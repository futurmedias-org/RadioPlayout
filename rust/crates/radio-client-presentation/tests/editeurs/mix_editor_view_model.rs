//! `MixEditorViewModelTests.cs` et `ListenFromPointTests.cs` (partie editeur de mix).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Mutex},
};

use radio_client_core::{
    Error, Result,
    mix_auditioner::{MixAudition, MixAuditionRequest},
};
use radio_client_presentation::{
    services::{ConfirmSeverity, DialogService, ManualUiClock, StubDialogService, answered},
    view_models::{
        AuditionMeterViewModel, ItemStatus, ItemType, LineCuesSender, MixEditorViewModel, PlaylistItemFacts, PlaylistItemViewModel,
        mix_editor_view_model::say,
    },
};
use radio_contracts::CuePointsDto;
use radio_ui::instruments::{MixHandle, MixHandleMove};

use crate::{
    cue_fakes::{FakeCueStore, media, sound},
    harness::{Scratch, ms, seconds, wait},
    support::{can, finish, run, run_with},
};

#[derive(Default)]
struct Heard {
    requests: Vec<MixAuditionRequest>,
    stops: usize,
    is_playing: bool,
    previous_ms: Option<i32>,
    next_ms: Option<i32>,
    peak: (f32, f32),
    failure: Option<&'static str>,
}

#[derive(Default)]
struct FakeMixAudition(Mutex<Heard>);

impl FakeMixAudition {
    fn with<T>(&self, change: impl FnOnce(&mut Heard) -> T) -> T {
        change(&mut self.0.lock().unwrap())
    }

    fn last(&self) -> MixAuditionRequest {
        self.with(|heard| heard.requests.last().unwrap().clone())
    }

    fn stops(&self) -> usize {
        self.with(|heard| heard.stops)
    }
}

impl MixAudition for FakeMixAudition {
    fn is_available(&self) -> bool {
        true
    }

    fn is_playing(&self) -> bool {
        self.with(|heard| heard.is_playing)
    }

    fn previous_position_ms(&self) -> Option<i32> {
        self.with(|heard| heard.previous_ms)
    }

    fn next_position_ms(&self) -> Option<i32> {
        self.with(|heard| heard.next_ms)
    }

    fn peak(&self) -> (f32, f32) {
        self.with(|heard| heard.peak)
    }

    fn play_transition(&self, request: &MixAuditionRequest) -> Result<()> {
        self.with(|heard| {
            if let Some(failure) = heard.failure {
                return Err(Error::InvalidOperation(failure.to_owned()));
            }
            heard.requests.push(request.clone());
            heard.is_playing = true;
            Ok(())
        })
    }

    fn stop(&self) {
        self.with(|heard| {
            heard.is_playing = false;
            heard.stops += 1;
        });
    }
}

type Applied = Rc<RefCell<Vec<(i64, CuePointsDto)>>>;

struct Rig {
    vm: Rc<MixEditorViewModel>,
    store: Arc<FakeCueStore>,
    audio: Arc<FakeMixAudition>,
    applied: Applied,
    clock: ManualUiClock,
    _scratch: Scratch,
}

const NO_ONE: i64 = 999;

impl Rig {
    fn new() -> Self {
        Self::with(None, None)
    }

