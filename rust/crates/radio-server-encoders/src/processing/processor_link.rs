use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use radio_audio::buffers::{RingConsumer, RingProducer};
use radio_audio::{SpscRingBuffer, stopwatch};

use super::latency_calibrator::LatencyCalibrationSignal;
use crate::support::lock;

/// Horloge en ticks de `stopwatch` (tests : temps simule).
pub type TickClock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub(crate) fn system_clock() -> TickClock {
    Arc::new(stopwatch::timestamp)
}

const UNKNOWN: i64 = i64::MIN;

/// Ce que le routeur voit d'un processeur externe en cours (une instance de stereo_tool_cmd) : l'anneau d'entree (le routeur ecrit, le thread
/// d'ecriture vers stdin lit), l'anneau de sortie (le thread de lecture de stdout ecrit, le routeur lit), la latence en trames et les compteurs
/// de sante. Deux anneaux SPSC : aucun des threads ne bloque l'autre, le thread audio n'est jamais concerne. Chaque bout d'anneau n'a qu'un
/// proprietaire ; son verrou n'est la que pour le verifier, il n'est jamais dispute.
///
/// Correspondance des index : l'entree du processeur d'index i est la trame absolue du routeur [`start_input_index`](Self::start_input_index) +
/// i ; ses [`calibration_frames`](Self::calibration_frames) premieres trames sont remplacees par le signal de calibration (le son de l'antenne
/// de ces index ne lui est jamais donne). La trame m de la sortie correspond a l'entree m − latence : au brut d'index `start_input_index` + m −
/// latence, a partir de [`live_input_index`](Self::live_input_index) seulement.
pub struct ProcessorLink {
    channels: usize,
    sample_rate: u32,
    clock: TickClock,
    feed_in: Mutex<RingProducer<f32>>,
    feed_out: Mutex<RingConsumer<f32>>,
    output_in: Mutex<RingProducer<f32>>,
    output_out: Mutex<RingConsumer<f32>>,
    feed_pending: Mutex<bool>,
    feed_signal: Condvar,
    latency_frames: AtomicI64,
    frames_fed: AtomicI64,
    frames_received: AtomicI64,
    feed_dropped: AtomicI64,
    output_dropped: AtomicI64,
    garbage: AtomicI64,
    last_feed_ticks: AtomicI64,
    last_output_ticks: AtomicI64,
    last_offer_ticks: AtomicI64,
    start_input_index: AtomicI64,
    /// Pose une seule fois, avant le rattachement : `calibrated` evite le verrou au routeur quand il n'y en a pas.
    calibration: Mutex<Option<Arc<LatencyCalibrationSignal>>>,
    calibrated: AtomicBool,
    /// Premieres trames de sortie (mono), reservees d'avance : le routeur n'alloue pas.
    capture: Mutex<Vec<f32>>,
    capture_limit: AtomicUsize,
    captured: AtomicUsize,
}

impl ProcessorLink {
    /// 10 s d'entree et 8 s de sortie en reserve, a l'horloge du systeme.
    pub fn new(channels: usize, sample_rate: u32) -> Self {
        Self::with_clock(channels, sample_rate, 10.0, 8.0, system_clock())
    }

