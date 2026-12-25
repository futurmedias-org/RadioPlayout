//! `CueEditorViewModelTests.cs`, `ExtendedMarkersTests.cs` (partie editeur) et `ListenFromPointTests.cs` (partie editeur de cue).

use std::{path::Path, rc::Rc, sync::Arc};

use radio_client_presentation::{
    services::ManualUiClock,
    view_models::{CueEditorViewModel, CueSource, CueTransportState, MarkerRowViewModel},
};
use radio_contracts::{CuePointsDto, MediaCueDto};
use radio_ui::instruments::CueMarker;

use crate::{
    cue_fakes::{FakeCueAudition, FakeCueStore, media, sound},
    harness::{Scratch, ms, wait},
    support::{can, finish, run, run_with},
};

fn item(file: &Path) -> MediaCueDto {
    let auto = CuePointsDto {
        cue_in_ms: 120,
        cue_out_ms: Some(184_500),
        outro_start_ms: Some(179_000),
        segue_ms: Some(181_000),
        gain_db: -3.5,
        ..CuePointsDto::default()
    };
    media(42, "Houdini", "Dua Lipa", file, 185_000, auto)
}

fn with_hook(file: &Path) -> MediaCueDto {
    let mut item = item(file);
    for cues in [&mut item.auto, &mut item.effective] {
        cues.hook_in_ms = Some(60_000);
        cues.hook_out_ms = Some(70_000);
        cues.hook_fade_ms = Some(1500);
    }
    item
}

struct Rig {
    vm: Rc<CueEditorViewModel>,
    store: Arc<FakeCueStore>,
    audio: Arc<FakeCueAudition>,
    clock: ManualUiClock,
    file: String,
    _scratch: Scratch,
}

impl Rig {
    fn new(item: impl FnOnce(&Path) -> MediaCueDto) -> Self {
        let scratch = Scratch::new();
        let item = item(&sound(scratch.dir(), "titre.wav"));
        let (id, file) = (item.media_item_id, item.file_path.clone());
        let store = FakeCueStore::of([item]);
        let (audio, clock) = (Arc::<FakeCueAudition>::default(), ManualUiClock::default());
        let vm = CueEditorViewModel::new(CueSource::Store(store.clone()), audio.clone(), &clock);
        load(&vm, id);
        Self {
            vm,
            store,
            audio,
            clock,
            file,
            _scratch: scratch,
        }
    }

    fn row(&self, marker: CueMarker) -> &MarkerRowViewModel {
        row(&self.vm, marker)
    }

    fn last(&self) -> (i32, Option<i32>) {
        self.audio.last().unwrap()
    }
}

pub fn load(vm: &Rc<CueEditorViewModel>, id: i64) {
    let vm = vm.clone();
    wait(async move { vm.load(id).await });
}

pub fn row(vm: &CueEditorViewModel, marker: CueMarker) -> &MarkerRowViewModel {
    vm.marker_rows.iter().find(|row| row.marker == marker).unwrap()
}

#[test]
fn load_exposes_effective_markers_waveform_and_origin_flags() {
    let rig = Rig::new(item);
    let vm = &rig.vm;
    assert_eq!(vm.title.get(), "Houdini");
    assert_eq!(vm.cue_in_ms(), 120);
    assert_eq!(vm.cue_out_ms(), 184_500);
    assert_eq!(vm.segue_ms(), Some(181_000));
    assert_eq!(vm.intro_end_ms(), None);
    assert_eq!(vm.peaks().unwrap().len(), 9250);
    assert!(!vm.is_manual(CueMarker::CueIn));
    assert!(!vm.is_dirty.get());
    assert!(!can(&vm.save_command));
    assert_eq!(vm.air_length_text(), "3:00.88", "enchainement − debut = 180 880 ms");
    assert!(vm.can_audition());
    assert_eq!(vm.loudness_text.get(), "−14,5 LUFS (gain −3,5 dB)");
    assert_eq!(vm.replay_gain_text.get(), "ReplayGain +3,5 dB");
}

