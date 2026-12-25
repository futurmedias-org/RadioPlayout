//! Console de studio du poste : les regles (typees ou apprises) agissent sur les commandes de l'antenne avec leurs gardes, la liaison suit la configuration, le
//! moniteur ecrit en clair.

use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use radio_audio::TimeSpan;
use radio_automation::{
    Clock, Event, ManualClock,
    cartwall::CartState,
    remote::{
        ConsoleActionKind, ConsoleDiscovery, ConsoleDriver, ConsoleFrame, ConsoleFraming, ConsoleKey, ConsoleLink, ConsoleLinkState,
        ConsoleLinkStatus, ConsoleMapping, ConsoleMappingFile, ConsoleReleaseAction, ConsoleRule, ConsoleRuleMode, ConsoleSignature,
        ConsoleTriggerKind, DhdRm2200dOptions, console_hex,
    },
};
use radio_client_presentation::{
    services::{
        AirController, CartwallRemote, ConsoleActions, ConsoleService, MainViewModelConsoleActions, ManualUiClock, Refusal, ServerTrigger,
        SingleSkinManager, StubDialogService, answered,
    },
    view_models::{CartwallViewModel, DeckState, DeckViewModel, MainViewModel, PlayoutMode, design_data},
};
use radio_contracts::{CuePointsDto, DateTime};
use radio_ui::model::Dispatcher;

use crate::{
    cartwall_view_model::{FakeCartwall, FakeStore},
    harness::{wait, wait_until},
};

// ---- liaison et actions factices

/// Etat pilote a la main, trames emises a la demande, a l'heure de l'horloge du test.
struct FakeLink {
    options: DhdRm2200dOptions,
    status: Mutex<ConsoleLinkStatus>,
    capture: AtomicBool,
    stopped: AtomicBool,
    status_changed: Event<ConsoleLinkStatus>,
    frame_received: Event<ConsoleFrame>,
}

impl FakeLink {
    fn new(options: DhdRm2200dOptions) -> Arc<Self> {
        Arc::new(Self {
            status: Mutex::new(ConsoleLinkStatus::idle(&options.host, options.port)),
            capture: options.capture_enabled.into(),
            options,
            stopped: AtomicBool::default(),
            status_changed: Event::default(),
            frame_received: Event::default(),
        })
    }

    fn change(&self, change: impl FnOnce(&mut ConsoleLinkStatus)) {
        let status = {
            let mut status = self.status.lock().unwrap();
            change(&mut status);
            status.clone()
        };
        self.status_changed.raise(&status);
    }

    fn set_state(&self, state: ConsoleLinkState, error: Option<&str>) {
        self.change(|status| {
            status.state = state;
            status.last_error = error.map(str::to_owned);
            status.connected_since_utc = (state == ConsoleLinkState::Connected).then(DateTime::utc_now);
        });
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }
}

impl ConsoleLink for FakeLink {
    fn name(&self) -> &str {
        "dhd"
    }

    fn framing(&self) -> ConsoleFraming {
        self.options.framing
    }

    fn status(&self) -> ConsoleLinkStatus {
        self.status.lock().unwrap().clone()
    }

    fn status_changed(&self) -> &Event<ConsoleLinkStatus> {
        &self.status_changed
    }

    fn frame_received(&self) -> &Event<ConsoleFrame> {
        &self.frame_received
    }

    fn capture_enabled(&self) -> bool {
        self.capture.load(Ordering::SeqCst)
    }

    fn set_capture_enabled(&self, enabled: bool) {
        self.capture.store(enabled, Ordering::SeqCst);
    }

    fn capture_directory(&self) -> &Path {
        Path::new("captures")
    }

    fn discovered(&self) -> Vec<ConsoleDiscovery> {
        Vec::new()
    }

    fn start(&self) {
        self.set_state(ConsoleLinkState::Connected, None);
    }

    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
    }
}

/// Chaque appel est note, un refus peut etre impose.
#[derive(Default)]
struct FakeActions {
    calls: RefCell<Vec<String>>,
    refusal: RefCell<Option<String>>,
    /// L'antenne est en AUTO (verrou de transport).
    locked: Cell<bool>,
}

impl FakeActions {
    fn note(&self, call: String) -> Option<String> {
        self.calls.borrow_mut().push(call);
        self.refusal.borrow().clone()
    }
}

impl ConsoleActions for FakeActions {
    fn play_deck(&self, deck: &str) -> Option<String> {
        self.note(format!("PlayDeck:{deck}"))
    }

    fn stop_deck(&self, deck: &str) -> Option<String> {
        self.note(format!("StopDeck:{deck}"))
    }

    fn fade_deck(&self, deck: &str) -> Option<String> {
        self.note(format!("FadeDeck:{deck}"))
    }

    fn pfl_deck(&self, deck: &str, on: Option<bool>) -> Option<String> {
        self.note(format!("PflDeck:{deck}:{on:?}"))
    }

    fn click_cart(&self, one_based: i32) -> Option<String> {
        self.note(format!("ClickCart:{one_based}"))
    }

    fn start_cart(&self, one_based: i32) -> Option<String> {
        self.note(format!("StartCart:{one_based}"))
    }

    fn stop_cart(&self, one_based: i32) -> Option<String> {
        self.note(format!("StopCart:{one_based}"))
    }

