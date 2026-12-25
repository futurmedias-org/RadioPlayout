//! `VoiceOverViewModelTests.cs`. La session de demonstration est dans `demo_voice_sessions.rs`.

use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
    sync::{Arc, Mutex},
};

use radio_audio::{
    AudioFormat,
    recording::{WavSampleFormat, WavWriter},
};
use radio_automation::{PlaylistEntry, voice_tracking::VoiceOverlayPlanResult};
use radio_client_core::Error;
use radio_client_presentation::{
    services::{ConfirmSeverity, ManualUiClock, StubDialogService, answered},
    session::{VoiceOverTake, VoiceSessions},
    view_models::{VoiceOverPlace, VoiceOverTimelineModel, VoiceOverViewModel},
};
use radio_contracts::{CuePointsDto, VoiceOverlayDto};
use radio_ui::{
    model::{Command, ToValue},
    value::Value,
};

use crate::{
    harness::{Scratch, ms, wait, wait_until},
    support::can,
    voice_fakes::{FakeOver, OverProbe},
};

fn host() -> PlaylistEntry {
    PlaylistEntry {
        id: 42,
        media_item_id: Some(4200),
        title: "Houdini".to_owned(),
        artist: "Dua Lipa".to_owned(),
        duration_ms: 200_000,
        file_path: r"C:\media\houdini.flac".to_owned(),
        cues: CuePointsDto {
            cue_out_ms: Some(200_000),
            intro_end_ms: Some(15_000),
            segue_ms: Some(195_000),
            fade_out_ms: Some(3000),
            ..CuePointsDto::default()
        },
        ..PlaylistEntry::default()
    }
}

fn existing() -> VoiceOverlayDto {
    VoiceOverlayDto {
        media_item_id: Some(77),
        file_path: r"C:\vt\voix.wav".to_owned(),
        title: "VT : Houdini".to_owned(),
        duration_ms: 12_400,
        cue_in_ms: 150,
        cue_out_ms: 12_150,
        offset_ms: 90_000,
        duck_db: -15.0,
        duck_down_ms: 500,
        duck_up_ms: 900,
        gain_db: 1.5,
    }
}

struct Rig {
    probes: Arc<Mutex<Vec<Arc<OverProbe>>>>,
    clock: Rc<ManualUiClock>,
    dialogs: Rc<StubDialogService>,
    vm: Rc<VoiceOverViewModel>,
    commits: Rc<RefCell<Vec<VoiceOverlayPlanResult>>>,
    removes: Rc<Cell<u32>>,
    closes: Rc<Cell<u32>>,
    failure: Rc<Cell<Option<&'static str>>>,
}

impl Rig {
    fn new() -> Self {
        Self::on(None)
    }

    fn on(existing: Option<VoiceOverlayDto>) -> Self {
        let probes = Arc::<Mutex<Vec<_>>>::default();
        let opened = probes.clone();
        let sessions = VoiceSessions::new(
            Arc::new(|_, _| unreachable!("aucune prise entre deux elements ici")),
            Arc::new(move |host| {
                let (over, probe) = FakeOver::new(host);
                opened.lock().unwrap().push(probe);
                Ok(VoiceOverTake::complete(over))
            }),
        );
        let (clock, dialogs) = (ManualUiClock::new(), Rc::<StubDialogService>::default());
        let rig = Self {
            probes,
            vm: VoiceOverViewModel::new(sessions, clock.clone(), dialogs.clone()),
            clock,
            dialogs,
            commits: Rc::default(),
            removes: Rc::default(),
            closes: Rc::default(),
            failure: Rc::default(),
        };
        let (commits, failure) = (rig.commits.clone(), rig.failure.clone());
        rig.vm.set_commit_handler(Rc::new(move |plan| {
            answered(match failure.get() {
                Some(reason) => Err(Error::InvalidOperation(reason.to_owned())),
                None => {
                    commits.borrow_mut().push(plan);
                    Ok("Voix posée.".to_owned())
                }
            })
        }));
        let removes = rig.removes.clone();
        rig.vm.set_remove_handler(Rc::new(move || {
            removes.set(removes.get() + 1);
            answered(Ok("Voix retirée.".to_owned()))
        }));
        let closes = rig.closes.clone();
        rig.vm
            .close_requested
            .on(&Rc::downgrade(&rig.vm), move |_, ()| closes.set(closes.get() + 1));
        let vm = rig.vm.clone();
        wait(async move {
            vm.open(VoiceOverPlace {
                existing,
                ..VoiceOverPlace::on(host())
            })
            .await;
        });
        rig
    }

