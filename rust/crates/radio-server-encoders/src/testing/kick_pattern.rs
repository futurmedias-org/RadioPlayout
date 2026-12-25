//! Musique de test tres reguliere, comme une station dance : 128 BPM exactement a 48 kHz (un temps = 22 500 trames), grosse caisse sur chaque
//! temps (clic puis sinus qui descend de 150 a 50 Hz), clap sur les temps 2 et 4, charleston sur les contretemps ; amplitude de chaque coup
//! variable (deterministe), mais chaque coup est le meme echantillon, comme une boucle. C'est le cas ou la correlation entree / sortie hesite
//! d'un temps a l'autre.

use std::f64::consts::PI;

use super::{hash, unit};

pub const SAMPLE_RATE: u32 = 48000;
pub const BEAT_FRAMES: i64 = 22500;

/// Echantillon mono a l'index absolu `n`.
pub fn sample(n: i64) -> f32 {
    let beat = n / BEAT_FRAMES;
    let k = n - beat * BEAT_FRAMES; // position dans le temps : chaque coup est le meme echantillon (boucle), seule son amplitude varie
    let rate = f64::from(SAMPLE_RATE);
    let t = k as f64 / rate;
    let mut v = 0.0;
    // Grosse caisse : clic de 2 ms puis frequence 50 + 100·e^(-t/0,03) Hz, decroissance 40 ms.
    let kick = 0.5 * (1.0 + 0.3 * random(beat * 3 + 1));
    let phase = 2.0 * PI * (50.0 * t + 100.0 * 0.03 * (1.0 - (-t / 0.03).exp()));
    v += kick * ((-t / 0.04).exp() * phase.sin() + 0.6 * (-t / 0.002).exp() * noise(k * 3 + 1));
    // Clap sur les temps 2 et 4 (bruit, 8 ms).
    if matches!(beat % 4, 1 | 3) {
        v += 0.35 * (1.0 + 0.3 * random(beat * 3 + 2)) * (-t / 0.008).exp() * noise(k);
    }
    // Charleston sur le contretemps (bruit, 3 ms).
    let th = t - BEAT_FRAMES as f64 / 2.0 / rate;
    if th >= 0.0 {
        v += 0.3 * (1.0 + 0.3 * random(beat * 3 + 3)) * (-th / 0.003).exp() * noise(k * 7 + 3);
    }
    v as f32
}

fn random(k: i64) -> f64 {
    unit(hash(k))
}

fn noise(n: i64) -> f64 {
    unit(hash(n ^ 0x5DEE_CE66D))
}
