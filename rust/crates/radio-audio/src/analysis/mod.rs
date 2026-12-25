//! Analyse hors temps reel (scan de mediatheque, prises de voix) : loudness, points de montage, forme d'onde.

mod audio_analyzer;
mod cue_detector;
mod loudness_meter;
mod waveform_builder;

pub use audio_analyzer::{AudioAnalysisResult, AudioAnalyzer};
pub use cue_detector::{CueDetection, CueDetector, CueDetectorOptions};
pub use loudness_meter::LoudnessMeter;
pub use waveform_builder::{Waveform, WaveformBuilder};
