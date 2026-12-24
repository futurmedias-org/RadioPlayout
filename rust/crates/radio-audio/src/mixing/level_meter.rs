use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use super::BusTap;
use super::silence_detector::{UtcClock, elapsed_between};
use crate::error::AudioError;
use crate::sync::{PeriodicThread, lock};
use crate::time_span::TimeSpan;

/// Niveaux d'un bus en dBFS : crete et RMS par canal sur la derniere fenetre (moins l'infini = rien).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelSnapshot {
    pub peak_left_dbfs: f64,
    pub peak_right_dbfs: f64,
    pub rms_left_dbfs: f64,
    pub rms_right_dbfs: f64,
    /// Instant de la mesure (UTC) ; l'epoque Unix tant que rien n'a ete mesure.
    pub at: SystemTime,
}

impl LevelSnapshot {
    pub const SILENT: LevelSnapshot = LevelSnapshot {
        peak_left_dbfs: f64::NEG_INFINITY,
        peak_right_dbfs: f64::NEG_INFINITY,
        rms_left_dbfs: f64::NEG_INFINITY,
        rms_right_dbfs: f64::NEG_INFINITY,
        at: SystemTime::UNIX_EPOCH,
    };
}

/// Vumetre d'un bus : consomme une prise de bus hors du thread audio (comme le detecteur de silence), calcule crete et RMS par canal
/// sur chaque fenetre lue (50 ms par defaut). Rien n'est alloue apres la construction ; le thread audio n'est jamais touche.
/// Une prise qui ne rend plus rien pendant 500 ms retombe au silence (sortie fermee ou moteur arrete). S'arrete au `drop`.
pub struct LevelMeter {
    core: Arc<Core>,
    poll: TimeSpan,
    thread: Mutex<Option<PeriodicThread>>,
}

struct Core {
    tap: Arc<BusTap>,
    utc_now: UtcClock,
    state: Mutex<State>,
    last: Mutex<LevelSnapshot>,
}

struct State {
    buffer: Box<[f32]>,
    last_block: Option<SystemTime>,
}

impl LevelMeter {
    pub fn new(tap: Arc<BusTap>) -> Self {
        Self::with_clock(tap, TimeSpan::from_millis(50), SystemTime::now)
    }

    /// Avec une periode choisie et une horloge injectee (tests).
    pub fn with_clock(tap: Arc<BusTap>, poll: TimeSpan, utc_now: impl Fn() -> SystemTime + Send + Sync + 'static) -> Self {
        let format = tap.format();
        let samples = (format.sample_rate as usize * format.channels / 4).max(2048);
        LevelMeter {
            core: Arc::new(Core {
                tap,
                utc_now: Arc::new(utc_now),
                state: Mutex::new(State {
                    buffer: vec![0.0; samples].into_boxed_slice(),
                    last_block: None,
                }),
                last: Mutex::new(LevelSnapshot::SILENT),
            }),
            poll,
            thread: Mutex::new(None),
        }
    }

    pub fn name(&self) -> &str {
        self.core.tap.name()
    }

    pub fn snapshot(&self) -> LevelSnapshot {
        *lock(&self.core.last)
    }

    /// Demarre la lecture periodique de la prise. Sans effet si elle tourne deja.
    pub fn start(&self) -> Result<(), AudioError> {
        let mut thread = lock(&self.thread);
        if thread.is_none() {
            lock(&self.core.state).last_block = Some((self.core.utc_now)());
            let core = self.core.clone();
            let started = PeriodicThread::start(format!("levels-{}", self.name()), self.poll.to_duration(), move || core.tick());
            *thread = Some(started.map_err(|e| AudioError::io("Démarrage du vumètre impossible", e))?);
        }
        Ok(())
    }

    /// Lit tout ce que la prise contient et met a jour le releve. Public pour les tests.
    pub fn tick(&self) {
        self.core.tick();
    }

    pub fn db(linear: f64) -> f64 {
        if linear > 0.0 { 20.0 * linear.log10() } else { f64::NEG_INFINITY }
    }
}

impl Core {
    fn tick(&self) {
        let now = (self.utc_now)();
        let channels = self.tap.format().channels;
        let mut guard = lock(&self.state);
        let state = &mut *guard;
        let (mut peak_left, mut peak_right) = (0f32, 0f32);
        let (mut sum_left, mut sum_right) = (0f64, 0f64);
        let mut frames: i64 = 0;
        loop {
            let n = self.tap.read(&mut state.buffer);
            if n == 0 {
                break;
            }
            for frame in state.buffer[..n].chunks_exact(channels) {
                let l = frame[0];
                let r = if channels > 1 { frame[1] } else { l };
                if l.abs() > peak_left {
                    peak_left = l.abs();
                }
                if r.abs() > peak_right {
                    peak_right = r.abs();
                }
                sum_left += f64::from(l) * f64::from(l);
                sum_right += f64::from(r) * f64::from(r);
                frames += 1;
            }
        }
        let snapshot = if frames > 0 {
            state.last_block = Some(now);
            LevelSnapshot {
                peak_left_dbfs: LevelMeter::db(f64::from(peak_left)),
                peak_right_dbfs: LevelMeter::db(f64::from(peak_right)),
                rms_left_dbfs: LevelMeter::db((sum_left / frames as f64).sqrt()),
                rms_right_dbfs: LevelMeter::db((sum_right / frames as f64).sqrt()),
                at: now,
            }
        } else if state
            .last_block
            .is_none_or(|last| elapsed_between(now, last) > TimeSpan::from_millis(500))
        {
            LevelSnapshot {
                at: now,
                ..LevelSnapshot::SILENT
            }
        } else {
            return;
        };
        *lock(&self.last) = snapshot;
    }
}
