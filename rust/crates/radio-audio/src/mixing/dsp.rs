use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::audio_format::AudioFormat;
use crate::error::RenderFault;
use crate::sync::AtomicF32;

/// Etage de traitement post-master d'un bus, execute sur le thread audio : contrat RT strict (aucune allocation,
/// aucun verrou, aucune E/S, temps borne). [`prepare`](Self::prepare) est appele hors RT avant insertion dans la chaine.
/// Les hotes de plug-ins natifs (VST cote client Windows, LADSPA/LV2 cote Linux) s'implementent derriere cette interface.
///
/// Un etage est partage entre le thread audio, qui traite, et l'interface, qui regle et mesure : d'ou `&self` partout, l'etat vit dans des
/// atomiques. Un etage qui echoue rend une [`RenderFault`] ; une panique est aussi arretee, mais elle alloue : c'est la derniere defense.
pub trait DspStage: Send + Sync {
    fn name(&self) -> &str;

    fn prepare(&self, format: AudioFormat);

    /// Traite le bloc entrelace en place.
    fn process(&self, interleaved: &mut [f32], frames: usize) -> Result<(), RenderFault>;
}

/// Etage publie vers un thread temps reel.
pub(crate) struct SharedStage(pub Arc<dyn DspStage>);

impl SharedStage {
    /// Traite le bloc ; faux si l'etage a echoue ou panique.
    pub fn process(&self, interleaved: &mut [f32], frames: usize) -> bool {
        matches!(catch_unwind(AssertUnwindSafe(|| self.0.process(interleaved, frames))), Ok(Ok(())))
    }
}

/// Gain fixe en dB, ajustable a chaud (lecture volatile, pas de zipper noise notable a 20 ms).
pub struct GainStage {
    linear: AtomicF32,
}

impl GainStage {
    pub fn new(gain_db: f64) -> Self {
        let stage = GainStage {
            linear: AtomicF32::new(1.0),
        };
        stage.set_gain_db(gain_db);
        stage
    }

    pub fn gain_db(&self) -> f64 {
        20.0 * f64::from(self.linear.load().max(1e-9)).log10()
    }

    pub fn set_gain_db(&self, gain_db: f64) {
        self.linear.store(10f64.powf(gain_db / 20.0) as f32);
    }
}

impl DspStage for GainStage {
    fn name(&self) -> &str {
        "Gain"
    }

    fn prepare(&self, _format: AudioFormat) {}

    fn process(&self, interleaved: &mut [f32], _frames: usize) -> Result<(), RenderFault> {
        let g = self.linear.load();
        if g != 1.0 {
            for v in interleaved {
                *v *= g;
            }
        }
        Ok(())
    }
}

/// Limiteur de crete a attaque instantanee et relachement exponentiel : la sortie ne depasse jamais le plafond
/// (protection de l'encodeur et du DAC). Ce n'est pas un processeur de son : le traitement multibande
/// reste externe (Stereo Tool et consorts, en amont de l'encodeur).
pub struct SoftLimiterStage {
    ceiling: AtomicF32,
    gain: AtomicF32,
    release_coef: AtomicF32,
    release_ms: f64,
}

impl SoftLimiterStage {
    pub const DEFAULT_RELEASE_MS: f64 = 80.0;

    pub fn new(ceiling_dbfs: f64, release_ms: f64) -> Self {
        let stage = SoftLimiterStage {
            ceiling: AtomicF32::new(1.0),
            gain: AtomicF32::new(1.0),
            release_coef: AtomicF32::new(0.0),
            release_ms,
        };
        stage.set_ceiling_dbfs(ceiling_dbfs);
        stage
    }

    pub fn ceiling_dbfs(&self) -> f64 {
        20.0 * f64::from(self.ceiling.load()).log10()
    }

    pub fn set_ceiling_dbfs(&self, ceiling_dbfs: f64) {
        self.ceiling.store(10f64.powf(ceiling_dbfs.min(0.0) / 20.0) as f32);
    }

