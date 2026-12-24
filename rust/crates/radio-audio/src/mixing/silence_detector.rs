use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use super::BusTap;
use crate::error::AudioError;
use crate::sync::{AtomicF64, PeriodicThread, lock};
use crate::time_span::TimeSpan;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SilenceDetectorOptions {
    /// En dessous de ce niveau crete (dBFS) le bloc est considere silencieux.
    pub threshold_dbfs: f64,
    /// Duree de silence continu avant de declarer le silence.
    pub trigger: TimeSpan,
    /// Duree de signal continu avant de declarer le retour du son.
    pub release: TimeSpan,
    /// Periode de lecture de la prise.
    pub poll: TimeSpan,
}

impl Default for SilenceDetectorOptions {
    fn default() -> Self {
        SilenceDetectorOptions {
            threshold_dbfs: -50.0,
            trigger: TimeSpan::from_secs(10),
            release: TimeSpan::from_secs(1),
            poll: TimeSpan::from_millis(100),
        }
    }
}

/// Horloge murale injectable (UTC).
pub(crate) type UtcClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;
type StartedHandler = Arc<dyn Fn(SystemTime) + Send + Sync>;
type EndedHandler = Arc<dyn Fn(SystemTime, TimeSpan) + Send + Sync>;

/// `now - since`, signe (l'horloge murale peut reculer).
pub(crate) fn elapsed_between(now: SystemTime, since: SystemTime) -> TimeSpan {
    match now.duration_since(since) {
        Ok(d) => d.into(),
        Err(e) => -TimeSpan::from(e.duration()),
    }
}

/// Detection de silence sur une prise de bus (jamais sur le thread audio) : lit la prise a intervalle regulier, mesure la
/// crete de chaque bloc, declare le silence apres [`SilenceDetectorOptions::trigger`] de blocs sous le seuil et
/// le retour du son apres [`SilenceDetectorOptions::release`] au-dessus. Une prise qui ne recoit plus rien
/// (sortie fermee) est aussi un silence. Les evenements sont leves sur le thread du detecteur : les abonnes ne doivent
/// pas bloquer. Pilotable par une horloge injectee pour les tests ([`tick`](Self::tick)). S'arrete au `drop`.
pub struct SilenceDetector {
    core: Arc<Core>,
    thread: Mutex<Option<PeriodicThread>>,
}

struct Core {
    tap: Arc<BusTap>,
    options: SilenceDetectorOptions,
    utc_now: UtcClock,
    state: Mutex<State>,
    level_dbfs: AtomicF64,
    is_silent: AtomicBool,
    episodes: AtomicI32,
    started: Mutex<Vec<StartedHandler>>,
    ended: Mutex<Vec<EndedHandler>>,
}

struct State {
    buffer: Box<[f32]>,
    below_since: Option<SystemTime>,
    above_since: Option<SystemTime>,
    silent_since: Option<SystemTime>,
    last_block: Option<SystemTime>,
}

impl SilenceDetector {
    pub fn new(tap: Arc<BusTap>, options: SilenceDetectorOptions) -> Self {
        Self::with_clock(tap, options, SystemTime::now)
    }

    /// Avec une horloge injectee (tests).
    pub fn with_clock(tap: Arc<BusTap>, options: SilenceDetectorOptions, utc_now: impl Fn() -> SystemTime + Send + Sync + 'static) -> Self {
        let format = tap.format();
        let samples = (format.sample_rate as usize * format.channels / 2).max(1024);
        SilenceDetector {
            core: Arc::new(Core {
                tap,
                options,
                utc_now: Arc::new(utc_now),
                state: Mutex::new(State {
                    buffer: vec![0.0; samples].into_boxed_slice(),
                    below_since: None,
                    above_since: None,
                    silent_since: None,
                    last_block: None,
                }),
                level_dbfs: AtomicF64::new(f64::NEG_INFINITY),
                is_silent: AtomicBool::new(false),
                episodes: AtomicI32::new(0),
                started: Mutex::default(),
                ended: Mutex::default(),
            }),
            thread: Mutex::new(None),
        }
    }

