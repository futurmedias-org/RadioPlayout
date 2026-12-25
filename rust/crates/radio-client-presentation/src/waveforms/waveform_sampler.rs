//! Mathematiques du rendu de forme d'onde : reduction (maximum par pixel quand on est dezoome), courbe lisse (Catmull-Rom quand on est zoome au-dela de la
//! resolution des donnees), corps lisse, normalisation au pic du fichier, pas de graduation. La base stocke un pic par colonne de `ms_per_column`
//! millisecondes (octet 0..255, racine carree de l'amplitude) : tout ceci n'est qu'une presentation de ces octets.

/// Largeur de la moyenne glissante qui donne le corps de l'onde, en pixels ; impaire.
pub const BODY_WINDOW: usize = 5;
/// Hauteur du corps par rapport a l'enveloppe lissee.
pub const BODY_SCALE: f64 = 0.65;
/// Pas de graduation possibles, en millisecondes : de 0,1 s a 1 h.
pub const TICK_STEPS: [i32; 12] = [
    100, 500, 1000, 5000, 10_000, 30_000, 60_000, 120_000, 300_000, 600_000, 1_800_000, 3_600_000,
];
/// Espace libre minimal entre deux etiquettes de la regle, en pixels.
pub const TICK_LABEL_GAP: f64 = 18.0;
/// En dessous, une colonne est du silence : hauteur nulle, jamais relevee.
pub const OVERVIEW_SILENCE_DB: f64 = -50.0;
/// Hauteur minimale d'un son audible.
pub const OVERVIEW_FLOOR: f64 = 0.1;

const OVERVIEW_GAMMA: f64 = 1.4;
const OVERVIEW_CREST: f64 = 0.65;
const OVERVIEW_LOCAL_CONTRAST: f64 = 2.0;

/// Amplitudes 0..1 par colonne de pixel.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Columns {
    pub envelope: Vec<f64>,
    pub body: Vec<f64>,
    /// La vue est plus fine que les donnees.
    pub interpolated: bool,
}

impl Columns {
    pub fn count(&self) -> usize {
        self.envelope.len()
    }

    fn silent(columns: usize) -> Self {
        Self {
            envelope: vec![0.0; columns],
            body: vec![0.0; columns],
            interpolated: false,
        }
    }
}

/// Pic du fichier ; 0 pour un fichier vide ou silencieux.
pub fn file_peak(peaks: &[u8]) -> u8 {
    peaks.iter().copied().max().unwrap_or(0)
}

/// Facteur d'affichage : en vue normalisee, le pic du fichier occupe toute la hauteur. Calcule sur tout le fichier : le zoom ne change pas l'echelle.
pub fn display_scale(file_peak: u8, normalize: bool) -> f64 {
    if normalize && file_peak > 0 {
        255.0 / f64::from(file_peak)
    } else {
        1.0
    }
}

/// Colonnes de donnees que couvre un pixel, dans les limites du fichier.
fn covered(start_ms: f64, ms_per_px: f64, ms_per_column: f64, length: usize) -> Option<std::ops::Range<usize>> {
    let first = (start_ms / ms_per_column).floor() as i64;
    let last = (first + 1).max(((start_ms + ms_per_px) / ms_per_column).ceil() as i64);
    let length = length as i64;
    (last > 0 && first < length).then(|| first.max(0) as usize..last.min(length) as usize)
}

