use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::audio_format::AudioFormat;
use crate::error::RenderFault;
use crate::mixing::{DspStage, SoftLimiterStage};
use crate::sync::{AtomicF32, RtCell, RtExclusive, lock};

/// Reglages de la chaine voix. Les valeurs par defaut conviennent a un micro de studio deja pre-amplifie
/// (voix autour de -18 dBFS). Tout etage se debranche individuellement (tests, reglages fins).
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceProcessorSettings {
    /// Coupe-bas 2e ordre (Butterworth) ; 0 ou moins = pas de filtre.
    pub high_pass_hz: f64,
    pub gate_enabled: bool,
    /// Le gate s'ouvre a ce niveau crete et se referme 6 dB plus bas (hysteresis).
    pub gate_threshold_dbfs: f64,
    pub gate_attack_ms: f64,
    pub gate_hold_ms: f64,
    pub gate_release_ms: f64,
    /// Attenuation gate ferme : -40 dB par defaut, `f64::NEG_INFINITY` = coupure totale.
    pub gate_floor_db: f64,
    pub compressor_enabled: bool,
    pub compressor_threshold_dbfs: f64,
    /// Ratio n:1, 2 a 4 pour une voix parlee.
    pub compressor_ratio: f64,
    pub compressor_attack_ms: f64,
    pub compressor_release_ms: f64,
    /// Largeur totale du genou doux en dB (0 = genou dur).
    pub compressor_knee_db: f64,
    pub makeup_gain_db: f64,
    pub limiter_enabled: bool,
    pub limiter_ceiling_dbfs: f64,
    pub limiter_release_ms: f64,
}

impl VoiceProcessorSettings {
    pub const DEFAULT: VoiceProcessorSettings = VoiceProcessorSettings {
        high_pass_hz: 80.0,
        gate_enabled: true,
        gate_threshold_dbfs: -45.0,
        gate_attack_ms: 5.0,
        gate_hold_ms: 150.0,
        gate_release_ms: 100.0,
        gate_floor_db: -40.0,
        compressor_enabled: true,
        compressor_threshold_dbfs: -18.0,
        compressor_ratio: 3.0,
        compressor_attack_ms: 10.0,
        compressor_release_ms: 120.0,
        compressor_knee_db: 6.0,
        makeup_gain_db: 4.0,
        limiter_enabled: true,
        limiter_ceiling_dbfs: -1.0,
        limiter_release_ms: 80.0,
    };

    /// Chaine transparente : ni gate, ni compression, ni limiteur, ni filtre (mesure, tests).
    pub const BYPASS: VoiceProcessorSettings = VoiceProcessorSettings {
        high_pass_hz: 0.0,
        gate_enabled: false,
        compressor_enabled: false,
        limiter_enabled: false,
        makeup_gain_db: 0.0,
        ..Self::DEFAULT
    };
}

impl Default for VoiceProcessorSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

const MIN_LEVEL: f32 = 1e-6; // -120 dBFS : plancher des detecteurs

/// Traitement de voix pour l'enregistrement (voice tracking) : coupe-bas ~80 Hz, noise gate, compresseur leger a
/// genou doux, limiteur de securite. Etage [`DspStage`] reutilisable dans n'importe quelle chaine.
/// Contrat RT : [`process`](DspStage::process) n'alloue pas, ne verrouille pas ; les detecteurs travaillent par frame
/// (crete sur les canaux), la conversion en dB et le gain se calculent une fois par frame, pas par canal.
/// Les mesures ([`peak_dbfs`](Self::peak_dbfs), [`gain_reduction_db`](Self::gain_reduction_db), [`gate_open`](Self::gate_open)) sont
/// ecrites en fin de bloc et lues en volatile par l'UI.
///
/// Les coefficients se publient d'un bloc : un bloc audio utilise soit les anciens reglages, soit les nouveaux, jamais un melange.
pub struct VoiceProcessor {
    limiter: SoftLimiterStage,
    control: Mutex<Control>,
    coefs: RtCell<Coefficients>,
    state: RtExclusive<State>,