#[test]
fn moving_a_marker_makes_it_manual_dirty_and_keeps_order() {
    let rig = Rig::new(item);
    let vm = &rig.vm;
    vm.move_marker(CueMarker::Segue, 170_000, false);
    assert_eq!(vm.segue_ms(), Some(170_000));
    assert!(vm.is_manual(CueMarker::Segue));
    assert!(vm.is_dirty.get());
    assert!(!vm.has_errors());

    vm.move_marker(CueMarker::CueOut, 160_000, false);
    assert_eq!(vm.cue_out_ms(), 160_000);
    assert_eq!(vm.segue_ms(), Some(160_000), "pousse : il ne peut pas depasser la fin");
    assert_eq!(vm.outro_start_ms(), Some(160_000));

    vm.move_marker(CueMarker::CueIn, 170_000, false);
    assert_eq!(vm.cue_in_ms(), 159_990, "le debut reste 10 ms avant la fin");

    vm.move_marker(CueMarker::IntroEnd, 1_000_000, false);
    assert_eq!(vm.intro_end_ms(), vm.segue_ms(), "l'intro est bornee par l'enchainement");
    vm.move_marker(CueMarker::IntroEnd, -50, false);
    assert_eq!(vm.intro_end_ms(), Some(vm.cue_in_ms()));
}

#[test]
fn nudge_and_set_at_playhead_act_on_the_selected_marker() {
    let rig = Rig::new(item);
    let vm = &rig.vm;
    run_with(&vm.select_marker_command, CueMarker::CueIn);
    run_with(&vm.nudge_command, 100);
    assert_eq!(vm.cue_in_ms(), 220);
    run_with(&vm.nudge_command, -1000);
    assert_eq!(vm.cue_in_ms(), 0, "borne a 0");
    run_with(&vm.select_marker_command, CueMarker::Segue);
    vm.seek(150_000);
    run(&vm.set_at_playhead_command);
    assert_eq!(vm.segue_ms(), Some(150_000));
    assert!(vm.is_manual(CueMarker::Segue));
}

#[test]
fn reset_returns_the_selected_marker_to_its_automatic_value() {
    let rig = Rig::new(item);
    let vm = &rig.vm;
    vm.move_marker(CueMarker::Segue, 100_000, false);
    run_with(&vm.select_marker_command, CueMarker::Segue);
    run(&vm.reset_selected_command);
    assert_eq!(vm.segue_ms(), Some(181_000));
    assert!(!vm.is_manual(CueMarker::Segue));
    assert!(vm.is_dirty.get(), "retirer une surcharge est une modification a enregistrer");
}

#[test]
fn save_sends_only_manual_overrides_and_revert_all_restores_the_loaded_state() {
    let rig = Rig::new(item);
    let vm = &rig.vm;
    vm.move_marker(CueMarker::Segue, 170_000, false);
    vm.move_marker(CueMarker::CueIn, 0, false);
    run_with(&vm.set_gain_command, -2.0);
    finish(&vm.save_command);
    let saved = rig.store.last_saved().unwrap();
    assert_eq!(saved.segue_ms, Some(170_000));
    assert_eq!(saved.cue_in_ms, Some(0));
    assert_eq!(saved.cue_out_ms, None, "jamais touche : pas de surcharge");
    assert_eq!(saved.gain_override_db, Some(-2.0));
    assert!(!vm.is_dirty.get());
    assert_eq!(vm.status.get(), "Marqueurs enregistrés");

    vm.move_marker(CueMarker::CueOut, 100_000, false);
    assert!(vm.is_dirty.get());
    run(&vm.revert_all_command);
    assert_eq!(vm.cue_out_ms(), 184_500);
    assert_eq!(vm.segue_ms(), Some(170_000), "la valeur enregistree est conservee");
    assert!(!vm.is_dirty.get());
}

#[test]
fn invalid_state_blocks_save_and_shows_errors() {
    let rig = Rig::new(item);
    let vm = &rig.vm;
    run_with(&vm.set_fade_out_command, 45_000);
    assert!(vm.has_errors());
    assert!(vm.errors_text().contains("fondu"), "{}", vm.errors_text());
    assert!(!can(&vm.save_command));
    assert_eq!(rig.store.last_saved(), None);
    assert!(vm.handle_key("Return"));
    assert!(vm.status.get().starts_with("Corrigez les marqueurs avant d'enregistrer : "));
}