/// Echantillonne la fenetre demandee sur `columns` pixels. Dezoome : maximum des colonnes couvertes, aucune crete perdue. Zoome : Catmull-Rom entre les
/// centres des colonnes de donnees.
pub fn sample(peaks: &[u8], ms_per_column: i32, view_start_ms: f64, view_length_ms: f64, columns: usize, display_scale: f64) -> Columns {
    if columns == 0 || peaks.is_empty() || ms_per_column <= 0 || view_length_ms.is_nan() || view_length_ms <= 0.0 {
        return Columns::silent(columns);
    }
    let ms_per_column = f64::from(ms_per_column);
    let ms_per_px = view_length_ms / columns as f64;
    let interpolated = ms_per_px < ms_per_column;
    let k = display_scale / 255.0;
    let envelope: Vec<f64> = (0..columns)
        .map(|x| {
            if interpolated {
                let t = view_start_ms + (x as f64 + 0.5) * ms_per_px;
                // Les donnees sont posees au centre de leur colonne.
                let u = t / ms_per_column - 0.5;
                let i = u.floor();
                let at = |step: i64| value_at(peaks, i as i64 + step);
                (catmull_rom(at(-1), at(0), at(1), at(2), u - i) * k).clamp(0.0, 1.0)
            } else {
                let covered = covered(view_start_ms + x as f64 * ms_per_px, ms_per_px, ms_per_column, peaks.len());
                covered.map_or(0.0, |range| (f64::from(file_peak(&peaks[range])) * k).min(1.0))
            }
        })
        .collect();
    let body = body(&envelope);
    Columns {
        envelope,
        body,
        interpolated,
    }
}

/// Vue d'ensemble d'un morceau (deck). Une musique limitee touche son plafond presque partout, et [`sample`] dessine alors un bloc plein ; ici chaque pixel
/// prend l'energie de ses colonnes, l'ecart aux voisins est amplifie, puis l'echelle est etiree sur la dynamique du morceau. La hauteur ne dit plus le
/// niveau absolu.
pub fn overview(peaks: &[u8], ms_per_column: i32, view_start_ms: f64, view_length_ms: f64, columns: usize, display_scale: f64) -> Columns {
    let is_fine = view_length_ms / columns as f64 >= f64::from(ms_per_column);
    if columns == 0 || peaks.is_empty() || ms_per_column <= 0 || !is_fine {
        return sample(peaks, ms_per_column, view_start_ms, view_length_ms, columns, display_scale);
    }
    let ms_per_px = view_length_ms / columns as f64;
    // Energie et crete de chaque pixel audible, en dB.
    let levels: Vec<Option<(f64, f64)>> = (0..columns)
        .map(|x| {
            let range = covered(
                view_start_ms + x as f64 * ms_per_px,
                ms_per_px,
                f64::from(ms_per_column),
                peaks.len(),
            )?;
            let covered = &peaks[range];
            let peak = file_peak(covered);
            if peak == 0 {
                return None;
            }
            let mut energy = 0.0;
            for p in covered {
                let v = f64::from(*p) / 255.0;
                let amplitude = v * v;
                energy += amplitude * amplitude;
            }
            let level = 10.0 * (energy / covered.len() as f64).log10();
            let top = 40.0 * (f64::from(peak) / 255.0).log10();
            (level > OVERVIEW_SILENCE_DB).then_some((level, top))
        })
        .collect();

    // Contraste local : l'ecart a la moyenne des voisins audibles, sur une largeur qui suit celle de la vue.
    let radius = (columns / 150).max(2);
    let lifted: Vec<Option<(f64, f64)>> = levels
        .iter()
        .enumerate()
        .map(|(x, level)| {
            let (level, top) = (*level)?;
            let (mut sum, mut n) = (0.0, 0);
            for (near, _) in levels[x.saturating_sub(radius)..=(x + radius).min(columns - 1)].iter().flatten() {
                sum += near;
                n += 1;
            }
            let body = level + OVERVIEW_LOCAL_CONTRAST * (level - sum / f64::from(n));
            Some((body, body + OVERVIEW_CREST * (top - level).max(0.0)))
        })
        .collect();
    let mut bodies: Vec<f64> = lifted.iter().flatten().map(|(body, _)| *body).collect();
    let mut envelopes: Vec<f64> = lifted.iter().flatten().map(|(_, envelope)| *envelope).collect();
    if bodies.is_empty() {
        return Columns::silent(columns);
    }
    bodies.sort_by(f64::total_cmp);
    envelopes.sort_by(f64::total_cmp);
    let low = bodies[(0.02 * (bodies.len() - 1) as f64) as usize] - 1.0;
    let high = (low + 3.0).max(envelopes[(0.999 * (envelopes.len() - 1) as f64) as usize]);
    let height = |db: f64| OVERVIEW_FLOOR + (1.0 - OVERVIEW_FLOOR) * ((db - low) / (high - low)).clamp(0.0, 1.0).powf(OVERVIEW_GAMMA);
    let mut result = Columns::silent(columns);
    for (x, lifted) in lifted.into_iter().enumerate() {
        if let Some((body, envelope)) = lifted {
            result.envelope[x] = height(envelope);
            result.body[x] = result.envelope[x].min(height(body));
        }
    }
    result
}