    fn session(&self) -> Arc<OverProbe> {
        self.probes.lock().unwrap().last().unwrap().clone()
    }

    fn settled(&self) {
        let orders = self.vm.orders.clone();
        wait(async move { orders.settled().await });
    }

    #[track_caller]
    fn act(&self, command: &Command) {
        assert!(command.execute(&Value::Null), "action grisee");
        wait_until("la fin du geste", || !command.is_running());
        self.settled();
    }

    #[track_caller]
    fn act_with(&self, command: &Command, parameter: impl ToValue) {
        assert!(command.execute(&parameter.to_value()), "action grisee");
        self.settled();
    }

    /// Une prise faite sans ecouter avant.
    fn take(&self) {
        self.act(&self.vm.talk_command);
        self.act(&self.vm.stop_command);
    }

    fn overlay(&self) -> VoiceOverlayDto {
        self.vm.plan().unwrap().overlay
    }

    fn questions(&self) -> usize {
        self.dialogs.confirmations.borrow().len()
    }
}

fn wav(dir: &Path, name: &str, seconds: usize) -> String {
    let path = dir.join(name);
    let mut writer = WavWriter::create(&path, AudioFormat::new(8000, 1), WavSampleFormat::Pcm16).unwrap();
    let frames = 8000 * seconds;
    writer.write(&vec![0.5; frames], frames).unwrap();
    writer.close().unwrap();
    path.to_string_lossy().into_owned()
}

#[test]
fn opens_ready_with_the_cursor_on_the_intro_end_and_says_what_space_does() {
    let rig = Rig::new();
    let vm = &rig.vm;
    assert_eq!(vm.state_label(), "PRÊT");
    assert_eq!(vm.window_title(), "Voice track pendant « Houdini »");
    assert_eq!(vm.host_label(), "Dua Lipa — Houdini");
    assert_eq!(vm.offset_ms.get(), 15_000, "on parle sur l'instrumental");
    assert_eq!(vm.counter_label(), "début de la voix");
    assert!(vm.hint_text().contains("Espace") && vm.hint_text().contains("M ouvre le micro"));
    assert!(!vm.can_remove(), "rien n'est encore pose");
    assert_eq!(vm.duck_text(), "−12 dB");
    assert_eq!(vm.timeline.host_intro_end_ms.get(), Some(15_000));
}

