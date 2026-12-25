//! `VoiceTrackViewModelTests.cs`. Les sessions de demonstration sont dans `demo_voice_sessions.rs`, le magasin local et le lecteur de pics dans `radio-client-core`.

use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use radio_audio::{AudioError, AudioFormat, TimeSpan, analysis::WaveformBuilder};
use radio_automation::{
    PlaylistEntry,
    voice_tracking::{
        RecordingResult, VoiceMonitorDuck, VoiceTrackAudio, VoiceTrackOptions, VoiceTrackPlanResult, VoiceTrackRecorder, VoiceTrackState,
        VoiceTrackTimeline, voice_track_planner,
    },
};
use radio_client_core::{Error, Result, voice_track_store::VoiceTrackStore};
use radio_client_presentation::{
    services::{ConfirmSeverity, ManualUiClock, StubDialogService},
    session::{VoiceSessions, VoiceTrackTake},
    view_models::{
        VoiceLevelHistory, VoiceTrackPlace, VoiceTrackViewModel,
        voice_track_view_model::{
            VoiceTrackCounterTone, VoiceTrackPlacement, VoiceTrackPrimaryTone, VoiceTrackStepKind, VoiceTrackStepState,
            VoiceTrackStepViewModel,
            flow::{self, HintContext, SpaceAction},
        },
    },
};
use radio_contracts::VoiceDuckDto;
use radio_ui::{
    instruments::{VoiceTrackHandle, VoiceTrackHandleMove},
    model::{Command, ToValue},
    value::Value,
};

use crate::{
    harness::{ms, settle, wait, wait_until},
    support::can,
    voice_fakes::{FakeTake, TakeProbe, next, previous},
};

#[derive(Default)]
struct FakeStore {
    commits: Mutex<Vec<(i32, i64, VoiceTrackPlanResult)>>,
    failure: Mutex<Option<&'static str>>,
}

#[async_trait]
impl VoiceTrackStore for FakeStore {
    async fn commit(&self, station_id: i32, previous_entry_id: i64, plan: &mut VoiceTrackPlanResult) -> Result<i64> {
        if let Some(reason) = *self.failure.lock().unwrap() {
            return Err(Error::InvalidOperation(reason.to_owned()));
        }
        let mut commits = self.commits.lock().unwrap();
        commits.push((station_id, previous_entry_id, plan.clone()));
        Ok(commits.len() as i64)
    }
}

type Probes = Arc<Mutex<Vec<Arc<TakeProbe>>>>;
type Committed = Rc<RefCell<Vec<(i64, VoiceTrackPlanResult)>>>;

/// Sessions sans studio, ou qui savent reecouter et donner la crete reelle ; `refuse` : raison de ne pas ouvrir la nieme.
fn sessions(probes: &Probes, is_studio: bool, refuse: impl Fn(usize) -> Option<&'static str> + Send + Sync + 'static) -> VoiceSessions {
    let probes = probes.clone();
    let open = move |previous: Option<PlaylistEntry>, next: Option<PlaylistEntry>| {
        let mut opened = probes.lock().unwrap();
        if let Some(reason) = refuse(opened.len()) {
            return Err(AudioError::InvalidOperation(reason.to_owned()));
        }
        let (take, probe) = FakeTake::new(previous, next);
        opened.push(probe);
        Ok(if is_studio {
            VoiceTrackTake::complete(take)
        } else {
            VoiceTrackTake::plain(take)
        })
    };
    VoiceSessions::new(Arc::new(open), Arc::new(|_| unreachable!("aucune voix posee ici")))
}

fn between() -> VoiceTrackPlace {
    VoiceTrackPlace {
        previous: Some(previous()),
        next: Some(next()),
        anchor_entry_id: 11,
        next_entry_id: Some(12),
        ..VoiceTrackPlace::default()
    }
}

fn after() -> VoiceTrackPlace {
    VoiceTrackPlace {
        next: None,
        next_entry_id: None,
        ..between()
    }
}

fn before() -> VoiceTrackPlace {
    VoiceTrackPlace {
        previous: None,
        anchor_entry_id: 10,
        ..between()
    }
}

struct Rig {
    probes: Probes,
    store: Arc<FakeStore>,
    clock: Rc<ManualUiClock>,
    dialogs: Rc<StubDialogService>,
    vm: Rc<VoiceTrackViewModel>,
    committed: Committed,
    closes: Rc<Cell<u32>>,
}

impl Rig {
    fn new() -> Self {
        Self::at(between(), false)
    }

    fn studio() -> Self {
        Self::at(between(), true)
    }

    fn at(place: VoiceTrackPlace, is_studio: bool) -> Self {
        let probes = Probes::default();
        let rig = Self::with(probes.clone(), sessions(&probes, is_studio, |_| None));
        rig.open(place);
        rig
    }

    fn with(probes: Probes, sessions: VoiceSessions) -> Self {
        let (store, clock, dialogs) = (
            Arc::<FakeStore>::default(),
            ManualUiClock::new(),
            Rc::<StubDialogService>::default(),
        );
        let vm = VoiceTrackViewModel::new(
            sessions,
            store.clone(),
            clock.clone(),
            dialogs.clone(),
            3,
            VoiceTrackOptions::default(),
        );
        let committed = Committed::default();
        let kept = committed.clone();
        vm.set_committed(Rc::new(move |anchor, plan| {
            kept.borrow_mut().push((anchor, plan.clone()));
            Ok(())
        }));
        let closes = Rc::new(Cell::new(0));
        let closed = closes.clone();
        vm.close_requested
            .on(&Rc::downgrade(&vm), move |_, ()| closed.set(closed.get() + 1));
        Self {
            probes,
            store,
            clock,
            dialogs,
            vm,
            committed,
            closes,
        }
    }

    fn open(&self, place: VoiceTrackPlace) {
        let vm = self.vm.clone();
        wait(async move { vm.open(place).await }).unwrap();
    }

    fn count(&self) -> usize {
        self.probes.lock().unwrap().len()
    }

    fn probe(&self, index: usize) -> Arc<TakeProbe> {
        self.probes.lock().unwrap()[index].clone()
    }

    /// La derniere session ouverte.
    fn session(&self) -> Arc<TakeProbe> {
        self.probes.lock().unwrap().last().unwrap().clone()
    }

    fn settled(&self) {
        let orders = self.vm.orders.clone();
        wait(async move { orders.settled().await });
    }

    /// Fait l'action, comme la touche, et attend sa fin.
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

    #[track_caller]
    fn space(&self) {
        self.act(&self.vm.advance_command);
    }

    fn tick(&self) {
        self.tick_ms(40);
    }

    fn tick_ms(&self, milliseconds: i64) {
        self.clock.advance(ms(milliseconds));
    }

