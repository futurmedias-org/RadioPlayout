//! Outils des tests de ce crate et de ceux du serveur : faux Stereo Tool (programme et traitement), signaux deterministes.
//!
//! Le faux programme est lance pour de vrai : un crate qui s'en sert en fait un exemple de trois lignes, `examples/fake_stereo_tool.rs`, qui
//! appelle [`fake_stereo_tool::run`] ; `cargo test` le construit avec les tests.

mod fake_processing;
pub mod fake_stereo_tool;
mod harness;
pub mod kick_pattern;

pub use fake_processing::{FakeProcessing, FakeProcessingSettings};
pub use harness::{ClockedTestSource, FakeStereoToolHarness, OutputRecorder};

/// Melangeur de bits deterministe des signaux de test (finaliseur de splitmix64).
fn hash(x: i64) -> u64 {
    mix((x as u64).wrapping_add(0x9E37_79B9_7F4A_7C15))
}

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Valeur dans [-1, 1] tiree d'un melange de bits.
fn unit(z: u64) -> f64 {
    (z % 20001) as f64 / 10000.0 - 1.0
}
