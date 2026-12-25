//! `ConsoleSettingsViewModelTests.cs`.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use radio_audio::TimeSpan;
use radio_automation::{
    Clock, ManualClock,
    remote::{
        ConsoleActionKind, ConsoleDiscovery, ConsoleDriver, ConsoleFraming, ConsoleLink, ConsoleMapping, ConsoleReleaseAction,
        ConsoleRuleMode, ConsoleTrigger, ConsoleTriggerKind, console_hex,
    },
};
use radio_client_presentation::{
    services::{ConfirmSeverity, ConsoleService, StubDialogService},
    view_models::{
        ConsoleRuleViewModel, ConsoleSettingsOptions, ConsoleSettingsViewModel,
        console_settings_view_model::{
            ConsoleActionOption, ConsoleDriverOption, ConsoleFramingOption, ConsoleModeOption, ConsoleTriggerOption,
        },
    },
};
use radio_contracts::DateTime;
use radio_ui::model::{Command, Dispatcher, ToValue};

use crate::{
    console_fakes::{FakeActions, FakeLink, blocks, dhd},
    harness::{RecordingClipboard, Scratch, wait_until},
    support::{can, finish, run, run_with},
};

type Rule = Rc<ConsoleRuleViewModel>;
type Action = Box<dyn FnOnce(&Bench)>;

struct Bench {
    clock: Arc<ManualClock>,
    dialogs: Rc<StubDialogService>,
    clipboard: Rc<RecordingClipboard>,
    actions: Rc<FakeActions>,
    service: Rc<ConsoleService>,
    links: Rc<RefCell<Vec<Arc<FakeLink>>>>,
    vm: Rc<ConsoleSettingsViewModel>,
    /// A faire une fois, a l'etape donnee.
    at_step: RefCell<HashMap<i32, Action>>,
    /// Pas de 100 ms du dernier geste attendu.
    steps: Cell<u32>,
}

fn t0() -> DateTime {
    DateTime::utc(2026, 9, 24, 10, 0, 0)
}

impl Bench {
    fn of(mapping: ConsoleMapping, can_edit: bool) -> Self {
        let clock = Arc::new(ManualClock::new(t0()));
        let links = Rc::<RefCell<Vec<Arc<FakeLink>>>>::default();
        let opened = links.clone();
        let factory = move |options| -> Arc<dyn ConsoleLink> {
            let link = FakeLink::new(options);
            opened.borrow_mut().push(link.clone());
            link
        };
        let service = ConsoleService::with_clock(mapping.clone(), Rc::new(factory), Rc::new(|_| {}), clock.clone());
        let actions = Rc::new(FakeActions::default());
        service.set_actions(Some(actions.clone()));
        let (dialogs, clipboard) = <(Rc<StubDialogService>, Rc<RecordingClipboard>)>::default();
        let vm = ConsoleSettingsViewModel::new(
            mapping,
            ConsoleSettingsOptions {
                service: Some(service.clone()),
                dialogs: dialogs.clone(),
                clipboard: Some(clipboard.clone()),
                can_edit,
                clock: clock.clone(),
            },
        );
        Self {
            clock,
            dialogs,
            clipboard,
            actions,
            service,
            links,
            vm,
            at_step: RefCell::default(),
            steps: Cell::default(),
        }
    }

    fn new() -> Self {
        Self::of(ConsoleMapping::default(), true)
    }

    fn link(&self) -> Arc<FakeLink> {
        self.links.borrow().last().unwrap().clone()
    }

    fn emit(&self, bytes: &[u8]) {
        self.link().emit(bytes, self.clock.utc_now());
    }

    /// La trame, recue par l'interface.
    fn hear(&self, bytes: &[u8]) {
        self.emit(bytes);
        Dispatcher::advance(Duration::ZERO);
    }

    fn connect(&self) {
        self.vm.selected_driver.set(ConsoleDriverOption::of(ConsoleDriver::DhdRm2200d));
        self.vm.host.set("192.168.1.50");
        assert!(run(&self.vm.connect_command));
        wait_until("la liaison", || self.vm.is_connected());
    }

    fn add_rule(&self) -> Rule {
        assert!(run(&self.vm.add_rule_command));
        self.vm.selected_rule.get().unwrap()
    }

    fn at(&self, step: i32, action: impl FnOnce(&Self) + 'static) {
        self.at_step.borrow_mut().insert(step, Box::new(action));
    }

    /// Lance l'ecoute ou l'apprentissage d'une regle et fait passer le temps jusqu'a sa fin.
    fn follow(&self, command: &Command, rule: &Rule) {
        assert!(run_with(command, rule.clone()));
        let mut steps = 0;
        while self.vm.is_learning.get() {
            assert!(steps < 1000, "ne finit pas");
            let action = self.at_step.borrow_mut().remove(&self.vm.learn_step.get());
            if let Some(action) = action {
                action(self);
            }
            self.clock.advance(TimeSpan::from_millis(100));
            Dispatcher::advance(Duration::from_millis(100));
            steps += 1;
        }
        self.steps.set(steps);
    }