/// La re-notification du C#, qui re-enfonce le segment, est affaire de vue : ici la valeur ne bouge pas.
#[test]
fn set_fade_out_with_the_current_value_neither_pushes_undo_nor_dirties() {
    let rig = Rig::new(item);
    let vm = &rig.vm;
    let initial = vm.fade_out_ms().unwrap_or(0);

    run_with(&vm.set_fade_out_command, 2000);
    assert_eq!(vm.fade_out_ms(), Some(2000));
    assert!(vm.is_dirty.get());
    assert!(can(&vm.undo_command));

    run_with(&vm.set_fade_out_command, 2000);
    assert_eq!(vm.fade_out_ms(), Some(2000));

    run(&vm.undo_command);
    assert_eq!(vm.fade_out_ms().unwrap_or(0), initial);
    assert!(!can(&vm.undo_command), "le second clic n'a pas empile d'entree vide");
    assert!(!vm.is_dirty.get());

    run_with(&vm.set_fade_out_command, initial);
    assert!(!vm.is_dirty.get());
    assert!(!can(&vm.undo_command));
}

#[test]
fn audition_commands_play_the_right_ranges_and_the_playhead_follows() {
    let rig = Rig::new(item);
    let vm = &rig.vm;
    run(&vm.play_intro_command);
    assert_eq!(rig.last(), (120, Some(184_500)), "sans intro, on ecoute jusqu'a la fin");
    assert_eq!(rig.audio.last_path(), Some(rig.file.clone()));
    assert_eq!(rig.audio.last_gain(), Some(-3.5));
    vm.move_marker(CueMarker::IntroEnd, 12_000, false);
    run(&vm.play_intro_command);
    assert_eq!(rig.last(), (120, Some(12_000)));
    run(&vm.play_segue_command);
    assert_eq!(rig.last(), (178_000, Some(184_500)), "3 s avant l'enchainement, jusqu'a la fin");
    run(&vm.play_end_command);
    assert_eq!(rig.last().0, 179_500);

    rig.audio.reaches(180_000);
    rig.audio.sounds((0.5, 0.25));
    rig.clock.advance(ms(40));
    assert_eq!(vm.playhead_ms.get(), 180_000);
    assert!(vm.is_playing.get());
    assert!(!vm.meter.is_silent());
    rig.audio.ends();
    rig.clock.advance(ms(40));
    assert!(!vm.is_playing.get());

    run(&vm.toggle_play_command);
    assert_eq!(rig.last().0, vm.playhead_ms.get());
    run(&vm.toggle_play_command);
    assert!(!vm.is_playing.get());

    run(&vm.return_to_start_command);
    assert_eq!(vm.playhead_ms.get(), 180_000, "⏹ ramene la ou la derniere lecture a demarre");
}

#[test]
fn audition_is_refused_when_the_file_is_missing_on_this_workstation() {
    let rig = Rig::new(|_| item(Path::new("/nexiste/pas.flac")));
    let vm = &rig.vm;
    assert!(!vm.can_audition());
    assert_eq!(vm.transport_state(), CueTransportState::Unavailable);
    run(&vm.play_from_playhead_command);
    assert_eq!(rig.audio.last(), None);
    assert_eq!(vm.status.get(), "Pré-écoute indisponible : fichier absent sur ce poste");
}

/// Le C# laissait l'erreur de la carte son sortir de la commande.
#[test]
fn an_audition_that_fails_is_said_and_leaves_the_transport_stopped() {
    let rig = Rig::new(item);
    rig.audio.fail("carte son débranchée");
    run(&rig.vm.play_from_playhead_command);
    assert_eq!(rig.vm.status.get(), "Pré-écoute impossible : carte son débranchée");
    assert!(!rig.vm.is_playing.get());
}

