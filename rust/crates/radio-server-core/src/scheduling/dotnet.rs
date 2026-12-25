//! Ce que la programmation prenait dans .NET : le tirage `System.Random` et l'ecriture des dates et des nombres dans les textes.
//!
//! Le serveur C# tourne en culture invariante (« Mon ») ; les phrases d'operateur demandent le francais (« lun. », « lundi »).

use std::hash::{BuildHasher, Hasher, RandomState};

use radio_audio::TimeSpan;
use radio_contracts::{DateTime, text};

const JOURS: [&str; 7] = ["dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"];
const JOURS_COURTS: [&str; 7] = ["dim.", "lun.", "mar.", "mer.", "jeu.", "ven.", "sam."];

/// `new Random(graine)` de .NET : generateur soustractif de Knuth, garde a l'identique par toutes les versions quand une graine est donnee.
#[derive(Debug, Clone)]
pub struct DotnetRandom {
    seeds: [i32; 56],
    next: usize,
    next_p: usize,
}

impl DotnetRandom {
    pub fn new(seed: i32) -> Self {
        let mut seeds = [0i32; 56];
        let subtraction = if seed == i32::MIN { i32::MAX } else { seed.abs() };
        let mut mj = 161_803_398i32.wrapping_sub(subtraction);
        seeds[55] = mj;
        let mut mk = 1i32;
        let mut ii = 0;
        for _ in 1..55 {
            ii += 21;
            if ii >= 55 {
                ii -= 55;
            }
            seeds[ii] = mk;
            mk = mj.wrapping_sub(mk);
            if mk < 0 {
                mk = mk.wrapping_add(i32::MAX);
            }
            mj = seeds[ii];
        }
        for _ in 1..5 {
            for i in 1..56 {
                let mut n = i + 30;
                if n >= 55 {
                    n -= 55;
                }
                seeds[i] = seeds[i].wrapping_sub(seeds[1 + n]);
                if seeds[i] < 0 {
                    seeds[i] = seeds[i].wrapping_add(i32::MAX);
                }
            }
        }
        DotnetRandom {
            seeds,
            next: 0,
            next_p: 21,
        }
    }

    /// Sans graine (`Random.Shared`) : une suite differente a chaque fois.
    pub fn shared() -> Self {
        Self::new(RandomState::new().build_hasher().finish() as i32)
    }

    /// Avec la graine demandee, sinon au hasard.
    pub fn with_seed(seed: Option<i32>) -> Self {
        seed.map_or_else(Self::shared, Self::new)
    }

    /// `Next(max)` : un entier de 0 inclus a `max` exclu.
    pub fn next(&mut self, max: usize) -> usize {
        (self.sample() * max as f64) as usize
    }

    fn sample(&mut self) -> f64 {
        self.next = if self.next >= 55 { 1 } else { self.next + 1 };
        self.next_p = if self.next_p >= 55 { 1 } else { self.next_p + 1 };
        let mut value = self.seeds[self.next].wrapping_sub(self.seeds[self.next_p]);
        if value == i32::MAX {
            value -= 1;
        }
        if value < 0 {
            value += i32::MAX;
        }
        self.seeds[self.next] = value;
        f64::from(value) * (1.0 / f64::from(i32::MAX))
    }
}

/// « HH:mm »
pub(crate) fn hm(t: DateTime) -> String {
    t.naive().format("%H:%M").to_string()
}

/// « HH:mm:ss »
pub(crate) fn hms(t: DateTime) -> String {
    t.naive().format("%H:%M:%S").to_string()
}

/// « dd/MM »
pub(crate) fn dm(t: DateTime) -> String {
    t.naive().format("%d/%m").to_string()
}

/// « dd/MM/yyyy »
pub(crate) fn dmy(t: DateTime) -> String {
    t.naive().format("%d/%m/%Y").to_string()
}

/// « Mon 21/09 12:00 » : `ddd dd/MM HH:mm` en culture invariante, dans le detail technique et le journal.
pub(crate) fn invariant_day_hm(t: DateTime) -> String {
    t.naive().format("%a %d/%m %H:%M").to_string()
}

/// « Mon 21/09 12:00:30 »
pub(crate) fn invariant_day_hms(t: DateTime) -> String {
    t.naive().format("%a %d/%m %H:%M:%S").to_string()
}

/// « lundi »
pub(crate) fn day_name(t: DateTime) -> &'static str {
    JOURS[t.day_of_week() as usize]
}

/// « lun. »
pub(crate) fn short_day_name(t: DateTime) -> &'static str {
    JOURS_COURTS[t.day_of_week() as usize]
}

/// `DateTime` au format « u » : « 2026-09-21 12:00:00Z ».
pub(crate) fn universal(t: DateTime) -> String {
    t.naive().format("%Y-%m-%d %H:%M:%SZ").to_string()
}

/// Nombre au format « 0.# » en francais : « 12,5 », « 12 ».
pub(crate) fn fr_one_decimal(value: f64) -> String {
    let text = text::fixed(value, 1);
    text.strip_suffix(".0").map_or_else(|| text.replace('.', ","), str::to_owned)
}

/// Nombre au format « 0 ».
pub(crate) fn whole(value: f64) -> String {
    let text = text::fixed(value, 0);
    text.strip_suffix('.').unwrap_or(&text).to_owned()
}

/// Duree : « 1:02:03 » a partir d'une heure, « 2:03 » sinon ; signe et fractions laisses de cote, comme les formats de `TimeSpan`.
pub fn fmt(span: TimeSpan) -> String {
    let s = span.ticks().unsigned_abs() / TimeSpan::TICKS_PER_SECOND as u64;
    if span.ticks() >= 3600 * TimeSpan::TICKS_PER_SECOND {
        format!("{}:{:02}:{:02}", s / 3600 % 24, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60 % 60, s % 60)
    }
}

pub(crate) fn fmt_ms(ms: i64) -> String {
    fmt(TimeSpan::from_millis(ms))
}