    fn learn(&self, rule: &Rule) {
        self.follow(&self.vm.learn_command, rule);
    }

    fn listen_fader(&self, rule: &Rule) {
        self.follow(&self.vm.listen_fader_command, rule);
    }

    fn listen_key(&self, rule: &Rule) {
        self.follow(&self.vm.listen_key_command, rule);
    }

    fn status(&self) -> String {
        self.vm.status.get()
    }

    #[track_caller]
    fn says(&self, start: &str) {
        assert!(self.status().starts_with(start), "{}", self.status());
    }
}

const LEARNED: ConsoleTriggerKind = ConsoleTriggerKind::Learned;

fn trigger(rule: &ConsoleRuleViewModel, kind: ConsoleTriggerKind) {
    rule.trigger.set(ConsoleTriggerOption::of(kind));
}

fn matches(signature: &radio_ui::model::Observable<Option<radio_automation::remote::ConsoleSignature>>, frame: &[u8]) -> bool {
    signature.get().is_some_and(|signature| signature.matches(frame))
}

#[test]
fn a_toggle_rule_is_learned_in_three_guided_steps_with_noise_filtered_out() {
    let bench = Bench::new();
    bench.connect();
    assert!(bench.vm.connection_text().starts_with("Connectée"));
    let rule = bench.add_rule();
    assert_eq!(rule.label.get(), "Fader 1 ouvert");
    assert_eq!(rule.channel(), Some(1));
    trigger(&rule, LEARNED); // l'ancien apprentissage par l'exemple
    assert!(!rule.is_learned() && rule.show_learned());
    assert_eq!(rule.trigger_text(), "– à apprendre");
    bench.at(1, |bench| {
        bench.emit(&blocks::keep_alive());
        bench.emit(&blocks::meter(1));
        bench.emit(&blocks::keep_alive());
        bench.emit(&blocks::meter(2));
    });
    bench.at(2, |bench| {
        assert_eq!(
            bench.vm.learn_instruction.get(),
            "2. Faites le geste maintenant : ouvrez le fader 1."
        );
        bench.emit(&blocks::keep_alive());
        bench.emit(&blocks::meter(7));
        bench.emit(&blocks::fader1(true));
        bench.emit(&blocks::fader1(true));
    });
    bench.at(3, |bench| {
        assert_eq!(bench.vm.learn_instruction.get(), "3. Revenez au repos : refermez le fader 1.");
        bench.emit(&blocks::fader1(true));
        bench.emit(&blocks::fader1(false));
    });
    bench.learn(&rule);

    assert!(bench.at_step.borrow().is_empty());
    assert_eq!(bench.vm.learn_step.get(), 0);
    assert!(matches(&rule.on, &blocks::fader1(true)));
    assert!(matches(&rule.off, &blocks::fader1(false)));
    assert_eq!(rule.trigger_text(), "✓ appris (2 états)");
    assert_eq!(rule.on_candidates.get().len(), 1);
    assert!(!bench.vm.has_error.get());
    bench.says("Déclencheur appris pour « Fader 1 ouvert » : activation 02 00 11 0E 00 01 01 01");
    assert!(bench.status().contains("repos 02 00 11 0E 00 01 01 00"));
    let mapping = bench.vm.build_mapping();
    assert_eq!(
        mapping.rules[0].on_hex.as_deref(),
        Some(&*console_hex::compact(&blocks::fader1(true)))
    );
    assert!(bench.vm.is_dirty());
}

#[test]
fn a_pulse_rule_learns_one_step_and_keeps_every_new_frame_as_a_candidate() {
    let bench = Bench::new();
    bench.connect();
    let rule = bench.add_rule();
    trigger(&rule, LEARNED);
    rule.action.set(ConsoleActionOption::of(ConsoleActionKind::Cartwall));
    rule.mode.set(ConsoleModeOption::of(ConsoleRuleMode::Pulse));
    assert!(!rule.show_release_test());
    bench.at(2, |bench| {
        bench.emit(&blocks::button());
        bench.emit(&blocks::live_button());
    });
    bench.learn(&rule);
    assert_eq!(rule.on_candidates.get().len(), 2);
    assert!(rule.has_many_on_candidates());
    assert!(matches(&rule.on, &blocks::button()), "la premiere trame nouvelle est retenue");
    assert_eq!(rule.off.get(), None);
    assert!(bench.status().contains("2 trames nouvelles"));
    rule.on.set(rule.on_candidates.get().get(1).cloned());
    assert_eq!(rule.on_hex_text(), console_hex::format(&blocks::live_button()));
}

