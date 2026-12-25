//! Heures fixes sur le moteur reel, a 20 ms pres : un seul test a la fois, et un binaire a part pour ne rien partager avec les autres.

#[macro_use]
#[path = "../common/mod.rs"]
mod common;

mod gap_fill_tests;
mod hard_time_staging_tests;
mod hard_time_tests;

use std::ops::Deref;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use radio_audio::TimeSpan;
use radio_automation::*;
use radio_contracts::DateTime;

use common::{Observed, ShiftedClock, Studio, at, item, ms, options, secs};

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Heure ronde de reference des scenarios (le 25/09 a 21:00 UTC).
fn hour() -> DateTime {
    DateTime::utc(2026, 9, 25, 21, 0, 0)
}

fn from_hour(seconds: f64) -> DateTime {
    hour().plus(secs(seconds))
}

/// Moteur reel sur la sortie logicielle et decodeur synthetique, horloge decalee : base commune des tests d'heures fixes.
struct Fixture {
    studio: Studio,
    _alone: MutexGuard<'static, ()>,
}

impl Fixture {
    fn new() -> Self {
        let alone = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        Fixture {
            studio: Studio::new(),
            _alone: alone,
        }
    }

    fn append(&self, title: &str, seconds: f64) -> i64 {
        self.playlist.append(item(title, seconds)).id()
    }

    fn top(&self, title: &str, seconds: f64) -> i64 {
        self.playlist.append(hard(title, seconds, hour())).id()
    }

    fn auto(&self, clock: &Arc<ShiftedClock>, options: AutomationOptions) -> Observed {
        self.engine_on(clock.clone(), PlayoutMode::Auto, options)
    }

    fn fillers(&self) -> Vec<PlaylistEntry> {
        self.playlist
            .snapshot()
            .into_iter()
            .filter(|e| e.origin == EntryOrigin::Filler)
            .collect()
    }
}

impl Deref for Fixture {
    type Target = Studio;

    fn deref(&self) -> &Studio {
        &self.studio
    }
}

fn hard(title: &str, seconds: f64, fixed: DateTime) -> PlaylistEntry {
    at(item(title, seconds), EntryTiming::Hard, fixed)
}

fn fast(player_count: usize) -> AutomationOptions {
    AutomationOptions {
        hard_fade: ms(100),
        ..options(player_count)
    }
}

/// Bouche-trous rendus par une fonction de test.
fn fill_with(engine: &AutomationEngine, fill: impl Fn(&GapFillRequest) -> GapFill + Send + Sync + 'static) {
    engine.set_gap_filler(Some(Arc::new(move |ask| Ok(Some(fill(ask))))));
}

fn filled(entry: PlaylistEntry) -> GapFill {
    GapFill {
        entries: vec![entry],
        source: None,
    }
}

#[track_caller]
fn assert_near(actual: Option<DateTime>, expected: DateTime, tolerance: TimeSpan, why: &str) {
    let off = actual.expect("un depart").since(expected).total_milliseconds();
    assert_close!(off, 0.0, tolerance.total_milliseconds(), why);
}

const ON_THE_HOUR: TimeSpan = TimeSpan::from_millis(20);