#[test]
fn zoom_keeps_the_anchor_in_place_and_stays_inside_the_file() {
    let rig = Rig::new(item);
    let vm = &rig.vm;
    assert_eq!(vm.view_length_ms.get(), 185_000);
    vm.zoom(2.0, 100_000);
    assert_eq!(vm.view_length_ms.get(), 92_500);
    assert!(vm.view_start_ms.get() + vm.view_length_ms.get() <= 185_000);
    assert!((50_000..=60_000).contains(&vm.view_start_ms.get()));
    vm.zoom(100.0, 0);
    assert_eq!(vm.view_length_ms.get(), 2000, "zoom minimal 2 s");
    assert_eq!(vm.view_start_ms.get(), 0);
    vm.scroll(-5000);
    assert_eq!(vm.view_start_ms.get(), 0);
    run(&vm.zoom_all_command);
    assert_eq!(vm.view_length_ms.get(), 185_000);
    run_with(&vm.select_marker_command, CueMarker::Segue);
    run(&vm.zoom_selected_command);
    assert_eq!(vm.view_length_ms.get(), 20_000);
    assert_eq!(vm.view_start_ms.get(), 165_000, "borne a la fin du fichier");
}

/// Un element change ailleurs est relu ; une edition en cours n'est jamais ecrasee.
#[test]
fn an_element_changed_elsewhere_is_read_again_and_never_overwrites_an_edit() {
    let rig = Rig::new(item);
    let vm = &rig.vm;
    let change = |segue: i32| {
        rig.store.change(42, |item| {
            item.manual.segue_ms = Some(segue);
            item.effective.segue_ms = Some(segue);
        });
        let vm = vm.clone();
        wait(async move { vm.on_external_change().await });
    };
    vm.zoom(2.0, 100_000);
    let view = (vm.view_start_ms.get(), vm.view_length_ms.get());
    change(150_000);
    assert_eq!(vm.segue_ms(), Some(150_000));
    assert_eq!((vm.view_start_ms.get(), vm.view_length_ms.get()), view, "le zoom est garde");
    assert!(!vm.has_external_change.get());

    vm.move_marker(CueMarker::CueIn, 500, false);
    change(140_000);
    assert!(vm.has_external_change.get());
    assert_eq!((vm.segue_ms(), vm.cue_in_ms()), (Some(150_000), 500));

    let reload = vm.clone();
    wait(async move { reload.reload_from_server().await });
    assert_eq!((vm.segue_ms(), vm.cue_in_ms()), (Some(140_000), 120));
    assert!(!vm.has_external_change.get());
}

/// Un glisser complet compte pour une seule annulation.
#[test]
fn a_whole_drag_is_one_undo_step() {
    let rig = Rig::new(item);
    let vm = &rig.vm;
    for at in [170_000, 169_000, 168_000] {
        vm.move_marker(CueMarker::Segue, at, true);
    }
    run(&vm.end_drag_command);
    vm.move_marker(CueMarker::Segue, 167_000, true);
    assert_eq!(vm.undo_depth(), 2);
    vm.undo();
    assert_eq!(vm.segue_ms(), Some(168_000));
    assert_eq!(vm.status.get(), "Annulé (1 restant)");
    vm.undo();
    assert_eq!(vm.segue_ms(), Some(181_000));
    assert_eq!(vm.status.get(), "Annulé");
    assert!(!vm.is_dirty.get());
}

// ---- marqueurs etendus

#[test]
fn marker_rows_cover_every_marker_with_value_origin_and_colour_key() {
    let rig = Rig::new(with_hook);
    let vm = &rig.vm;
    assert_eq!(vm.marker_rows.len(), 12);
    for (index, row) in vm.marker_rows.iter().enumerate() {
        assert_eq!(row.marker as usize, index);
        assert!(
            !row.label.is_empty() && !row.hint.is_empty(),
            "couleur toujours doublee d'un libelle"
        );
    }
    let cue_in = rig.row(CueMarker::CueIn);
    assert_eq!(cue_in.value_text(), "0:00.12");
    assert_eq!(cue_in.origin_text(), "auto");
    assert!(cue_in.is_selected());
    assert_eq!(cue_in.color_key, "Brush.Ready");
    let hook = rig.row(CueMarker::HookIn);
    assert!(hook.has_value(), "detecte a l'analyse");
    assert_eq!(hook.origin_text(), "auto");
    assert_eq!(hook.reset_label(), "Auto");
    assert!(!hook.can_reset(), "deja a la valeur automatique");
    let anchor = rig.row(CueMarker::Anchor);
    assert!(!anchor.has_value());
    assert_eq!(anchor.value_text(), "—");
    assert_eq!(anchor.origin_text(), "non posé");
    assert_eq!(anchor.reset_label(), "Effacer");
    assert_eq!(vm.hook_text(), "1:00.00 → 1:10.00 (10 s, fondu 1,5 s)");
    assert_eq!(vm.loop_text(), "pas de boucle");
}

