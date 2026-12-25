use std::collections::BTreeMap;
use std::str::FromStr;

use super::{mix, unit};

/// Reglages du traitement du faux Stereo Tool, partages par le faux programme et par les tests en temps simule. Defaut : retard pur et gain. Le
/// reste imite un traitement d'antenne brutal : attaque (`drive`), compresseur rapide (seuil, taux), ecretage dur (`clip`), sortie muette au
/// debut (`mute_frames` : balayage de calibration detruit) et, pour imiter ce que l'on soupconne de -l, remplissage par du silence quand l'entree
/// arrive en retard (`pad_late_ms`, gere par l'appelant qui connait l'heure). `wobble` : gain qui flotte lentement (± `wobble`, valeur
/// pseudo-aleatoire tous les 100 ms, lissee), comme un AGC pilote par le reste du programme ; il ne doit rien changer a la calibration mais
/// suffit a faire hesiter la mesure sur la musique d'un temps a l'autre.
#[derive(Clone, Debug, PartialEq)]
pub struct FakeProcessingSettings {
    pub delay_frames: usize,
    pub gain: f32,
    pub drive: f32,
    pub clip: f32,
    pub comp_threshold: f32,
    pub comp_ratio: f32,
    pub mute_frames: i64,
    pub pad_late_ms: u64,
    pub pad_frames: usize,
    pub wobble: f32,
    pub sample_rate: u32,
}

impl Default for FakeProcessingSettings {
    fn default() -> Self {
        FakeProcessingSettings {
            delay_frames: 0,
            gain: 1.0,
            drive: 1.0,
            clip: 0.0,
            comp_threshold: 0.0,
            comp_ratio: 4.0,
            mute_frames: 0,
            pad_late_ms: 0,
            pad_frames: 1024,
            wobble: 0.0,
            sample_rate: 48000,
        }
    }
}

/// Variable d'environnement en nombre, ou la valeur par defaut.
pub(super) fn variable<T: FromStr>(name: &str, fallback: T) -> T {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(fallback)
}

impl FakeProcessingSettings {
    /// Retard pur et gain.
    pub fn new(delay_frames: usize, gain: f32) -> Self {
        FakeProcessingSettings {
            delay_frames,
            gain,
            ..Self::default()
        }
    }

    /// Traitement brutal type « dance » : attaque x6, compresseur 8:1 rapide, ecretage dur a 0,5, gain 0,9.
    pub fn heavy(delay_frames: usize) -> Self {
        FakeProcessingSettings {
            drive: 6.0,
            clip: 0.5,
            comp_threshold: 0.25,
            comp_ratio: 8.0,
            ..Self::new(delay_frames, 0.9)
        }
    }

    /// Lecture depuis les variables d'environnement FAKE_ST_* (faux programme).
    pub fn from_environment(sample_rate: u32, pad_frames: usize) -> Self {
        FakeProcessingSettings {
            delay_frames: variable("FAKE_ST_DELAY_FRAMES", 0),
            gain: variable("FAKE_ST_GAIN", 1.0),
            drive: variable("FAKE_ST_DRIVE", 1.0),
            clip: variable("FAKE_ST_CLIP", 0.0),
            comp_threshold: variable("FAKE_ST_COMP_THRESHOLD", 0.0),
            comp_ratio: variable("FAKE_ST_COMP_RATIO", 4.0),
            mute_frames: variable("FAKE_ST_MUTE_FRAMES", 0),
            pad_late_ms: variable("FAKE_ST_PAD_LATE_MS", 0),
            wobble: variable("FAKE_ST_WOBBLE", 0.0),
            pad_frames,
            sample_rate,
        }
    }

    /// Variables d'environnement equivalentes (pour lancer le faux programme avec ces reglages).
    pub fn to_environment(&self) -> BTreeMap<String, String> {
        [
            ("FAKE_ST_DELAY_FRAMES", self.delay_frames.to_string()),
            ("FAKE_ST_GAIN", self.gain.to_string()),
            ("FAKE_ST_DRIVE", self.drive.to_string()),
            ("FAKE_ST_CLIP", self.clip.to_string()),
            ("FAKE_ST_COMP_THRESHOLD", self.comp_threshold.to_string()),
            ("FAKE_ST_COMP_RATIO", self.comp_ratio.to_string()),
            ("FAKE_ST_MUTE_FRAMES", self.mute_frames.to_string()),
            ("FAKE_ST_PAD_LATE_MS", self.pad_late_ms.to_string()),
            ("FAKE_ST_WOBBLE", self.wobble.to_string()),
        ]
        .map(|(name, value)| (name.to_owned(), value))
        .into()
    }
}