#[test]
fn learning_without_a_new_frame_fails_with_an_explanation_and_can_be_cancelled() {
    let bench = Bench::new();
    bench.connect();
    let rule = bench.add_rule();
    trigger(&rule, LEARNED);
    bench.at(1, |bench| bench.emit(&blocks::keep_alive()));
    bench.at(2, |bench| bench.emit(&blocks::keep_alive()));
    bench.learn(&rule);
    assert!(bench.vm.has_error.get());
    bench.says("Aucune trame nouvelle pendant le geste (1 trame(s) reçue(s)");
    assert!(!rule.is_learned());
    assert!(bench.steps.get() > 210, "le geste est attendu 20 s : {}", bench.steps.get());

    bench.at(2, |bench| {
        run(&bench.vm.cancel_learn_command);
    });
    bench.learn(&rule);
    assert_eq!(bench.status(), "Apprentissage annulé.");
    assert!(!can(&bench.vm.cancel_learn_command));
}

#[test]
fn learning_needs_a_connected_console_and_recent_repeated_frames_count_as_noise() {
    let bench = Bench::new();
    let rule = bench.add_rule();
    bench.learn(&rule);
    assert!(bench.vm.has_error.get());
    bench.says("Connectez d'abord la console");

    bench.connect();
    for _ in 0..3 {
        bench.clock.advance(TimeSpan::from_secs(5));
        bench.hear(&blocks::keep_alive());
    }
    bench.clock.advance(TimeSpan::from_secs(5));
    bench.hear(&blocks::fader1(true)); // un geste isole juste avant : pas du bruit
    bench.at(2, |bench| {
        bench.emit(&blocks::keep_alive());
        bench.emit(&blocks::fader1(true));
    });
    bench.learn(&rule);
    assert!(!bench.vm.has_error.get(), "{}", bench.status());
    assert!(matches(&rule.on, &blocks::fader1(true)), "le battement repete est filtre");
}

/// La meme regle, sur ce fader.
fn on_channel(mut rule: radio_automation::remote::ConsoleRule, channel: i32) -> radio_automation::remote::ConsoleRule {
    rule.channel = Some(channel);
    rule
}

fn first_fader() -> ConsoleMapping {
    let mut mapping = blocks::mapping();
    mapping.rules = vec![on_channel(mapping.rules[0].clone(), 1)];
    mapping
}

#[test]
fn duplicate_for_faders_3_to_16_proposes_disabled_rules_from_faders_1_and_2() {
    let bench = Bench::of(first_fader(), true);
    let duplicate = &bench.vm.duplicate_for_faders_command;
    assert!(!can(duplicate), "il faut deux faders appris");
    let second = blocks::rule(
        "Fader 2 ouvert",
        ConsoleActionKind::DeckBPlay,
        &blocks::fader2(true),
        Some(blocks::fader2(false)),
    );
    bench.vm.rules.push(ConsoleRuleViewModel::new(&on_channel(second, 2)));
    assert!(run(duplicate));
    assert_eq!(bench.vm.rules.len(), 16);
    bench.says("14 règle(s) proposée(s) pour les faders 3 à 16 (octet 7, pas +1)");
    let rules = bench.vm.rules.to_vec();
    let ninth = rules.iter().find(|rule| rule.channel() == Some(9)).unwrap();
    assert_eq!(ninth.label.get(), "Fader 9 ouvert");
    assert!(!ninth.is_enabled.get());
    assert_eq!(ninth.action_kind(), ConsoleActionKind::ServerTrigger);
    assert_eq!(ninth.server_key.get(), "fader-9");
    assert_eq!(ninth.on.get().unwrap().bytes()[6..8], [9, 1]);
    assert_eq!(ninth.off.get().unwrap().bytes()[6..8], [9, 0]);
    run(duplicate);
    assert_eq!(bench.status(), "Les faders 3 à 16 ont déjà une règle.");
    assert_eq!(bench.vm.validate(), Vec::<String>::new());

    let odd = Bench::of(first_fader(), true);
    let block = blocks::block(2, 0x110E_0001, &[2, 2]);
    let second = blocks::rule("Fader 2 ouvert", ConsoleActionKind::DeckBPlay, &block, None);
    odd.vm.rules.push(ConsoleRuleViewModel::new(&on_channel(second, 2)));
    run(&odd.vm.duplicate_for_faders_command);
    assert!(odd.vm.has_error.get());
    assert!(odd.status().contains("plusieurs octets"));
    assert_eq!(odd.vm.rules.len(), 2);
}