    fn labels(&self) -> Vec<&'static str> {
        self.vm.steps().iter().map(|step| step.label).collect()
    }

    fn marks(&self) -> Vec<String> {
        self.vm.steps().iter().map(|step| step.mark()).collect()
    }

    fn commits(&self) -> Vec<(i32, i64, VoiceTrackPlanResult)> {
        self.store.commits.lock().unwrap().clone()
    }

    /// Une prise de 8 s jugee par le vrai planificateur, B lance a 4 s de voix.
    fn real_take(&self, leading_silence_ms: i32, trailing_silence_ms: i32) {
        for command in [
            &self.vm.start_preview_command,
            &self.vm.start_recording_command,
            &self.vm.start_next_command,
        ] {
            self.act(command);
        }
        let probe = self.session();
        let recording = RecordingResult {
            file_path: probe.file(),
            duration_ms: 8000,
            leading_silence_ms,
            trailing_silence_ms,
            peak_dbfs: -6.0,
            format: AudioFormat::STUDIO48,
        };
        let timeline = VoiceTrackTimeline {
            previous_position_at_record_start_ms: Some(175_000),
            next_start_offset_in_recording_ms: Some(4000),
            recording_duration_ms: 8000,
        };
        let plan = voice_track_planner::build(
            Some(&previous()),
            Some(&next()),
            &recording,
            timeline,
            &VoiceTrackOptions::default(),
        );
        probe.see().plan = Some(plan.unwrap());
        self.act(&self.vm.stop_command);
    }

    fn segue(&self) -> Option<i32> {
        self.vm.plan().unwrap().voice_track.cues.segue_ms
    }

    fn previous_segue(&self) -> Option<i32> {
        self.vm.plan().unwrap().previous_cues.unwrap().segue_ms
    }
}

fn exists(path: &str) -> bool {
    Path::new(path).exists()
}

#[test]
fn open_exposes_both_items_the_step_bar_and_a_ready_state_with_coherent_commands() {
    let rig = Rig::new();
    let vm = &rig.vm;
    assert_eq!(
        (vm.previous_title().as_str(), vm.previous_artist().as_str()),
        ("Houdini", "Dua Lipa")
    );
    assert_eq!(
        vm.previous_segue_text(),
        "enchaînement à 3:01",
        "vocabulaire d'antenne : enchainement, pas segue"
    );
    assert_eq!(
        (vm.next_title().as_str(), vm.next_intro_text().as_str()),
        ("Padam Padam", "intro de 12 s")
    );
    assert_eq!(
        (vm.previous_kind_label(), vm.previous_kind_brush_key()),
        ("MUS", "Brush.Type.Music")
    );
    assert_eq!((vm.anchor_entry_id(), vm.next_entry_id()), (11, Some(12)));
    assert_eq!(vm.placement(), VoiceTrackPlacement::Between);
    assert_eq!(vm.window_title(), "Voice track — Houdini ▸ Padam Padam");
    assert_eq!(vm.state_label(), "PRÊT");
    assert!(!vm.has_error.get() && !vm.is_closed.get());
    assert_eq!(vm.status.get(), "", "rien a dire quand tout va bien : la phrase d'aide guide");
    assert_eq!(rig.count(), 1);

    assert_eq!(rig.labels(), ["DÉPART", "PARLER", "LANCER", "STOP", "VALIDER"]);
    assert_eq!(rig.marks(), ["1", "2", "3", "4", ""], "session sans reecoute : pas d'etape ÉCOUTER");
    assert_eq!(vm.current_step(), Some(VoiceTrackStepKind::Start));
    assert!(vm.steps()[0].is_current());
    assert_eq!(
        vm.hint_text(),
        "Espace : écoute la fin de « Houdini » depuis 8 s avant l'enchaînement"
    );
    assert_eq!((vm.primary_label(), vm.primary_tone()), ("▶ DÉPART", VoiceTrackPrimaryTone::Go));
    assert!(vm.show_primary_button() && !vm.show_result_buttons());
    assert_eq!(vm.counter_label.get(), "fin de A dans");
    assert_eq!(
        vm.counter_text.get(),
        "8.0",
        "au repos le compteur montre ce que l'ecoute couvrira, pas un tiret"
    );

    assert!(can(&vm.advance_command) && can(&vm.start_preview_command) && can(&vm.abandon_command));
    assert!(can(&vm.start_recording_command), "on peut enregistrer sans ecouter avant");
    let greyed = [
        &vm.start_next_command,
        &vm.stop_command,
        &vm.commit_command,
        &vm.retake_command,
        &vm.replay_result_command,
    ];
    assert!(greyed.iter().all(|command| !can(command)));
}

#[test]
fn space_bar_walks_the_four_steps_and_each_step_says_what_the_next_press_does() {
    let rig = Rig::studio();
    let vm = &rig.vm;
    assert_eq!(rig.labels(), ["DÉPART", "PARLER", "LANCER", "STOP", "ÉCOUTER", "VALIDER"]);

    rig.space();
    assert_eq!((vm.state_label(), vm.current_step()), ("ÉCOUTE", Some(VoiceTrackStepKind::Talk)));
    assert_eq!(rig.marks(), ["✓", "2", "3", "4", "", ""]);
    assert_eq!(vm.hint_text(), "Espace : le micro s'ouvre, la musique baisse");
    assert_eq!((vm.primary_label(), vm.primary_tone()), ("● PARLER", VoiceTrackPrimaryTone::Record));
    assert_eq!(vm.counter_label.get(), "fin de A dans");
    assert!(!can(&vm.start_preview_command));
    assert!(can(&vm.stop_command), "S pendant l'ecoute arrete l'ecoute");

    rig.space();
    assert_eq!(
        (vm.state_label(), vm.current_step()),
        ("ENREGISTREMENT", Some(VoiceTrackStepKind::Launch))
    );
    assert!(vm.is_recording());
    assert_eq!(vm.hint_text(), "Espace : lance « Padam Padam » sous votre voix");
    assert_eq!(vm.primary_label(), "▶▶ LANCER B");
    assert_eq!(vm.counter_label.get(), "voix");
    assert!(can(&vm.start_next_command));

    rig.space();
    assert_eq!(
        (vm.state_label(), vm.current_step()),
        ("ENREGISTREMENT + SUIVANT", Some(VoiceTrackStepKind::Stop))
    );
    assert_eq!(vm.hint_text(), "Espace : fin de la prise");
    assert_eq!((vm.primary_label(), vm.primary_tone()), ("■ STOP", VoiceTrackPrimaryTone::Stop));
    assert!(!can(&vm.start_next_command), "le suivant ne part qu'une fois");

    rig.space();
    assert_eq!((vm.state_label(), vm.current_step()), ("TERMINÉ", Some(VoiceTrackStepKind::Listen)));
    assert_eq!(rig.marks(), ["✓", "✓", "✓", "✓", "", ""]);
    assert!(vm.hint_text().starts_with("Espace : réécoute depuis 3 s avant la voix"));
    assert_eq!(vm.counter_label.get(), "prise");
    assert!(!vm.show_primary_button() && vm.show_result_buttons());
    assert!(can(&vm.commit_command) && can(&vm.retake_command) && !can(&vm.stop_command));
    assert_eq!(rig.session().calls(), ["preview", "record", "next", "stop"]);
}