    fn with(dialogs: Option<Rc<dyn DialogService>>, next_fade_in_ms: Option<i32>) -> Self {
        let scratch = Scratch::new();
        let previous = CuePointsDto {
            cue_in_ms: 500,
            cue_out_ms: Some(199_000),
            intro_end_ms: Some(8000),
            outro_start_ms: Some(190_000),
            segue_ms: Some(195_000),
            fade_out_ms: Some(3000),
            gain_db: -1.0,
            ..CuePointsDto::default()
        };
        let next = CuePointsDto {
            cue_in_ms: 200,
            cue_out_ms: Some(179_500),
            intro_end_ms: Some(6000),
            segue_ms: Some(175_000),
            fade_in_ms: next_fade_in_ms,
            ..CuePointsDto::default()
        };
        let store = FakeCueStore::of([
            media(10, "Titre 10", "Artiste", &sound(scratch.dir(), "a.wav"), 200_000, previous),
            media(11, "Titre 11", "Artiste", &sound(scratch.dir(), "b.wav"), 180_000, next),
        ]);
        let (audio, applied, clock) = (Arc::<FakeMixAudition>::default(), Applied::default(), ManualUiClock::default());
        let sent = applied.clone();
        let send: LineCuesSender = Rc::new(move |line, cues| {
            sent.borrow_mut().push((line, cues));
            answered((line == NO_ONE).then(|| "refus".to_owned()))
        });
        let vm = MixEditorViewModel::new(store.clone(), audio.clone(), &clock, send, dialogs);
        Self {
            vm,
            store,
            audio,
            applied,
            clock,
            _scratch: scratch,
        }
    }

    fn open(&self, previous: Rc<PlaylistItemViewModel>) {
        let (vm, next) = (self.vm.clone(), line(2, 11, None));
        wait(async move { vm.open(&previous, &next).await });
    }
}

fn line(id: i64, media: i64, cues: Option<CuePointsDto>) -> Rc<PlaylistItemViewModel> {
    let line = PlaylistItemViewModel::of(PlaylistItemFacts {
        id,
        media_item_id: Some(media),
        file_path: String::new(),
        type_: ItemType::Music,
        artist: "Artiste".to_owned(),
        title: format!("Titre {media}"),
        duration: seconds(200),
        intro: seconds(0),
        outro: seconds(0),
        category: "Musique".to_owned(),
    });
    line.status.set(ItemStatus::Queued);
    line.cues.replace(cues);
    line
}

/// Enchainement et fondu de la ligne differents de ceux du titre.
fn own_cues() -> CuePointsDto {
    CuePointsDto {
        cue_in_ms: 500,
        cue_out_ms: Some(199_000),
        intro_end_ms: Some(8000),
        outro_start_ms: Some(190_000),
        segue_ms: Some(192_000),
        fade_out_ms: Some(2000),
        gain_db: -1.0,
        ..CuePointsDto::default()
    }
}

#[track_caller]
fn near(value: f64, expected: f64) {
    assert!((value - expected).abs() < 0.01, "{value} au lieu de {expected}");
}

#[test]
fn open_uses_line_cues_when_known_else_media_effective_and_frames_the_transition() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.open(line(1, 10, Some(own_cues())));
    assert!(vm.is_loaded.get());
    assert_eq!(vm.segue_ms(), 192_000, "les marqueurs de ligne priment");
    assert_eq!(vm.prev_fade_out_ms(), 2000);
    assert_eq!(vm.next_cue_in_ms(), 200, "sans marqueurs de ligne : ceux du titre");
    assert_eq!(vm.overlap_text(), "Chevauchement 7 s");
    assert_eq!(vm.view_start_ms.get(), 162_000);
    assert_eq!(vm.view_length_ms.get(), 60_000);
    assert!(!vm.is_dirty());
    assert!(can(&vm.reset_command), "les valeurs du titre different de la ligne");
    assert!(vm.can_audition());
    assert_eq!(vm.prev_peaks().unwrap().len(), 10_000);
}