#[test]
fn test_buttons_run_the_rule_through_the_service_with_the_same_guards() {
    let bench = Bench::of(blocks::mapping(), true);
    let rule = bench.vm.rules.get(1).unwrap();
    run_with(&bench.vm.test_command, rule.clone());
    assert_eq!(*bench.actions.calls.borrow(), ["PlayDeck:B"]);
    bench.says("Console (test) : « Fader 2 ouvert » activé → Deck B : PLAY (suivi, FADE à la fermeture)");
    run_with(&bench.vm.test_release_command, rule.clone());
    assert_eq!(*bench.actions.calls.borrow(), ["PlayDeck:B", "FadeDeck:B"]);
    bench.service.set_actions(None);
    run_with(&bench.vm.test_command, rule);
    assert!(bench.status().ends_with("ignoré, aucune antenne ouverte sur ce poste"));
}

#[test]
fn export_then_import_round_trips_connection_and_rules() {
    let scratch = Scratch::new();
    let file = scratch.dir().join("console.json");
    let path = Some(file.to_string_lossy().into_owned());
    let source = Bench::of(blocks::mapping(), true);
    source.dialogs.file_to_save.replace(path.clone());
    finish(&source.vm.export_command);
    assert!(file.is_file());
    assert!(source.status().contains("exportée"));

    let target = Bench::new();
    assert!(target.vm.rules.is_empty());
    target.dialogs.file_to_pick.replace(path);
    finish(&target.vm.import_command);
    assert_eq!(target.vm.rules.len(), 7);
    assert_eq!(target.vm.host.get(), "192.168.1.50");
    assert_eq!(target.vm.selected_driver.get().driver, ConsoleDriver::DhdRm2200d);
    assert!(matches(&target.vm.rules.get(0).unwrap().on, &blocks::fader1(true)));
    target.says("7 règle(s) importée(s) depuis console.json");
    assert_eq!(target.vm.build_mapping().to_json(), source.vm.build_mapping().to_json());

    target.dialogs.file_to_pick.replace(None);
    finish(&target.vm.import_command);
    assert_eq!(target.vm.rules.len(), 7, "import annule");
    source.dialogs.file_to_save.replace(None);
    finish(&source.vm.export_command);
    assert_eq!(source.status(), "Export annulé.");

    std::fs::write(&file, "{ pas du json").unwrap();
    target.dialogs.file_to_pick.replace(Some(file.to_string_lossy().into_owned()));
    finish(&target.vm.import_command);
    target.says("Import impossible : ");
    assert_eq!(target.vm.rules.len(), 7);
}

#[test]
fn host_role_can_view_and_test_but_not_edit() {
    let bench = Bench::of(blocks::mapping(), false);
    let vm = &bench.vm;
    let rule = vm.selected_rule.get().unwrap().to_value();
    assert!(vm.read_only_hint().contains("Modifier les événements"));
    for command in [
        &vm.add_rule_command,
        &vm.remove_rule_command,
        &vm.import_command,
        &vm.duplicate_for_faders_command,
    ] {
        assert!(!can(command));
    }
    assert!(!vm.learn_command.can_execute(&rule));
    assert!(vm.test_command.can_execute(&rule));
    assert!(can(&vm.export_command));
    assert!(can(&vm.connect_command), "la connexion est un reglage du poste");
    let editor = Bench::of(blocks::mapping(), true);
    assert_eq!(editor.vm.read_only_hint(), "");
    assert!(can(&editor.vm.add_rule_command));
    assert!(editor.vm.learn_command.can_execute(&rule));
}

#[test]
fn draft_validation_and_connection_details_are_written_in_french() {
    let bench = Bench::of(blocks::mapping(), true);
    let vm = &bench.vm;
    let only = |problem: &str| {
        let errors = vm.validate();
        assert!(errors.len() == 1 && errors[0].contains(problem), "{errors:?}");
    };
    vm.port_text.set("abc");
    only("port entre 1 et 65535");
    vm.port_text.set("2200");
    let rules = vm.rules.to_vec();
    rules[0].channel_text.set("x");
    only("numéro de fader illisible");
    rules[0].channel_text.set("");
    rules[2].cart_index_text.set("0");
    only("numéro de case du cartwall");
    rules[2].cart_index_text.set("3");
    assert_eq!(vm.validate(), Vec::<String>::new());
    vm.selected_framing.set(ConsoleFramingOption::of(ConsoleFraming::Raw));
    vm.capture_enabled.set(true);
    assert_eq!(
        vm.capture_text(),
        "Capture demandée : elle démarre à la connexion (Connecter ou Enregistrer)."
    );
    let mapping = vm.build_mapping();
    assert_eq!(mapping.framing, ConsoleFraming::Raw);
    assert!(mapping.capture_enabled);
    assert_eq!(mapping.rules.len(), 7);
    assert!(vm.is_dirty());
    vm.committed(mapping);
    assert!(!vm.is_dirty());

    run(&vm.connect_command);
    let link = bench.link();
    assert_eq!(link.options.framing, ConsoleFraming::Raw);
    assert!(link.capture_enabled());
    assert!(vm.capture_text().starts_with("Capture active, en attente de la première trame"));
    vm.capture_enabled.set(false);
    wait_until("l'arret de la capture", || !link.capture_enabled());
    assert_eq!(vm.capture_text(), "Capture inactive · dossier : captures");
    bench.says("Connexion à 192.168.1.50:2200 demandée");
    assert!(run(&vm.disconnect_command));
    assert!(!vm.is_connected());
    assert_eq!(vm.connection_text(), "Non connectée.");
    assert!(!can(&vm.disconnect_command));
}