    fn play_next(&self) -> Option<String> {
        self.note("PlayNext".to_owned())
    }

    fn fade(&self) -> Option<String> {
        self.note("Fade".to_owned())
    }

    fn stop(&self) -> Option<String> {
        self.note("Stop".to_owned())
    }

    fn set_mode(&self, mode: PlayoutMode) -> Option<String> {
        self.note(format!("SetMode:{mode:?}"))
    }

    fn server_trigger(&self, key: &str) -> Refusal {
        answered(self.note(format!("Server:{key}")))
    }

    fn is_transport_locked(&self) -> bool {
        self.locked.get()
    }
}

// ---- trames

/// Blocs de 16 a la maniere du tunnel CAN de la console, pour les regles apprises.
mod blocks {
    use super::*;

    pub fn block(len: u8, id: u32, data: &[u8]) -> Vec<u8> {
        let mut block = vec![0; 16];
        block[0] = len;
        block[2..6].copy_from_slice(&id.to_be_bytes());
        block[6..6 + data.len()].copy_from_slice(data);
        block
    }

    fn state(channel: u8, on: u8) -> Vec<u8> {
        block(2, 0x110E_0001, &[channel, on])
    }

    pub fn fader1(on: bool) -> Vec<u8> {
        state(1, on.into())
    }

    pub fn fader2(on: bool) -> Vec<u8> {
        state(2, on.into())
    }

    pub fn mic(on: bool) -> Vec<u8> {
        state(3, on.into())
    }

    pub fn cue(on: bool) -> Vec<u8> {
        block(2, 0x110E_0002, &[1, on.into()])
    }

    pub fn button() -> Vec<u8> {
        block(1, 0x110F_0007, &[1])
    }

    pub fn live_button() -> Vec<u8> {
        block(1, 0x110F_0008, &[1])
    }

    pub fn disabled() -> Vec<u8> {
        block(1, 0x110F_0009, &[1])
    }

    pub fn keep_alive() -> Vec<u8> {
        block(0, 1, &[])
    }

    pub fn meter(level: u8) -> Vec<u8> {
        block(4, 0x2200_0010, &[0, level, 0, level])
    }

    pub fn rule(label: &str, action: ConsoleActionKind, on: &[u8], off: Option<Vec<u8>>) -> ConsoleRule {
        let signature = |bytes: &[u8]| ConsoleSignature::new(bytes, None).unwrap();
        let mut rule = ConsoleRule {
            label: label.to_owned(),
            trigger: ConsoleTriggerKind::Learned,
            action,
            ..ConsoleRule::default()
        };
        rule.set_on(Some(&signature(on)));
        rule.set_off(off.map(|off| signature(&off)).as_ref());
        rule
    }

    pub fn mapping() -> ConsoleMapping {
        let rules = vec![
            rule("Fader 1 ouvert", ConsoleActionKind::DeckAPlay, &fader1(true), Some(fader1(false))),
            ConsoleRule {
                release: ConsoleReleaseAction::Fade,
                ..rule("Fader 2 ouvert", ConsoleActionKind::DeckBPlay, &fader2(true), Some(fader2(false)))
            },
            ConsoleRule {
                mode: ConsoleRuleMode::Pulse,
                cart_index: 3,
                ..rule("Jingle", ConsoleActionKind::Cartwall, &button(), None)
            },
            rule("PFL A", ConsoleActionKind::DeckAPfl, &cue(true), Some(cue(false))),
            rule("Live", ConsoleActionKind::ModeLive, &live_button(), None),
            ConsoleRule {
                server_key: Some("micro".to_owned()),
                ..rule("Micro", ConsoleActionKind::ServerTrigger, &mic(true), Some(mic(false)))
            },
            ConsoleRule {
                is_enabled: false,
                ..rule("Coupée", ConsoleActionKind::PlayNext, &disabled(), None)
            },
        ];
        mapping_of("192.168.1.50", rules)
    }
}

/// Trames DHD reelles (FD LEN charge utile), pour les regles a declencheur type.
mod dhd {
    use super::*;

    /// 0x6028 a l'antenne, 0x2028 ON ferme, 0x0028 OFF.
    pub fn state(fader: u8, state: u16) -> Vec<u8> {
        let [high, low] = state.to_be_bytes();
        vec![0xFD, 0x06, 0xC9, fader, high, low, 0x00, 0x0C]
    }

    pub fn key(id: u16, pressed: bool) -> Vec<u8> {
        let [high, low] = id.to_be_bytes();
        vec![0xFD, 0x04, 0x47, high, low, pressed.into()]
    }

    /// Premiere paire a `first`, les deux autres au repos.
    pub fn meters(first: u16) -> Vec<u8> {
        let pair = [(first >> 4) as u8, ((first & 0x0F) << 4 | first >> 8) as u8, first as u8];
        [
            &[0xFD, 0x0E, 0x50, 0x00, 0x80][..],
            &pair,
            &[0x80, 0xBA, 0x6B, 0xA6, 0x80, 0xBA, 0x6B, 0xA6],
        ]
        .concat()
    }

    pub fn value(fader: u8, value: u16) -> Vec<u8> {
        let [high, low] = value.to_be_bytes();
        vec![0xFD, 0x06, 0xC8, fader, high, low, 0x00, 0x12]
    }