#[test]
fn handles_move_by_drag_and_nudge_and_apply_writes_both_lines() {
    let rig = Rig::new();
    let vm = &rig.vm;
    assert!(!can(&vm.play_transition_command), "rien n'est encore charge");
    rig.open(line(1, 10, None));
    let to = MixHandleMove {
        handle: MixHandle::Segue,
        timeline_ms: 193_000,
    };
    run_with(&vm.move_handle_to_command, Rc::new(to));
    assert_eq!(vm.segue_ms(), 193_000);
    assert_eq!(vm.selected_handle.get(), MixHandle::Segue);
    assert!(vm.is_dirty());
    vm.move_handle(MixHandle::PrevFadeEnd, 195_500);
    assert_eq!(vm.prev_fade_out_ms(), 2500);
    vm.move_handle(MixHandle::NextFadeEnd, 194_200);
    assert_eq!(vm.next_fade_in_ms(), 1200);
    vm.move_handle(MixHandle::NextCueIn, 192_000);
    assert_eq!(vm.next_cue_in_ms(), 1200, "l'onde tiree d'1 s vers la gauche : debut 1 s plus tard");
    run_with(&vm.select_handle_command, MixHandle::PrevCueOut);
    run_with(&vm.nudge_command, -1000);
    assert_eq!(vm.prev_cue_out_ms(), 198_000);
    assert!(!vm.has_errors());

    finish(&vm.apply_command);
    let applied = rig.applied.borrow();
    assert_eq!(applied.len(), 2);
    let (previous, next) = (&applied[0], &applied[1]);
    assert_eq!((previous.0, next.0), (1, 2));
    assert_eq!(previous.1.segue_ms, Some(193_000));
    assert_eq!(previous.1.cue_out_ms, Some(198_000));
    assert_eq!(previous.1.fade_out_ms, Some(2500));
    assert_eq!(next.1.cue_in_ms, 1200);
    assert_eq!(next.1.fade_in_ms, Some(1200));
    assert!(!vm.is_dirty(), "la transition appliquee devient la reference");
    assert_eq!(vm.status.get(), "Transition appliquée aux deux lignes de la playlist");
}

#[test]
fn listening_plays_ten_seconds_before_the_segue_and_playheads_follow_the_timeline() {
    let rig = Rig::new();
    let vm = &rig.vm;
    let on_air = line(1, 10, None);
    on_air.status.set(ItemStatus::Playing);
    rig.open(on_air);
    assert!(vm.previous_is_on_air.get());
    run(&vm.play_transition_command);
    let asked = rig.audio.last();
    assert_eq!(asked.previous_start_ms, 185_000);
    assert_eq!(asked.previous_segue_ms, 195_000);
    assert_eq!(asked.previous_cue_out_ms, 199_000);
    assert_eq!(asked.previous_fade_out_ms, 3000);
    assert_eq!(asked.next_cue_in_ms, 200);
    assert_eq!(asked.previous_gain_db, -1.0);
    assert!(vm.is_playing.get());

    rig.audio
        .with(|heard| (heard.previous_ms, heard.next_ms) = (Some(196_000), Some(1200)));
    rig.clock.advance(ms(100));
    assert_eq!(vm.prev_playhead_ms.get(), Some(196_000));
    assert_eq!(vm.next_playhead_ms.get(), Some(196_000), "meme instant sur l'axe");

    run(&vm.segue_at_playhead_command);
    assert_eq!(vm.segue_ms(), 196_000);

    rig.audio.with(|heard| heard.is_playing = false);
    rig.clock.advance(ms(100));
    assert!(!vm.is_playing.get());
    assert_eq!(vm.prev_playhead_ms.get(), None);
}

#[test]
fn reset_returns_to_media_values_revert_to_the_line_and_apply_to_media_saves_manual_cues() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.open(line(1, 10, Some(own_cues())));
    run(&vm.reset_command);
    assert_eq!((vm.segue_ms(), vm.prev_fade_out_ms()), (195_000, 3000), "valeurs du titre");
    run(&vm.revert_command);
    assert_eq!(vm.segue_ms(), 192_000, "valeurs de la ligne");
    assert!(!vm.is_dirty());

    vm.move_handle(MixHandle::Segue, 191_000);
    vm.move_handle(MixHandle::NextFadeEnd, 191_800);
    finish(&vm.apply_to_media_command);
    let saved = rig.store.saved();
    assert_eq!(saved.len(), 2);
    let ((first, previous), (second, next)) = (&saved[0], &saved[1]);
    assert_eq!((*first, *second), (10, 11));
    assert_eq!(
        (previous.segue_ms, previous.cue_out_ms, previous.fade_out_ms),
        (Some(191_000), Some(199_000), Some(2000))
    );
    assert_eq!((next.cue_in_ms, next.fade_in_ms), (Some(200), Some(800)));
    assert_eq!(rig.applied.borrow().len(), 2, "les lignes suivent aussi");
    assert!(!can(&vm.reset_command), "les titres portent maintenant ces valeurs");
    assert_eq!(
        vm.status.get(),
        "Marqueurs enregistrés dans les deux titres et appliqués aux deux lignes"
    );
}