fn seen(address: &str, datagrams: i32, sample_hex: &str) -> ConsoleDiscovery {
    ConsoleDiscovery {
        address: address.to_owned(),
        port: 2201,
        first_seen_utc: t0(),
        last_seen_utc: t0(),
        datagrams,
        sample_hex: sample_hex.to_owned(),
    }
}

#[test]
fn discover_lists_udp_sources_and_use_copies_the_address() {
    let bench = Bench::new();
    let vm = &bench.vm;
    run(&vm.discover_command);
    assert_eq!(bench.link().options.host, "", "sans liaison, l'ecoute UDP seule demarre");
    assert!(vm.discovered.is_empty());
    assert!(vm.discovery_text.get().contains("rien de vu"));
    bench.link().found.lock().unwrap().push(seen("192.168.1.77", 3, "AA"));
    bench.clock.advance(TimeSpan::from_secs(4));
    run(&vm.discover_command);
    let rows = vm.discovered.to_vec();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text, "192.168.1.77 · vue il y a 4 s · 3 annonce(s)");
    run_with(&vm.use_discovered_command, rows[0].clone());
    assert_eq!(vm.host.get(), "192.168.1.77");
    assert_eq!(vm.selected_driver.get().driver, ConsoleDriver::DhdRm2200d);
    assert!(can(&vm.connect_command));
}

#[test]
fn removing_a_rule_asks_for_confirmation_and_selects_a_neighbour() {
    let bench = Bench::of(blocks::mapping(), true);
    let vm = &bench.vm;
    vm.selected_rule.set(vm.rules.get(1));
    bench.dialogs.answer.set(false);
    finish(&vm.remove_rule_command);
    assert_eq!(vm.rules.len(), 7);
    bench.dialogs.answer.set(true);
    finish(&vm.remove_rule_command);
    assert_eq!(vm.rules.len(), 6);
    assert_eq!(vm.selected_rule.get().unwrap().label.get(), "Jingle");
    let asked = bench.dialogs.confirmations.take();
    assert_eq!(asked.len(), 2);
    for request in asked {
        assert_eq!(request.question, "Supprimer la règle « Fader 2 ouvert » ?");
        assert_eq!(request.verb, "Supprimer la règle");
        assert_eq!(request.severity, ConfirmSeverity::Destructive);
    }
    vm.selected_rule.set(vm.rules.get(5));
    finish(&vm.remove_rule_command);
    assert_eq!(vm.selected_rule.get(), vm.rules.get(4), "la derniere : celle d'avant");
}

// ---- protocole decode : declencheurs types, Écouter, moniteur

#[test]
fn framings_start_with_dhd_and_a_new_rule_follows_the_first_free_fader_on_air() {
    let framings = ConsoleFramingOption::all();
    assert_eq!(framings[0].framing, ConsoleFraming::Dhd);
    assert_eq!(framings[0].label, "DHD (FD + longueur, recommandé)");
    let kinds: Vec<_> = ConsoleTriggerOption::all().iter().map(|option| option.kind).collect();
    assert_eq!(
        kinds,
        [
            ConsoleTriggerKind::FaderOnAir,
            ConsoleTriggerKind::FaderOn,
            ConsoleTriggerKind::Key,
            LEARNED
        ]
    );
    let bench = Bench::new();
    assert_eq!(bench.vm.selected_framing.get().framing, ConsoleFraming::Dhd);
    let first = bench.add_rule();
    assert_eq!(first.label.get(), "Fader 1 ouvert");
    assert_eq!(first.kind(), ConsoleTriggerKind::FaderOnAir);
    assert_eq!(first.channel(), Some(1));
    assert_eq!(first.action_kind(), ConsoleActionKind::DeckAPlay);
    assert_eq!(first.mode.get().mode, ConsoleRuleMode::Tally);
    assert_eq!(first.release.get().release, ConsoleReleaseAction::Stop);
    assert!(first.is_learned(), "le fader est choisi : la regle est complete");
    assert_eq!(first.trigger_text(), "Fader 1 à l'antenne");
    assert!(!first.show_learned() && !first.show_key());
    assert_eq!(first.action_text(), "Deck A : PLAY (suivi, STOP à la fermeture)");
    bench.says("Règle ajoutée pour le fader 1");
    let second = bench.add_rule();
    assert_eq!(second.label.get(), "Fader 2 ouvert");
    assert_eq!(second.channel(), Some(2));
    assert_eq!(second.action_kind(), ConsoleActionKind::DeckBPlay);
    first.channel_text.set("5");
    let third = bench.add_rule();
    assert_eq!(third.channel(), Some(1), "le premier numero libre");
    assert_eq!(third.action_kind(), ConsoleActionKind::DeckAPlay);
    assert_eq!(bench.vm.validate(), Vec::<String>::new());
    let mapping = bench.vm.build_mapping();
    assert!(mapping.rules.iter().all(|rule| rule.trigger == ConsoleTriggerKind::FaderOnAir));
    first.channel_text.set("");
    assert!(!first.is_learned());
    assert_eq!(first.trigger_text(), "– fader à choisir");
    let errors = bench.vm.validate();
    assert!(errors.len() == 1 && errors[0].contains("Fader 1 ouvert") && errors[0].contains("bouton Écouter"));
    trigger(&first, ConsoleTriggerKind::FaderOn);
    first.channel_text.set("3");
    assert_eq!(first.trigger_text(), "Fader 3 ON");
}