#[test]
fn space_listens_5_s_before_the_cursor_talks_stops_then_replays_and_commit_hands_the_plan_over() {
    let rig = Rig::new();
    let (vm, probe) = (&rig.vm, rig.session());
    rig.act(&vm.advance_command);
    assert_eq!(probe.calls(), ["preview(10000)"]);
    assert_eq!(vm.state_label(), "ÉCOUTE");

    probe.see().host_ms = Some(14_000);
    vm.duck_db.set(-18.0);
    rig.act(&vm.advance_command);
    assert_eq!(vm.state_label(), "ENREGISTREMENT");
    let recorded_with = probe.see().recorded_with.unwrap();
    assert_eq!(
        recorded_with.duck_db, -18.0,
        "la baisse reglee avant de parler est celle de l'ecoute"
    );

    rig.act(&vm.advance_command);
    assert!(vm.is_done());
    assert_eq!(vm.state_label(), "TERMINÉ");
    assert_eq!(
        rig.overlay().offset_ms,
        14_000,
        "la voix commence la ou l'element etait quand le micro s'est ouvert"
    );
    assert_eq!(rig.overlay().duck_db, -18.0);
    assert!(vm.timeline.can_move_voice.get());
    assert!(vm.voice_length_text().contains("à 0:14.0"), "{}", vm.voice_length_text());

    rig.act(&vm.advance_command);
    assert_eq!(probe.see().replayed.as_ref().unwrap().1, VoiceOverViewModel::REPLAY_LEAD_IN_MS);
    assert!(vm.is_replaying.get());

    rig.act(&vm.commit_command);
    let offsets: Vec<i32> = rig.commits.borrow().iter().map(|plan| plan.overlay.offset_ms).collect();
    assert_eq!(offsets, [14_000]);
    assert!(probe.calls().contains(&"stop-replay".to_owned()));
    assert!(vm.is_closed.get());
    assert_eq!(rig.closes.get(), 1);
    assert_eq!(vm.status.get(), "Voix posée.");
    wait_until("la fin de la session", || probe.see().is_released);
    assert!(Path::new(&probe.file()).exists(), "la prise validee appartient au depot");
}

#[test]
fn talk_without_listening_places_the_voice_at_the_cursor() {
    let rig = Rig::new();
    rig.take();
    assert_eq!(rig.overlay().offset_ms, 15_000);
}

#[test]
fn nudge_moves_the_voice_by_100_ms_and_is_bounded_with_a_sentence() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.act_with(&vm.nudge_command, 100);
    assert_eq!(vm.offset_ms.get(), 15_100);
    rig.act_with(&vm.nudge_command, -20_000);
    assert_eq!(vm.offset_ms.get(), 0);
    assert_eq!(vm.status.get(), "La voix ne peut pas commencer avant l'élément.");

    rig.take();
    rig.act_with(&vm.nudge_command, -100);
    assert_eq!(rig.overlay().offset_ms, 0);
    rig.act_with(&vm.move_voice_command, 90_000);
    assert_eq!(rig.overlay().offset_ms, 90_000);
    assert_eq!(vm.offset_text(), "1:30.0 dans l'élément");
}

#[test]
fn sound_settings_change_the_plan_without_moving_it_and_stop_a_replay() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.take();
    rig.act(&vm.replay_result_command);
    let offset_ms = rig.overlay().offset_ms;

    vm.duck_db.set(-24.0);
    vm.duck_down_ms.set(600);
    vm.duck_up_ms.set(1200);
    vm.gain_db.set(3.0);
    let expected = VoiceOverlayDto {
        duck_db: -24.0,
        duck_down_ms: 600,
        duck_up_ms: 1200,
        gain_db: 3.0,
        offset_ms,
        ..rig.overlay()
    };
    assert_eq!(rig.overlay(), expected);
    assert!(!vm.is_replaying.get(), "une reecoute ne joue jamais d'anciens reglages");
    assert!((vm.timeline.duck_gain.get() - 10f64.powf(-24.0 / 20.0)).abs() < 1e-9);
    assert_eq!(vm.gain_text(), "+3 dB");
    vm.duck_db.set(0.0);
    assert_eq!(vm.duck_text(), "pas de baisse");
    assert_eq!(vm.timeline.duck_gain.get(), 1.0);
}