    // Mesures (RT ecrit, UI lit)
    limiter_enabled: AtomicBool,
    input_peak: AtomicF32,
    comp_reduction_db: AtomicF32,
    gate_open: AtomicBool,
}

struct Control {
    settings: VoiceProcessorSettings,
    sample_rate: u32,
}

struct Coefficients {
    /// Coupe-bas (biquad) ; `None` = debranche.
    high_pass: Option<Biquad>,

    gate_enabled: bool,
    gate_open_lin: f32,
    gate_close_lin: f32,
    gate_floor_lin: f32,
    gate_attack: f32,
    gate_release: f32,
    gate_detector_decay: f32,
    gate_hold_frames: i32,

    comp_enabled: bool,
    comp_threshold_db: f32,
    comp_slope: f32,
    comp_knee_db: f32,
    comp_attack: f32,
    comp_release: f32,
    comp_env_decay: f32,
    makeup_lin: f32,

    limiter_enabled: bool,
}

struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

/// Memoire du coupe-bas d'un canal (forme directe I).
#[derive(Clone, Default)]
struct BiquadMemory {
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

struct State {
    high_pass: Vec<BiquadMemory>,
    gate_env: f32,
    gate_gain: f32,
    gate_open: bool,
    gate_hold_remaining: i32,
    comp_env: f32,
    comp_gr_db: f32, // reduction lissee, dB positifs
}

impl State {
    /// Etat de depart : gate ferme au plancher, detecteurs a zero.
    fn new(channels: usize, gate_floor_lin: f32) -> Self {
        State {
            high_pass: vec![BiquadMemory::default(); channels],
            gate_env: 0.0,
            gate_gain: gate_floor_lin,
            gate_open: false,
            gate_hold_remaining: 0,
            comp_env: 0.0,
            comp_gr_db: 0.0,
        }
    }
}

impl Coefficients {
    fn new(s: &VoiceProcessorSettings, sample_rate: u32) -> Self {
        let rate = f64::from(sample_rate);

        // Coupe-bas : Butterworth 2e ordre (RBJ), Q = 1/sqrt(2).
        let high_pass = (s.high_pass_hz > 0.0 && s.high_pass_hz < rate / 2.0).then(|| {
            let w0 = 2.0 * std::f64::consts::PI * s.high_pass_hz / rate;
            let (cos, sin) = (w0.cos(), w0.sin());
            #[allow(clippy::approx_constant)] // la valeur de la version C#, au chiffre pres
            let alpha = sin / (2.0 * 0.70710678);
            let a0 = 1.0 + alpha;
            Biquad {
                b0: ((1.0 + cos) / 2.0 / a0) as f32,
                b1: (-(1.0 + cos) / a0) as f32,
                b2: ((1.0 + cos) / 2.0 / a0) as f32,
                a1: (-2.0 * cos / a0) as f32,
                a2: ((1.0 - alpha) / a0) as f32,
            }
        });

        let ratio = s.compressor_ratio.max(1.0);
        Coefficients {
            high_pass,
            gate_enabled: s.gate_enabled,
            gate_open_lin: db_to_lin(s.gate_threshold_dbfs),
            gate_close_lin: db_to_lin(s.gate_threshold_dbfs - 6.0),
            gate_floor_lin: if s.gate_floor_db == f64::NEG_INFINITY {
                0.0
            } else {
                db_to_lin(s.gate_floor_db.min(0.0))
            },
            gate_attack: one_pole(s.gate_attack_ms, rate),
            gate_release: one_pole(s.gate_release_ms, rate),
            gate_detector_decay: 1.0 - one_pole(20.0, rate), // memoire crete de 20 ms
            gate_hold_frames: (s.gate_hold_ms * rate / 1000.0).max(0.0) as i32,
            comp_enabled: s.compressor_enabled,
            comp_threshold_db: s.compressor_threshold_dbfs as f32,
            comp_slope: (1.0 / ratio - 1.0) as f32, // dB de sortie par dB au-dessus du seuil, negatif
            comp_knee_db: s.compressor_knee_db.max(0.0) as f32,
            comp_attack: one_pole(s.compressor_attack_ms, rate),
            comp_release: one_pole(s.compressor_release_ms, rate),
            comp_env_decay: 1.0 - one_pole(s.compressor_release_ms, rate), // memoire crete du detecteur = relachement
            makeup_lin: db_to_lin(s.makeup_gain_db),
            limiter_enabled: s.limiter_enabled,
        }
    }
}

/// Coefficient d'un lissage exponentiel atteignant 63 % de l'ecart en `ms`.
fn one_pole(ms: f64, rate: f64) -> f32 {
    if ms <= 0.0 {
        1.0
    } else {
        (1.0 - (-1.0 / (ms * 0.001 * rate)).exp()) as f32
    }
}

fn db_to_lin(db: f64) -> f32 {
    10f64.powf(db / 20.0) as f32
}

impl VoiceProcessor {
    pub fn new(settings: VoiceProcessorSettings) -> Self {
        let sample_rate = 48000;
        let coefs = Coefficients::new(&settings, sample_rate);
        VoiceProcessor {
            limiter: SoftLimiterStage::new(settings.limiter_ceiling_dbfs, settings.limiter_release_ms),
            limiter_enabled: AtomicBool::new(coefs.limiter_enabled),
            state: RtExclusive::new(State::new(0, coefs.gate_floor_lin)),
            coefs: RtCell::new(Some(Arc::new(coefs))),
            control: Mutex::new(Control { settings, sample_rate }),
            input_peak: AtomicF32::new(0.0),
            comp_reduction_db: AtomicF32::new(0.0),
            gate_open: AtomicBool::new(false),
        }
    }

