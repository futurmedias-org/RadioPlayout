//! Hauteurs d'une forme d'onde (`WaveformSampler.cs`) : une par colonne de pixels, depuis les pics du media (un octet par tranche de quelques
//! millisecondes, en racine carree de l'amplitude).

/// Enveloppe des pics et corps lisse, de 0 a 1.
#[derive(Debug, Default)]
pub struct Columns {
    pub envelope: Vec<f64>,
    pub body: Vec<f64>,
}

impl Columns {
    fn silent(count: usize) -> Self {
        Self {
            envelope: vec![0.0; count],
            body: vec![0.0; count],
        }
    }
}

/// Partie visible du media.
#[derive(Debug, Clone, Copy)]
pub struct View {
    pub start_ms: f64,
    pub length_ms: f64,
    /// Largeur, en pixels de l'ecran.
    pub columns: usize,
}

/// Facteur d'affichage : en vue normalisee, le pic du fichier entier occupe toute la hauteur, quel que soit le zoom.
pub fn display_scale(peaks: &[u8], normalize: bool) -> f64 {
    match peaks.iter().max() {
        Some(&peak) if normalize && peak > 0 => 255.0 / f64::from(peak),
        _ => 1.0,
    }
}

/// Tranches que couvre une colonne de pixels, bornees au media ; vide hors de lui.
fn covered(peaks: &[u8], ms_per_peak: f64, from_ms: f64, to_ms: f64) -> &[u8] {
    let first = (from_ms / ms_per_peak).floor() as i64;
    let end = ((to_ms / ms_per_peak).ceil() as i64).max(first.saturating_add(1));
    let bound = |index: i64| usize::try_from(index).unwrap_or(0).min(peaks.len());
    &peaks[bound(first)..bound(end)]
}

/// Dezoome, le maximum des tranches de chaque colonne ; zoome au-dela des donnees, une courbe de Catmull-Rom entre leurs centres.
pub fn sample(peaks: &[u8], ms_per_peak: i64, view: View, scale: f64) -> Columns {
    let View {
        start_ms,
        length_ms,
        columns,
    } = view;
    if peaks.is_empty() || ms_per_peak <= 0 || length_ms <= 0.0 {
        return Columns::silent(columns);
    }
    let ms_per_peak = ms_per_peak as f64;
    let ms_per_pixel = length_ms / columns as f64;
    let factor = scale / 255.0;
    let envelope: Vec<f64> = (0..columns)
        .map(|x| {
            if ms_per_pixel < ms_per_peak {
                let place = (start_ms + (x as f64 + 0.5) * ms_per_pixel) / ms_per_peak - 0.5;
                let index = place.floor();
                let around = [-1.0, 0.0, 1.0, 2.0].map(|offset| peak_at(peaks, index + offset));
                (catmull_rom(around, place - index) * factor).clamp(0.0, 1.0)
            } else {
                let from = start_ms + x as f64 * ms_per_pixel;
                let peak = covered(peaks, ms_per_peak, from, from + ms_per_pixel).iter().max();
                (peak.map_or(0.0, |&peak| f64::from(peak)) * factor).min(1.0)
            }
        })
        .collect();
    let body = body(&envelope);
    Columns { envelope, body }
}

/// Pic d'une tranche : le premier repete avant le debut, le silence apres la fin.
fn peak_at(peaks: &[u8], index: f64) -> f64 {
    let index = if index < 0.0 { 0 } else { index as usize };
    peaks.get(index).map_or(0.0, |&peak| f64::from(peak))
}

