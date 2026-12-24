/// Forme d'onde compacte : un pic (0..255) par colonne, a resolution fixe en ms.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Waveform {
    pub duration_ms: i32,
    pub ms_per_column: i32,
    pub peaks: Vec<u8>,
}

impl Waveform {
    pub fn columns(&self) -> usize {
        self.peaks.len()
    }

    /// Reduit a au plus `max_columns` colonnes (max des colonnes fusionnees).
    pub fn reduce(&self, max_columns: usize) -> Waveform {
        if self.peaks.len() <= max_columns || max_columns == 0 {
            return self.clone();
        }
        let factor = self.peaks.len().div_ceil(max_columns);
        Waveform {
            duration_ms: self.duration_ms,
            ms_per_column: self.ms_per_column * factor as i32,
            peaks: self.peaks.chunks(factor).map(|c| c.iter().copied().max().unwrap_or(0)).collect(),
        }
    }

    /// Pic normalise (0..1) a un instant donne.
    pub fn peak_at(&self, ms: i32) -> f32 {
        if self.peaks.is_empty() {
            return 0.0;
        }
        let i = (ms / self.ms_per_column).clamp(0, self.peaks.len() as i32 - 1);
        f32::from(self.peaks[i as usize]) / 255.0
    }
}

/// Construit la forme d'onde en flux pendant le scan : pic absolu toutes les `ms_per_column` ms
/// (20 ms par defaut, soit 50 colonnes par seconde, 15 000 colonnes pour 5 minutes, 15 Ko en base).
/// Echelle : racine carree de l'amplitude, pour que les passages doux restent visibles.
pub struct WaveformBuilder {
    sample_rate: u32,
    channels: usize,
    ms_per_column: i32,
    frames_per_column: usize,
    peaks: Vec<u8>,
    current: f32,
    fill: usize,
    frames: i64,
}

impl WaveformBuilder {
    pub const DEFAULT_MS_PER_COLUMN: i32 = 20;

    pub fn new(sample_rate: u32, channels: usize) -> Self {
        Self::with_resolution(sample_rate, channels, Self::DEFAULT_MS_PER_COLUMN)
    }

    pub fn with_resolution(sample_rate: u32, channels: usize, ms_per_column: i32) -> Self {
        let frames = i64::from(sample_rate) * i64::from(ms_per_column) / 1000;
        WaveformBuilder {
            sample_rate,
            channels,
            ms_per_column,
            frames_per_column: frames.max(1) as usize,
            peaks: Vec::new(),
            current: 0.0,
            fill: 0,
            frames: 0,
        }
    }

    pub fn ms_per_column(&self) -> i32 {
        self.ms_per_column
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn process(&mut self, interleaved: &[f32], frames: usize) {
        for frame in interleaved[..frames * self.channels].chunks_exact(self.channels) {
            for v in frame {
                let v = v.abs();
                if v > self.current {
                    self.current = v;
                }
            }
            self.fill += 1;
            if self.fill == self.frames_per_column {
                self.flush();
            }
        }
        self.frames += frames as i64;
    }

    fn flush(&mut self) {
        self.peaks.push(Self::encode(self.current));
        self.current = 0.0;
        self.fill = 0;
    }

    /// Amplitude lineaire -> 0..255. Courbe : racine carree (met en valeur les passages doux sans ecraser les forts).
    pub fn encode(peak: f32) -> u8 {
        if peak.is_nan() || peak <= 0.0 {
            return 0;
        }
        let v = f64::from(peak).min(1.0).sqrt();
        (v * 255.0).round_ties_even() as u8
    }

    pub fn decode(b: u8) -> f32 {
        let v = f64::from(b) / 255.0;
        (v * v) as f32
    }

    /// Termine la colonne en cours et rend la forme d'onde.
    pub fn build(&mut self) -> Waveform {
        if self.fill > 0 {
            self.flush();
        }
        Waveform {
            duration_ms: (self.frames as f64 * 1000.0 / f64::from(self.sample_rate)).round_ties_even() as i32,
            ms_per_column: self.ms_per_column,
            peaks: self.peaks.clone(),
        }
    }
}
