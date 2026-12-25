//! Calibration de la latence de Stereo Tool au demarrage du processus (complement ADR-0041 du 2026-10-03) : un balayage logarithmique
//! (60 Hz → 8 kHz, −14 dBFS, 1,8 s, entre deux silences de 300 ms) est donne au processus avant le son de l'antenne, puis retrouve dans sa
//! sortie par un filtre adapte blanchi (GCC-PHAT : correlation croisee par FFT, chaque frequence ramenee a sa phase seule). Le blanchiment
//! rend la position du pic insensible a la compression, a l'ecretage, a l'egalisation et au traitement multibande ; un balayage n'a aucune
//! periodicite, donc aucun pic secondaire a un temps de musique. Seules images connues : les harmoniques d'un balayage logarithmique
//! (ecretage) donnent des pics AVANT le vrai, a T·ln(k)/ln(f1/f0) ; elles sont ecartees de la verification du rapport pic / suivant.
//! Jamais sur le thread audio ni sur celui du routeur (quelques FFT de 2^19 points, environ 100 ms).

use std::f64::consts::PI;
use std::sync::{Arc, Mutex};

use super::fft::{next_pow2, transform};
use crate::support::lock;

/// Reglages du signal de calibration et de sa recherche (valeurs par defaut = production).
#[derive(Debug, Clone, PartialEq)]
pub struct LatencyCalibrationOptions {
    /// Silence avant le balayage (ms).
    pub lead_silence_ms: i32,
    /// Duree du balayage logarithmique (ms).
    pub chirp_ms: i32,
    /// Silence apres le balayage, avant le son de l'antenne (ms).
    pub tail_silence_ms: i32,
    pub start_hz: f64,
    pub end_hz: f64,
    /// Niveau crete du balayage (dBFS), identique sur les deux canaux.
    pub level_dbfs: f64,
    /// Montee et descente en cosinus du balayage (pas de clic).
    pub fade_ms: i32,
    /// Latence maximale cherchee (ms) : la sortie est gardee jusqu'a la fin du signal + ce delai.
    pub max_lag_ms: i32,
    /// Rapport minimal entre le pic et le pic suivant (hors voisinage et hors images harmoniques).
    pub min_peak_ratio: f64,
    /// Voisinage du pic exclu de la recherche du pic suivant (ms).
    pub exclusion_ms: i32,
}

impl Default for LatencyCalibrationOptions {
    fn default() -> Self {
        LatencyCalibrationOptions {
            lead_silence_ms: 300,
            chirp_ms: 1800,
            tail_silence_ms: 300,
            start_hz: 60.0,
            end_hz: 8000.0,
            level_dbfs: -14.0,
            fade_ms: 20,
            max_lag_ms: 4000,
            min_peak_ratio: 3.0,
            exclusion_ms: 10,
        }
    }
}

/// Issue d'une recherche : trouve, sortie encore trop courte (attendre), introuvable (sortie complete examinee).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalibrationOutcome {
    Found,
    NeedMore,
    NotFound,
}

/// Resultat d'une recherche du balayage dans la sortie : latence en trames (sortie j = entree j − L), rapport du pic au suivant.
#[derive(Debug, Clone, PartialEq)]
pub struct LatencyCalibrationResult {
    pub outcome: CalibrationOutcome,
    pub latency_frames: i32,
    pub peak_ratio: f64,
    pub note: String,
}

impl LatencyCalibrationResult {
    pub fn latency_ms(&self, sample_rate: u32) -> f64 {
        f64::from(self.latency_frames) * 1000.0 / f64::from(sample_rate)
    }
}

/// Signal de calibration d'une instance de Stereo Tool : silence, balayage logarithmique, silence (mono, a recopier sur chaque canal).
/// Donne au processus avant le son de l'antenne ; sa sortie n'atteint jamais les encodeurs.
#[derive(Debug)]
pub struct LatencyCalibrationSignal {
    sample_rate: u32,
    options: LatencyCalibrationOptions,
    mono: Vec<f32>,
    chirp_start: usize,
    chirp_frames: usize,
}

/// Trames d'une duree en millisecondes.
fn frames(ms: i32, sample_rate: u32) -> usize {
    (i64::from(ms) * i64::from(sample_rate) / 1000) as usize
}