    /// Deux decks sur les faders 1 et 2, une voie ON vers le serveur, une touche centrale, une touche ON en impulsion.
    pub fn mapping() -> ConsoleMapping {
        let on_air = |label: &str, action, channel| ConsoleRule {
            label: label.to_owned(),
            trigger: ConsoleTriggerKind::FaderOnAir,
            action,
            channel: Some(channel),
            ..ConsoleRule::default()
        };
        let rules = vec![
            on_air("Fader 1 ouvert", ConsoleActionKind::DeckAPlay, 1),
            ConsoleRule {
                release: ConsoleReleaseAction::Fade,
                ..on_air("Fader 2 ouvert", ConsoleActionKind::DeckBPlay, 2)
            },
            ConsoleRule {
                trigger: ConsoleTriggerKind::FaderOn,
                server_key: Some("mic".to_owned()),
                ..on_air("Micro", ConsoleActionKind::ServerTrigger, 3)
            },
            ConsoleRule {
                label: "Suivant".to_owned(),
                trigger: ConsoleTriggerKind::Key,
                action: ConsoleActionKind::PlayNext,
                key_id: Some(0x0123),
                ..ConsoleRule::default()
            },
            ConsoleRule {
                trigger: ConsoleTriggerKind::Key,
                cart_index: 3,
                mode: ConsoleRuleMode::Pulse,
                key_id: Some(on_key(4).into()),
                ..on_air("Jingle", ConsoleActionKind::Cartwall, 4)
            },
        ];
        mapping_of("192.168.10.2", rules)
    }
}

fn on_key(fader: i32) -> u16 {
    ConsoleKey::on_key_id(fader).unwrap()
}

fn mapping_of(host: &str, rules: Vec<ConsoleRule>) -> ConsoleMapping {
    ConsoleMapping {
        file: ConsoleMappingFile {
            driver: ConsoleDriver::DhdRm2200d,
            host: host.to_owned(),
            port: 2200,
            rules,
            ..ConsoleMappingFile::default()
        },
        storage_path: None,
    }
}

// ---- le service sous test

struct Bench {
    clock: Arc<ManualClock>,
    logs: Rc<RefCell<Vec<String>>>,
    actions: Rc<FakeActions>,
    links: Rc<RefCell<Vec<Arc<FakeLink>>>>,
    service: Rc<ConsoleService>,
}

impl Bench {
    fn idle(mapping: ConsoleMapping) -> Self {
        let clock = Arc::new(ManualClock::new(DateTime::utc(2026, 9, 24, 10, 0, 0)));
        let (logs, links) = <(Rc<RefCell<Vec<String>>>, Rc<RefCell<Vec<Arc<FakeLink>>>>)>::default();
        let (opened, said) = (links.clone(), logs.clone());
        let factory = move |options| -> Arc<dyn ConsoleLink> {
            let link = FakeLink::new(options);
            opened.borrow_mut().push(link.clone());
            link
        };
        let log = move |line: &str| said.borrow_mut().push(line.to_owned());
        let service = ConsoleService::with_clock(mapping, Rc::new(factory), Rc::new(log), clock.clone());
        let actions = Rc::new(FakeActions::default());
        service.set_actions(Some(actions.clone()));
        Self {
            clock,
            logs,
            actions,
            links,
            service,
        }
    }

    fn started(mapping: ConsoleMapping) -> Self {
        let bench = Self::idle(mapping);
        bench.service.start();
        if bench.service.is_configured() {
            bench.connected();
        }
        bench
    }

    fn connected(&self) {
        wait_until("la liaison", || self.service.is_connected());
    }

    fn link(&self) -> Arc<FakeLink> {
        self.links.borrow().last().unwrap().clone()
    }

    fn emit_after(&self, seconds: f64, bytes: &[u8]) {
        self.clock.advance(TimeSpan::from_secs_f64(seconds));
        let link = self.link();
        let utc = self.clock.utc_now();
        link.change(|status| {
            status.frames_received += 1;
            status.bytes_received += bytes.len() as i64;
            status.last_frame_hex = Some(console_hex::format(bytes));
            status.last_frame_utc = Some(utc);
        });
        link.frame_received.raise(&ConsoleFrame {
            utc,
            bytes: bytes.to_vec(),
            framing: link.options.framing,
        });
        Dispatcher::advance(std::time::Duration::ZERO);
    }

    fn emit(&self, bytes: &[u8]) {
        self.emit_after(1.0, bytes);
    }

    #[track_caller]
    fn did(&self, calls: &[&str]) {
        assert_eq!(*self.actions.calls.borrow(), calls);
    }

    fn last(&self) -> String {
        self.actions.calls.borrow().last().cloned().unwrap_or_default()
    }

    #[track_caller]
    fn logged(&self, line: &str) {
        assert!(self.logs.borrow().iter().any(|l| l == line), "{:?}", self.logs);
    }

    fn rule(&self, label: &str) -> ConsoleRule {
        self.service
            .mapping()
            .rules
            .iter()
            .find(|rule| rule.label == label)
            .unwrap()
            .clone()
    }
}