const FADER_STEP: i32 = ConsoleSettingsViewModel::LISTEN_FADER_STEP;
const KEY_STEP: i32 = ConsoleSettingsViewModel::LISTEN_KEY_STEP;

#[test]
fn listen_fills_the_fader_number_from_a_fader_state_or_a_strip_key() {
    let bench = Bench::new();
    bench.connect();
    let rule = bench.add_rule();
    assert_eq!(rule.channel_text.get(), "1");
    bench.at(FADER_STEP, |bench| {
        let vm = &bench.vm;
        assert_eq!(vm.learn_title.get(), "Écoute du fader pour « Fader 1 ouvert »");
        assert_eq!(
            vm.learn_instruction.get(),
            "Ouvrez ou fermez le fader voulu sur la console, ou appuyez sur sa touche ON… (20 s)"
        );
        assert!(!can(&vm.connect_command), "pas de reconnexion pendant une ecoute");
        bench.emit(&dhd::meters(0xBDD));
        bench.emit(&dhd::value(2, 0x344));
        bench.emit(&dhd::key(0x000F, false)); // relachement : ignore
        bench.emit(&dhd::state(7, 0x6000));
        bench.emit(&dhd::state(9, 0x6020)); // trop tard : le premier compte
    });
    bench.listen_fader(&rule);
    assert_eq!(rule.channel_text.get(), "7");
    assert_eq!(rule.trigger_text(), "Fader 7 à l'antenne");
    assert!(!bench.vm.has_error.get());
    bench.says("Fader 7 détecté (à l'antenne)");
    assert_eq!(bench.vm.learn_step.get(), 0);
    assert!(bench.vm.is_dirty());

    let cases = [
        (dhd::key(0x000F, true), "2", "Fader 2 détecté (touche ON)"),
        (dhd::state(3, 0x2028), "3", "Fader 3 détecté (ON, fermé)"),
        (dhd::key(0x0003, true), "1", "Fader 1 détecté (touche 3)"),
    ];
    for (frame, fader, status) in cases {
        bench.at(FADER_STEP, move |bench| bench.emit(&frame));
        bench.listen_fader(&rule);
        assert_eq!(rule.channel_text.get(), fader);
        bench.says(status);
    }
}

#[test]
fn listen_needs_a_link_times_out_after_20_seconds_and_can_be_cancelled() {
    let bench = Bench::new();
    let rule = bench.add_rule();
    bench.listen_fader(&rule);
    assert!(bench.vm.has_error.get());
    assert_eq!(bench.status(), "Connectez la console d'abord (bouton Connecter).");

    bench.connect();
    bench.at(FADER_STEP, |bench| {
        bench.emit(&dhd::meters(0xBA6));
        bench.emit(&dhd::key(0x0123, true)); // touche centrale : pas de fader
    });
    bench.listen_fader(&rule);
    assert!(bench.vm.has_error.get());
    assert_eq!(bench.status(), "Rien reçu en 20 s : la console est-elle reliée ?");
    assert!((199..=202).contains(&bench.steps.get()), "{}", bench.steps.get());
    assert_eq!(rule.channel_text.get(), "1", "inchange");

    bench.at(FADER_STEP, |bench| {
        run(&bench.vm.cancel_learn_command);
    });
    bench.listen_fader(&rule);
    assert_eq!(bench.status(), "Écoute annulée.");
    assert!(!can(&bench.vm.cancel_learn_command));

    let host = Bench::of(first_fader(), false);
    host.connect();
    let rule = host.vm.selected_rule.get().to_value();
    assert!(!host.vm.listen_fader_command.can_execute(&rule));
    assert!(!host.vm.listen_key_command.can_execute(&rule));
}