/// Traitement du faux Stereo Tool, stereo lie, trame par trame : attaque, compresseur (enveloppe crete, attaque 1 ms, relachement 80 ms),
/// ecretage, gain, puis ligne a retard (des zeros d'abord). Conserve le nombre d'echantillons : autant de trames en sortie qu'en entree, sauf
/// [`FakeProcessing::pad`] (remplissage par du silence, qui en ajoute).
pub struct FakeProcessing {
    settings: FakeProcessingSettings,
    channels: usize,
    line: Vec<f32>,
    line_head: usize,
    attack: f64,
    release: f64,
    envelope: f64,
    out_frames: i64,
}

impl FakeProcessing {
    pub fn new(settings: FakeProcessingSettings, channels: usize) -> Self {
        let rate = f64::from(settings.sample_rate);
        FakeProcessing {
            line: vec![0.0; settings.delay_frames.max(1) * channels],
            line_head: 0,
            attack: (-1.0 / (0.001 * rate)).exp(),
            release: (-1.0 / (0.080 * rate)).exp(),
            envelope: 0.0,
            out_frames: 0,
            channels,
            settings,
        }
    }

    pub fn settings(&self) -> &FakeProcessingSettings {
        &self.settings
    }

    /// Trames rendues depuis le debut (remplissage compris).
    pub fn output_frames(&self) -> i64 {
        self.out_frames
    }

    /// Traite des trames entrelacees ; ecrit autant d'echantillons au debut de `output`.
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) {
        let s = &self.settings;
        let channels = self.channels;
        for (frame, out) in input.chunks_exact(channels).zip(output.chunks_exact_mut(channels)) {
            let peak = frame.iter().fold(0f64, |peak, v| peak.max(f64::from((v * s.drive).abs())));
            let mut g = 1.0;
            let threshold = f64::from(s.comp_threshold);
            if threshold > 0.0 {
                let k = if peak > self.envelope { self.attack } else { self.release };
                self.envelope = k * self.envelope + (1.0 - k) * peak;
                if self.envelope > threshold {
                    g = threshold * (self.envelope / threshold).powf(1.0 / f64::from(s.comp_ratio)) / self.envelope;
                }
            }
            let mute = self.out_frames < s.mute_frames;
            let wobble = if s.wobble > 0.0 {
                (1.0 + f64::from(s.wobble) * wander(self.out_frames, s.sample_rate)) as f32
            } else {
                1.0
            };
            for (c, (v, out)) in frame.iter().zip(out).enumerate() {
                let mut v = f64::from(v * s.drive) * g;
                if s.clip > 0.0 {
                    v = v.clamp(-f64::from(s.clip), f64::from(s.clip));
                }
                let processed = (v * f64::from(s.gain)) as f32;
                let delayed = if s.delay_frames > 0 {
                    std::mem::replace(&mut self.line[self.line_head * channels + c], processed)
                } else {
                    processed
                };
                *out = if mute { 0.0 } else { delayed * wobble };
            }
            if s.delay_frames > 0 {
                self.line_head = (self.line_head + 1) % s.delay_frames;
            }
            self.out_frames += 1;
        }
    }

    /// Remplissage : `frames` trames de silence ajoutees a la sortie (ce que l'on soupconne de -l quand l'entree tarde).
    pub fn pad(&mut self, output: &mut [f32], frames: usize) {
        output[..frames * self.channels].fill(0.0);
        self.out_frames += frames as i64;
    }
}

/// Valeur lissee dans [-1, 1] a l'index de sortie `o` : interpolation entre des valeurs tirees tous les 100 ms.
fn wander(o: i64, sample_rate: u32) -> f64 {
    let segment = i64::from(sample_rate / 10).max(1);
    let s = o / segment;
    let fraction = (o - s * segment) as f64 / segment as f64;
    random(s) * (1.0 - fraction) + random(s + 1) * fraction
}

fn random(k: i64) -> f64 {
    unit(mix((k as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(0x632B_E59B_D9B4_E019)))
}