#[test]
fn an_existing_voice_opens_as_placed_and_removal_is_confirmed_by_naming_the_element() {
    let rig = Rig::on(Some(existing()));
    let vm = &rig.vm;
    assert!(vm.is_done());
    assert_eq!(vm.state_label(), "VOIX POSÉE");
    assert_eq!((vm.offset_ms.get(), vm.duck_db.get(), vm.gain_db.get()), (90_000, -15.0, 1.5));
    assert!(vm.can_remove());

    rig.dialogs.answer.set(false);
    rig.act(&vm.remove_voice_command);
    assert_eq!(rig.removes.get(), 0);
    let asked = rig.dialogs.confirmations.borrow().clone();
    let [question] = asked.as_slice() else {
        panic!("une seule question")
    };
    assert_eq!(question.question, "Retirer la voix posée pendant « Houdini » ?");
    assert_eq!(
        (question.severity, question.verb.as_str()),
        (ConfirmSeverity::Destructive, "Retirer la voix")
    );

    rig.dialogs.answer.set(true);
    rig.act(&vm.remove_voice_command);
    assert_eq!(rig.removes.get(), 1);
    assert!(vm.is_closed.get());

    // Deplacer une voix existante sans nouvelle prise : le plan garde le voice track depose.
    let moved = Rig::on(Some(existing()));
    moved.act_with(&moved.vm.nudge_command, 1000);
    moved.act(&moved.vm.commit_command);
    let committed: Vec<_> = moved
        .commits
        .borrow()
        .iter()
        .map(|plan| (plan.overlay.media_item_id, plan.overlay.offset_ms))
        .collect();
    assert_eq!(committed, [(Some(77), 91_000)]);
}

#[test]
fn cancel_confirms_only_when_a_take_would_be_lost_and_deletes_it_but_never_an_imported_file() {
    let rig = Rig::new();
    rig.act(&rig.vm.abandon_command);
    assert_eq!(rig.questions(), 0, "rien a perdre");
    assert!(rig.vm.is_closed.get());

    let rig = Rig::new();
    rig.take();
    let file = rig.session().file();
    rig.dialogs.answer.set(false);
    rig.act(&rig.vm.abandon_command);
    assert!(!rig.vm.is_closed.get());
    assert_eq!(rig.dialogs.confirmations.borrow()[0].question, "Abandonner la voix sans la poser ?");
    rig.dialogs.answer.set(true);
    rig.act(&rig.vm.abandon_command);
    assert!(rig.vm.is_closed.get());
    wait_until("la suppression d'une prise jamais posee", || !Path::new(&file).exists());

    let scratch = Scratch::new();
    let imported = wav(scratch.dir(), "habillage.wav", 8);
    let rig = Rig::new();
    rig.dialogs.file_to_pick.replace(Some(imported.clone()));
    rig.act(&rig.vm.import_file_command);
    assert!(rig.vm.is_done());
    let voice = rig.overlay();
    assert_eq!(voice.file_path, imported);
    assert_eq!((voice.offset_ms, voice.cue_in_ms, voice.cue_out_ms), (15_000, 0, 8000));
    assert_eq!(rig.vm.status.get(), "Fichier importé : « habillage.wav » (8 s).");
    let probe = rig.session();
    rig.act(&rig.vm.abandon_command);
    assert!(rig.vm.is_closed.get());
    wait_until("la fin de la session", || probe.see().is_released);
    assert!(
        Path::new(&imported).exists(),
        "un fichier choisi par l'operateur n'est jamais supprime"
    );
}

#[test]
fn an_unreadable_import_is_refused_in_a_sentence() {
    let scratch = Scratch::new();
    let not_a_wav = scratch.dir().join("voix.mp3");
    std::fs::write(&not_a_wav, b"ID3 pas un wav").unwrap();
    for path in [not_a_wav, scratch.dir().join("nulle-part").join("voix.mp3")] {
        let rig = Rig::new();
        rig.dialogs.file_to_pick.replace(Some(path.to_string_lossy().into_owned()));
        rig.act(&rig.vm.import_file_command);
        assert!(rig.vm.has_error.get());
        assert_eq!(rig.vm.status.get(), "Fichier illisible : « voix.mp3 » n'est pas un WAV lisible.");
        assert!(rig.vm.is_idle());
    }
}

#[test]
fn a_failed_commit_keeps_the_window_open_with_the_reason() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.failure.set(Some("L'heure est déjà chargée dans la playlist."));
    rig.take();
    rig.act(&vm.commit_command);
    assert!(!vm.is_closed.get());
    assert!(vm.has_error.get());
    assert_eq!(
        vm.status.get(),
        "Échec de la validation : L'heure est déjà chargée dans la playlist."
    );
    assert!(can(&vm.commit_command), "on peut revalider");
}

