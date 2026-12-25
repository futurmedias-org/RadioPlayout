//! Porte de `IClock.cs`, avec les calculs entre dates du contrat et durees du moteur audio.

use std::sync::atomic::{AtomicI64, Ordering};

use radio_audio::TimeSpan;
use radio_contracts::time::{span_from_ticks, span_ticks};
use radio_contracts::{DateTime, DateTimeKind, TimeZone};

/// Horloge injectable : temps reel en production, pilotee a la main dans les tests.
pub trait Clock: Send + Sync {
    fn utc_now(&self) -> DateTime;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn utc_now(&self) -> DateTime {
        DateTime::utc_now()
    }
}

#[derive(Debug)]
pub struct ManualClock {
    ticks: AtomicI64,
}

impl ManualClock {
    pub fn new(start: DateTime) -> Self {
        ManualClock {
            ticks: AtomicI64::new(start.ticks()),
        }
    }

    pub fn advance(&self, delta: TimeSpan) {
        self.ticks.fetch_add(delta.ticks(), Ordering::SeqCst);
    }

    pub fn set(&self, utc: DateTime) {
        self.ticks.store(utc.ticks(), Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn utc_now(&self) -> DateTime {
        DateTime::from_ticks(self.ticks.load(Ordering::SeqCst), DateTimeKind::Utc)
    }
}

/// Le contrat compte ses durees en `TimeDelta`, le moteur audio en [`TimeSpan`] (100 ns, troncature de .NET). L'automation calcule tout en
/// [`TimeSpan`] : ces methodes font le pont, sans perte.
pub trait DateTimeSpans: Sized {
    fn plus(self, span: TimeSpan) -> Self;
    fn minus(self, span: TimeSpan) -> Self;
    /// Temps ecoule depuis `earlier` (negatif si `earlier` est plus tard).
    fn since(self, earlier: Self) -> TimeSpan;
}

impl DateTimeSpans for DateTime {
    fn plus(self, span: TimeSpan) -> Self {
        self + span_from_ticks(span.ticks())
    }

    fn minus(self, span: TimeSpan) -> Self {
        self - span_from_ticks(span.ticks())
    }

    fn since(self, earlier: Self) -> TimeSpan {
        TimeSpan::from_ticks(span_ticks(self - earlier))
    }
}

/// `mm\:ss` et `h\:mm\:ss` de .NET : heures de 0 a 23, signe et fractions laisses de cote.
pub(crate) fn hms(t: TimeSpan) -> String {
    let s = t.ticks().unsigned_abs() / TimeSpan::TICKS_PER_SECOND as u64;
    format!("{}:{:02}:{:02}", s / 3600 % 24, s / 60 % 60, s % 60)
}

pub(crate) fn mm_ss(t: TimeSpan) -> String {
    let s = t.ticks().unsigned_abs() / TimeSpan::TICKS_PER_SECOND as u64;
    format!("{:02}:{:02}", s / 60 % 60, s % 60)
}

/// `HH:mm:ss` d'un instant UTC, a l'heure du fuseau.
pub(crate) fn local_hms(utc: DateTime, zone: TimeZone) -> String {
    utc.in_zone(zone).naive().format("%H:%M:%S").to_string()
}