    /// Silence declare (apres la duree de declenchement). Argument : debut du silence (UTC).
    pub fn on_silence_started(&self, handler: impl Fn(SystemTime) + Send + Sync + 'static) {
        lock(&self.core.started).push(Arc::new(handler));
    }

    /// Retour du son. Arguments : debut du silence, duree totale.
    pub fn on_silence_ended(&self, handler: impl Fn(SystemTime, TimeSpan) + Send + Sync + 'static) {
        lock(&self.core.ended).push(Arc::new(handler));
    }

    pub fn is_silent(&self) -> bool {
        self.core.is_silent.load(Ordering::Acquire)
    }

    pub fn silent_since(&self) -> Option<SystemTime> {
        lock(&self.core.state).silent_since
    }

    pub fn level_dbfs(&self) -> f64 {
        self.core.level_dbfs.load()
    }

    pub fn episodes(&self) -> i32 {
        self.core.episodes.load(Ordering::Acquire)
    }

    pub fn current_silence_duration(&self) -> TimeSpan {
        self.silent_since()
            .map_or(TimeSpan::ZERO, |since| elapsed_between((self.core.utc_now)(), since))
    }

    pub fn threshold_dbfs(&self) -> f64 {
        self.core.options.threshold_dbfs
    }

    pub fn trigger(&self) -> TimeSpan {
        self.core.options.trigger
    }

    /// Demarre la lecture periodique de la prise. Sans effet si elle tourne deja.
    pub fn start(&self) -> Result<(), AudioError> {
        let mut thread = lock(&self.thread);
        if thread.is_none() {
            lock(&self.core.state).last_block = Some((self.core.utc_now)());
            let core = self.core.clone();
            let name = format!("silence-{}", core.tap.name());
            let started = PeriodicThread::start(name, core.options.poll.to_duration(), move || core.tick());
            *thread = Some(started.map_err(|e| AudioError::io("Démarrage du détecteur de silence impossible", e))?);
        }
        Ok(())
    }

    /// Lit ce que la prise contient et met a jour l'etat. Public pour les tests (horloge injectee).
    pub fn tick(&self) {
        self.core.tick();
    }
}

impl Core {
    fn tick(&self) {
        let now = (self.utc_now)();
        let mut guard = lock(&self.state);
        let state = &mut *guard;
        let mut peak = 0f32;
        let mut any = false;
        loop {
            let n = self.tap.read(&mut state.buffer);
            if n == 0 {
                break;
            }
            any = true;
            for v in &state.buffer[..n] {
                let a = v.abs();
                if a > peak {
                    peak = a;
                }
            }
        }
        // Rien recu : soit le bloc n'est pas encore arrive (on ne decide rien), soit la sortie est fermee depuis plus
        // d'une seconde : c'est un silence.
        let level = if any {
            state.last_block = Some(now);
            if peak > 0.0 {
                20.0 * f64::from(peak).log10()
            } else {
                f64::NEG_INFINITY
            }
        } else if state
            .last_block
            .is_none_or(|last| elapsed_between(now, last) > TimeSpan::from_secs(1))
        {
            f64::NEG_INFINITY
        } else {
            return;
        };
        self.level_dbfs.store(level);

        if level < self.options.threshold_dbfs {
            state.above_since = None;
            let since = *state.below_since.get_or_insert(now);
            if !self.is_silent.load(Ordering::Acquire) && elapsed_between(now, since) >= self.options.trigger {
                state.silent_since = Some(since);
                self.is_silent.store(true, Ordering::Release);
                self.episodes.fetch_add(1, Ordering::AcqRel);
                drop(guard);
                let handlers = lock(&self.started).clone();
                for handler in handlers {
                    handler(since);
                }
            }
        } else {
            state.below_since = None;
            let above = *state.above_since.get_or_insert(now);
            if self.is_silent.load(Ordering::Acquire) && elapsed_between(now, above) >= self.options.release {
                let since = state.silent_since.take().unwrap_or(now);
                self.is_silent.store(false, Ordering::Release);
                drop(guard);
                let handlers = lock(&self.ended).clone();
                for handler in handlers {
                    handler(since, elapsed_between(now, since));
                }
            }
        }
    }
}
