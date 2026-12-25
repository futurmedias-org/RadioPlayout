use std::{
    fmt,
    rc::{Rc, Weak},
};

use chrono::{Local, NaiveDateTime};
use radio_audio::TimeSpan;

use crate::abstractions::{LocalEvent, Subscription};

/// Temps ecoule depuis le tic precedent, et heure locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tick {
    pub delta: TimeSpan,
    pub now: NaiveDateTime,
}

/// Horloge unique de l'interface (20 a 30 Hz). Tous les compteurs s'y abonnent : jamais une minuterie par controle.
pub trait UiClock {
    fn tick(&self) -> &LocalEvent<Tick>;
}

/// Heure locale du poste (`DateTime.Now`).
pub fn local_now() -> NaiveDateTime {
    Local::now().naive_local()
}

/// Horloge d'une antenne ouverte : relaie celle du poste tant que la session vit. La fermer coupe d'un coup tous ses abonnes.
pub struct SessionUiClock {
    tick: Rc<LocalEvent<Tick>>,
    source: std::cell::Cell<Option<Subscription>>,
}

impl SessionUiClock {
    pub fn new(source: &dyn UiClock) -> Self {
        let tick = Rc::new(LocalEvent::new());
        let relayed: Weak<LocalEvent<Tick>> = Rc::downgrade(&tick);
        let source = source.tick().subscribe(move |value| {
            if let Some(tick) = relayed.upgrade() {
                tick.raise(value);
            }
        });
        Self {
            tick,
            source: std::cell::Cell::new(Some(source)),
        }
    }

    pub fn dispose(&self) {
        drop(self.source.take());
        self.tick.clear();
    }
}

impl fmt::Debug for SessionUiClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SessionUiClock")
    }
}

impl UiClock for SessionUiClock {
    fn tick(&self) -> &LocalEvent<Tick> {
        &self.tick
    }
}

/// Horloge pilotee a la main : tests et outils.
#[derive(Debug, Default)]
pub struct ManualUiClock(LocalEvent<Tick>);

impl ManualUiClock {
    pub fn new() -> Rc<Self> {
        Rc::default()
    }

    pub fn advance(&self, delta: TimeSpan) {
        self.advance_to(delta, local_now());
    }

    pub fn advance_to(&self, delta: TimeSpan, now: NaiveDateTime) {
        self.0.raise(&Tick { delta, now });
    }
}

impl UiClock for ManualUiClock {
    fn tick(&self) -> &LocalEvent<Tick> {
        &self.0
    }
}