#[test]
fn row_buttons_set_nudge_reset_and_test_the_marker() {
    let rig = Rig::new(with_hook);
    let vm = &rig.vm;
    let intro2 = rig.row(CueMarker::Intro2);
    vm.seek(12_000);
    run(&intro2.set_here_command);
    assert_eq!(vm.selected_marker.get(), CueMarker::Intro2);
    assert_eq!(vm.intro2_ms(), Some(12_000));
    assert!(intro2.is_manual());
    assert_eq!(intro2.origin_text(), "manuel");
    assert!(vm.is_dirty.get());

    run_with(&intro2.nudge_command, 100);
    assert_eq!(vm.intro2_ms(), Some(12_100));
    run_with(&intro2.nudge_command, -100);
    assert_eq!(vm.intro2_ms(), Some(12_000));

    // Intro 2 apres la fin d'intro, Intro 3 apres Intro 2.
    vm.move_marker(CueMarker::IntroEnd, 14_000, false);
    vm.move_marker(CueMarker::Intro2, 13_000, false);
    assert_eq!(vm.intro2_ms(), Some(14_000));
    vm.move_marker(CueMarker::Intro3, 10_000, false);
    assert_eq!(vm.intro3_ms(), Some(14_000));
    assert!(!vm.has_errors());

    run(&intro2.test_command);
    assert_eq!(rig.last(), (11_000, Some(16_000)), "3 s avant, 2 s apres");
    run(&rig.row(CueMarker::CueOut).test_command);
    assert_eq!(rig.last(), (179_500, Some(184_500)), "5 s jusqu'a la fin");

    finish(&vm.save_command);
    let saved = rig.store.last_saved().unwrap();
    assert_eq!(saved.intro2_ms, Some(14_000));
    assert_eq!(saved.intro3_ms, Some(14_000));
    assert_eq!(saved.intro_end_ms, Some(14_000));
    assert_eq!(saved.hook_in_ms, None, "pas touche : il reste automatique");
    assert_eq!(saved.anchor_ms, None);

    run(&intro2.reset_command);
    assert_eq!(vm.intro2_ms(), None, "pas de valeur automatique");
    assert!(!intro2.has_value());
    assert!(vm.is_dirty.get());
}

#[test]
fn hook_and_loop_move_as_pairs_and_reset_together() {
    let rig = Rig::new(with_hook);
    let vm = &rig.vm;
    vm.move_marker(CueMarker::HookIn, 100_000, false);
    assert_eq!(vm.hook_in_ms(), Some(100_000));
    assert_eq!(vm.hook_out_ms(), Some(110_000), "la fin suit quand elle etait avant le debut");
    assert!(vm.is_manual(CueMarker::HookIn) && vm.is_manual(CueMarker::HookOut));
    vm.move_marker(CueMarker::HookOut, 104_000, false);
    assert_eq!(vm.hook_out_ms(), Some(104_000));
    run(&vm.play_hook_command);
    assert_eq!(rig.last(), (100_000, Some(104_000)));
    run_with(&vm.set_hook_fade_command, 500);
    assert!(vm.hook_text().ends_with("(4 s, fondu 0,5 s)"), "{}", vm.hook_text());

    vm.move_marker(CueMarker::LoopOut, 50_000, false);
    assert_eq!(vm.loop_in_ms(), Some(42_000), "un debut de boucle est cree 8 s avant");
    assert_eq!(vm.loop_out_ms(), Some(50_000));
    run(&vm.play_loop_command);
    assert_eq!(rig.last(), (42_000, Some(50_000)));

    vm.move_marker(CueMarker::Anchor, 130_000, false);
    assert!(!vm.has_errors());
    finish(&vm.save_command);
    let saved = rig.store.last_saved().unwrap();
    assert_eq!(
        (saved.hook_in_ms, saved.hook_out_ms, saved.hook_fade_ms),
        (Some(100_000), Some(104_000), Some(500))
    );
    assert_eq!((saved.loop_in_ms, saved.loop_out_ms), (Some(42_000), Some(50_000)));
    assert_eq!(saved.anchor_ms, Some(130_000));

    run(&rig.row(CueMarker::HookOut).reset_command);
    assert_eq!(vm.hook_in_ms(), Some(60_000), "les deux bornes ensemble");
    assert_eq!(vm.hook_out_ms(), Some(70_000));
    assert_eq!(vm.hook_fade_ms(), Some(1500));
    run(&rig.row(CueMarker::LoopIn).reset_command);
    assert_eq!((vm.loop_in_ms(), vm.loop_out_ms()), (None, None));
    assert_eq!(vm.loop_text(), "pas de boucle");
}