    pub fn settings(&self) -> VoiceProcessorSettings {
        lock(&self.control).settings.clone()
    }

    /// Crete de l'entree du dernier bloc en dBFS (-inf = silence numerique).
    pub fn peak_dbfs(&self) -> f64 {
        let linear = self.input_peak.load();
        if linear <= 0.0 {
            f64::NEG_INFINITY
        } else {
            20.0 * f64::from(linear).log10()
        }
    }

    /// Reduction de gain courante en fin de bloc (compresseur + limiteur), dB positifs, 0 = aucune.
    pub fn gain_reduction_db(&self) -> f64 {
        let limiter = if self.limiter_enabled.load(Ordering::Acquire) {
            self.limiter.gain_reduction_db()
        } else {
            0.0
        };
        f64::from(self.comp_reduction_db.load()) + limiter
    }

    pub fn gate_open(&self) -> bool {
        self.gate_open.load(Ordering::Acquire)
    }

    /// Change les reglages a chaud (hors RT). L'etat des detecteurs est conserve.
    pub fn configure(&self, settings: VoiceProcessorSettings) {
        let mut control = lock(&self.control);
        self.limiter.set_ceiling_dbfs(settings.limiter_ceiling_dbfs);
        control.settings = settings;
        self.apply_settings(&control);
    }

    fn apply_settings(&self, control: &Control) -> f32 {
        let coefs = Coefficients::new(&control.settings, control.sample_rate);
        let floor = coefs.gate_floor_lin;
        self.limiter_enabled.store(coefs.limiter_enabled, Ordering::Release);
        self.coefs.store(Some(Arc::new(coefs)));
        floor
    }
}

impl Default for VoiceProcessor {
    fn default() -> Self {
        VoiceProcessor::new(VoiceProcessorSettings::DEFAULT)
    }
}

impl DspStage for VoiceProcessor {
    fn name(&self) -> &str {
        "Voix"
    }

    fn prepare(&self, format: AudioFormat) {
        let mut control = lock(&self.control);
        control.sample_rate = format.sample_rate;
        self.limiter.prepare(format);
        let floor = self.apply_settings(&control);
        let fresh = State::new(format.channels, floor);
        let old = std::mem::replace(&mut *self.state.enter(), fresh);
        drop(old); // hors de la section exclusive
    }

