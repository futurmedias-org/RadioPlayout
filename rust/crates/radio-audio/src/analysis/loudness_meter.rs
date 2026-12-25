use std::f64::consts::PI;
use std::sync::OnceLock;

use super::audio_analyzer::round;
use crate::time_span::TimeSpan;

/// Coefficients de la fenetre d'interpolation du true peak : phases, prises par phase.
const TP_PHASES: usize = 4;
const TP_TAPS: usize = 12;

/// Mesure EBU R128 / ITU-R BS.1770-4 : loudness integree (gating absolu -70 LUFS, relatif -10 LU),
/// loudness range (LRA, fenetres 3 s, gating relatif -20 LU), pic echantillon et true peak (sur-echantillonnage x4).
/// Traitement en flux : appeler [`process`](Self::process) par blocs, puis lire les resultats.
/// Hors chemin temps reel (scan) : les allocations sont libres.
pub struct LoudnessMeter {
    rate: u32,
    channels: Vec<ChannelState>,

    // Blocs de 400 ms, pas de 100 ms (recouvrement 75 %).
    hop_frames: usize,
    hop_fill: usize,
    /// Energie moyenne (toutes voies ponderees) de chaque hop de 100 ms.
    hop_energies: Vec<f64>,

    sample_peak: f64,
    true_peak: f64,
    frames: i64,
}

struct ChannelState {
    shelf: Biquad,
    high_pass: Biquad,
    /// Somme des carres du hop courant.
    hop_sum_squares: f64,
    // True peak : sur-echantillonnage x4 par interpolation FIR (12 taps par phase, fenetre de Hann).
    history: [f32; TP_TAPS],
}

impl LoudnessMeter {
    /// 1 a 5 canaux.
    pub fn new(sample_rate: u32, channels: usize) -> Self {
        assert!((1..=5).contains(&channels), "1 a 5 canaux");
        let (shelf, high_pass) = k_weighting(sample_rate);
        LoudnessMeter {
            rate: sample_rate,
            channels: (0..channels)
                .map(|_| ChannelState {
                    shelf: shelf.clone(),
                    high_pass: high_pass.clone(),
                    hop_sum_squares: 0.0,
                    history: [0.0; TP_TAPS],
                })
                .collect(),
            hop_frames: (sample_rate as usize / 10).max(1),
            hop_fill: 0,
            hop_energies: Vec::new(),
            sample_peak: 0.0,
            true_peak: 0.0,
            frames: 0,
        }
    }

    pub fn frames(&self) -> i64 {
        self.frames
    }

    pub fn duration(&self) -> TimeSpan {
        TimeSpan::from_secs_f64(self.frames as f64 / f64::from(self.rate))
    }

    /// Traite un bloc interleave.
    pub fn process(&mut self, interleaved: &[f32], frames: usize) {
        let phases = phases();
        let ch = self.channels.len();
        for frame in interleaved[..frames * ch].chunks_exact(ch) {
            for (channel, &x) in self.channels.iter_mut().zip(frame) {
                let ax = f64::from(x).abs();
                if ax > self.sample_peak {
                    self.sample_peak = ax;
                }
                channel.true_peak_step(x, phases, &mut self.true_peak);

                let y = channel.high_pass.process(channel.shelf.process(f64::from(x)));
                channel.hop_sum_squares += y * y;
            }
            self.hop_fill += 1;
            if self.hop_fill == self.hop_frames {
                self.flush_hop();
            }
        }
        self.frames += frames as i64;
    }

    fn flush_hop(&mut self) {
        let mut e = 0.0;
        for (c, channel) in self.channels.iter_mut().enumerate() {
            let weight = if c >= 3 { 1.41 } else { 1.0 }; // Ls / Rs a +1.5 dB (5.0), LFE exclu en amont
            e += weight * channel.hop_sum_squares / self.hop_frames as f64;
            channel.hop_sum_squares = 0.0;
        }
        self.hop_energies.push(e);
        self.hop_fill = 0;
    }

    // ------------------------------------------------------------------
    // Resultats
    // ------------------------------------------------------------------

    /// Loudness integree en LUFS, ou -infini si tout est sous le gate absolu.
    pub fn integrated_lufs(&self) -> f64 {
        let mut blocks = self.block_energies(4, 1); // 400 ms = 4 hops
        const ABS_GATE: f64 = -70.0;
        blocks.retain(|&z| to_lufs(z) > ABS_GATE);
        if blocks.is_empty() {
            return f64::NEG_INFINITY;
        }
        let rel_gate = to_lufs(average(&blocks)) - 10.0;
        blocks.retain(|&z| to_lufs(z) > rel_gate);
        if blocks.is_empty() {
            return f64::NEG_INFINITY;
        }
        to_lufs(average(&blocks))
    }

    /// Loudness range en LU (EBU Tech 3342).
    pub fn loudness_range_lu(&self) -> f64 {
        let mut windows = self.block_energies(30, 10); // fenetres 3 s, pas 1 s
        windows.retain(|&z| to_lufs(z) > -70.0);
        if windows.len() < 2 {
            return 0.0;
        }
        let rel_gate = to_lufs(average(&windows)) - 20.0;
        let mut gated: Vec<f64> = windows.into_iter().map(to_lufs).filter(|&l| l > rel_gate).collect();
        gated.sort_by(f64::total_cmp);
        if gated.len() < 2 {
            return 0.0;
        }
        percentile(&gated, 0.95) - percentile(&gated, 0.10)
    }