#[test]
fn without_previous_the_flow_starts_at_parler_and_space_opens_the_mic_first() {
    let rig = Rig::at(before(), false);
    let vm = &rig.vm;
    assert_eq!(vm.placement(), VoiceTrackPlacement::BeforeNext);
    assert!(!vm.has_previous());
    assert_eq!(vm.window_title(), "Voice track — avant « Padam Padam »");
    assert_eq!(vm.anchor_entry_id(), 10, "l'ancre est l'element qui precede B");
    assert_eq!(rig.labels(), ["PARLER", "LANCER", "STOP", "VALIDER"]);
    assert_eq!(rig.marks(), ["1", "2", "3", ""]);
    assert_eq!(vm.current_step(), Some(VoiceTrackStepKind::Talk));
    assert_eq!(vm.hint_text(), "Espace : le micro s'ouvre, la prise démarre");
    assert_eq!(vm.primary_label(), "● PARLER");
    assert_eq!(vm.counter_label.get(), "prise");
    assert!(!can(&vm.start_preview_command), "rien a ecouter sans precedent");
    assert!(!vm.timeline.has_previous.get());
    assert_eq!(vm.timeline.next_ghost_ms.get(), Some(0), "B en fantome au depart de la prise");

    rig.space();
    assert!(vm.is_recording());
    assert_eq!(rig.session().calls(), ["record"]);
    rig.space();
    assert_eq!(vm.state.get(), VoiceTrackState::RecordingWithNext);
    rig.space();
    assert!(vm.is_done());
    assert!(!vm.plan().unwrap().has_previous());
    assert_eq!(vm.voice_offset_text(), "");
    assert!(vm.next_offset_text().contains("B part à"));
    assert!(
        !vm.nudge_voice_command.can_execute(&100.to_value()),
        "sans A, le debut de la voix ne se regle pas"
    );
    assert!(vm.nudge_next_command.can_execute(&100.to_value()));
}

#[test]
fn without_next_there_is_no_lancer_step_and_space_stops_the_take() {
    let rig = Rig::at(after(), false);
    let vm = &rig.vm;
    assert_eq!(vm.placement(), VoiceTrackPlacement::AfterPrevious);
    assert_eq!(vm.next_entry_id(), None);
    assert_eq!(vm.window_title(), "Voice track — après « Houdini »");
    assert_eq!(rig.labels(), ["DÉPART", "PARLER", "STOP", "VALIDER"]);
    assert!(!vm.timeline.has_next.get());

    rig.space();
    rig.space();
    assert_eq!(vm.current_step(), Some(VoiceTrackStepKind::Stop));
    assert_eq!(
        (vm.hint_text().as_str(), vm.primary_label()),
        ("Espace : fin de la prise", "■ STOP")
    );
    assert!(!can(&vm.start_next_command));
    rig.space();
    assert!(vm.is_done());
    assert_eq!(rig.session().calls(), ["preview", "record", "stop"]);
    assert!(vm.plan().unwrap().has_previous());
    assert_eq!(vm.next_offset_text(), "");
    assert!(!vm.nudge_next_command.can_execute(&100.to_value()));
    assert!(vm.nudge_voice_command.can_execute(&100.to_value()));
}

#[test]
fn stop_during_preview_returns_to_ready_with_a_fresh_session() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.act(&vm.start_preview_command);
    rig.act(&vm.stop_command);
    assert_eq!(vm.state_label(), "PRÊT");
    assert_eq!(rig.count(), 2);
    assert!(rig.probe(0).calls().contains(&"cancel"));
    assert!(rig.probe(0).see().is_released);
    assert!(can(&vm.start_preview_command));
    assert!(vm.status.get().contains("arrêtée"));
    assert_eq!(vm.current_step(), Some(VoiceTrackStepKind::Start));
}

#[test]
fn cancel_asks_for_confirmation_only_while_recording() {
    let rig = Rig::new();
    rig.act(&rig.vm.start_preview_command);
    rig.act(&rig.vm.abandon_command);
    assert!(rig.dialogs.asked.borrow().is_empty(), "rien n'est enregistre : pas de confirmation");
    wait_until("la fin de la session", || rig.session().calls().contains(&"cancel"));
    assert!(rig.vm.is_closed.get());
    assert_eq!(rig.closes.get(), 1);
    assert_eq!(rig.vm.state_label(), "ANNULÉ");
    assert!(!can(&rig.vm.start_preview_command));

    let rig = Rig::new();
    rig.act(&rig.vm.start_recording_command);
    rig.dialogs.answer.set(false);
    rig.act(&rig.vm.abandon_command);
    assert_eq!(*rig.dialogs.asked.borrow(), ["Abandonner l'enregistrement en cours ?"]);
    let asked = rig.dialogs.confirmations.borrow()[0].clone();
    assert_eq!(
        (asked.verb.as_str(), asked.severity),
        ("Abandonner la prise", ConfirmSeverity::Destructive)
    );
    assert_eq!(asked.safe_choice, "Continuer la prise");
    assert!(rig.vm.is_recording(), "refus : la prise continue");
    assert!(!rig.vm.is_closed.get());
    assert!(!rig.session().calls().contains(&"cancel"));

    rig.dialogs.answer.set(true);
    rig.act(&rig.vm.abandon_command);
    assert_eq!(rig.dialogs.asked.borrow().len(), 2);
    wait_until("la fin de la prise", || rig.session().calls().contains(&"cancel"));
    assert!(rig.vm.is_closed.get());
    assert!(rig.commits().is_empty());
}

#[test]
fn stop_builds_the_plan_and_shows_its_warnings_in_their_own_band() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.act(&vm.start_recording_command);
    let probe = rig.session();
    let warnings = ["Voice track long : 52 s.", "Le suivant n'a pas été lancé pendant la prise."];
    let plan = probe.plan(52_000, None, 170_000, &warnings);
    probe.see().plan = Some(plan);
    rig.act(&vm.stop_command);
    assert_eq!(vm.plan().unwrap().timeline.recording_duration_ms, 52_000);
    assert!(vm.has_warnings());
    assert_eq!(vm.warnings().len(), 2);
    assert!(vm.warnings_text().contains("52 s") && vm.warnings_text().contains("suivant"));
    assert_eq!((vm.counter_label.get().as_str(), vm.counter_text.get().as_str()), ("prise", "0:52"));
    assert_eq!(
        vm.counter_secondary_text.get(),
        "voix de 52 s après rognage · B part à la fin de la voix"
    );
    assert_eq!(vm.recording_elapsed_text(), "0:52");
    assert!(vm.hint_text().contains("Ctrl+S : valide"));
    assert_eq!(
        vm.status.get(),
        "",
        "les avertissements ont leur bande ambre, le statut ne les repete pas"
    );
    assert!(!vm.has_error.get());
}