#[test]
fn refusal_from_the_air_controller_is_shown_and_keeps_the_edit_pending() {
    let rig = Rig::new();
    rig.open(line(NO_ONE, 10, None));
    rig.vm.move_handle(MixHandle::Segue, 193_000);
    finish(&rig.vm.apply_command);
    assert!(rig.vm.has_error.get());
    assert_eq!(rig.vm.status.get(), "Refusé : refus");
    assert!(rig.vm.is_dirty());
}

#[test]
fn enter_applies_then_closes_saving_to_the_titles_is_confirmed_and_texts_use_the_glossary() {
    let dialogs = Rc::new(StubDialogService::default());
    dialogs.answer.set(false);
    let rig = Rig::with(Some(dialogs.clone()), None);
    let vm = &rig.vm;
    let closed = Rc::new(Cell::new(0));
    let count = closed.clone();
    let _closed = vm.close_requested.subscribe(move |()| count.set(count.get() + 1));
    rig.open(line(1, 10, None));
    assert_eq!(vm.segue_text(), "3:15.00");
    assert_eq!(vm.segue_detail_text(), "le précédent joue encore 4 s");
    assert_eq!(vm.prev_fade_text(), "3 s");
    assert_eq!(vm.next_fade_text(), "aucun");
    assert_eq!(vm.overlap_text(), "Chevauchement 4 s");
    assert_eq!(vm.describe_text(), "fondu de sortie 3 s · entrée sèche");
    assert_eq!(vm.selected_handle_text(), "Enchaînement");
    assert_eq!(
        say("Le départ du suivant doit être entre le cue-in et le cue-out du précédent."),
        "L'enchaînement doit être entre le début et la fin du précédent."
    );

    vm.move_handle(MixHandle::Segue, 194_000);
    finish(&vm.apply_to_media_command);
    let asked = dialogs.confirmations.take();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].verb, "Enregistrer dans les deux titres");
    assert_eq!(asked[0].severity, ConfirmSeverity::Normal);
    assert_eq!(
        asked[0].question,
        "Enregistrer cette transition dans « Artiste — Titre 10 » et « Artiste — Titre 11 » ?"
    );
    assert!(asked[0].detail.contains("toutes leurs prochaines diffusions"));
    assert!(rig.store.saved().is_empty(), "les titres ne changent pas");

    finish(&vm.apply_and_close_command);
    assert_eq!(rig.applied.borrow().len(), 2);
    assert_eq!(closed.get(), 1);
    assert!(!vm.is_dirty());
    finish(&vm.apply_and_close_command);
    assert_eq!(closed.get(), 2, "rien a appliquer : Entrée ferme seulement");
    assert_eq!(rig.applied.borrow().len(), 2);
}

/// Toutes les sorties arretent l'ecoute sans condition : l'editeur a pu se croire a l'arret pendant la releve entre les deux lecteurs.
#[test]
fn every_way_out_stops_the_audition_even_when_the_editor_believes_it_already_stopped() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.open(line(1, 10, None));
    run(&vm.play_transition_command);

    rig.audio.with(|heard| heard.is_playing = false);
    rig.clock.advance(ms(40));
    assert!(!vm.is_playing.get());
    assert_eq!(rig.audio.stops(), 1, "la fin constatee arrete l'auditionneur");
    assert!(!can(&vm.stop_command));

    vm.stop_audition();
    assert_eq!(rig.audio.stops(), 2);
    finish(&vm.apply_and_close_command);
    assert_eq!(rig.audio.stops(), 3);

    vm.dispose();
    assert_eq!(rig.audio.stops(), 4);
    rig.audio
        .with(|heard| (heard.is_playing, heard.previous_ms, heard.peak) = (true, Some(190_000), (0.5, 0.5)));
    rig.clock.advance(ms(40));
    assert_eq!(vm.prev_playhead_ms.get(), None, "editeur ferme : plus de tic");
    assert!(vm.meter.is_silent());
    vm.dispose();
    assert_eq!(rig.audio.stops(), 4);
}