    pub fn sample_peak_dbfs(&self) -> f64 {
        peak_db(self.sample_peak)
    }

    pub fn true_peak_dbtp(&self) -> f64 {
        self.sample_peak_dbfs().max(peak_db(self.true_peak))
    }

    /// ReplayGain 2.0 : reference -18 LUFS.
    pub fn replay_gain_db(&self) -> f64 {
        let lufs = self.integrated_lufs();
        if lufs == f64::NEG_INFINITY { 0.0 } else { round(-18.0 - lufs) }
    }

    fn block_energies(&self, hops_per_block: usize, hop_step: usize) -> Vec<f64> {
        self.hop_energies
            .windows(hops_per_block)
            .step_by(hop_step)
            .map(|block| block.iter().fold(0.0, |sum, e| sum + e) / hops_per_block as f64)
            .collect()
    }
}

impl ChannelState {
    fn true_peak_step(&mut self, x: f32, phases: &[[f64; TP_TAPS]; TP_PHASES], true_peak: &mut f64) {
        self.history.copy_within(1.., 0);
        self.history[TP_TAPS - 1] = x;
        for taps in phases {
            let mut acc = 0f64;
            for (tap, h) in taps.iter().zip(&self.history) {
                acc += tap * f64::from(*h);
            }
            let a = acc.abs();
            if a > *true_peak {
                *true_peak = a;
            }
        }
    }
}

fn average(values: &[f64]) -> f64 {
    values.iter().fold(0.0, |sum, v| sum + v) / values.len() as f64
}

fn peak_db(peak: f64) -> f64 {
    if peak <= 0.0 { f64::NEG_INFINITY } else { 20.0 * peak.log10() }
}

fn to_lufs(mean_square: f64) -> f64 {
    if mean_square <= 0.0 {
        f64::NEG_INFINITY
    } else {
        -0.691 + 10.0 * mean_square.log10()
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    let idx = p * (sorted.len() - 1) as f64;
    let (lo, hi) = (idx.floor() as usize, idx.ceil() as usize);
    sorted[lo] + (sorted[hi] - sorted[lo]) * (idx - lo as f64)
}

// ------------------------------------------------------------------
// Filtres
// ------------------------------------------------------------------

/// Filtre K (pre-filtre en plateau, puis passe-haut) pour une frequence quelconque (derivation libebur128).
#[allow(clippy::excessive_precision)]
fn k_weighting(sample_rate: u32) -> (Biquad, Biquad) {
    let fs = f64::from(sample_rate);
    let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
    let k = (PI * f0 / fs).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Biquad::new(
        [
            (vh + vb * k / q + k * k) / a0,
            2.0 * (k * k - vh) / a0,
            (vh - vb * k / q + k * k) / a0,
        ],
        [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
    );

    let (f0, q) = (38.13547087602444, 0.5003270373238773);
    let k = (PI * f0 / fs).tan();
    let high_pass = Biquad::new(
        [1.0, -2.0, 1.0],
        [
            2.0 * (k * k - 1.0) / (1.0 + k / q + k * k),
            (1.0 - k / q + k * k) / (1.0 + k / q + k * k),
        ],
    );
    (shelf, high_pass)
}

fn phases() -> &'static [[f64; TP_TAPS]; TP_PHASES] {
    static PHASES: OnceLock<[[f64; TP_TAPS]; TP_PHASES]> = OnceLock::new();
    PHASES.get_or_init(|| {
        let mut phases = [[0.0; TP_TAPS]; TP_PHASES];
        for (p, h) in phases.iter_mut().enumerate() {
            let mut sum = 0.0;
            for (i, tap) in h.iter_mut().enumerate() {
                let t = i as f64 - (TP_TAPS - 1) as f64 / 2.0 - p as f64 / TP_PHASES as f64; // decalage fractionnaire (vers le passe)
                let sinc = if t == 0.0 { 1.0 } else { (PI * t).sin() / (PI * t) };
                let window = 0.5 * (1.0 - (2.0 * PI * (i as f64 + 0.5) / TP_TAPS as f64).cos());
                *tap = sinc * window;
                sum += *tap;
            }
            for tap in h.iter_mut() {
                *tap /= sum; // gain DC unitaire
            }
        }
        phases
    })
}

#[derive(Clone)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z1: f64,
    z2: f64,
}

impl Biquad {
    /// `a` : a1 et a2, a0 vaut 1.
    fn new(b: [f64; 3], a: [f64; 2]) -> Self {
        Biquad { b, a, z1: 0.0, z2: 0.0 }
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        // Forme directe II transposee
        let y = self.b[0] * x + self.z1;
        self.z1 = self.b[1] * x - self.a[0] * y + self.z2;
        self.z2 = self.b[2] * x - self.a[1] * y;
        y
    }
}