#[test]
fn commit_calls_the_store_with_the_anchor_then_raises_committed_and_closes() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.act(&vm.start_recording_command);
    rig.act(&vm.stop_command);
    let plan = vm.plan().unwrap();
    rig.act(&vm.commit_command);
    let commits = rig.commits();
    let [(station, anchor, sent)] = commits.as_slice() else {
        panic!("un seul depot")
    };
    assert_eq!((*station, *anchor), (3, 11));
    // Le plan depose porte les reglages de son : placement et rognage inchanges, baisse par defaut.
    assert_eq!(sent.voice_track.cues, plan.voice_track.cues);
    assert_eq!(sent.previous_cues, plan.previous_cues);
    let duck = VoiceDuckDto {
        duck_db: -12.0,
        down_ms: 400,
        up_ms: 800,
    };
    assert_eq!(sent.voice_track.duck, Some(duck));
    assert_eq!(*rig.committed.borrow(), [(11, sent.clone())]);
    assert!(vm.is_closed.get());
    assert_eq!(rig.closes.get(), 1);
    assert!(vm.status.get().contains("validé") && vm.status.get().contains('1'));
    wait_until("la fin de la session", || rig.session().see().is_released);
    assert!(!rig.session().calls().contains(&"cancel"), "la prise validee n'est pas supprimee");
    assert!(!can(&vm.commit_command));

    // Voix « avant B » : l'ancre est l'element qui precede B, et B est connu pour l'insertion sans ancre.
    let before = Rig::at(before(), false);
    before.act(&before.vm.start_recording_command);
    before.act(&before.vm.stop_command);
    before.act(&before.vm.commit_command);
    assert_eq!(before.commits()[0].1, 10);
    assert_eq!(before.committed.borrow()[0].0, 10);
    assert_eq!(before.vm.next_entry_id(), Some(12));
    assert!(!before.committed.borrow()[0].1.has_previous());
}

#[test]
fn store_failure_is_shown_as_status_without_exception_and_can_be_retried() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.act(&vm.start_recording_command);
    rig.act(&vm.stop_command);
    *rig.store.failure.lock().unwrap() = Some("serveur injoignable");
    rig.act(&vm.commit_command);
    assert!(vm.has_error.get());
    assert!(vm.status.get().contains("Échec") && vm.status.get().contains("serveur injoignable"));
    assert!(rig.committed.borrow().is_empty());
    assert!(!vm.is_closed.get() && vm.is_done() && !vm.is_busy.get());
    assert!(can(&vm.commit_command), "on peut reessayer");

    *rig.store.failure.lock().unwrap() = None;
    rig.act(&vm.commit_command);
    assert_eq!(rig.committed.borrow().len(), 1);
    assert!(!vm.has_error.get());
}

#[test]
fn tick_refreshes_levels_gate_compression_zone_and_positions() {
    let rig = Rig::new();
    let (vm, probe) = (&rig.vm, rig.session());
    rig.act(&vm.start_preview_command);
    probe.see().previous_ms = Some(176_000);
    probe.see().peak_dbfs = -12.0;
    rig.tick();
    assert_eq!(vm.previous_position_text(), "2:56");
    assert_eq!(vm.previous_remaining_ms.get(), Some(5000), "enchainement a 181 000");
    assert_eq!(
        vm.previous_remaining_text(),
        "5.0",
        "un compte a rebours ecrit comme le reste d'un deck"
    );
    assert_eq!(
        (vm.counter_label.get().as_str(), vm.counter_text.get().as_str()),
        ("fin de A dans", "5.0")
    );
    assert_eq!(vm.counter_tone.get(), VoiceTrackCounterTone::Normal);
    assert!((vm.input_level() - 0.8).abs() < 0.001, "-12 dBFS sur une echelle -60..0");
    assert_eq!(vm.input_level_text(), "-12,0 dBFS");
    assert!(!vm.is_input_hot());
    assert_eq!((vm.mic_zone_label(), vm.gate_label()), ("bon", "Silence"));
    assert_eq!(vm.gain_reduction_text(), "", "la puce COMP n'existe que quand la compression agit");
    assert!(!vm.is_compressing());

    probe.see().previous_ms = Some(179_000);
    rig.tick();
    assert_eq!(
        vm.counter_tone.get(),
        VoiceTrackCounterTone::Warning,
        "moins de 3 s avant l'enchainement : ambre"
    );

    rig.act(&vm.start_recording_command);
    {
        let mut take = probe.see();
        take.peak_dbfs = -3.0;
        take.gate_open = true;
        take.reduction_db = 2.4;
        take.elapsed_ms = 1500;
        take.next_ms = None;
    }
    rig.tick();
    assert!(vm.is_input_hot(), "au-dessus de -6 dBFS : trop fort");
    assert_eq!((vm.mic_zone_label(), vm.gate_label()), ("trop fort", "Voix détectée"));
    assert!((vm.input_level() - 0.95).abs() < 0.001);
    assert!(vm.is_compressing());
    assert_eq!(vm.gain_reduction_text(), "Compression −2,4 dB");
    assert_eq!(vm.recording_elapsed_text(), "0:01");
    assert_eq!((vm.counter_label.get().as_str(), vm.counter_text.get().as_str()), ("voix", "0:01"));
    assert_eq!(vm.counter_secondary_text.get(), "fin de A dans 2 s");

    probe.see().peak_dbfs = -40.0;
    rig.tick();
    assert_eq!(vm.mic_zone_label(), "trop bas");
    probe.see().peak_dbfs = f64::NEG_INFINITY;
    rig.tick();
    assert_eq!(
        (vm.input_level(), vm.input_level_text().as_str(), vm.mic_zone_label()),
        (0.0, "−∞ dBFS", "")
    );
}

#[test]
fn counter_counts_the_intro_once_b_is_launched_amber_under_3s_red_when_you_talk_over_the_vocals() {
    let rig = Rig::new();
    let (vm, probe) = (&rig.vm, rig.session());
    rig.act(&vm.start_recording_command);
    for frame in 1..=25 {
        probe.see().elapsed_ms = 40 * frame;
        rig.tick();
    }
    rig.act(&vm.start_next_command);
    probe.see().next_ms = Some(4000);
    probe.see().elapsed_ms = 5000;
    rig.tick();
    assert_eq!(
        (vm.counter_label.get().as_str(), vm.counter_text.get().as_str()),
        ("intro restante", "8.0")
    );
    assert_eq!(vm.counter_tone.get(), VoiceTrackCounterTone::Normal);
    assert_eq!(vm.counter_secondary_text.get(), "voix 0:05 · B lancé à 1 s de voix");
    assert_eq!(vm.next_intro_remaining_text(), "8.0");

    probe.see().next_ms = Some(10_000);
    rig.tick();
    assert_eq!(
        (vm.counter_text.get().as_str(), vm.counter_tone.get()),
        ("2.0", VoiceTrackCounterTone::Warning)
    );

    probe.see().next_ms = Some(12_500);
    rig.tick();
    assert_eq!(
        (vm.counter_text.get().as_str(), vm.counter_tone.get()),
        ("0.0", VoiceTrackCounterTone::Critical)
    );
    assert_eq!(vm.counter_secondary_text.get(), "vous parlez sur le chant");
}