#[test]
fn start_opens_the_configured_link_and_the_chip_follows_its_state() {
    let bench = Bench::started(blocks::mapping());
    let (service, link) = (&bench.service, bench.link());
    assert_eq!(bench.links.borrow().len(), 1);
    assert_eq!((link.options.host.as_str(), link.options.port), ("192.168.1.50", 2200));
    assert!(service.is_configured());
    assert_eq!(service.status_label.get(), "CONSOLE OK");
    let status = service.describe(service.status().as_ref());
    assert!(status.starts_with("Connectée") && status.contains("192.168.1.50:2200"), "{status}");
    link.set_state(ConsoleLinkState::Disconnected, Some("connexion coupée par la console"));
    Dispatcher::advance(std::time::Duration::ZERO);
    assert!(!service.is_connected());
    assert_eq!(service.status_label.get(), "CONSOLE PERDUE");
    assert!(service.tooltip.get().contains("coupée"));
    link.set_state(ConsoleLinkState::Connecting, None);
    Dispatcher::advance(std::time::Duration::ZERO);
    assert_eq!(service.status_label.get(), "CONSOLE : CONNEXION…");
}

#[test]
fn without_a_configured_console_nothing_is_opened() {
    let bench = Bench::started(ConsoleMapping::default());
    assert!(bench.links.borrow().is_empty());
    assert!(!bench.service.is_configured());
    assert_eq!(bench.service.status_label.get(), "");
    assert!(bench.service.tooltip.get().contains("Aucune console configurée"));
}

#[test]
fn tally_deck_rules_play_on_open_and_stop_or_fade_on_close() {
    let bench = Bench::started(blocks::mapping());
    bench.emit(&blocks::fader1(true));
    bench.did(&["PlayDeck:A"]);
    bench.emit(&blocks::fader1(false));
    bench.did(&["PlayDeck:A", "StopDeck:A"]);
    bench.emit(&blocks::fader2(true));
    bench.emit(&blocks::fader2(false));
    bench.did(&["PlayDeck:A", "StopDeck:A", "PlayDeck:B", "FadeDeck:B"]);
    bench.logged("Console : « Fader 1 ouvert » activé → Deck A : PLAY (suivi, STOP à la fermeture)");
    bench.logged("Console : « Fader 2 ouvert » relâché → Deck B : PLAY (suivi, FADE à la fermeture)");
    assert!(bench.service.last_event_text.get().contains("Fader 2 ouvert relâché"));
    assert!(bench.service.tooltip.get().contains("Dernier événement"));
    bench.emit_after(0.02, &blocks::fader1(true));
    bench.emit_after(0.01, &blocks::fader1(true));
    let plays = bench.actions.calls.borrow().iter().filter(|call| *call == "PlayDeck:A").count();
    assert_eq!(plays, 2, "la repetition de l'etat ouvert n'est pas un nouveau front");
}

#[test]
fn pulse_cart_pfl_mode_and_server_rules_map_to_the_right_actions() {
    let bench = Bench::started(blocks::mapping());
    for frame in [
        blocks::button(),
        blocks::cue(true),
        blocks::cue(false),
        blocks::live_button(),
        blocks::mic(true),
        blocks::mic(false),
    ] {
        bench.emit(&frame);
    }
    bench.did(&[
        "ClickCart:3",
        "PflDeck:A:Some(true)",
        "PflDeck:A:Some(false)",
        "SetMode:Live",
        "Server:micro",
        "Server:micro:off",
    ]);
    bench.emit_after(0.5, &blocks::button());
    assert_eq!(bench.last(), "ClickCart:3", "une impulsion agit a chaque appui");
}

#[test]
fn disabled_rules_and_unknown_frames_do_nothing() {
    let bench = Bench::started(blocks::mapping());
    bench.emit(&blocks::disabled());
    bench.emit(&blocks::keep_alive());
    bench.emit(&blocks::meter(3));
    bench.did(&[]);
    assert!(bench.logs.borrow().is_empty());
    assert_eq!(bench.service.recent_frames().len(), 3);
}

#[test]
fn nothing_runs_while_no_station_is_open_on_this_post() {
    let bench = Bench::started(blocks::mapping());
    bench.service.set_actions(None);
    bench.emit(&blocks::fader1(true));
    bench.did(&[]);
    assert_eq!(bench.logs.borrow().len(), 1);
    assert!(bench.logs.borrow()[0].ends_with("ignoré, aucune antenne ouverte sur ce poste"));
    assert!(bench.service.last_event_text.get().contains("ignoré"));

    bench.service.set_actions(Some(bench.actions.clone()));
    bench.service.set_is_station_open(Rc::new(|| false));
    bench.emit(&blocks::fader1(false));
    bench.did(&[]);
    assert_eq!(bench.logs.borrow().len(), 2);
}