    /// Reserves et horloge choisies (tests : temps simule).
    pub fn with_clock(channels: usize, sample_rate: u32, feed_seconds: f64, output_seconds: f64, clock: TickClock) -> Self {
        let ring = |seconds: f64| {
            let samples = (seconds * f64::from(sample_rate)) as usize * channels;
            SpscRingBuffer::<f32>::new(samples.max(2).next_power_of_two())
                .expect("taille en puissance de deux")
                .split()
        };
        let (feed_in, feed_out) = ring(feed_seconds);
        let (output_in, output_out) = ring(output_seconds);
        ProcessorLink {
            channels,
            sample_rate,
            clock,
            feed_in: Mutex::new(feed_in),
            feed_out: Mutex::new(feed_out),
            output_in: Mutex::new(output_in),
            output_out: Mutex::new(output_out),
            feed_pending: Mutex::new(false),
            feed_signal: Condvar::new(),
            latency_frames: AtomicI64::new(UNKNOWN),
            frames_fed: AtomicI64::new(0),
            frames_received: AtomicI64::new(0),
            feed_dropped: AtomicI64::new(0),
            output_dropped: AtomicI64::new(0),
            garbage: AtomicI64::new(0),
            last_feed_ticks: AtomicI64::new(0),
            last_output_ticks: AtomicI64::new(0),
            last_offer_ticks: AtomicI64::new(0),
            start_input_index: AtomicI64::new(-1),
            calibration: Mutex::new(None),
            calibrated: AtomicBool::new(false),
            capture: Mutex::new(Vec::new()),
            capture_limit: AtomicUsize::new(0),
            captured: AtomicUsize::new(0),
        }
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Latence (trames) entre l'entree et la sortie du processeur, calibree au demarrage ; `None` tant qu'elle n'est pas connue (pas
    /// d'alignement possible). Negative seulement pour un processeur qui aurait mange des trames au demarrage.
    pub fn latency_frames(&self) -> Option<i32> {
        match self.latency_frames.load(Ordering::Acquire) {
            UNKNOWN => None,
            v => Some(v as i32),
        }
    }

    pub fn set_latency_frames(&self, value: Option<i32>) {
        self.latency_frames.store(value.map_or(UNKNOWN, i64::from), Ordering::Release);
    }

    /// Index absolu (cote routeur) de la premiere trame donnee a ce processeur ; -1 avant son rattachement.
    pub fn start_input_index(&self) -> i64 {
        self.start_input_index.load(Ordering::Acquire)
    }

    pub(crate) fn set_start_input_index(&self, index: i64) {
        self.start_input_index.store(index, Ordering::Release);
    }

    /// Signal de calibration donne avant le son de l'antenne (`None` = aucun).
    pub fn calibration(&self) -> Option<Arc<LatencyCalibrationSignal>> {
        if !self.calibrated.load(Ordering::Acquire) {
            return None;
        }
        lock(&self.calibration).clone()
    }

    /// Trames de calibration en tete de l'entree du processeur.
    pub fn calibration_frames(&self) -> usize {
        self.calibration().map_or(0, |c| c.frames())
    }

    /// Premier index absolu du brut reellement donne au processeur (apres la calibration) ; -1 avant le rattachement.
    pub fn live_input_index(&self) -> i64 {
        match self.start_input_index() {
            start if start < 0 => -1,
            start => start + self.calibration_frames() as i64,
        }
    }

    /// Pose le signal de calibration, AVANT le rattachement au routeur (panique sinon) : il remplace les premieres trames donnees au processeur,
    /// et les premieres trames de sa sortie (mono) sont gardees pour y chercher le balayage.
    pub fn set_calibration(&self, signal: Arc<LatencyCalibrationSignal>) {
        assert!(self.start_input_index() < 0, "calibration a poser avant le rattachement au routeur");
        let frames = signal.capture_frames();
        *lock(&self.capture) = Vec::with_capacity(frames);
        self.captured.store(0, Ordering::Release);
        self.capture_limit.store(frames, Ordering::Release);
        *lock(&self.calibration) = Some(signal);
        self.calibrated.store(true, Ordering::Release);
    }

    /// Trames de sortie gardees pour la calibration (croit jusqu'a [`LatencyCalibrationSignal::capture_frames`]).
    pub fn calibration_recorded(&self) -> usize {
        self.captured.load(Ordering::Acquire)
    }

    /// Copie des `frames` premieres trames de sortie gardees (mono), au plus celles deja recues.
    pub fn calibration_output(&self, frames: usize) -> Vec<f32> {
        let capture = lock(&self.capture);
        capture[..frames.min(capture.len())].to_vec()
    }

    pub fn frames_fed(&self) -> i64 {
        self.frames_fed.load(Ordering::Acquire)
    }

    pub fn frames_received(&self) -> i64 {
        self.frames_received.load(Ordering::Acquire)
    }

    /// Trames que le routeur n'a pas pu donner (anneau d'entree plein : processeur bloque). La correspondance des index est perdue.
    pub fn feed_dropped(&self) -> i64 {
        self.feed_dropped.load(Ordering::Acquire)
    }

    /// Trames de sortie perdues (anneau de sortie plein) : la correspondance des index est perdue aussi.
    pub fn output_dropped(&self) -> i64 {
        self.output_dropped.load(Ordering::Acquire)
    }

    /// Echantillons de sortie illisibles (NaN, infini, amplitude absurde) : sortie desalignee ou corrompue.
    pub fn garbage_samples(&self) -> i64 {
        self.garbage.load(Ordering::Acquire)
    }

    pub fn last_feed_ticks(&self) -> i64 {
        self.last_feed_ticks.load(Ordering::Acquire)
    }

    /// Dernier bloc propose par le routeur (donne ou perdu) : l'entree « arrive », meme si le processus ne la lit plus.
    pub fn last_offer_ticks(&self) -> i64 {
        self.last_offer_ticks.load(Ordering::Acquire)
    }

    pub fn last_output_ticks(&self) -> i64 {
        self.last_output_ticks.load(Ordering::Acquire)
    }

    // ------------------------------------------------------------------ cote routeur

    /// Thread du routeur : bloc a donner au processeur pour les trames du brut a partir de `first_dry_index` : le brut tel quel, ou, pour les
    /// index encore dans la calibration, le signal de calibration (meme valeur sur chaque canal) recopie dans `scratch`.
    pub(crate) fn prepare_feed<'a>(&self, live: &'a [f32], scratch: &'a mut [f32], first_dry_index: i64) -> &'a [f32] {
        let start = self.start_input_index();
        let Some(calibration) = self.calibration().filter(|_| start >= 0) else {
            return live;
        };
        let mono = calibration.mono();
        let i0 = first_dry_index - start;
        if i0 >= mono.len() as i64 {
            return live;
        }
        let block = &mut scratch[..live.len()];
        block.copy_from_slice(live);
        for (f, frame) in block.chunks_exact_mut(self.channels).enumerate() {
            let i = i0 + f as i64;
            if i >= mono.len() as i64 {
                break;
            }
            if i >= 0 {
                frame.fill(mono[i as usize]);
            }
        }
        block
    }

    /// Thread du routeur : donne un bloc au processeur (tout ou rien). Faux si l'anneau est plein (le bloc est perdu et compte).
    pub(crate) fn try_feed(&self, block: &[f32]) -> bool {
        self.last_offer_ticks.store((self.clock)(), Ordering::Release);
        if !lock(&self.feed_in).try_write(block) {
            self.feed_dropped.fetch_add((block.len() / self.channels) as i64, Ordering::AcqRel);
            return false;
        }
        self.wake();
        true
    }

    /// Thread du routeur : sortie disponible du processeur.
    pub(crate) fn read_output(&self, destination: &mut [f32]) -> usize {
        let max = destination.len() - destination.len() % self.channels;
        lock(&self.output_out).read(&mut destination[..max])
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn output_available_frames(&self) -> usize {
        lock(&self.output_out).count() / self.channels
    }

    /// Thread du routeur : garde les premieres trames de sortie (mono) pour la calibration, jusqu'a la capacite prevue.
    pub(crate) fn record_output(&self, interleaved: &[f32]) {
        let limit = self.capture_limit.load(Ordering::Acquire);
        let done = self.captured.load(Ordering::Acquire);
        if done >= limit {
            return;
        }
        let mut capture = lock(&self.capture);
        for frame in interleaved.chunks_exact(self.channels).take(limit - done) {
            let mut sum = 0.0;
            for v in frame {
                sum += v;
            }
            capture.push(sum / self.channels as f32);
        }
        self.captured.store(capture.len(), Ordering::Release);
    }

    // ------------------------------------------------------------------ cote processus

    /// Thread d'ecriture vers le processus : prochain bloc a envoyer, attend au plus `wait_ms` s'il n'y a rien.
    pub fn read_feed(&self, destination: &mut [f32], wait_ms: u64) -> usize {
        let max = destination.len() - destination.len() % self.channels;
        let mut n = lock(&self.feed_out).read(&mut destination[..max]);
        if n == 0 && wait_ms > 0 {
            let mut pending = lock(&self.feed_pending);
            if !*pending {
                pending = self
                    .feed_signal
                    .wait_timeout_while(pending, Duration::from_millis(wait_ms), |pending| !*pending)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
            *pending = false;
            drop(pending);
            n = lock(&self.feed_out).read(&mut destination[..max]);
        }
        n - n % self.channels
    }

    /// Thread d'ecriture : le bloc vient d'etre ecrit sur stdin.
    pub fn mark_fed(&self, samples: usize) {
        self.frames_fed.fetch_add((samples / self.channels) as i64, Ordering::AcqRel);
        self.last_feed_ticks.store((self.clock)(), Ordering::Release);
    }

    /// Thread de lecture de stdout : trames traitees recues (entrelacees, multiple du nombre de canaux).
    pub fn write_output(&self, samples: &[f32]) {
        let bad = samples.iter().filter(|v| !(v.is_finite() && v.abs() <= 16.0)).count();
        if bad > 0 {
            self.garbage.fetch_add(bad as i64, Ordering::AcqRel);
        }
        let frames = (samples.len() / self.channels) as i64;
        if !lock(&self.output_in).try_write(samples) {
            self.output_dropped.fetch_add(frames, Ordering::AcqRel);
        }
        self.frames_received.fetch_add(frames, Ordering::AcqRel);
        self.last_output_ticks.store((self.clock)(), Ordering::Release);
    }

    /// Reveille le thread d'ecriture (bloc donne, ou arret).
    pub fn wake(&self) {
        *lock(&self.feed_pending) = true;
        self.feed_signal.notify_one();
    }
}