impl LatencyCalibrationSignal {
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn options(&self) -> &LatencyCalibrationOptions {
        &self.options
    }

    /// Echantillons du signal (mono).
    pub fn mono(&self) -> &[f32] {
        &self.mono
    }

    pub fn frames(&self) -> usize {
        self.mono.len()
    }

    pub fn chirp_start(&self) -> usize {
        self.chirp_start
    }

    pub fn chirp_frames(&self) -> usize {
        self.chirp_frames
    }

    pub fn chirp_end(&self) -> usize {
        self.chirp_start + self.chirp_frames
    }

    pub fn max_lag_frames(&self) -> usize {
        frames(self.options.max_lag_ms, self.sample_rate)
    }

    /// Latence negative toleree (sortie en avance d'index : processeur qui aurait mange des trames au demarrage).
    pub fn min_lag_frames(&self) -> i64 {
        -(self.chirp_start as i64) / 2
    }

    /// Trames de sortie a garder pour la recherche complete.
    pub fn capture_frames(&self) -> usize {
        self.frames() + self.max_lag_frames()
    }

    /// Premier essai de recherche : le signal entier plus une seconde (latences jusqu'a environ 1,3 s).
    pub fn first_attempt_frames(&self) -> usize {
        self.capture_frames().min(self.frames() + self.sample_rate as usize)
    }
}

/// Signal de calibration pour cette frequence et ces reglages (garde en cache : le meme a chaque demarrage).
pub fn signal(sample_rate: u32, options: Option<&LatencyCalibrationOptions>) -> Arc<LatencyCalibrationSignal> {
    static CACHED: Mutex<Option<Arc<LatencyCalibrationSignal>>> = Mutex::new(None);
    let o = options.cloned().unwrap_or_default();
    let mut cached = lock(&CACHED);
    if let Some(c) = cached.as_ref().filter(|c| c.sample_rate == sample_rate && c.options == o) {
        return Arc::clone(c);
    }
    let rate = f64::from(sample_rate);
    let lead = frames(o.lead_silence_ms, sample_rate);
    let chirp = frames(o.chirp_ms, sample_rate);
    let tail = frames(o.tail_silence_ms, sample_rate);
    let fade = frames(o.fade_ms, sample_rate).max(1);
    let mut mono = vec![0f32; lead + chirp + tail];
    let amp = 10f64.powf(o.level_dbfs / 20.0);
    let t = chirp as f64 / rate;
    let k = (o.end_hz / o.start_hz).ln();
    for (i, sample) in mono[lead..lead + chirp].iter_mut().enumerate() {
        let s = i as f64 / rate;
        // Balayage exponentiel : f(s) = f0·(f1/f0)^(s/T), phase = 2π·f0·T/ln(f1/f0)·((f1/f0)^(s/T) − 1).
        #[allow(clippy::suboptimal_flops)] // meme suite d'operations que la version C#
        let phase = 2.0 * PI * o.start_hz * t / k * ((s / t * k).exp() - 1.0);
        let mut g = 1.0;
        if i < fade {
            g = 0.5 - 0.5 * (PI * i as f64 / fade as f64).cos();
        } else if i + fade >= chirp {
            g = 0.5 - 0.5 * (PI * (chirp - 1 - i) as f64 / fade as f64).cos();
        }
        *sample = (amp * g * phase.sin()) as f32;
    }
    let made = Arc::new(LatencyCalibrationSignal {
        sample_rate,
        options: o,
        mono,
        chirp_start: lead,
        chirp_frames: chirp,
    });
    *cached = Some(Arc::clone(&made));
    made
}

