#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CueDetectorOptions {
    pub silence_threshold_dbfs: f64,
    pub outro_drop_db: f64,
    pub max_outro_seconds: f64,
    pub min_outro_seconds: f64,
    pub fade_in_drop_db: f64,
    pub max_fade_in_seconds: f64,
    /// Duree de l'extrait « hook » propose (teasers, jingles de programmation).
    pub hook_seconds: f64,
}

impl Default for CueDetectorOptions {
    fn default() -> Self {
        CueDetectorOptions {
            silence_threshold_dbfs: -50.0,
            outro_drop_db: 9.0,
            max_outro_seconds: 15.0,
            min_outro_seconds: 0.5,
            fade_in_drop_db: 9.0,
            max_fade_in_seconds: 8.0,
            hook_seconds: 10.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CueDetection {
    pub cue_in_ms: i32,
    pub cue_out_ms: i32,
    pub segue_ms: Option<i32>,
    pub outro_start_ms: Option<i32>,
    pub fade_in_end_ms: Option<i32>,
    pub silence_threshold_dbfs: f64,
    /// Hook propose : fenetre de `hook_seconds` la plus energique du titre (RMS 1 s), hors intro et outro ; `None` si le titre est trop court.
    pub hook_in_ms: Option<i32>,
    pub hook_out_ms: Option<i32>,
}

/// Duree d'un bloc d'analyse.
const BLOCK_MS: i32 = 1000 / 100;
/// Fenetre du RMS glissant, en blocs (1 s).
const RMS_WINDOW: usize = 100;

/// Detection des points de montage par analyse de niveau, en flux, par blocs de 10 ms :
///  - cue-in  : premier bloc dont le pic depasse le seuil de silence ;
///  - cue-out : fin du dernier bloc au-dessus du seuil ;
///  - outro / segue : dernier instant ou le niveau RMS (fenetre 1 s) reste a moins de `outro_drop_db` sous le
///    niveau RMS de croisiere du titre ; borne a `max_outro_seconds` avant le cue-out. Le segue = debut d'outro ;
///  - fade-in : premier instant ou le RMS 1 s atteint le niveau de croisiere - `fade_in_drop_db` (`None` si immediat).
///
/// L'intro (ramp) n'est pas detectable par le niveau seul : elle reste a saisir dans l'editeur de cue.
pub struct CueDetector {
    channels: usize,
    options: CueDetectorOptions,
    block_frames: usize,
    block_peaks: Vec<f32>,
    /// Moyenne des carres par bloc.
    block_mean_squares: Vec<f64>,
    current_peak: f32,
    current_sum: f64,
    current_fill: usize,
}

impl CueDetector {
    pub fn new(sample_rate: u32, channels: usize, options: CueDetectorOptions) -> Self {
        CueDetector {
            channels,
            options,
            block_frames: (sample_rate as usize / 100).max(1),
            block_peaks: Vec::new(),
            block_mean_squares: Vec::new(),
            current_peak: 0.0,
            current_sum: 0.0,
            current_fill: 0,
        }
    }

    pub fn process(&mut self, interleaved: &[f32], frames: usize) {
        for frame in interleaved[..frames * self.channels].chunks_exact(self.channels) {
            let mut mono = 0f64;
            for v in frame {
                let a = v.abs();
                if a > self.current_peak {
                    self.current_peak = a;
                }
                mono += f64::from(*v);
            }
            mono /= self.channels as f64;
            self.current_sum += mono * mono;
            self.current_fill += 1;
            if self.current_fill == self.block_frames {
                self.flush();
            }
        }
    }

    fn flush(&mut self) {
        self.block_peaks.push(self.current_peak);
        self.block_mean_squares.push(self.current_sum / self.block_frames as f64);
        self.current_peak = 0.0;
        self.current_sum = 0.0;
        self.current_fill = 0;
    }

    /// Termine le bloc en cours et rend les points trouves.
    pub fn result(&mut self) -> CueDetection {
        if self.current_fill > 0 {
            self.flush();
        }
        let options = &self.options;
        let nothing = CueDetection {
            silence_threshold_dbfs: options.silence_threshold_dbfs,
            ..CueDetection::default()
        };
        let threshold = 10f64.powf(options.silence_threshold_dbfs / 20.0) as f32;
        let bounds = (
            self.block_peaks.iter().position(|&p| p >= threshold),
            self.block_peaks.iter().rposition(|&p| p >= threshold),
        );
        let (Some(first), Some(last)) = bounds else {
            return CueDetection {
                cue_out_ms: self.block_peaks.len() as i32 * BLOCK_MS,
                ..nothing
            };
        };

        let cue_in = first as i32 * BLOCK_MS;
        let cue_out = (last as i32 + 1) * BLOCK_MS;

        // RMS glissant 1 s (100 blocs) sur la zone utile.
        let mut acc = 0f64;
        let mut rms_db = Vec::with_capacity(self.block_mean_squares.len());
        for (i, mean_square) in self.block_mean_squares.iter().enumerate() {
            acc += mean_square;
            if i >= RMS_WINDOW {
                acc -= self.block_mean_squares[i - RMS_WINDOW];
            }
            let len = (i + 1).min(RMS_WINDOW) as f64;
            rms_db.push(if acc / len <= 1e-12 { -120.0 } else { 10.0 * (acc / len).log10() });
        }

        // Niveau de croisiere : mediane du RMS entre cue-in et cue-out.
        let mut body = rms_db[first..=last].to_vec();
        body.sort_by(f64::total_cmp);
        let cruise = body[body.len() / 2];

        // Outro : dernier bloc dont le RMS 1 s est >= cruise - outro_drop_db.
        let mut last_loud = last;
        while last_loud > first && rms_db[last_loud] < cruise - options.outro_drop_db {
            last_loud -= 1;
        }
        let outro_seconds = f64::from((last - last_loud) as i32 * BLOCK_MS) / 1000.0;
        let outro_start = (outro_seconds >= options.min_outro_seconds).then(|| {
            let bounded = outro_seconds.min(options.max_outro_seconds);
            cue_out - (bounded * 1000.0).round_ties_even() as i32
        });

        // Fade-in : premier bloc ou le RMS 1 s atteint cruise - fade_in_drop_db (seulement si ce n'est pas quasi immediat).
        let mut first_loud = first;
        while first_loud < last && rms_db[first_loud] < cruise - options.fade_in_drop_db {
            first_loud += 1;
        }
        let fade_seconds = f64::from((first_loud - first) as i32 * BLOCK_MS) / 1000.0;
        let fade_in_end = (fade_seconds >= 1.0 && fade_seconds <= options.max_fade_in_seconds).then_some(first_loud as i32 * BLOCK_MS);

        let zone_end = outro_start.map_or(last as i32, |outro| outro / BLOCK_MS);
        let hook_in = self.find_hook(&rms_db, first_loud as i32, zone_end);
        CueDetection {
            cue_in_ms: cue_in,
            cue_out_ms: cue_out,
            segue_ms: outro_start,
            outro_start_ms: outro_start,
            fade_in_end_ms: fade_in_end,
            hook_in_ms: hook_in,
            hook_out_ms: hook_in.map(|start| cue_out.min(start + (options.hook_seconds * 1000.0) as i32)),
            ..nothing
        }
    }

    /// Hook : fenetre glissante de `hook_seconds` la plus forte (somme des RMS 1 s), entre le fade-in et l'outro ;
    /// un titre plus court que 3 fenetres ne propose rien (l'extrait serait le titre entier).
    fn find_hook(&self, rms_db: &[f64], zone_start: i32, zone_end: i32) -> Option<i32> {
        let blocks = (self.options.hook_seconds * 1000.0 / f64::from(BLOCK_MS)).round_ties_even() as i32;
        if blocks <= 0 || zone_end - zone_start < blocks * 3 {
            return None;
        }
        let (mut best, mut sum) = (f64::NEG_INFINITY, 0f64);
        let mut best_start = zone_start;
        for i in zone_start..zone_end {
            sum += rms_db[i as usize];
            if i - zone_start >= blocks {
                sum -= rms_db[(i - blocks) as usize];
            }
            if i - zone_start >= blocks - 1 && sum > best {
                best = sum;
                best_start = i - blocks + 1;
            }
        }
        // Alignement sur la seconde : un depart de hook en plein milieu d'une mesure sonne rarement bien ; l'operateur affine.
        Some(best_start * BLOCK_MS / 1000 * 1000)
    }
}