#[test]
fn a_key_rule_listens_for_any_pressed_key_and_fills_the_fader_when_the_key_belongs_to_a_strip() {
    let bench = Bench::new();
    bench.connect();
    let rule = bench.add_rule();
    trigger(&rule, ConsoleTriggerKind::Key);
    rule.channel_text.set("");
    assert!(rule.show_key());
    assert!(rule.show_learned(), "une touche non identifiee s'apprend encore par l'exemple");
    assert!(!rule.is_learned());
    assert_eq!(rule.trigger_text(), "– touche à écouter");
    let errors = bench.vm.validate();
    assert!(errors.len() == 1 && errors[0].contains("Écouter la touche"), "{errors:?}");
    bench.at(KEY_STEP, |bench| {
        assert_eq!(
            bench.vm.learn_instruction.get(),
            "Appuyez sur la touche voulue sur la console… (20 s)"
        );
        bench.emit(&dhd::state(2, 0x6028)); // un etat de fader n'est pas une touche
        bench.emit(&dhd::key(0x000F, false)); // relachement : ignore
        bench.emit(&dhd::key(0x0123, true));
    });
    bench.listen_key(&rule);
    assert_eq!(bench.vm.learn_title.get(), "Écoute de la touche pour « Fader 1 ouvert »");
    assert_eq!(rule.key_id_text.get(), "0x0123");
    assert_eq!(rule.key_id(), Some(0x0123));
    assert_eq!(rule.channel_text.get(), "", "touche de la section centrale");
    assert_eq!(rule.trigger_text(), "Touche 0x0123");
    assert!(rule.is_learned());
    bench.says("Touche 0x0123 détectée.");
    assert_eq!(bench.vm.validate(), Vec::<String>::new());

    bench.at(KEY_STEP, |bench| bench.emit(&dhd::key(0x000F, true)));
    bench.listen_key(&rule);
    assert_eq!((rule.key_id_text.get(), rule.channel_text.get()), ("0x000F".into(), "2".into()));
    assert_eq!(rule.trigger_text(), "Touche ON du fader 2");
    bench.says("Touche 0x000F détectée (ON du fader 2)");

    bench.at(KEY_STEP, |bench| bench.emit(&dhd::key(0x0003, true)));
    bench.listen_key(&rule);
    bench.says("Touche 0x0003 détectée (touche 3 du fader 1)");
    assert_eq!(rule.channel_text.get(), "1");

    rule.key_id_text.set("zz");
    assert_eq!(rule.key_id(), None);
    let errors = bench.vm.validate();
    assert!(errors.iter().any(|error| error.contains("identifiant de touche illisible")));
    rule.key_id_text.set("000F");
    assert_eq!(rule.key_id(), Some(0x000F));
    assert_eq!(bench.vm.validate(), Vec::<String>::new());
    let mapping = bench.vm.build_mapping();
    let saved = &mapping.rules[0];
    assert_eq!(saved.trigger, ConsoleTriggerKind::Key);
    assert_eq!((saved.key_id, saved.channel), (Some(0x000F), Some(1)));
    assert_eq!(saved.to_trigger(), Some(ConsoleTrigger::for_key(&saved.id, 0x000F, true)));
    assert_eq!(ConsoleRuleViewModel::parse_key_id("0X12ab"), Some(0x12AB));
    assert_eq!(
        ConsoleRuleViewModel::parse_key_id("12345"),
        None,
        "quatre chiffres hexadecimaux au plus"
    );
}

