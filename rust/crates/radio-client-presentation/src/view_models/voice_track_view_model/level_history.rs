use std::rc::Rc;

use radio_audio::analysis::WaveformBuilder;

/// Onde de la voix construite en direct : a chaque tic, la crete du signal traite remplit autant de colonnes que le temps ecoule, au format des formes d'onde
/// (octet, racine carree). L'etat du gate est note par colonne, pour eteindre les silences.
#[derive(Debug)]
pub struct VoiceLevelHistory {
    ms_per_column: i32,
    peaks: Vec<u8>,
    gate: Vec<u8>,
    filled_ms: f64,
    version: i32,
    /// Copies donnees a la vue, tant que rien n'a ete ecrit depuis.
    shared: (Rc<[u8]>, Rc<[u8]>),
}

impl Default for VoiceLevelHistory {
    fn default() -> Self {
        Self::new(Self::DEFAULT_MS_PER_COLUMN)
    }
}

impl VoiceLevelHistory {
    pub const DEFAULT_MS_PER_COLUMN: i32 = 20;

    pub fn new(ms_per_column: i32) -> Self {
        Self {
            ms_per_column: ms_per_column.max(1),
            peaks: Vec::new(),
            gate: Vec::new(),
            filled_ms: 0.0,
            version: 0,
            shared: (Rc::default(), Rc::default()),
        }
    }

    pub fn ms_per_column(&self) -> i32 {
        self.ms_per_column
    }

    /// Colonnes ecrites.
    pub fn count(&self) -> usize {
        self.peaks.len()
    }

    /// Pics 0..255.
    pub fn peaks(&self) -> Rc<[u8]> {
        self.shared.0.clone()
    }

    /// 1 : voix, 0 : silence eteint a l'ecran.
    pub fn gate(&self) -> Rc<[u8]> {
        self.shared.1.clone()
    }

    pub fn duration_ms(&self) -> i32 {
        i32::try_from(self.count()).unwrap_or(i32::MAX).saturating_mul(self.ms_per_column)
    }

    /// Change a chaque ecriture.
    pub fn version(&self) -> i32 {
        self.version
    }

    fn written(&mut self) {
        self.version = self.version.wrapping_add(1);
        self.shared = (self.peaks.as_slice().into(), self.gate.as_slice().into());
    }

    pub fn reset(&mut self) {
        self.peaks.clear();
        self.gate.clear();
        self.filled_ms = 0.0;
        self.written();
    }

    /// Ajoute `elapsed_ms` de signal a cette crete lineaire. Un tic trop court pour une colonne garde sa crete dans la derniere.
    pub fn append(&mut self, elapsed_ms: f64, linear_peak: f32, gate_open: bool) {
        let encoded = WaveformBuilder::encode(if linear_peak.is_finite() {
            linear_peak.clamp(0.0, 1.0)
        } else {
            0.0
        });
        let gate = u8::from(gate_open);
        self.filled_ms += elapsed_ms.max(0.0);
        let target = (self.filled_ms / f64::from(self.ms_per_column)).floor() as usize;
        if target > self.count() {
            self.peaks.resize(target, encoded);
            self.gate.resize(target, gate);
            self.written();
        } else if let (Some(peak), Some(open)) = (self.peaks.last_mut(), self.gate.last_mut())
            && (encoded > *peak || gate > *open)
        {
            *peak = encoded.max(*peak);
            *open = gate.max(*open);
            self.written();
        }
    }

    /// Remplace l'onde en direct par des pics calcules sur le fichier, au meme pas. Le gate n'est plus dessine.
    pub fn replace(&mut self, peaks: Vec<u8>) {
        self.gate = vec![1; peaks.len()];
        self.peaks = peaks;
        self.filled_ms = self.count() as f64 * f64::from(self.ms_per_column);
        self.written();
    }

    /// Crete lineaire 0..1 d'une valeur en dBFS.
    pub fn linear_from_dbfs(dbfs: f64) -> f32 {
        if dbfs.is_finite() {
            10f64.powf(dbfs / 20.0).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}