    /// Reduction de gain courante en dB (0 = aucune), pour l'affichage.
    pub fn gain_reduction_db(&self) -> f64 {
        -20.0 * f64::from(self.gain.load().max(1e-6)).log10()
    }
}

impl Default for SoftLimiterStage {
    fn default() -> Self {
        SoftLimiterStage::new(-1.0, Self::DEFAULT_RELEASE_MS)
    }
}

impl DspStage for SoftLimiterStage {
    fn name(&self) -> &str {
        "Limiteur"
    }

    fn prepare(&self, format: AudioFormat) {
        // Constante de temps : le gain remonte de 63 % de l'ecart en release_ms.
        let coef = (-1.0 / (self.release_ms * 0.001 * f64::from(format.sample_rate))).exp();
        self.release_coef.store(coef as f32);
    }

    fn process(&self, interleaved: &mut [f32], frames: usize) -> Result<(), RenderFault> {
        let ceiling = self.ceiling.load();
        let release = self.release_coef.load();
        let mut gain = self.gain.load();
        let channels = interleaved.len() / frames.max(1);
        if channels == 0 {
            return Ok(());
        }
        for frame in interleaved.chunks_exact_mut(channels).take(frames) {
            let mut peak = 0f32;
            for v in frame.iter() {
                let a = if *v < 0.0 { -*v } else { *v };
                if a > peak {
                    peak = a;
                }
            }
            let needed = if peak * gain > ceiling { ceiling / peak } else { 1.0 };
            if needed < gain {
                gain = needed; // attaque instantanee
            } else {
                gain = needed + (gain - needed) * release; // relachement exponentiel vers 1 (ou vers needed)
            }
            if gain > 1.0 {
                gain = 1.0;
            }
            for sample in frame {
                let mut v = *sample * gain;
                if v > ceiling {
                    v = ceiling;
                } else if v < -ceiling {
                    v = -ceiling; // securite absolue
                }
                *sample = v;
            }
        }
        self.gain.store(gain);
        Ok(())
    }
}

/// Chaine d'etages appliquee au master d'un bus. Immuable (on remplace la chaine entiere, lecture volatile cote RT).
/// Un etage qui echoue met la chaine en defaut : elle est contournee (le son passe sans traitement),
/// un evenement est emis, l'antenne n'est jamais coupee.
pub struct DspChain {
    stages: Box<[SharedStage]>,
    bypass: AtomicBool,
    faulted: AtomicBool,
}

impl DspChain {
    pub fn new(stages: impl IntoIterator<Item = Arc<dyn DspStage>>) -> Self {
        DspChain {
            stages: stages.into_iter().map(SharedStage).collect(),
            bypass: AtomicBool::new(false),
            faulted: AtomicBool::new(false),
        }
    }

    pub fn stages(&self) -> impl Iterator<Item = &Arc<dyn DspStage>> {
        self.stages.iter().map(|s| &s.0)
    }

    pub fn is_faulted(&self) -> bool {
        self.faulted.load(Ordering::Acquire)
    }

    pub fn reset_fault(&self) {
        self.faulted.store(false, Ordering::Release);
    }

    pub fn bypass(&self) -> bool {
        self.bypass.load(Ordering::Acquire)
    }

    pub fn set_bypass(&self, bypass: bool) {
        self.bypass.store(bypass, Ordering::Release);
    }

    pub(crate) fn prepare(&self, format: AudioFormat) {
        for stage in self.stages() {
            stage.prepare(format);
        }
    }

    /// Retourne false si la chaine vient de passer en defaut sur ce bloc.
    pub(crate) fn process(&self, interleaved: &mut [f32], frames: usize) -> bool {
        if self.bypass() || self.is_faulted() {
            return true;
        }
        if self.stages.iter().all(|stage| stage.process(interleaved, frames)) {
            return true;
        }
        self.faulted.store(true, Ordering::Release);
        false
    }
}
