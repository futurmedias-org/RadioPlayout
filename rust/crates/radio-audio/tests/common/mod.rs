//! Outils communs aux tests d'integration.
#![allow(dead_code, unused_macros)] // chaque binaire de test n'en prend qu'une partie

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{AudioEngine, AudioEngineOptions, AudioEvent, AudioEventKind, AudioFormat, NullAudioBackend, TimeSpan};

pub const FMT: AudioFormat = AudioFormat::STUDIO48;
/// Attente large d'un travail d'arriere-plan (decodage, pompe) sur une machine chargee.
pub const LONG: TimeSpan = TimeSpan::from_secs(5);

/// `|actual - expected| <= tolerance`, avec les deux valeurs dans le message.
macro_rules! assert_close {
    ($actual:expr, $expected:expr, $tolerance:expr) => {
        assert_close!($actual, $expected, $tolerance, "")
    };
    ($actual:expr, $expected:expr, $tolerance:expr, $why:expr) => {{
        let (actual, expected, tolerance) = (f64::from($actual), f64::from($expected), f64::from($tolerance));
        assert!(
            (actual - expected).abs() <= tolerance,
            "{actual} attendu {expected} a {tolerance} pres. {}",
            $why
        );
    }};
}

/// Tous les echantillons verifient la condition ; sinon l'indice et la valeur du premier fautif.
#[track_caller]
pub fn assert_all(samples: &[f32], why: &str, ok: impl Fn(f32) -> bool) {
    if let Some(i) = samples.iter().position(|&v| !ok(v)) {
        panic!("echantillon {i} = {} : {why}", samples[i]);
    }
}

pub fn near(expected: f32, tolerance: f32) -> impl Fn(f32) -> bool {
    move |v| (v - expected).abs() < tolerance
}

pub fn engine(options: AudioEngineOptions) -> AudioEngine {
    AudioEngine::new(
        FMT,
        Arc::new(NullAudioBackend::new()),
        Arc::new(SyntheticDecoderFactory::new()),
        options,
    )
    .unwrap()
}

/// Lit le flux commun du moteur jusqu'a l'evenement voulu.
pub fn wait_event(engine: &AudioEngine, kind: AudioEventKind, player_id: i32, timeout: Duration) -> Option<AudioEvent> {
    let limit = Instant::now() + timeout;
    loop {
        let event = engine.events().read_timeout(limit.saturating_duration_since(Instant::now()))?;
        if event.kind == kind && event.player_id == player_id {
            return Some(event);
        }
    }
}

/// Dossier temporaire propre au test, supprime avec tout son contenu a la fin.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        let unique = format!("{name}-{}-{:?}", std::process::id(), std::thread::current().id());
        let dir = std::env::temp_dir().join(unique.replace(['(', ')'], ""));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// WAV PCM 16 bits stereo ecrit a la main : la lecture ne se verifie pas avec notre propre ecriture.
pub fn write_wav(path: &Path, rate: u32, samples: impl ExactSizeIterator<Item = f32>) {
    let data_bytes = samples.len() as u32 * 4;
    let mut w = Vec::with_capacity(44 + data_bytes as usize);
    w.extend(b"RIFF");
    w.extend((36 + data_bytes).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(2u16.to_le_bytes());
    w.extend(rate.to_le_bytes());
    w.extend((rate * 4).to_le_bytes());
    w.extend(4u16.to_le_bytes());
    w.extend(16u16.to_le_bytes());
    w.extend(b"data");
    w.extend(data_bytes.to_le_bytes());
    for v in samples {
        let s = ((v * 32767.0) as i16).to_le_bytes();
        w.extend(s);
        w.extend(s);
    }
    std::fs::write(path, w).unwrap();
}
