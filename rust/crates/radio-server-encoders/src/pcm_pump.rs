use std::io;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::MonotonicClock;

use crate::pcm_source::PcmSource;
use crate::support::{Worker, io_message, lock};

/// Destination d'un bloc PCM f32le entrelace (stdin de FFmpeg).
pub type PcmWriter = Box<dyn Fn(&[u8]) + Send + Sync>;

/// Recoit le message d'une erreur de la pompe.
pub type PumpErrorHandler = Box<dyn Fn(&str) + Send + Sync>;

/// Reglages d'une pompe.
pub struct PcmPumpOptions {
    /// Trames lues au plus par tour.
    pub read_frames: usize,
    /// Trames de silence au plus par tour quand la source se tait.
    pub silence_frames: usize,
    /// Pause entre deux tours.
    pub sleep_ms: u64,
    pub clock: MonotonicClock,
    /// Appele au debut de chaque tour (rotation du logger) ; une erreur finit dans `on_error`, et le tour s'arrete la.
    pub before_tick: Option<Box<dyn Fn() -> io::Result<()> + Send + Sync>>,
    pub on_error: Option<PumpErrorHandler>,
}

/// Pompe PCM au rythme reel, commune aux encodeurs de flux et au logger d'antenne : lit sa source (prise du routeur ou du bus) au rythme de
/// l'horloge, ou fabrique du silence quand la source se tait, et ecrit dans FFmpeg. Le calcul des trames dues passe par [`MonotonicClock`] (sans
/// debordement : cause de l'incident du 2026-10-06, complement ADR-0013 du 2026-10-08).
///
/// Chien de garde : [`resync`](Self::resync) remet la cadence a zero et jette l'arriere de la source ;
/// [`replace_thread`](Self::replace_thread) lance un nouveau thread si l'ancien ne tourne plus (l'ancien sort a son prochain tour : un seul
/// lecteur de la source a la fois, sous verrou).
pub struct PcmPump {
    shared: Arc<Shared>,
    thread: Mutex<Option<Worker>>,
}

struct Shared {
    name: String,
    source: Arc<dyn PcmSource>,
    write: PcmWriter,
    options: PcmPumpOptions,
    read_gate: Mutex<()>,
    stopped: AtomicBool,
    generation: AtomicU64,
    resync: AtomicBool,
    beat_ticks: AtomicI64,
    fed_frames: AtomicI64,
    resyncs: AtomicI64,
}

impl PcmPump {
    pub fn new(name: &str, source: Arc<dyn PcmSource>, write: PcmWriter, mut options: PcmPumpOptions) -> Self {
        options.read_frames = options.read_frames.max(1);
        options.silence_frames = options.silence_frames.max(1);
        options.sleep_ms = options.sleep_ms.max(1);
        PcmPump {
            shared: Arc::new(Shared {
                name: name.to_owned(),
                source,
                write,
                read_gate: Mutex::new(()),
                stopped: AtomicBool::new(false),
                generation: AtomicU64::new(0),
                resync: AtomicBool::new(false),
                beat_ticks: AtomicI64::new(options.clock.now()),
                fed_frames: AtomicI64::new(0),
                resyncs: AtomicI64::new(0),
                options,
            }),
            thread: Mutex::new(None),
        }
    }

    /// Trames donnees a FFmpeg depuis le demarrage (son et silence), toutes cadences confondues.
    pub fn fed_frames(&self) -> i64 {
        self.shared.fed_frames.load(Ordering::Acquire)
    }

    /// Remises a zero de la cadence demandees par le chien de garde.
    pub fn resyncs(&self) -> i64 {
        self.shared.resyncs.load(Ordering::Acquire)
    }

    /// Millisecondes depuis le dernier tour de boucle : au-dela de quelques secondes, le thread est bloque.
    pub fn beat_age_ms(&self) -> i64 {
        self.shared.options.clock.ms_since(self.shared.beat_ticks.load(Ordering::Acquire))
    }

    pub fn start(&self) -> io::Result<()> {
        let mut thread = lock(&self.thread);
        if thread.is_none() {
            *thread = Some(self.start_thread()?);
        }
        Ok(())
    }

    /// Au prochain tour : cadence remise a zero (depart = maintenant) et arriere de la source jete (on repart du direct).
    pub fn resync(&self) {
        self.shared.resync.store(true, Ordering::Release);
    }