/// En AUTO, un fader ouvert par megarde n'interrompt pas l'automation ; PFL, cartouches, modes et declencheur serveur restent actifs.
#[test]
fn in_auto_transport_rules_are_ignored_and_logged_while_pfl_carts_modes_and_server_triggers_still_act() {
    let bench = Bench::started(blocks::mapping());
    bench.actions.locked.set(true);
    for frame in [
        blocks::fader1(true),
        blocks::fader1(false),
        blocks::fader2(true),
        blocks::fader2(false),
    ] {
        bench.emit(&frame);
    }
    bench.did(&[]);
    {
        let logs = bench.logs.borrow();
        assert_eq!(logs.len(), 4);
        assert!(logs.iter().all(|line| line.contains("ignoré en AUTO")), "{logs:?}");
        assert!(
            logs[..2]
                .iter()
                .all(|line| line.starts_with("Console : « Fader 1 ouvert » ignoré en AUTO")),
            "{logs:?}"
        );
        assert!(
            logs[0].contains("activé → Deck A : PLAY") && logs[1].contains("relâché"),
            "{logs:?}"
        );
    }
    let last = bench.service.last_event_text.get();
    assert!(last.contains("Fader 2 ouvert relâché") && last.contains("ignoré en AUTO"), "{last}");

    // Le test d'une regle desactivee suit la meme garde.
    let tested = bench.service.simulate(&bench.rule("Coupée"), true);
    assert!(tested.starts_with("Console (test) : « Coupée » ignoré en AUTO"), "{tested}");
    bench.did(&[]);

    for frame in [blocks::button(), blocks::cue(true), blocks::live_button(), blocks::mic(true)] {
        bench.emit(&frame);
    }
    bench.did(&["ClickCart:3", "PflDeck:A:Some(true)", "SetMode:Live", "Server:micro"]);

    bench.actions.locked.set(false);
    bench.emit(&blocks::fader1(true));
    assert_eq!(bench.last(), "PlayDeck:A");
}

#[test]
fn refusals_are_logged_and_written_in_the_last_event() {
    let bench = Bench::started(blocks::mapping());
    bench.actions.refusal.replace(Some("deck A vide".to_owned()));
    bench.emit(&blocks::fader1(true));
    assert_eq!(bench.logs.borrow().len(), 1);
    assert!(bench.logs.borrow()[0].ends_with(" : deck A vide"));
    assert!(bench.service.last_event_text.get().ends_with("deck A vide"));
    assert_eq!(bench.service.last_event_utc.get(), Some(bench.clock.utc_now()));
}

#[test]
fn simulate_runs_a_rule_even_disabled_and_marks_it_as_a_test() {
    let bench = Bench::started(blocks::mapping());
    let line = bench.service.simulate(&bench.rule("Coupée"), true);
    assert!(line.starts_with("Console (test) : « Coupée » activé → PLAY NEXT"), "{line}");
    bench.did(&["PlayNext"]);
    let pulse = bench.rule("Jingle");
    let line = bench.service.simulate(&pulse, false);
    assert!(line.ends_with("le relâchement n'agit pas en mode impulsion"), "{line}");
    bench.did(&["PlayNext"]);
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    let _kept = bench
        .service
        .rule_executed
        .subscribe(move |line| seen.borrow_mut().push(line.clone()));
    bench.service.simulate(&pulse, true);
    assert_eq!(events.borrow().len(), 1);
    assert!(events.borrow()[0].contains("Cartwall : case 3"), "{events:?}");
}

#[test]
fn apply_reloads_rules_and_reconnects_only_when_the_link_changed() {
    let bench = Bench::started(blocks::mapping());
    let (service, first) = (&bench.service, bench.link());
    let mut mapping = service.mapping();
    mapping
        .rules
        .push(blocks::rule("Stop", ConsoleActionKind::Stop, &blocks::disabled(), None));
    mapping.capture_enabled = true;
    service.apply(mapping.clone());
    assert_eq!(bench.links.borrow().len(), 1, "meme adresse : la liaison reste");
    wait_until("la capture", || first.capture_enabled());
    assert!(!first.is_stopped());
    bench.emit(&blocks::disabled());
    bench.did(&["Stop"]);

    mapping.port = 2201;
    service.apply(mapping.clone());
    wait_until("la fin de la premiere liaison", || first.is_stopped());
    assert_eq!(bench.links.borrow().len(), 2);
    assert_eq!(bench.link().options.port, 2201);
    bench.connected();

    mapping.driver = ConsoleDriver::None;
    service.apply(mapping);
    wait_until("la fin de la seconde", || bench.link().is_stopped());
    assert!(service.link().is_none());
    assert!(!service.is_configured());
    assert_eq!(service.status_label.get(), "");
}

#[test]
fn connect_and_disconnect_are_immediate_and_recent_frames_keep_one_minute() {
    let bench = Bench::idle(ConsoleMapping::default());
    let service = &bench.service;
    service.connect("10.0.0.5", 2200, ConsoleFraming::Raw, Some(true));
    let link = bench.link();
    assert_eq!(link.options.host, "10.0.0.5");
    assert_eq!(link.options.framing, ConsoleFraming::Raw);
    assert!(link.options.capture_enabled);
    bench.connected();
    for seconds in [0.0, 30.0, 45.0] {
        bench.emit_after(seconds, &blocks::keep_alive());
    }
    assert_eq!(service.recent_frames().len(), 2, "la premiere trame a plus d'une minute");
    service.disconnect();
    assert!(service.link().is_none());
    assert!(!service.is_connected());
    assert_eq!(service.status(), None);
    wait_until("la fin de la liaison", || link.is_stopped());
    service.dispose();
}

// ---- declencheurs types (protocole decode)