#[test]
fn timeline_puts_a_the_voice_and_b_on_one_axis_and_shows_the_ducking() {
    let rig = Rig::new();
    let (vm, probe, t) = (&rig.vm, rig.session(), &rig.vm.timeline);
    assert!(t.has_previous.get() && t.has_next.get());
    assert_eq!(
        t.previous_offset_ms.get(),
        181_000,
        "au repos, l'enchainement de A est pose au debut de la prise (axe 0)"
    );
    assert_eq!(t.ruler_zero_ms.get(), 0);
    assert_eq!((t.view_start_ms.get(), t.view_length_ms.get()), (-20_000, 45_000));
    assert_eq!(t.playhead_ms.get(), None);
    assert_eq!(
        t.next_ghost_ms.get(),
        Some(0),
        "B en fantome a l'enchainement de A tant qu'il n'est pas lance"
    );

    rig.act(&vm.start_preview_command);
    probe.see().previous_ms = Some(173_000);
    let play = |frames: i32, is_talking: bool| {
        for _ in 0..frames {
            rig.tick();
            let mut take = probe.see();
            take.previous_ms = take.previous_ms.map(|at| at + 40);
            if is_talking {
                take.elapsed_ms += 40;
            }
        }
    };
    play(50, false);
    assert_eq!(t.previous_offset_ms.get(), 173_000, "l'ecoute part 8 s avant l'enchainement");
    assert_eq!(t.ruler_zero_ms.get(), 8000, "0 de la regle : l'enchainement de A");
    assert_eq!(t.view_start_ms.get(), -12_000);
    assert_eq!(t.playhead_ms.get(), Some(2000));
    assert_eq!(t.previous_axis_ms(181_000), 8000);
    assert_eq!(t.voice_start_ms.get(), None);
    assert!(!t.is_ducking.get());

    rig.act(&vm.start_recording_command);
    probe.see().peak_dbfs = -12.0;
    probe.see().gate_open = true;
    play(25, true);
    assert_eq!(t.voice_start_ms.get(), Some(2000));
    assert_eq!(
        (t.voice_columns.get(), t.voice_length_ms.get()),
        (50, 1000),
        "1 s de voix a 20 ms par colonne"
    );
    assert!(t.is_recording_live.get());
    assert!(t.is_ducking.get(), "A joue encore sous la voix");
    assert_eq!(t.previous_fade_start_ms.get(), Some(175_000), "A baisse la ou la voix a commence");
    assert_eq!(t.previous_fade_ms.get(), 2000);
    assert_eq!(
        t.next_ghost_ms.get(),
        Some(3000),
        "le fantome de B suit la tete de lecture pendant la prise"
    );
    assert_eq!(t.next_start_ms.get(), None);

    rig.act(&vm.start_next_command);
    probe.see().previous_ms = None;
    play(25, true);
    assert_eq!((t.next_start_ms.get(), t.next_ghost_ms.get()), (Some(3000), None));
    assert!(!t.is_ducking.get(), "A ne joue plus");
    assert_eq!(t.next_intro_end_axis_ms(), Some(15_000), "fin d'intro 12 s apres le depart de B");

    let plan = probe.plan(2000, Some(1000), 175_000, &[]);
    probe.see().plan = Some(plan);
    rig.act(&vm.stop_command);
    assert!(!t.is_recording_live.get());
    assert_eq!(
        t.voice_start_ms.get(),
        Some(2000),
        "apres le STOP, la voix se place d'apres le plan"
    );
    assert_eq!(
        (t.voice_length_ms.get(), t.voice_trim_in_ms.get(), t.voice_trim_out_ms.get()),
        (2000, 0, 2000)
    );
    assert_eq!(t.next_start_ms.get(), Some(3000));
    assert_eq!(t.previous_fade_start_ms.get(), Some(175_000));
    assert_eq!(t.playhead_ms.get(), None, "rien ne joue apres le STOP");
    assert!(t.can_move_voice.get() && t.can_move_next.get());
    assert_eq!(vm.voice_offset_text(), "voix 6 s avant l'enchaînement de A");
    assert_eq!(vm.next_offset_text(), "B part à 1 s de voix");
    assert!(t.view_end_ms() >= 15_000 + 4000, "la fin d'intro de B reste visible");
}

#[test]
fn voice_wave_grows_from_real_peaks_when_the_studio_provides_them_and_dims_gate_closed_parts() {
    let rig = Rig::studio();
    let (vm, probe, t) = (&rig.vm, rig.session(), &rig.vm.timeline);
    let column = |at: usize| (t.voice_peaks().unwrap()[at], t.voice_gate().unwrap()[at]);
    let hears = |peak: f32, is_open: bool| {
        let mut take = probe.see();
        take.live_peak = peak;
        take.gate_open = is_open;
    };
    rig.act(&vm.start_recording_command);
    assert_eq!(
        probe.see().peaks_taken,
        1,
        "les cretes accumulees avant la prise sont jetees au depart"
    );
    hears(0.5, true);
    rig.tick_ms(600);
    assert_eq!(t.voice_columns.get(), 30, "600 ms a 20 ms par colonne");
    assert_eq!(
        column(0),
        (WaveformBuilder::encode(0.5), 1),
        "meme echelle que la base (racine carree)"
    );
    hears(0.01, false);
    rig.tick_ms(400);
    assert_eq!(t.voice_columns.get(), 50);
    assert_eq!(
        column(40),
        (WaveformBuilder::encode(0.01), 0),
        "gate ferme : la colonne sera eteinte"
    );
    assert_eq!(probe.see().peaks_taken, 3);

    // Sans studio, la crete vient de la valeur instantanee en dBFS.
    let plain = Rig::new();
    plain.act(&plain.vm.start_recording_command);
    plain.session().see().peak_dbfs = -6.0;
    plain.tick_ms(200);
    assert_eq!(plain.vm.timeline.voice_columns.get(), 10);
    let expected = WaveformBuilder::encode(VoiceLevelHistory::linear_from_dbfs(-6.0));
    assert_eq!(plain.vm.timeline.voice_peaks().unwrap()[0], expected);
}