/// Bord repete au debut, silence au-dela de la fin du fichier.
fn value_at(peaks: &[u8], i: i64) -> f64 {
    let at = usize::try_from(i).unwrap_or(0);
    peaks.get(at).copied().map_or(0.0, f64::from)
}

/// Spline de Catmull-Rom entre `p1` et `p2`, `t` dans [0, 1].
pub fn catmull_rom(p0: f64, p1: f64, p2: f64, p3: f64, t: f64) -> f64 {
    let (t2, t3) = (t * t, t * t * t);
    0.5 * (2.0 * p1 + (-p0 + p2) * t + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2 + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

/// Corps : moyenne glissante de l'enveloppe, jamais au-dessus d'elle.
pub fn body(envelope: &[f64]) -> Vec<f64> {
    let half = BODY_WINDOW / 2;
    let last = envelope.len().saturating_sub(1);
    (0..envelope.len())
        .map(|x| {
            let near = &envelope[x.saturating_sub(half)..=(x + half).min(last)];
            let mut sum = 0.0;
            for value in near {
                sum += value;
            }
            envelope[x].min(sum / near.len() as f64 * BODY_SCALE)
        })
        .collect()
}

/// Pas majeur (etiquette) et mineur (trait fin) : le plus petit pas dont les etiquettes ne se chevauchent pas.
pub fn choose_tick_step(view_length_ms: f64, width_px: f64, label_width_px: f64) -> (i32, i32) {
    let need = label_width_px + TICK_LABEL_GAP;
    let fits = |step: &i32| width_px * f64::from(*step) / view_length_ms.max(1.0) >= need;
    let major = TICK_STEPS.into_iter().find(fits).unwrap_or(TICK_STEPS[TICK_STEPS.len() - 1]);
    (major, minor_of(major))
}

/// Subdivision d'un pas majeur : 5 traits par etiquette (4 pour 1 min, 3 pour 30 s).
pub fn minor_of(major: i32) -> i32 {
    match major {
        100 => 50,
        500 => 100,
        30_000 => 10_000,
        60_000 => 15_000,
        120_000 => 30_000,
        1_800_000 => 600_000,
        3_600_000 => 900_000,
        _ => major / 5,
    }
}

/// Etiquette de graduation : « m:ss », avec le dixieme quand le pas est inferieur a la seconde.
pub fn format_tick(ms: i32, major: i32) -> String {
    let ms = ms.max(0);
    let (m, s, tenth) = (ms / 60_000, ms / 1000 % 60, ms % 1000 / 100);
    if major < 1000 {
        format!("{m}:{s:02}.{tenth}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Largeur deja jouee dans une vue, en pixels.
pub fn played_width(playhead_ms: i32, view_start_ms: i32, view_length_ms: i32, width_px: f64) -> f64 {
    if view_length_ms <= 0 || width_px <= 0.0 {
        return 0.0;
    }
    let f = (f64::from(playhead_ms) - f64::from(view_start_ms)) / f64::from(view_length_ms);
    f.clamp(0.0, 1.0) * width_px
}