#[test]
fn typed_rules_follow_the_decoded_fader_states_and_keys() {
    let bench = Bench::started(dhd::mapping());
    for frame in [
        dhd::state(1, 0x6028),
        dhd::meters(0xBDD),
        dhd::state(2, 0x2028),
        dhd::state(2, 0x6028),
        dhd::state(1, 0x0028),
        dhd::state(3, 0x2000),
        dhd::state(3, 0x6000),
        dhd::state(3, 0x0000),
        dhd::key(0x0123, true),
        dhd::key(0x0123, false),
        dhd::key(on_key(4), true),
        dhd::key(on_key(4), false),
        dhd::value(2, 0x344),
    ] {
        bench.emit(&frame);
    }
    let mut calls = vec![
        "PlayDeck:A",
        // Fader 2 : etat inconnu, puis ferme : le relachement (un FADE inoffensif).
        "FadeDeck:B",
        "PlayDeck:B",
        "StopDeck:A",
        // Voie 3 ON, fader encore ferme.
        "Server:mic",
        "Server:mic:off",
        "PlayNext",
        "ClickCart:3",
    ];
    bench.did(&calls);
    bench.logged("Console : « Fader 1 ouvert » activé → Deck A : PLAY (suivi, STOP à la fermeture)");
    bench.logged("Console : « Fader 2 ouvert » relâché → Deck B : PLAY (suivi, FADE à la fermeture)");
    assert!(!bench.logs.borrow().iter().any(|line| line.contains("le relâchement n'agit pas")));
    bench.emit(&dhd::state(1, 0x6028));
    calls.push("PlayDeck:A");
    bench.did(&calls);
    bench.emit_after(0.01, &dhd::state(1, 0x0028));
    bench.did(&calls);
    bench.emit(&dhd::state(1, 0x0028));
    calls.push("StopDeck:A");
    bench.did(&calls);
}

#[test]
fn decoded_events_skip_meters_and_repeated_fader_values_and_meters_are_throttled_to_four_per_second() {
    let bench = Bench::started(dhd::mapping());
    let service = &bench.service;
    let (events, meters) = (Rc::new(RefCell::new(Vec::new())), Rc::new(RefCell::new(Vec::new())));
    let (seen, read) = (events.clone(), meters.clone());
    let _events = service.event_received.subscribe(move |event| seen.borrow_mut().push(event.clone()));
    let _meters = service
        .meters_changed
        .subscribe(move |values| read.borrow_mut().push(values.pairs[0].0));
    for (seconds, level) in [(0.0, 0xBA6), (0.04, 0xBDD), (0.04, 0xBDE), (0.25, 0xC00)] {
        bench.emit_after(seconds, &dhd::meters(level));
    }
    assert_eq!(*meters.borrow(), [0xBA6, 0xC00], "au plus une publication toutes les 250 ms");
    assert_eq!(service.last_meters().unwrap().pairs[0].0, 0xC00);
    assert_eq!(service.meter_frames_received(), 4);
    assert!(events.borrow().is_empty(), "les mesureurs ne sont pas des evenements");

    for frame in [
        dhd::value(2, 0x344),
        dhd::value(2, 0x344),
        dhd::value(2, 0x345),
        dhd::value(3, 0x344),
        dhd::state(2, 0x6028),
        dhd::key(0x000F, false),
    ] {
        bench.emit(&frame);
    }
    let descriptions: Vec<_> = events.borrow().iter().map(|event| event.description()).collect();
    assert_eq!(
        descriptions,
        [
            "Fader 2 : valeur 0x344 (message C8)",
            "Fader 2 : valeur 0x345 (message C8)",
            "Fader 3 : valeur 0x344 (message C8)",
            "Fader 2 : à l'antenne (ON, ouvert)",
            "Touche ON du fader 2 relâchée",
        ]
    );
    assert_eq!(service.repeated_fader_values(), 1);
    assert_eq!(service.recent_events().len(), 5);
    assert_eq!(service.recent_frames().len(), 10, "l'anneau brut garde tout");
    let text = events.borrow()[3].text();
    let (time, words) = text.split_once(' ').unwrap();
    let shape: String = time.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
    assert_eq!((shape.as_str(), words), ("00:00:00.000", "Fader 2 : à l'antenne (ON, ouvert)"));
    let detailed = events.borrow()[3].detailed_text();
    assert!(
        detailed.ends_with(" FD 06 C9 02 60 28 00 0C — Fader 2 : à l'antenne (ON, ouvert)"),
        "{detailed}"
    );

    for i in 0..320 {
        bench.emit_after(0.001, &dhd::key(0x0200, i % 2 == 0));
    }
    let recent = service.recent_events();
    assert_eq!(
        recent.len(),
        ConsoleService::EVENT_CAPACITY,
        "les 300 derniers evenements hors mesureurs"
    );
    assert_eq!(recent.last().unwrap().description(), "Touche 0x0200 relâchée");

    service.connect("192.168.10.2", 2200, ConsoleFraming::Dhd, None);
    assert!(service.recent_events().is_empty(), "nouvelle liaison : moniteur vide");
    assert_eq!(service.meter_frames_received(), 0);
    assert_eq!(service.repeated_fader_values(), 0);
    assert_eq!(service.last_meters(), None);
    bench.emit(&dhd::value(2, 0x344));
    assert_eq!(
        service.recent_events().len(),
        1,
        "la valeur n'etait plus connue apres la reconnexion"
    );
}