#[test]
fn nudging_b_and_the_voice_revises_the_plan_within_the_planner_rules_and_explains_refusals() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.real_take(200, 400);
    assert!(vm.adjust_hint.get().contains("Glissez"));
    assert_eq!((rig.segue(), rig.previous_segue()), (Some(4000), Some(175_050)));

    let next = |delta_ms: i32| rig.act_with(&vm.nudge_next_command, delta_ms);
    let voice = |delta_ms: i32| rig.act_with(&vm.nudge_voice_command, delta_ms);
    next(100);
    assert_eq!(rig.segue(), Some(4100));
    assert_eq!(vm.plan().unwrap().timeline.next_start_offset_in_recording_ms, Some(4100));
    assert_eq!(
        vm.next_offset_text(),
        "B part à 4,05 s de voix",
        "moins le rognage de tete de 50 ms"
    );
    assert!(
        vm.adjust_hint.get().contains("Glissez"),
        "deplacement accepte : pas de refus a expliquer"
    );

    next(99_000);
    assert_eq!(rig.segue(), Some(7850), "jamais apres la fin de la voix");
    assert_eq!(
        vm.adjust_hint.get(),
        "« Padam Padam » ne peut pas partir après la fin de la voix : au plus tard, il démarre quand la voix se termine."
    );
    assert_eq!(vm.next_offset_text(), "B part à la fin de la voix");
    next(-99_000);
    assert_eq!(rig.segue(), Some(50), "jamais avant le debut de la voix");
    assert_eq!(
        vm.adjust_hint.get(),
        "« Padam Padam » ne peut pas partir avant le début de la voix."
    );

    voice(-100);
    assert_eq!(vm.plan().unwrap().timeline.previous_position_at_record_start_ms, Some(174_900));
    assert_eq!(rig.previous_segue(), Some(174_950));
    assert_eq!(vm.voice_offset_text(), "voix 6,05 s avant l'enchaînement de A");
    assert_eq!(
        vm.timeline.voice_start_ms.get(),
        Some(174_900 - 173_000),
        "la voix recule sur l'axe, A ne bouge pas"
    );
    voice(99_000);
    assert_eq!(
        rig.previous_segue(),
        Some(181_000),
        "l'enchainement de A ne recule jamais apres l'original"
    );
    assert_eq!(
        vm.adjust_hint.get(),
        "La voix ne peut pas commencer après l'enchaînement prévu de « Houdini » (3:01) : il serait déjà terminé."
    );
    assert_eq!(vm.voice_offset_text(), "voix à l'enchaînement de A");
    voice(-999_000);
    assert_eq!(vm.adjust_hint.get(), "La voix ne peut pas commencer avant le début de « Houdini ».");
    assert_eq!(rig.previous_segue(), Some(120), "cue-in de A");
    assert!(vm.has_warnings(), "A coupe de plus de 20 s : le planificateur le dit");
    assert!(can(&vm.commit_command));
}

#[test]
fn handle_drags_move_the_voice_relative_to_a_and_b_relative_to_the_voice() {
    let rig = Rig::new();
    let (vm, t) = (&rig.vm, &rig.vm.timeline);
    rig.real_take(0, 0);
    let voice_start = t.voice_start_ms.get().unwrap();
    assert_eq!(voice_start, 2000);

    let drag = |handle, axis_ms| rig.act_with(&vm.move_handle_command, Rc::new(VoiceTrackHandleMove { handle, axis_ms }));
    drag(VoiceTrackHandle::Next, voice_start + 2500);
    assert_eq!(rig.segue(), Some(2500));
    assert_eq!(t.next_start_ms.get(), Some(voice_start + 2500));
    assert_eq!(t.selected_handle.get(), Some(VoiceTrackHandle::Next));

    drag(VoiceTrackHandle::Voice, 1000);
    let position = vm.plan().unwrap().timeline.previous_position_at_record_start_ms;
    assert_eq!(position, Some(174_000), "axe 1000 + decalage 173 000");
    assert_eq!(
        (t.voice_start_ms.get(), t.next_start_ms.get()),
        (Some(1000), Some(3500)),
        "B suit la voix"
    );
    assert_eq!(t.selected_handle.get(), Some(VoiceTrackHandle::Voice));
    rig.act(&vm.select_handle_command);
    assert_eq!(t.selected_handle.get(), None);
}

#[test]
fn replay_toggles_with_space_follows_the_playhead_and_marks_the_listen_step_done() {
    let rig = Rig::studio();
    let (vm, probe, t) = (&rig.vm, rig.session(), &rig.vm.timeline);
    rig.act(&vm.start_preview_command);
    rig.act(&vm.start_recording_command);
    rig.act(&vm.start_next_command);
    let plan = probe.plan(6000, Some(4000), 175_000, &[]);
    probe.see().plan = Some(plan);
    rig.act(&vm.stop_command);
    assert!(vm.can_replay());
    assert_eq!(vm.current_step(), Some(VoiceTrackStepKind::Listen));
    assert_eq!(vm.replay_label(), "◁ Réécouter");

    rig.space();
    assert!(vm.is_replaying.get());
    assert_eq!(
        (vm.replay_label(), vm.hint_text().as_str()),
        ("■ Arrêter", "Espace : arrête la réécoute")
    );
    let request = probe.see().replayed.clone().unwrap();
    assert_eq!(request.lead_in_ms, 3000);
    assert!(request.previous.is_some() && request.next.is_some());
    assert_eq!(request.previous_cues.unwrap().segue_ms, Some(175_000));
    assert_eq!(
        vm.current_step(),
        Some(VoiceTrackStepKind::Commit),
        "une fois la reecoute lancee, l'etape suivante est VALIDER"
    );
    let steps = vm.steps();
    assert!(steps.iter().any(|step| step.kind == VoiceTrackStepKind::Listen && step.is_done()));

    let hears = |previous: Option<i32>, voice: Option<i32>, next: Option<i32>| {
        let mut take = probe.see();
        (take.replay_previous_ms, take.replay_voice_ms, take.replay_next_ms) = (previous, voice, next);
        drop(take);
        rig.tick();
        t.playhead_ms.get()
    };
    assert_eq!(hears(Some(174_000), None, None), Some(1000), "la tete suit A pendant l'amorce");
    assert_eq!(hears(None, Some(500), None), Some(2500), "puis la voix");
    assert_eq!(
        hears(None, None, Some(1000)),
        Some(2000 + 4000 + 1000),
        "puis B a partir de son depart"
    );

    rig.space();
    assert!(!vm.is_replaying.get());
    assert!(probe.calls().contains(&"stop-replay"));
    assert!(vm.hint_text().starts_with("Espace : réécoute"));

    rig.space();
    probe.see().replay_ended = true;
    rig.tick();
    assert!(!vm.is_replaying.get(), "la fin naturelle de la reecoute est vue au tic");
    assert_eq!(t.playhead_ms.get(), None);

    rig.space();
    assert!(vm.is_replaying.get());
    rig.act_with(&vm.nudge_next_command, 100);
    assert!(!vm.is_replaying.get(), "un recalage arrete la reecoute en cours");
}

#[test]
fn retake_cancels_the_previous_take_and_opens_a_new_session_on_the_same_items() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.act(&vm.start_recording_command);
    rig.act(&vm.stop_command);
    let file = rig.session().file();
    assert!(exists(&file));
    rig.act(&vm.retake_command);
    assert_eq!(rig.count(), 2);
    assert!(rig.probe(0).calls().contains(&"cancel"));
    assert!(rig.probe(0).see().is_released);
    assert!(!exists(&file), "la prise precedente est supprimee");
    assert_eq!(rig.probe(1).previous.as_ref().unwrap().title, "Houdini");
    assert_eq!(vm.state_label(), "PRÊT");
    assert!(vm.plan().is_none() && !vm.has_warnings());
    assert_eq!((vm.timeline.voice_start_ms.get(), vm.timeline.voice_columns.get()), (None, 0));
    assert_eq!(vm.current_step(), Some(VoiceTrackStepKind::Start));
    assert!(can(&vm.start_recording_command) && !can(&vm.commit_command));
    assert!(rig.dialogs.asked.borrow().is_empty());
}