#[test]
fn the_meter_reads_the_audition_peak_on_each_tick_and_falls_back_after_stop() {
    let rig = Rig::new();
    let vm = &rig.vm;
    let meter = &vm.meter;
    rig.open(line(1, 10, None));
    assert!(meter.is_silent());
    rig.audio.with(|heard| heard.peak = (0.5, 0.25));
    rig.clock.advance(ms(40));
    assert_eq!(
        meter.peak_left_db.get(),
        AuditionMeterViewModel::FLOOR_DB,
        "pas d'ecoute, pas de niveau"
    );

    run(&vm.play_transition_command);
    rig.clock.advance(ms(40));
    near(meter.peak_left_db.get(), -6.02);
    near(meter.peak_right_db.get(), -12.04);
    near(meter.bar_left_db.get(), -6.02);

    // −20 dBFS : les barres retombent a 24 dB/s.
    rig.audio.with(|heard| heard.peak = (0.1, 0.1));
    rig.clock.advance(ms(250));
    near(meter.peak_left_db.get(), -20.0);
    near(meter.bar_left_db.get(), -6.02 - 6.0);

    run(&vm.stop_command);
    rig.clock.advance(ms(500));
    assert_eq!(meter.peak_left_db.get(), AuditionMeterViewModel::FLOOR_DB);
    near(meter.bar_left_db.get(), -6.02 - 6.0 - 12.0);
    rig.clock.advance(seconds(5));
    assert!(meter.is_silent());
}

#[test]
fn mix_editor_listens_from_the_mix_point_itself_and_keeps_the_ten_second_lead_on_p() {
    let rig = Rig::with(None, Some(1500));
    rig.open(line(1, 10, None));
    run(&rig.vm.play_transition_command);
    assert_eq!(rig.audio.last().previous_start_ms, 185_000);

    run(&rig.vm.play_from_segue_command);
    let asked = rig.audio.last();
    assert_eq!(asked.previous_start_ms, 195_000, "exactement a l'enchainement");
    assert_eq!(asked.previous_segue_ms, 195_000, "le suivant demarre aussitot");
    assert_eq!(asked.previous_fade_out_ms, 3000);
    assert_eq!(asked.next_cue_in_ms, 200);
    assert_eq!(asked.next_fade_in_ms, 1500);
    assert!(rig.vm.is_playing.get());
}

/// Le C# laissait l'erreur sortir de la commande.
#[test]
fn an_audition_that_fails_is_said() {
    let rig = Rig::new();
    rig.open(line(1, 10, None));
    rig.audio.with(|heard| heard.failure = Some("carte son débranchée"));
    run(&rig.vm.play_transition_command);
    assert_eq!(rig.vm.status.get(), "Écoute impossible : carte son débranchée");
    assert!(rig.vm.has_error.get() && !rig.vm.is_playing.get());
}

/// Le C# effacait aussitot « Marqueurs indisponibles ».
#[test]
fn markers_that_cannot_be_read_are_said_and_the_line_still_opens() {
    let rig = Rig::new();
    rig.store.lose("serveur injoignable");
    rig.open(line(1, 10, None));
    assert_eq!(rig.vm.status.get(), "Marqueurs indisponibles : serveur injoignable");
    assert_eq!(rig.vm.segue_ms(), 197_000, "a defaut : 3 s avant la fin de la ligne");
    assert!(!can(&rig.vm.apply_to_media_command));
}