// ---- les actions de console sur la fenetre d'antenne : memes commandes, memes droits, memes verrous

#[derive(Default)]
struct RecordingAir(RefCell<Vec<String>>);

impl RecordingAir {
    fn note(&self, call: impl Into<String>) -> Refusal {
        self.0.borrow_mut().push(call.into());
        answered(None)
    }
}

impl AirController for RecordingAir {
    fn play_next(&self) -> Refusal {
        self.note("PlayNext")
    }

    fn fade(&self) -> Refusal {
        self.note("Fade")
    }

    fn stop(&self) -> Refusal {
        self.note("Stop")
    }

    fn stop_entry(&self, entry_id: i64) -> Refusal {
        self.note(format!("StopEntry:{entry_id}"))
    }

    fn fade_entry(&self, entry_id: i64) -> Refusal {
        self.note(format!("FadeEntry:{entry_id}"))
    }

    fn set_mode(&self, mode: PlayoutMode) -> Refusal {
        self.note(format!("SetMode:{mode:?}"))
    }

    fn make_next(&self, entry_id: i64) -> Refusal {
        self.note(format!("MakeNext:{entry_id}"))
    }

    fn move_to(&self, entry_id: i64, _new_index: i32) -> Refusal {
        self.note(format!("Move:{entry_id}"))
    }

    fn play_now(&self, entry_id: i64) -> Refusal {
        self.note(format!("PlayNow:{entry_id}"))
    }

    fn recycle(&self, entry_id: i64) -> Refusal {
        self.note(format!("Recycle:{entry_id}"))
    }

    fn remove(&self, entry_id: i64) -> Refusal {
        self.note(format!("Remove:{entry_id}"))
    }

    fn insert(&self, media_item_id: i64, _at_end: bool) -> Refusal {
        self.note(format!("Insert:{media_item_id}"))
    }

    fn pause(&self) -> Refusal {
        self.note("Pause")
    }

    fn unpause(&self) -> Refusal {
        self.note("Unpause")
    }

    fn can_set_gain(&self) -> bool {
        false
    }

    fn set_gain(&self, entry_id: i64, _gain_db: f64) -> Refusal {
        self.note(format!("Gain:{entry_id}"))
    }

    fn set_cues(&self, entry_id: i64, _cues: CuePointsDto) -> Refusal {
        self.note(format!("SetCues:{entry_id}"))
    }
}

/// Antenne de demonstration reliee a un controleur qui note.
struct Air {
    _clock: Rc<ManualUiClock>,
    main: Rc<MainViewModel>,
    air: Rc<RecordingAir>,
    engine: Arc<FakeCartwall>,
    logs: Rc<RefCell<Vec<String>>>,
    actions: Rc<MainViewModelConsoleActions>,
}

impl Air {
    fn new(mode: PlayoutMode, server_trigger: Option<ServerTrigger>) -> Self {
        let (clock, dialogs) = (ManualUiClock::new(), Rc::new(StubDialogService::default()));
        dialogs.answer.set(true);
        let engine = Arc::new(FakeCartwall::default());
        let remote = CartwallRemote::inline(engine.clone());
        let cartwall = CartwallViewModel::new(remote, FakeStore::new(|_| {}), &*clock, dialogs.clone(), 1, false);
        let main = MainViewModel::new(&*clock, dialogs, Rc::new(SingleSkinManager::default()), cartwall);
        design_data::populate(&main);
        let air = Rc::new(RecordingAir::default());
        main.set_air(Some(air.clone()));
        main.has_control.set(true);
        main.mode.set(mode);
        // Le mode pose ici n'est pas un geste du test.
        Dispatcher::advance(std::time::Duration::ZERO);
        air.0.borrow_mut().clear();
        let logs = Rc::<RefCell<Vec<String>>>::default();
        let said = logs.clone();
        let actions = MainViewModelConsoleActions::new(&main, server_trigger, Rc::new(move |line| said.borrow_mut().push(line.to_owned())));
        Self {
            _clock: clock,
            main,
            air,
            engine,
            logs,
            actions,
        }
    }

    fn deck(&self, which: fn(&DeckViewModel) -> bool) -> Rc<DeckViewModel> {
        self.main.decks.iter().find(|deck| which(deck)).unwrap().clone()
    }

    #[track_caller]
    fn sent(&self, calls: &[&str]) {
        assert_eq!(*self.air.0.borrow(), calls);
    }
}

#[track_caller]
fn refused(answer: Option<String>, words: &str) {
    assert!(
        answer.as_ref().is_some_and(|why| why.contains(words)),
        "{answer:?} au lieu de « {words} »"
    );
}

const NOT_HOLDING: &str = "ce poste ne tient pas l'antenne";