    fn process(&self, interleaved: &mut [f32], frames: usize) -> Result<(), RenderFault> {
        let channels = interleaved.len().checked_div(frames).unwrap_or(0);
        if channels == 0 {
            return Ok(());
        }
        let coefs = self.coefs.read();
        let Some(k) = coefs.get() else { return Ok(()) };
        let mut guard = self.state.try_enter().ok_or(RenderFault::Busy)?;
        let state = &mut *guard;

        let mut input_peak = 0f32;
        let (mut gate_env, mut gate_gain) = (state.gate_env, state.gate_gain);
        let mut gate_open = state.gate_open;
        let mut hold = state.gate_hold_remaining;
        let (mut comp_env, mut comp_gr_db) = (state.comp_env, state.comp_gr_db);
        let makeup = k.makeup_lin;

        for frame in interleaved.chunks_exact_mut(channels).take(frames) {
            let mut peak = 0f32;
            for (c, sample) in frame.iter_mut().enumerate() {
                let x = *sample;
                let mut ax = if x < 0.0 { -x } else { x };
                if ax > input_peak {
                    input_peak = ax;
                }
                if let (Some(hp), Some(m)) = (&k.high_pass, state.high_pass.get_mut(c)) {
                    let y = hp.b0 * x + hp.b1 * m.x1 + hp.b2 * m.x2 - hp.a1 * m.y1 - hp.a2 * m.y2;
                    m.x2 = m.x1;
                    m.x1 = x;
                    m.y2 = m.y1;
                    m.y1 = y;
                    *sample = y;
                    ax = if y < 0.0 { -y } else { y };
                }
                if ax > peak {
                    peak = ax;
                }
            }

            let mut gain = 1f32;

            // --- Gate : detecteur crete a memoire courte, hysteresis, maintien, attaque / relachement sur le gain.
            if k.gate_enabled {
                gate_env = if peak > gate_env { peak } else { gate_env * k.gate_detector_decay };
                if gate_env >= k.gate_open_lin {
                    gate_open = true;
                    hold = k.gate_hold_frames;
                } else if gate_open && gate_env < k.gate_close_lin {
                    if hold > 0 {
                        hold -= 1;
                    } else {
                        gate_open = false;
                    }
                }
                let target = if gate_open { 1.0 } else { k.gate_floor_lin };
                gate_gain += (target - gate_gain) * if target > gate_gain { k.gate_attack } else { k.gate_release };
                gain = gate_gain;
            }

            // --- Compresseur (feed-forward) : detecteur crete a memoire (relachement), courbe statique a genou doux,
            //     attaque / relachement appliques a la reduction de gain, puis gain de compensation.
            if k.comp_enabled {
                let detected = peak * gain;
                comp_env = if detected > comp_env {
                    detected
                } else {
                    comp_env * k.comp_env_decay
                };
                let level_db = 20.0 * (if comp_env < MIN_LEVEL { MIN_LEVEL } else { comp_env }).log10();
                let over = level_db - k.comp_threshold_db;
                // Reduction visee, dB positifs.
                let target = if k.comp_knee_db > 0.0 && over > -k.comp_knee_db / 2.0 && over < k.comp_knee_db / 2.0 {
                    let t = over + k.comp_knee_db / 2.0;
                    -k.comp_slope * t * t / (2.0 * k.comp_knee_db)
                } else if over > 0.0 {
                    -k.comp_slope * over
                } else {
                    0.0
                };
                comp_gr_db += (target - comp_gr_db) * if target > comp_gr_db { k.comp_attack } else { k.comp_release };
                gain *= if comp_gr_db < 0.001 {
                    makeup
                } else {
                    makeup * 10f32.powf(-comp_gr_db / 20.0)
                };
            }

            if gain != 1.0 {
                for sample in frame {
                    *sample *= gain;
                }
            }
        }

        state.gate_env = gate_env;
        state.gate_gain = gate_gain;
        state.gate_open = gate_open;
        state.gate_hold_remaining = hold;
        state.comp_env = comp_env;
        state.comp_gr_db = comp_gr_db;

        let limited = if k.limiter_enabled {
            self.limiter.process(interleaved, frames)
        } else {
            Ok(())
        };

        self.input_peak.store(input_peak);
        self.comp_reduction_db.store(comp_gr_db); // valeur courante en fin de bloc
        self.gate_open.store(gate_open || !k.gate_enabled, Ordering::Release);
        limited
    }
}