#[test]
fn timeline_duck_envelope_has_the_engine_shape_around_the_audible_voice() {
    let t = VoiceOverTimelineModel::default();
    t.voice_start_ms.set(Some(10_000));
    t.voice_trim_in_ms.set(500);
    t.voice_trim_out_ms.set(6500);
    t.voice_columns.set(300);
    t.duck_gain.set(0.25);
    t.duck_down_ms.set(400);
    t.duck_up_ms.set(800);
    assert_eq!((t.voice_audible_start_ms(), t.voice_audible_end_ms()), (Some(10_500), Some(16_500)));
    assert_eq!(t.duck_at(10_000), 1.0, "avant la descente");
    assert!((t.duck_at(10_300) - 0.625).abs() < 1e-9, "mi-descente");
    assert_eq!(t.duck_at(12_000), 0.25);
    assert!((t.duck_at(16_900) - 0.625).abs() < 1e-9);
    assert_eq!(t.duck_at(17_300), 1.0);
    t.is_recording_live.set(true);
    assert_eq!(t.duck_at(12_000), 1.0, "pendant la prise la baisse n'a pas encore de fin");
    t.is_recording_live.set(false);
    t.duck_gain.set(1.0);
    assert_eq!(t.duck_at(12_000), 1.0, "sans baisse");
}

#[test]
fn timeline_fits_around_the_voice_and_follows_the_playhead() {
    let t = VoiceOverTimelineModel::default();
    t.duck_down_ms.set(400);
    t.duck_up_ms.set(800);
    t.host_cue_in_ms.set(120);
    t.host_next_start_ms.set(181_000);
    assert_eq!(t.host_air_ms(), 180_880);
    t.fit_around(90_000, 20_000);
    assert_eq!(t.view_start_ms.get(), 90_000 - 400 - VoiceOverTimelineModel::VIEW_MARGIN_MS);
    assert_eq!(t.view_end_ms(), 90_000 + 20_000 + 800 + VoiceOverTimelineModel::VIEW_MARGIN_MS);
    t.fit_around(2000, 1000);
    assert_eq!(t.view_start_ms.get(), 0, "jamais avant le debut de l'element");
    assert_eq!(t.view_length_ms.get(), VoiceOverTimelineModel::MIN_VIEW_MS);
    t.follow(29_000);
    assert_eq!(t.view_start_ms.get(), 29_000 - VoiceOverTimelineModel::MIN_VIEW_MS / 3);
}

// ---- propre au portage

/// Le fichier d'une prise que l'import remplace part avec elle ; celui de l'import reste.
#[test]
fn an_import_over_a_take_deletes_the_take_and_can_be_placed() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.take();
    let take = rig.session().file();
    let scratch = Scratch::new();
    let imported = wav(scratch.dir(), "retouche.wav", 3);
    rig.act(&vm.replay_result_command);
    rig.dialogs.file_to_pick.replace(Some(imported.clone()));
    rig.act(&vm.import_file_command);
    wait_until("la suppression de la prise", || !Path::new(&take).exists());
    assert!(!vm.is_replaying.get());
    rig.act(&vm.commit_command);
    assert_eq!(rig.commits.borrow()[0].overlay.file_path, imported);
    assert!(Path::new(&imported).exists());
}

#[test]
fn the_hint_follows_the_voice_and_a_dropped_editor_lets_the_microphone_go() {
    let rig = Rig::new();
    let before = rig.vm.hint_text();
    rig.act_with(&rig.vm.nudge_command, 2000);
    assert_ne!(rig.vm.hint_text(), before, "la phrase cite l'endroit de la voix");

    rig.act(&rig.vm.talk_command);
    let (probe, clock, gone) = (rig.session(), rig.clock.clone(), Rc::downgrade(&rig.vm));
    drop(rig);
    wait_until("la fin de la session", || probe.see().is_released);
    assert!(gone.upgrade().is_none());
    clock.advance(ms(40));
}
