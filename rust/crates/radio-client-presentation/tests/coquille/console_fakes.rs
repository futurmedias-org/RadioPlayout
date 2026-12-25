//! Liaison et actions de console factices, trames de reference : pour le service de console et pour Paramètres › Console.

#![allow(dead_code)]

use std::{
    cell::{Cell, RefCell},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use radio_automation::{
    Event,
    remote::{
        ConsoleActionKind, ConsoleDiscovery, ConsoleDriver, ConsoleFrame, ConsoleFraming, ConsoleKey, ConsoleLink, ConsoleLinkState,
        ConsoleLinkStatus, ConsoleMapping, ConsoleMappingFile, ConsoleReleaseAction, ConsoleRule, ConsoleRuleMode, ConsoleSignature,
        ConsoleTriggerKind, DhdRm2200dOptions, console_hex,
    },
};
use radio_client_presentation::{
    services::{ConsoleActions, Refusal, answered},
    view_models::PlayoutMode,
};
use radio_contracts::DateTime;

// ---- liaison et actions factices

/// Etat pilote a la main, trames emises a la demande, a l'heure de l'horloge du test.
pub struct FakeLink {
    pub options: DhdRm2200dOptions,
    status: Mutex<ConsoleLinkStatus>,
    capture: AtomicBool,
    /// Adresses vues sur le reseau.
    pub found: Mutex<Vec<ConsoleDiscovery>>,
    stopped: AtomicBool,
    pub status_changed: Event<ConsoleLinkStatus>,
    pub frame_received: Event<ConsoleFrame>,
}

impl FakeLink {
    pub fn new(options: DhdRm2200dOptions) -> Arc<Self> {
        Arc::new(Self {
            status: Mutex::new(ConsoleLinkStatus::idle(&options.host, options.port)),
            capture: options.capture_enabled.into(),
            options,
            found: Mutex::default(),
            stopped: AtomicBool::default(),
            status_changed: Event::default(),
            frame_received: Event::default(),
        })
    }

    pub fn change(&self, change: impl FnOnce(&mut ConsoleLinkStatus)) {
        let status = {
            let mut status = self.status.lock().unwrap();
            change(&mut status);
            status.clone()
        };
        self.status_changed.raise(&status);
    }

    pub fn set_state(&self, state: ConsoleLinkState, error: Option<&str>) {
        self.change(|status| {
            status.state = state;
            status.last_error = error.map(str::to_owned);
            status.connected_since_utc = (state == ConsoleLinkState::Connected).then(DateTime::utc_now);
        });
    }

    /// Comme le pilote reel : l'etat (compteurs, derniere trame) est publie, puis la trame.
    pub fn emit(&self, bytes: &[u8], utc: DateTime) {
        self.change(|status| {
            status.frames_received += 1;
            status.bytes_received += bytes.len() as i64;
            status.last_frame_hex = Some(console_hex::format(bytes));
            status.last_frame_utc = Some(utc);
        });
        self.frame_received.raise(&ConsoleFrame {
            utc,
            bytes: bytes.to_vec(),
            framing: self.options.framing,
        });
    }

    pub fn is_stopped(&self) -> bool {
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
        self.found.lock().unwrap().clone()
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
pub struct FakeActions {
    pub calls: RefCell<Vec<String>>,
    pub refusal: RefCell<Option<String>>,
    /// L'antenne est en AUTO (verrou de transport).
    pub locked: Cell<bool>,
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
pub mod blocks {
    use super::*;

    pub fn block(len: u8, id: u32, data: &[u8]) -> Vec<u8> {
        let mut block = vec![0; 16];
        block[0] = len;
        block[2..6].copy_from_slice(&id.to_be_bytes());
        block[6..6 + data.len()].copy_from_slice(data);
        block
    }

    pub fn state(channel: u8, on: u8) -> Vec<u8> {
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
pub mod dhd {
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

pub fn on_key(fader: i32) -> u16 {
    ConsoleKey::on_key_id(fader).unwrap()
}

pub fn mapping_of(host: &str, rules: Vec<ConsoleRule>) -> ConsoleMapping {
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
