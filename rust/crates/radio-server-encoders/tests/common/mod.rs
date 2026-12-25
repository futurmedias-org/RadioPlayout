//! Outils communs aux tests d'integration.
#![allow(dead_code, unused_macros, unused_imports)] // chaque binaire de test n'en prend qu'une partie

#[path = "../../../radio-audio/tests/common/alloc_counter.rs"]
pub mod alloc_counter;
pub mod log;
pub mod simulated_stereo_tool_chain;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Attente large, pour une machine chargee : la condition decide, pas le delai.
pub const LONG: Duration = Duration::from_secs(30);

/// `|actual - expected| <= tolerance`, avec les deux valeurs dans le message.
macro_rules! assert_close {
    ($actual:expr, $expected:expr, $tolerance:expr, $($why:tt)+) => {{
        let (actual, expected, tolerance) = (f64::from($actual), f64::from($expected), f64::from($tolerance));
        assert!((actual - expected).abs() <= tolerance, "{actual} attendu {expected} a {tolerance} pres : {}", format!($($why)+));
    }};
}
pub(crate) use assert_close;

/// Vrai des que la condition l'est ; faux au bout du delai.
pub async fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let limit = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= limit {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Meme chose sans runtime.
pub fn wait_blocking(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let limit = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= limit {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Dossier temporaire propre au test, supprime avec tout son contenu a la fin.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let unique = format!("{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn text(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