#[test]
fn session_errors_are_shown_as_status_never_thrown() {
    let rig = Rig::new();
    rig.session().see().refuses_to_record = Some("périphérique absent");
    rig.act(&rig.vm.start_recording_command);
    assert!(rig.vm.has_error.get());
    assert!(rig.vm.status.get().contains("périphérique absent"));
    assert_eq!(rig.vm.state_label(), "PRÊT");

    let probes = Probes::default();
    let no_mic = Rig::with(probes.clone(), sessions(&probes, false, |_| Some("aucun micro")));
    no_mic.open(between());
    let vm = &no_mic.vm;
    assert!(vm.has_error.get());
    let status = vm.status.get();
    assert!(status.starts_with("Micro indisponible : choisissez une entrée dans Paramètres › Audio") && status.contains("aucun micro"));
    assert_eq!((vm.hint_text().as_str(), vm.current_step()), ("", None));
    assert!(!can(&vm.start_preview_command) && !can(&vm.start_recording_command) && !can(&vm.advance_command));
    assert!(can(&vm.abandon_command), "on peut toujours fermer");
    assert!(can(&vm.retake_command), "reessayer une fois le micro branche");
    let vm = vm.clone();
    assert!(wait(async move { vm.open(VoiceTrackPlace::default()).await }).is_err());
}

#[test]
fn flow_rules_number_the_steps_per_placement_and_map_the_space_bar() {
    use VoiceTrackPlacement::{AfterPrevious, BeforeNext, Between};
    use VoiceTrackState::{Cancelled, Done, Idle, Previewing, Recording, RecordingWithNext};

    let written = |steps: Vec<Rc<VoiceTrackStepViewModel>>| {
        steps
            .iter()
            .map(|step| format!("{}{}", step.number, step.label))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        written(flow::steps(Between, true)),
        ["1DÉPART", "2PARLER", "3LANCER", "4STOP", "ÉCOUTER", "VALIDER"]
    );
    assert_eq!(
        written(flow::steps(AfterPrevious, true)),
        ["1DÉPART", "2PARLER", "3STOP", "ÉCOUTER", "VALIDER"]
    );
    assert_eq!(written(flow::steps(BeforeNext, false)), ["1PARLER", "2LANCER", "3STOP", "VALIDER"]);

    for (state, placement, can_replay, action) in [
        (Idle, Between, true, SpaceAction::StartPreview),
        (Idle, BeforeNext, true, SpaceAction::StartRecording),
        (Previewing, Between, true, SpaceAction::StartRecording),
        (Recording, Between, true, SpaceAction::StartNext),
        (Recording, AfterPrevious, true, SpaceAction::Stop),
        (RecordingWithNext, Between, true, SpaceAction::Stop),
        (Done, Between, true, SpaceAction::ToggleReplay),
        (Done, Between, false, SpaceAction::None),
        (Cancelled, Between, true, SpaceAction::None),
    ] {
        assert_eq!(flow::space_action(state, placement, can_replay), action, "{state:?} {placement:?}");
    }

    let context = HintContext {
        previous_title: "Titre A",
        next_title: "Titre B",
        preroll_ms: 10_000,
        can_replay: true,
        is_replaying: false,
    };
    assert_eq!(
        flow::hint(Idle, Between, context),
        "Espace : écoute la fin de « Titre A » depuis 10 s avant l'enchaînement"
    );
    assert_eq!(
        flow::hint(Recording, Between, context),
        "Espace : lance « Titre B » sous votre voix"
    );
    let without_replay = HintContext {
        can_replay: false,
        ..context
    };
    assert_eq!(
        flow::hint(Done, Between, without_replay),
        "Ctrl+S : valide et insère dans la playlist · Retour arrière : nouvelle prise"
    );
    assert_eq!(flow::primary(Done, Between), None);
    assert_eq!(
        flow::primary(Recording, AfterPrevious),
        Some(("■ STOP", VoiceTrackPrimaryTone::Stop))
    );

    let steps = flow::steps(Between, true);
    let states = || steps.iter().map(|step| step.state.get()).collect::<Vec<_>>();
    flow::apply(&steps, Some(VoiceTrackStepKind::Launch));
    use VoiceTrackStepState::{Current, Done as Made, Todo};
    assert_eq!(states(), [Made, Made, Current, Todo, Todo, Todo]);
    flow::apply(&steps, None);
    assert_eq!(states(), [Todo; 6]);
}

#[test]
fn level_history_fills_columns_by_elapsed_time_and_merges_short_ticks() {
    let encode = WaveformBuilder::encode;
    let mut h = VoiceLevelHistory::new(20);
    h.append(600.0, 0.5, true);
    assert_eq!(h.count(), 30);
    assert!(h.peaks().iter().all(|peak| *peak == encode(0.5)));
    assert!(h.gate().iter().all(|gate| *gate == 1));
    h.append(10.0, 0.9, true);
    assert_eq!(h.count(), 30, "10 ms ne font pas une colonne");
    assert_eq!(
        h.peaks()[29],
        encode(0.9),
        "mais la crete n'est pas perdue : fusionnee dans la derniere colonne"
    );
    h.append(10.0, 0.1, false);
    assert_eq!(h.count(), 31);
    assert_eq!((h.peaks()[30], h.gate()[30], h.duration_ms()), (encode(0.1), 0, 620));
    let version = h.version();
    h.append(2000.0, f32::NAN, true);
    assert_eq!(h.count(), 131, "les tampons grandissent sans limite pratique");
    assert_eq!(h.peaks()[100], 0, "NaN : silence");
    assert!(h.version() > version);
    h.replace(vec![1, 2, 3]);
    assert_eq!((h.count(), h.gate().to_vec()), (3, vec![1, 1, 1]));
    h.reset();
    assert_eq!(h.count(), 0);
    assert!((VoiceLevelHistory::linear_from_dbfs(-6.0) - 0.501).abs() < 0.001);
    assert_eq!(VoiceLevelHistory::linear_from_dbfs(f64::NEG_INFINITY), 0.0);
}

#[test]
fn reopening_a_closed_view_model_resubscribes_to_the_ui_clock() {
    let rig = Rig::new();
    let vm = &rig.vm;
    rig.act(&vm.abandon_command);
    assert!(vm.is_closed.get());

    rig.open(between());
    assert!(!vm.is_closed.get());
    assert_eq!(vm.state_label(), "PRÊT");
    rig.act(&vm.start_preview_command);
    rig.session().see().previous_ms = Some(176_000);
    rig.tick();
    assert_eq!(
        vm.previous_position_text(),
        "2:56",
        "la fenetre rouverte doit continuer a recevoir les tics"
    );
    assert_eq!(vm.previous_remaining_ms.get(), Some(5000));

    // Une seule inscription a l'horloge : un tic, une mise a jour.
    rig.act(&vm.abandon_command);
    rig.open(between());
    rig.act(&vm.start_preview_command);
    rig.session().see().previous_ms = Some(100_000);
    rig.tick_ms(600);
    assert_eq!(
        vm.timeline.playhead_ms.get(),
        Some(600),
        "un tic de 600 ms ne doit pas etre compte deux fois"
    );
}