fn catmull_rom([p0, p1, p2, p3]: [f64; 4], t: f64) -> f64 {
    let (t2, t3) = (t * t, t * t * t);
    0.5 * (2.0 * p1 + (-p0 + p2) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2 + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

/// Moyenne glissante de l'enveloppe, attenuee, jamais au-dessus d'elle.
fn body(envelope: &[f64]) -> Vec<f64> {
    const HALF_WINDOW: usize = 2;
    const SCALE: f64 = 0.65;
    let average = |x: usize| {
        let near = &envelope[x.saturating_sub(HALF_WINDOW)..(x + HALF_WINDOW + 1).min(envelope.len())];
        near.iter().sum::<f64>() / near.len() as f64
    };
    envelope.iter().enumerate().map(|(x, &top)| top.min(average(x) * SCALE)).collect()
}

/// Vue d'ensemble d'un morceau : l'energie de chaque colonne en dB, son ecart aux voisines amplifie, etiree sur la dynamique du morceau. Une
/// musique limitee ne dessine donc pas un bloc plein. Plus fine que les donnees, c'est `sample`.
pub fn overview(peaks: &[u8], ms_per_peak: i64, view: View, scale: f64) -> Columns {
    /// En dessous, en dB, une colonne est du silence.
    const SILENCE: f64 = -50.0;
    const FLOOR: f64 = 0.1;
    const GAMMA: f64 = 1.4;
    const CREST: f64 = 0.65;
    const LOCAL_CONTRAST: f64 = 2.0;
    let View {
        start_ms,
        length_ms,
        columns,
    } = view;
    if columns == 0 || peaks.is_empty() || ms_per_peak <= 0 || length_ms <= 0.0 || length_ms / (columns as f64) < ms_per_peak as f64 {
        return sample(peaks, ms_per_peak, view, scale);
    }
    let ms_per_pixel = length_ms / columns as f64;
    // Energie et crete de chaque colonne audible, en dB.
    let levels: Vec<Option<(f64, f64)>> = (0..columns)
        .map(|x| {
            let from = start_ms + x as f64 * ms_per_pixel;
            let slices = covered(peaks, ms_per_peak as f64, from, from + ms_per_pixel);
            let peak = slices.iter().max().filter(|peak| **peak > 0)?;
            let mut energy = 0.0;
            for &slice in slices {
                let root = f64::from(slice) / 255.0;
                let amplitude = root * root;
                energy += amplitude * amplitude;
            }
            let level = 10.0 * (energy / slices.len() as f64).log10();
            (level > SILENCE).then(|| (level, 40.0 * (f64::from(*peak) / 255.0).log10()))
        })
        .collect();

    let radius = (columns / 150).max(2);
    let relief: Vec<Option<(f64, f64)>> = levels
        .iter()
        .enumerate()
        .map(|(x, own)| {
            let (level, top) = (*own)?;
            let (mut sum, mut count) = (0.0, 0);
            for (near, _) in levels[x.saturating_sub(radius)..(x + radius + 1).min(columns)].iter().flatten() {
                sum += near;
                count += 1;
            }
            let body = level + LOCAL_CONTRAST * (level - sum / f64::from(count));
            Some((body + CREST * (top - level).max(0.0), body))
        })
        .collect();

    let sorted = |pick: fn(&(f64, f64)) -> f64| {
        let mut values: Vec<f64> = relief.iter().flatten().map(pick).collect();
        values.sort_by(f64::total_cmp);
        values
    };
    let (envelopes, bodies) = (sorted(|(envelope, _)| *envelope), sorted(|(_, body)| *body));
    let quantile = |values: &[f64], part: f64| values.get((part * values.len().saturating_sub(1) as f64) as usize).copied();
    let (Some(low), Some(high)) = (quantile(&bodies, 0.02), quantile(&envelopes, 0.999)) else {
        return Columns::silent(columns);
    };
    let low = low - 1.0;
    let high = high.max(low + 3.0);
    let height = |db: f64| FLOOR + (1.0 - FLOOR) * ((db - low) / (high - low)).clamp(0.0, 1.0).powf(GAMMA);
    let (envelope, body) = relief
        .iter()
        .map(|column| {
            column.map_or((0.0, 0.0), |(envelope, body)| {
                let envelope = height(envelope);
                (envelope, height(body).min(envelope))
            })
        })
        .unzip();
    Columns { envelope, body }
}

/// Pas majeur et mineur de la regle, en ms : le plus petit dont les etiquettes ne se touchent pas.
pub fn tick_step(length_ms: f64, width: f64, label_width: f64) -> (i64, i64) {
    const LABEL_GAP: f64 = 18.0;
    const STEPS: [(i64, i64); 12] = [
        (100, 50),
        (500, 100),
        (1000, 200),
        (5000, 1000),
        (10_000, 2000),
        (30_000, 10_000),
        (60_000, 15_000),
        (120_000, 30_000),
        (300_000, 60_000),
        (600_000, 120_000),
        (1_800_000, 600_000),
        (3_600_000, 900_000),
    ];
    let fits = |(major, _): &&(i64, i64)| width * *major as f64 / length_ms.max(1.0) >= label_width + LABEL_GAP;
    *STEPS.iter().find(fits).unwrap_or(&STEPS[STEPS.len() - 1])
}

/// Etiquette d'une graduation : « 1:05 », avec le dixieme quand le pas est sous la seconde.
pub fn tick_label(ms: i64, major: i64) -> String {
    let ms = ms.max(0);
    let (minutes, seconds, tenth) = (ms / 60_000, ms / 1000 % 60, ms % 1000 / 100);
    if major < 1000 {
        format!("{minutes}:{seconds:02}.{tenth}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(start_ms: f64, length_ms: f64, columns: usize) -> View {
        View {
            start_ms,
            length_ms,
            columns,
        }
    }

    #[test]
    fn zoomed_out_columns_keep_every_peak() {
        let mut peaks = [10u8; 100];
        peaks[37] = 255;
        let columns = sample(&peaks, 20, view(0.0, 2000.0, 10), 1.0);
        assert_eq!(columns.envelope[3], 1.0);
        assert!(columns.envelope[4] < 0.05);
        assert!(columns.body.iter().zip(&columns.envelope).all(|(body, top)| body <= top));
    }

    #[test]
    fn a_window_outside_the_media_is_silent() {
        let peaks = [200u8; 10];
        assert_eq!(sample(&peaks, 20, view(5000.0, 1000.0, 4), 1.0).envelope, [0.0; 4]);
        assert_eq!(sample(&peaks, 20, view(-5000.0, 1000.0, 4), 1.0).envelope, [0.0; 4]);
        assert_eq!(overview(&[0; 100], 20, view(0.0, 2000.0, 4), 1.0).envelope, [0.0; 4]);
        assert!(sample(&peaks, 20, view(0.0, 100.0, 0), 1.0).envelope.is_empty());
    }

    #[test]
    fn ruler_labels_never_touch() {
        assert_eq!(tick_step(30_000.0, 600.0, 45.0), (5000, 1000));
        assert_eq!(tick_step(1e9, 10.0, 45.0), (3_600_000, 900_000));
        assert_eq!(tick_label(65_300, 500), "1:05.3");
        assert_eq!(tick_label(65_300, 1000), "1:05");
    }
}