/// Cherche le balayage dans les premieres trames de sortie (mono) du processus. `is_final` : la sortie couvre toute la plage de recherche, une
/// absence est definitive (introuvable) ; sinon elle demande d'attendre plus de sortie.
pub fn locate(signal: &LatencyCalibrationSignal, output: &[f32], is_final: bool) -> LatencyCalibrationResult {
    let n = output.len();
    let sr = i64::from(signal.sample_rate);
    let o = &signal.options;
    let not_yet = |latency: i64, ratio: f64, note: String| LatencyCalibrationResult {
        outcome: if is_final {
            CalibrationOutcome::NotFound
        } else {
            CalibrationOutcome::NeedMore
        },
        latency_frames: latency as i32,
        peak_ratio: ratio,
        note,
    };
    if n < signal.chirp_end() {
        return not_yet(0, 0.0, "sortie trop courte".to_owned());
    }

    let m = next_pow2(n + signal.frames());
    let padded = |samples: &[f32]| {
        let mut re = vec![0f64; m];
        for (to, &from) in re.iter_mut().zip(samples) {
            *to = f64::from(from);
        }
        re
    };
    let (mut yr, mut yi) = (padded(output), vec![0f64; m]);
    let (mut sr0, mut si) = (padded(&signal.mono), vec![0f64; m]);
    transform(&mut yr, &mut yi, false);
    transform(&mut sr0, &mut si, false);

    // Interspectre Y·conj(S) blanchi (phase seule), limite a la bande du balayage : chaque frequence compte autant, quel que soit le
    // gain que le traitement lui a donne.
    let lo = o.start_hz * 0.9;
    let hi = (o.end_hz * 1.05).min(sr as f64 / 2.0);
    for b in 0..m {
        let f = b.min(m - b) as f64 * sr as f64 / m as f64;
        let re = yr[b] * sr0[b] + yi[b] * si[b];
        let im = yi[b] * sr0[b] - yr[b] * si[b];
        let mag = (re * re + im * im).sqrt();
        if f < lo || f > hi || mag < 1e-20 {
            yr[b] = 0.0;
            yi[b] = 0.0;
        } else {
            yr[b] = re / mag;
            yi[b] = im / mag;
        }
    }
    transform(&mut yr, &mut yi, true);
    // r[τ] (τ negatif rabattu en fin de tableau) : la sortie j ressemble au signal j − τ.
    let r = |lag: i64| yr[if lag >= 0 { lag as usize } else { (m as i64 + lag) as usize }].abs();

    let min_lag = signal.min_lag_frames();
    let max_lag = (signal.max_lag_frames() as i64).min(n as i64 - signal.chirp_start as i64 - sr / 10);
    if max_lag <= min_lag {
        return not_yet(0, 0.0, "sortie trop courte".to_owned());
    }
    let mut best = min_lag;
    let mut peak = -1.0;
    for lag in min_lag..=max_lag {
        let v = r(lag);
        if v > peak {
            peak = v;
            best = lag;
        }
    }
    if peak <= 0.0 {
        return not_yet(0, 0.0, "sortie muette".to_owned());
    }
    // Le balayage entier doit tenir dans la sortie examinee, sinon le pic peut encore changer : attendre plus de sortie.
    if best + signal.chirp_end() as i64 > n as i64 {
        return not_yet(best, 0.0, "balayage pas encore entierement sorti".to_owned());
    }

    let excl = (i64::from(o.exclusion_ms) * sr / 1000).max(1);
    let per_ln = signal.chirp_frames as f64 / (o.end_hz / o.start_hz).ln();
    let images: Vec<i64> = (2..=8)
        .map(|h| best - (per_ln * f64::from(h).ln()).round_ties_even() as i64)
        .collect();
    let mut second = 0.0;
    let mut second_lag = best;
    for lag in min_lag..=max_lag {
        if (lag - best).abs() <= excl || images.iter().any(|image| (lag - image).abs() <= excl) {
            continue;
        }
        let v = r(lag);
        if v > second {
            second = v;
            second_lag = lag;
        }
    }
    let ratio = if second <= 0.0 { f64::INFINITY } else { peak / second };
    let ratio_text = if ratio.is_infinite() {
        "∞".to_owned()
    } else {
        format!("{ratio:.1}")
    };
    if ratio < o.min_peak_ratio {
        return not_yet(
            best,
            ratio,
            format!("pic ambigu ({best} trames, {ratio_text} fois le suivant a {second_lag} trames)"),
        );
    }
    LatencyCalibrationResult {
        outcome: CalibrationOutcome::Found,
        latency_frames: best as i32,
        peak_ratio: ratio,
        note: format!(
            "balayage retrouve a {best} trames ({:.1} ms), pic {ratio_text} fois au-dessus du suivant",
            best as f64 * 1000.0 / sr as f64
        ),
    }
}
