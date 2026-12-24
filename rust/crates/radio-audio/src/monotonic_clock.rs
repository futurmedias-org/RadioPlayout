use std::sync::{Arc, OnceLock};
use std::time::Instant;

use crate::time_span::TimeSpan;

/// Compteur monotone du systeme, equivalent de `Stopwatch` : [`stopwatch::timestamp`] en ticks de [`stopwatch::FREQUENCY`] par seconde.
/// Utilisable sur le thread audio (ni allocation, ni verrou ; l'origine est posee au premier appel, fait hors temps reel par le moteur).
pub mod stopwatch {
    use super::{Instant, MonotonicClock, OnceLock, TimeSpan};

    /// Ticks par seconde : la nanoseconde, sur tous les systemes.
    pub const FREQUENCY: i64 = 1_000_000_000;

    /// Instant courant en ticks, toujours strictement positif (0 veut dire « jamais » dans le moteur).
    pub fn timestamp() -> i64 {
        static ORIGIN: OnceLock<Instant> = OnceLock::new();
        let origin = *ORIGIN.get_or_init(Instant::now);
        origin.elapsed().as_nanos() as i64 + 1
    }

    /// Temps ecoule depuis un instant rendu par [`timestamp`] (`Stopwatch.GetElapsedTime`).
    pub fn elapsed(start_ticks: i64) -> TimeSpan {
        TimeSpan::from_ticks(MonotonicClock::scale(
            timestamp() - start_ticks,
            TimeSpan::TICKS_PER_SECOND,
            FREQUENCY,
        ))
    }
}

/// Horloge monotone (compteur du systeme en production, injectable dans les tests) et conversions d'ecarts de ticks sans debordement.
///
/// Incident du 2026-10-06 (complement ADR-0013 du 2026-10-08) : « (maintenant - depart) * 48000 / frequence » deborde un long au bout de
/// 2^63 / 48000 ns = 192 153 s (53 h 22 min) quand la frequence vaut 10^9 ; le resultat devient negatif et une pompe au rythme reel cesse pour
/// toujours d'alimenter FFmpeg. Toute conversion d'un ecart de ticks en trames ou en millisecondes passe donc par [`MonotonicClock::scale`],
/// qui divise avant de multiplier.
#[derive(Clone)]
pub struct MonotonicClock {
    now: Arc<dyn Fn() -> i64 + Send + Sync>,
    frequency: i64,
}

impl MonotonicClock {
    /// Horloge injectee ; `frequency` (ticks par seconde) doit etre strictement positive.
    pub fn new(now: impl Fn() -> i64 + Send + Sync + 'static, frequency: i64) -> Self {
        assert!(frequency > 0, "frequence d'horloge invalide");
        MonotonicClock {
            now: Arc::new(now),
            frequency,
        }
    }

    /// Ticks par seconde.
    pub fn frequency(&self) -> i64 {
        self.frequency
    }

    pub fn now(&self) -> i64 {
        (self.now)()
    }

    /// Trames ecoulees depuis `start_ticks` a `sample_rate` (exact, sans debordement avant des millions d'annees).
    pub fn frames_since(&self, start_ticks: i64, sample_rate: u32) -> i64 {
        Self::scale(self.now() - start_ticks, i64::from(sample_rate), self.frequency)
    }

    /// Millisecondes ecoulees depuis `start_ticks`.
    pub fn ms_since(&self, start_ticks: i64) -> i64 {
        Self::scale(self.now() - start_ticks, 1000, self.frequency)
    }

    /// Secondes ecoulees depuis `start_ticks` (affichage).
    pub fn seconds_since(&self, start_ticks: i64) -> f64 {
        (self.now() - start_ticks) as f64 / self.frequency as f64
    }

    /// Ticks correspondant a une duree.
    pub fn ticks_for(&self, duration: TimeSpan) -> i64 {
        Self::scale(duration.ticks(), self.frequency, TimeSpan::TICKS_PER_SECOND)
    }

    /// ticks * multiplier / frequency sans debordement intermediaire : partie entiere des secondes multipliee, puis le reste
    /// (|reste| < frequency, donc reste * multiplier tient dans un long pour tout multiplier raisonnable : 10^9 * 384 000 = 3,8e14).
    /// Arrondi vers zero comme la division entiere.
    pub fn scale(ticks: i64, multiplier: i64, frequency: i64) -> i64 {
        let whole = ticks / frequency;
        let rest = ticks % frequency;
        whole * multiplier + rest * multiplier / frequency
    }
}

impl Default for MonotonicClock {
    /// L'horloge du systeme.
    fn default() -> Self {
        MonotonicClock::new(stopwatch::timestamp, stopwatch::FREQUENCY)
    }
}