#[test]
fn stop_during_preview_keeps_the_error_when_the_new_session_cannot_be_created() {
    let probes = Probes::default();
    let rig = Rig::with(
        probes.clone(),
        sessions(&probes, false, |opened| (opened > 0).then_some("micro débranché")),
    );
    rig.open(between());
    let vm = &rig.vm;
    rig.act(&vm.start_preview_command);
    rig.act(&vm.stop_command);
    assert!(vm.has_error.get());
    assert!(
        vm.status.get().contains("micro débranché"),
        "l'erreur n'est pas ecrasee par « Écoute arrêtée »"
    );
    assert_eq!(vm.state_label(), "ANNULÉ");
    assert!(!can(&vm.start_preview_command));
    assert!(can(&vm.retake_command) && can(&vm.abandon_command));
}

#[test]
fn failure_of_the_committed_handler_is_reported_as_such_without_closing_or_recommitting() {
    let rig = Rig::new();
    let vm = &rig.vm;
    vm.set_committed(Rc::new(|_, _| Err("playlist verrouillée".to_owned())));
    rig.act(&vm.start_recording_command);
    rig.act(&vm.stop_command);
    rig.act(&vm.commit_command);
    assert_eq!(rig.commits().len(), 1, "le depot a bien eu lieu");
    assert!(vm.has_error.get());
    let status = vm.status.get();
    assert!(status.contains("validé") && status.contains("playlist verrouillée") && !status.contains("Échec de la validation"));
    assert!(!vm.is_closed.get(), "l'operateur doit voir le message");
    assert!(!vm.is_busy.get());
    assert!(!can(&vm.commit_command), "pas de second depot du meme voice track");
    rig.act(&vm.abandon_command);
    assert!(
        rig.dialogs.asked.borrow().is_empty(),
        "la prise est deposee : fermer ne demande pas de confirmation"
    );
    assert!(vm.is_closed.get());
}

#[test]
fn abandoning_a_finished_take_deletes_its_file_even_if_the_session_ignores_cancel_after_done() {
    let rig = Rig::new();
    let record = |rig: &Rig| {
        rig.session().see().keeps_file_when_done = true;
        rig.act(&rig.vm.start_recording_command);
        rig.act(&rig.vm.stop_command);
        rig.session().file()
    };
    let file = record(&rig);
    assert!(exists(&file));
    rig.act(&rig.vm.retake_command);
    assert!(!exists(&file), "REFAIRE abandonne la prise : son fichier ne doit pas rester");

    let file = record(&rig);
    rig.act(&rig.vm.abandon_command);
    wait_until("la suppression de la prise abandonnee", || !exists(&file));
    assert!(rig.vm.is_closed.get());

    // Apres validation, le fichier est l'affaire du depot.
    let rig = Rig::new();
    let file = record(&rig);
    rig.act(&rig.vm.commit_command);
    wait_until("la fin de la session", || rig.session().see().is_released);
    assert!(exists(&file), "la prise validee est conservee");
    std::fs::remove_file(file).unwrap();
}

// ---- propre au portage

#[derive(Default)]
struct Headphones(Mutex<Vec<String>>);

impl VoiceMonitorDuck for Headphones {
    fn duck_previous(&self, gain_linear: f32, ramp_ms: i32) {
        self.0.lock().unwrap().push(format!("baisse {gain_linear:.3} en {ramp_ms}"));
    }

    fn set_next_start_gain(&self, gain_linear: f32) {
        self.0.lock().unwrap().push(format!("suivant {gain_linear:.3}"));
    }
}

impl VoiceTrackAudio for Headphones {
    fn play_previous(&self, _: &PlaylistEntry, _: i32) -> std::result::Result<(), AudioError> {
        unreachable!()
    }

    fn play_next(&self, _: &PlaylistEntry) -> std::result::Result<(), AudioError> {
        unreachable!()
    }

    fn stop_all(&self, _: TimeSpan) {}

    fn previous_position_ms(&self) -> Option<i32> {
        None
    }

    fn next_position_ms(&self) -> Option<i32> {
        None
    }

    fn recorder(&self) -> &dyn VoiceTrackRecorder {
        unreachable!()
    }

    fn monitor_duck(&self) -> Option<&dyn VoiceMonitorDuck> {
        Some(self)
    }
}

#[test]
fn the_headphones_duck_like_the_antenna_when_the_mic_opens() {
    let headphones = Arc::<Headphones>::default();
    let audio = headphones.clone();
    let open = move |previous, next| {
        let take = VoiceTrackTake::plain(FakeTake::new(previous, next).0);
        Ok(VoiceTrackTake {
            audio: Some(audio.clone()),
            ..take
        })
    };
    let rig = Rig::with(Probes::default(), VoiceSessions::new(Arc::new(open), Arc::new(|_| unreachable!())));
    rig.open(between());
    rig.space();
    rig.space();
    let heard = || std::mem::take(&mut *headphones.0.lock().unwrap());
    assert_eq!(heard(), ["suivant 0.251", "baisse 0.251 en 400"]);

    // Sans ecoute, rien ne joue sous la voix ; sans baisse, le suivant part a son niveau.
    rig.space();
    rig.space();
    rig.act(&rig.vm.retake_command);
    rig.act(&rig.vm.start_recording_command);
    assert_eq!(heard(), ["suivant 0.251"]);
    rig.act(&rig.vm.stop_command);
    rig.act(&rig.vm.retake_command);
    rig.vm.duck_db.set(0.0);
    rig.act(&rig.vm.start_preview_command);
    rig.act(&rig.vm.start_recording_command);
    assert_eq!(heard(), ["suivant 1.000"]);
}

/// Une touche tapee pendant que le micro s'ouvre attend son tour, et se decide sur ce qu'elle trouve.
#[test]
fn keys_typed_while_the_microphone_opens_wait_their_turn() {
    let rig = Rig::studio();
    let vm = &rig.vm;
    let held = rig.session();
    {
        let _busy = held.see();
        assert!(vm.advance_command.execute(&Value::Null));
        assert!(vm.advance_command.execute(&Value::Null));
        rig.tick_ms(40);
        assert_eq!(vm.state_label(), "PRÊT", "l'interface n'attend pas la session");
    }
    rig.settled();
    assert_eq!(rig.session().calls(), ["preview", "record"]);
    assert_eq!(vm.state_label(), "ENREGISTREMENT");
}

#[test]
fn a_dropped_view_model_releases_the_microphone_and_leaves_the_clock() {
    let rig = Rig::new();
    rig.act(&rig.vm.start_recording_command);
    let (probe, clock) = (rig.session(), rig.clock.clone());
    let gone = Rc::downgrade(&rig.vm);
    drop(rig);
    settle();
    assert!(gone.upgrade().is_none());
    wait_until("la fin de la session", || probe.see().is_released);
    clock.advance(ms(40));
}
