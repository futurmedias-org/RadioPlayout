//! Mesure du retard d'un processeur (Stereo Tool) entre son entree et sa sortie, sans rien injecter dans le son : correlation des enveloppes
//! (pas de 32 echantillons, robuste a la compression, a l'ecretage et aux rotations de phase d'un traitement d'antenne) pour le retard grossier,
//! puis correlation de la forme d'onde autour de ce retard pour la precision a l'echantillon quand le traitement la conserve. Un passage
//! silencieux ou trop pauvre ne donne pas de mesure : on garde alors la derniere mesure connue.
//!
//! Depuis le complement ADR-0041 du 2026-10-03, ce n'est plus la mesure de reference : sur une musique tres reguliere (dance, 128 BPM) la
//! correlation a des pics presque egaux a chaque temps et le pic retenu saute d'un temps a l'autre (staging : 216, 23 159, 46 195 trames…). La
//! latence est calibree par un balayage au demarrage ([`latency_calibrator`](super::latency_calibrator)) ; cette mesure ne sert plus qu'au
//! diagnostic (verification periodique) et au secours quand la calibration a echoue deux fois.

use super::signal_router::LatencyWindow;

/// Resultat d'une mesure de latence sur la musique : retard en trames, confiance (correlation d'enveloppe), precision (echantillon ou enveloppe),
/// correlation de la forme d'onde au retard retenu.
#[derive(Debug, Clone, PartialEq)]
pub struct LatencyEstimate {
    pub latency_frames: i32,
    pub confidence: f64,
    pub sample_accurate: bool,
    pub note: String,
    pub waveform_correlation: f64,
}

impl LatencyEstimate {
    pub fn latency_ms(&self, sample_rate: u32) -> f64 {
        f64::from(self.latency_frames) * 1000.0 / f64::from(sample_rate)
    }
}

pub const HOP: usize = 32;
/// Correlation d'enveloppe minimale pour accepter une mesure.
pub const MIN_CONFIDENCE: f64 = 0.5;
/// Niveau RMS minimal (environ −54 dBFS) de l'entree comme de la sortie.
pub const MIN_RMS: f64 = 0.002;

pub fn estimate(window: &LatencyWindow) -> Option<LatencyEstimate> {
    let x = &window.input[..];
    let y = &window.output[..];
    let max_lag = window.max_lag - window.max_lag % HOP;
    let offset = window.max_lag - max_lag; // la fenetre d'entree commence max_lag trames avant : on l'aligne sur un multiple du pas
    let w = y.len() - y.len() % HOP;
    if w < 64 * HOP || rms(&y[..w]) < MIN_RMS || rms(x.get(offset..).unwrap_or_default()) < MIN_RMS {
        return None;
    }

    // Enveloppes : moyenne des valeurs absolues par pas de HOP.
    let envelope = |samples: &[f32]| -> Vec<f64> { samples.as_chunks::<HOP>().0.iter().map(|hop| mean_abs(hop)).collect() };
    let ey = envelope(&y[..w]);
    let ex = envelope(&x[offset..]);
    let (nx, ny) = (ex.len(), ey.len());

    // y[j] correspond a x[j + max_lag - L] ; pour L = c * HOP, ey[i] correspond a ex[i + max_lag/HOP - c].
    let lags = max_lag / HOP;
    let mean_y = ey.iter().sum::<f64>() / ny as f64;
    let var_y: f64 = ey.iter().map(|v| (v - mean_y) * (v - mean_y)).sum();
    if var_y <= 1e-18 {
        return None;
    }
    let corr: Vec<f64> = (0..=lags)
        .map(|c| {
            let start = lags - c;
            if start + ny > nx {
                return f64::MIN;
            }
            let ex = &ex[start..start + ny];
            let mean_x = ex.iter().sum::<f64>() / ny as f64;
            let (mut cov, mut var_x) = (0.0, 0.0);
            for (vx, vy) in ex.iter().zip(&ey) {
                let dx = vx - mean_x;
                cov += dx * (vy - mean_y);
                var_x += dx * dx;
            }
            if var_x <= 1e-18 { 0.0 } else { cov / (var_x * var_y).sqrt() }
        })
        .collect();
    let mut best = 0;
    for c in 1..=lags {
        if corr[c] > corr[best] {
            best = c;
        }
    }
    let peak = corr[best];
    if peak < MIN_CONFIDENCE {
        return None;
    }
    // Pic distinct : le meilleur retard hors voisinage (± 4 pas) doit etre nettement en dessous.
    let second = corr
        .iter()
        .enumerate()
        .filter(|(c, _)| c.abs_diff(best) > 4)
        .fold(f64::MIN, |second, (_, &v)| if v > second { v } else { second });
    if second != f64::MIN && peak - second < 0.02 {
        return None;
    }

    // Affinage a l'echantillon : correlation de la forme d'onde entre L0 - HOP et L0 + HOP, sur la partie la plus forte de la fenetre.
    let coarse = best * HOP;
    let seg = w.min(window.sample_rate as usize / 2);
    let seg_start = loudest_segment(&y[..w], seg);
    let mut best_abs = -1.0;
    let mut best_lag = coarse;
    for lag in coarse.saturating_sub(HOP)..=window.max_lag.min(coarse + HOP) {
        let xs = seg_start + window.max_lag - lag;
        let Some(xs) = x.get(xs..xs + seg) else { continue };
        let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
        for (&a, &b) in xs.iter().zip(&y[seg_start..seg_start + seg]) {
            let (a, b) = (f64::from(a), f64::from(b));
            sxy += a * b;
            sxx += a * a;
            syy += b * b;
        }
        let r = if sxx <= 0.0 || syy <= 0.0 {
            0.0
        } else {
            f64::abs(sxy) / f64::sqrt(sxx * syy)
        };
        if r > best_abs {
            best_abs = r;
            best_lag = lag;
        }
    }
    let sample_accurate = best_abs >= 0.5;
    Some(LatencyEstimate {
        latency_frames: if sample_accurate { best_lag } else { coarse } as i32,
        confidence: peak,
        sample_accurate,
        note: if sample_accurate {
            format!("forme d'onde (r = {best_abs:.2}), enveloppe {peak:.2}")
        } else {
            format!("enveloppe seule ({peak:.2}, ± {} échantillons)", HOP / 2)
        },
        waveform_correlation: best_abs.max(0.0),
    })
}

fn mean_abs(samples: &[f32]) -> f64 {
    samples.iter().map(|v| f64::from(v.abs())).sum::<f64>() / samples.len() as f64
}

fn rms(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|&v| f64::from(v) * f64::from(v)).sum::<f64>() / samples.len() as f64).sqrt()
}

fn loudest_segment(y: &[f32], seg: usize) -> usize {
    if seg >= y.len() {
        return 0;
    }
    let mut best = 0;
    let mut best_energy = -1.0;
    for start in (0..=y.len() - seg).step_by(HOP.max(seg / 4)) {
        let energy: f64 = y[start..start + seg].iter().step_by(8).map(|&v| f64::from(v) * f64::from(v)).sum();
        if energy > best_energy {
            best_energy = energy;
            best = start;
        }
    }
    best
}