#[test]
fn deck_play_respects_exclusivity_and_goes_through_the_air_controller() {
    let post = Air::new(PlayoutMode::Assist, None);
    let (on_air, ready) = (post.deck(DeckViewModel::is_on_air), post.deck(DeckViewModel::is_ready));
    refused(post.actions.play_deck(&ready.name), "bloqué");
    refused(post.actions.play_deck(&on_air.name), "déjà à l'antenne");
    refused(post.actions.play_deck("Z"), "introuvable");
    assert_eq!(post.actions.stop_deck(&on_air.name), None);
    assert_eq!(post.actions.fade_deck(&on_air.name), None);
    refused(post.actions.stop_deck(&ready.name), "n'est pas à l'antenne");
    let id = on_air.item.get().unwrap().id;
    post.sent(&[&format!("StopEntry:{id}"), &format!("FadeEntry:{id}")]);
    // Le deck a l'antenne se libere (etat renvoye par le serveur) : le deck pret peut partir.
    on_air.item.set(None);
    on_air.state.set(DeckState::Empty);
    Dispatcher::advance(std::time::Duration::ZERO);
    assert_eq!(post.actions.play_deck(&ready.name), None);
    let last = post.air.0.borrow().last().cloned();
    assert_eq!(last, Some(format!("PlayNow:{}", ready.item.get().unwrap().id)));
}

#[test]
fn without_control_every_air_action_is_refused_in_plain_french() {
    let post = Air::new(PlayoutMode::Assist, None);
    post.main.has_control.set(false);
    let actions = &post.actions;
    let not_holding = Some(NOT_HOLDING.to_owned());
    assert_eq!(actions.play_deck(&post.deck(DeckViewModel::is_ready).name), not_holding);
    assert_eq!(actions.stop_deck("A"), not_holding);
    refused(actions.play_next(), "indisponible");
    refused(actions.fade(), "indisponible");
    refused(actions.stop(), "indisponible");
    assert_eq!(actions.set_mode(PlayoutMode::Live), not_holding);
    assert_eq!(actions.click_cart(1), not_holding);
    assert_eq!(actions.start_cart(1), not_holding);
    post.sent(&[]);
}

#[test]
fn transport_modes_and_cartwall_use_the_existing_commands() {
    let post = Air::new(PlayoutMode::Assist, None);
    let (actions, engine) = (&post.actions, &post.engine);
    wait(post.main.cartwall.clone().load()).unwrap();
    assert_eq!(actions.play_next(), None);
    assert_eq!(actions.fade(), None);
    assert_eq!(actions.stop(), None);
    assert_eq!(actions.set_mode(PlayoutMode::Live), None);
    post.sent(&["PlayNext", "Fade", "Stop", "SetMode:Live"]);
    assert_eq!(actions.click_cart(3), None);
    assert!(engine.called("trigger:2"));
    assert_eq!(actions.start_cart(1).as_deref(), Some("case 1 vide"));
    engine.put(0, CartState::Playing);
    assert_eq!(actions.start_cart(1), None, "deja en lecture : rien a faire");
    assert_eq!(actions.stop_cart(1), None);
    assert!(engine.called("stop:0"));
    engine.put(1, CartState::Ready);
    assert_eq!(actions.start_cart(2), None);
    assert!(engine.called("trigger:1"));
    assert_eq!(actions.stop_cart(2), None, "la case lancee s'arrete en fondu");
    assert!(engine.called("stop:1"));
    refused(actions.start_cart(99), "hors de la page");
}

#[test]
fn in_auto_the_window_refuses_console_transport_but_modes_and_carts_still_act() {
    let post = Air::new(PlayoutMode::Auto, None);
    let actions = &post.actions;
    wait(post.main.cartwall.clone().load()).unwrap();
    assert!(actions.is_transport_locked());
    let on_air = post.deck(DeckViewModel::is_on_air);
    for answer in [
        actions.play_next(),
        actions.fade(),
        actions.stop(),
        actions.stop_deck(&on_air.name),
        actions.fade_deck(&on_air.name),
    ] {
        refused(answer, "ignoré en AUTO");
    }
    post.sent(&[]);
    assert_eq!(actions.click_cart(3), None);
    assert!(post.engine.called("trigger:2"));
    assert_eq!(actions.set_mode(PlayoutMode::Assist), None);
    post.sent(&["SetMode:Assist"]);
}

#[test]
fn pfl_and_server_trigger_report_what_they_can_do() {
    let server: ServerTrigger = Rc::new(|key| answered(Ok((key != "micro").then(|| "403 : interdit".to_owned()))));
    let post = Air::new(PlayoutMode::Assist, Some(server));
    let actions = &post.actions;
    let (on_air, ready) = (post.deck(DeckViewModel::is_on_air), post.deck(DeckViewModel::is_ready));
    refused(actions.pfl_deck(&on_air.name, Some(true)), "pré-écoute indisponible");
    assert_eq!(actions.pfl_deck(&ready.name, Some(false)), None, "deja eteint : rien a faire");
    assert_eq!(
        actions.pfl_deck(&ready.name, None),
        None,
        "bascule demandee : la commande PFL du deck est executee"
    );
    assert_eq!(wait(actions.server_trigger("micro")), None);
    refused(wait(actions.server_trigger("autre")), "403");
    assert_eq!(post.logs.borrow().len(), 1);
    assert!(post.logs.borrow()[0].contains("« autre » refusé"), "{:?}", post.logs);
    let offline = Air::new(PlayoutMode::Assist, None);
    assert_eq!(
        wait(offline.actions.server_trigger("micro")).as_deref(),
        Some("pas de serveur relié")
    );
}