#[test]
fn monitor_shows_decoded_events_without_meters_and_the_copied_text_counts_the_omitted_meters() {
    let bench = Bench::new();
    bench.connect();
    let vm = &bench.vm;
    assert!(!vm.has_monitor());
    assert_eq!(vm.console_meters_text.get(), "");
    bench.hear(&dhd::meters(0xBDD));
    assert_eq!(vm.console_meters_text.get(), "Mesureurs : BDD / BA6 / BA6");
    assert!(!vm.has_monitor(), "les mesureurs ne sont pas des evenements");
    assert_eq!(
        vm.last_frame_text(),
        "Dernière trame : FD 0E 50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6 — Mesureurs : BDD/BDD · BA6/BA6 · BA6/BA6"
    );
    bench.hear(&dhd::key(0x000F, true));
    bench.hear(&dhd::state(2, 0x2028));
    bench.hear(&dhd::state(2, 0x6028));
    bench.hear(&dhd::value(2, 0x344));
    bench.hear(&dhd::value(2, 0x344));
    assert!(vm.has_monitor());
    let text = vm.console_monitor_text.get();
    let lines: Vec<_> = text.lines().collect();
    let ends = [
        " Fader 2 : valeur 0x344 (message C8)",
        " Fader 2 : à l'antenne (ON, ouvert)",
        " Fader 2 : ON, fermé",
        " Touche ON du fader 2 appuyée",
    ];
    assert_eq!(lines.len(), 4, "la valeur C8 repetee n'apparait qu'une fois");
    for (line, end) in lines.iter().zip(ends) {
        assert!(line.ends_with(end), "{line}");
        let shape: String = line[..12].chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
        assert_eq!(shape, "00:00:00.000");
    }
    assert_eq!(
        vm.last_frame_text(),
        "Dernière trame : FD 06 C8 02 03 44 00 12 — Fader 2 : valeur 0x344 (message C8)"
    );
    for _ in 0..20 {
        bench.hear(&dhd::key(0x0200, true));
    }
    assert_eq!(vm.console_monitor_text.get().lines().count(), 12, "les douze derniers seulement");

    let text = vm.build_recent_frames_text();
    assert!(
        text.starts_with(
            "Console 192.168.1.50:2200 · découpage DHD (FD + longueur, recommandé) · 24 événement(s) décodé(s) hors mesureurs"
        ),
        "{text}"
    );
    assert!(!text.contains("Mesureurs :"));
    for expected in [
        " FD 06 C9 02 60 28 00 0C — Fader 2 : à l'antenne (ON, ouvert)",
        " FD 04 47 00 0F 01 — Touche ON du fader 2 appuyée",
        "1 trame(s) de mesureurs omise(s)",
        "1 valeur(s) de fader (message C8) répétée(s) sans changement omise(s)",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
    assert_eq!(text.lines().filter(|line| line.contains(" — ")).count(), 24);
    finish(&vm.copy_recent_frames_command);
    assert!(bench.clipboard.0.borrow().as_ref().is_some_and(|copied| copied.contains(" — ")));
    bench.says("24 événement(s) décodé(s) copié(s) dans le presse-papiers (1 trame(s) de mesureurs omise(s))");

    run(&vm.connect_command);
    assert!(!vm.has_monitor(), "nouvelle liaison : moniteur vide");
    let empty = Bench::new();
    finish(&empty.vm.copy_recent_frames_command);
    assert!(empty.vm.has_error.get());
    empty.says("Aucune trame reçue");
}

#[test]
fn duplicate_for_faders_clones_a_typed_rule_for_faders_3_to_16_without_any_inference() {
    let bench = Bench::new();
    let vm = &bench.vm;
    let duplicate = &vm.duplicate_for_faders_command;
    assert!(!can(duplicate), "aucune regle");
    bench.add_rule();
    assert!(can(duplicate), "une regle typee avec son fader suffit");
    bench.add_rule();
    run(duplicate);
    assert_eq!(vm.rules.len(), 16);
    let rules = vm.rules.to_vec();
    let ninth = rules.iter().find(|rule| rule.channel() == Some(9)).unwrap();
    assert_eq!(ninth.label.get(), "Fader 9 ouvert");
    assert_eq!(ninth.kind(), ConsoleTriggerKind::FaderOnAir);
    assert!(!ninth.is_enabled.get());
    assert_eq!(ninth.action_kind(), ConsoleActionKind::ServerTrigger);
    assert_eq!(ninth.server_key.get(), "fader-9");
    assert_eq!(ninth.mode.get().mode, ConsoleRuleMode::Tally);
    assert_eq!(ninth.trigger_text(), "Fader 9 à l'antenne");
    assert_eq!(ninth.on.get(), None, "rien a deviner");
    bench.says("14 règle(s) ajoutée(s) pour les faders 3 à 16 (déclencheur « Fader à l'antenne (ouvert et ON) »)");
    run(duplicate);
    assert_eq!(bench.status(), "Les faders 3 à 16 ont déjà une règle.");
    assert_eq!(vm.validate(), Vec::<String>::new());
    assert_eq!(vm.build_mapping().triggers().count(), 2, "les regles ajoutees sont desactivees");
}

#[test]
fn discovery_row_writes_the_address_announced_by_the_console_beacon() {
    let bench = Bench::new();
    run(&bench.vm.discover_command);
    let beacon = "DEADBEEF0000032624010898C0A80A02FFFFFF000000000000000000C0A80A02";
    bench.link().found.lock().unwrap().push(seen("192.168.10.2", 7, beacon));
    run(&bench.vm.discover_command);
    let rows = bench.vm.discovered.to_vec();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].text,
        "192.168.10.2 · vue il y a 0 s · 7 annonce(s) · s'annonce comme 192.168.10.2 (masque 255.255.255.0)"
    );
}