    /// Nouveau thread de pompe ; l'ancien, s'il se reveille, voit que sa generation est perimee et sort sans lire la source.
    pub fn replace_thread(&self) -> io::Result<()> {
        if self.shared.stopped.load(Ordering::Acquire) {
            return Ok(());
        }
        self.resync();
        *lock(&self.thread) = Some(self.start_thread()?);
        Ok(())
    }

    fn start_thread(&self) -> io::Result<Worker> {
        let generation = self.shared.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.shared.beat_ticks.store(self.shared.options.clock.now(), Ordering::Release);
        let shared = Arc::clone(&self.shared);
        Worker::spawn(format!("pcm-pump-{}", self.shared.name), move || shared.run(generation))
    }

    /// Arrete la pompe et attend son thread une seconde au plus.
    pub fn dispose(&self) {
        self.shared.stopped.store(true, Ordering::Release);
        if let Some(thread) = lock(&self.thread).as_mut() {
            thread.join(Duration::from_millis(1000));
        }
    }
}

impl Drop for PcmPump {
    fn drop(&mut self) {
        self.dispose();
    }
}

/// Cadence d'un thread de pompe.
struct Pace {
    start_ticks: i64,
    fed: i64,
    floats: Vec<f32>,
    bytes: Vec<u8>,
}

impl Shared {
    fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::Acquire) == generation && !self.stopped.load(Ordering::Acquire)
    }

    fn run(&self, generation: u64) {
        let o = &self.options;
        let ch = self.source.format().channels;
        let mut pace = Pace {
            start_ticks: o.clock.now(),
            fed: 0,
            floats: vec![0f32; o.read_frames * ch],
            bytes: vec![0u8; o.read_frames.max(o.silence_frames) * ch * size_of::<f32>()],
        };
        while self.is_current(generation) {
            self.beat_ticks.store(o.clock.now(), Ordering::Release);
            match self.tick(generation, &mut pace) {
                Ok(true) => {}
                Ok(false) => return,
                Err(error) => {
                    if let Some(on_error) = &o.on_error {
                        on_error(&io_message(&error));
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(o.sleep_ms));
        }
    }

    /// Un tour ; faux si ce thread est remplace.
    fn tick(&self, generation: u64, pace: &mut Pace) -> io::Result<bool> {
        let o = &self.options;
        let format = self.source.format();
        let ch = format.channels;
        let rate = i64::from(format.sample_rate);
        if self.resync.swap(false, Ordering::AcqRel) {
            pace.start_ticks = o.clock.now();
            pace.fed = 0;
            self.resyncs.fetch_add(1, Ordering::AcqRel);
            // Au plus 8 s jetees (un generateur rend toujours plein : pas de boucle sans fin).
            let _reading = lock(&self.read_gate);
            let mut drained = 0;
            while self.is_current(generation) && drained < rate * 8 {
                let n = self.source.read(&mut pace.floats);
                if n == 0 {
                    break;
                }
                drained += (n / ch) as i64;
            }
        }
        if let Some(before_tick) = &o.before_tick {
            before_tick()?;
        }
        let deficit = o.clock.frames_since(pace.start_ticks, format.sample_rate) - pace.fed;
        if deficit <= 0 {
            return Ok(true);
        }
        let want = deficit.min(o.read_frames as i64) as usize * ch;
        let got = {
            let _reading = lock(&self.read_gate);
            if !self.is_current(generation) {
                return Ok(false);
            }
            self.source.read(&mut pace.floats[..want])
        };
        if got > 0 {
            let bytes = &mut pace.bytes[..got * size_of::<f32>()];
            for (to, from) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(&pace.floats[..got]) {
                *to = from.to_le_bytes();
            }
            (self.write)(bytes);
            pace.fed += (got / ch) as i64;
            self.fed_frames.fetch_add((got / ch) as i64, Ordering::AcqRel);
        } else if !self.source.is_live() {
            // Source muette (veille, sortie fermee, routeur arrete) : silence au rythme reel pour garder le flux vivant.
            let frames = deficit.min(o.silence_frames as i64);
            let bytes = &mut pace.bytes[..frames as usize * ch * size_of::<f32>()];
            bytes.fill(0);
            (self.write)(bytes);
            pace.fed += frames;
            self.fed_frames.fetch_add(frames, Ordering::AcqRel);
        } else if deficit > rate * 2 {
            // Source vivante mais tres en retard (pause systeme) : on saute plutot que d'accumuler.
            pace.fed += deficit;
        }
        Ok(true)
    }
}