#[test]
fn invalid_extended_markers_block_saving_with_a_readable_message() {
    let rig = Rig::new(with_hook);
    let vm = &rig.vm;
    vm.move_marker(CueMarker::Anchor, 130_000, false);
    vm.move_marker(CueMarker::CueOut, 120_000, false);
    assert!(vm.has_errors());
    assert!(vm.errors_text().contains("ancre"), "{}", vm.errors_text());
    assert!(rig.row(CueMarker::Anchor).has_error());
    assert!(!can(&vm.save_command));
    run(&rig.row(CueMarker::Anchor).reset_command);
    assert!(!vm.has_errors());
}

/// Le champ de temps d'une ligne : une valeur lisible place le marqueur, le reste est dit et remis.
#[test]
fn a_typed_time_moves_the_marker_and_an_unreadable_one_is_put_back() {
    let rig = Rig::new(item);
    let segue = rig.row(CueMarker::Segue);
    assert_eq!(segue.edit_text.get(), "3:01.00");
    segue.edit_text.set("2:50");
    assert!(segue.commit_edit());
    assert_eq!(rig.vm.segue_ms(), Some(170_000));
    segue.edit_text.set("abc");
    assert!(!segue.commit_edit());
    assert_eq!(
        rig.vm.status.get(),
        "Enchaînement : temps illisible « abc » (attendu m:ss.cc, par exemple 2:35.12)"
    );
    assert_eq!(segue.edit_text.get(), "2:50.00");
    segue.edit_text.set("9:00");
    assert!(segue.commit_edit());
    assert_eq!(rig.vm.status.get(), "Enchaînement ramené à 3:04.50 (entre ses voisins)");
    segue.edit_text.set("");
    assert!(segue.commit_edit());
    assert_eq!(rig.vm.segue_ms(), Some(181_000));
}

// ---- ecouter depuis le point

fn with_intro(file: &Path) -> MediaCueDto {
    let mut item = item(file);
    item.auto.intro_end_ms = Some(20_000);
    item.effective.intro_end_ms = Some(20_000);
    item
}

#[test]
fn cue_editor_shift_p_plays_exactly_from_the_chosen_marker_while_p_keeps_its_lead() {
    let rig = Rig::new(with_intro);
    let vm = &rig.vm;
    run_with(&vm.select_marker_command, CueMarker::Segue);
    assert!(vm.handle_key("P"));
    assert_eq!(rig.last().0, 178_000, "3 s avant l'enchainement");
    assert!(vm.handle_key("Shift+P"));
    assert_eq!(rig.last().0, 181_000, "sans avance");
    assert_eq!(vm.playhead_ms.get(), 181_000);

    run_with(&vm.select_marker_command, CueMarker::CueOut);
    run(&vm.play_from_selected_command);
    assert_eq!(rig.last().0, 184_500);
}

#[test]
fn cue_editor_play_from_an_unset_marker_says_so_instead_of_playing_the_start() {
    let rig = Rig::new(with_intro);
    run_with(&rig.vm.select_marker_command, CueMarker::Anchor);
    run(&rig.vm.play_from_selected_command);
    assert_eq!(rig.audio.last(), None);
    assert_eq!(rig.vm.status.get(), "Marqueur non posé");
}

/// Un editeur lache ne garde ni l'horloge ni ses lignes.
#[test]
fn a_released_editor_goes_away() {
    let rig = Rig::new(item);
    let (editor, row) = (Rc::downgrade(&rig.vm), Rc::downgrade(&rig.vm.marker_rows[0]));
    rig.vm.move_marker(CueMarker::Segue, 170_000, false);
    drop(rig.vm);
    assert!(editor.upgrade().is_none() && row.upgrade().is_none());
}
