use std::sync::Arc;

use super::{CueDetection, CueDetector, CueDetectorOptions, LoudnessMeter, Waveform, WaveformBuilder};
use crate::audio_format::AudioFormat;
use crate::cancellation::CancellationToken;
use crate::decoding::{AudioDecoder, AudioDecoderFactory};
use crate::error::AudioError;
use crate::time_span::TimeSpan;

#[derive(Clone, Debug, PartialEq)]
pub struct AudioAnalysisResult {
    pub duration_ms: i32,
    pub integrated_lufs: f64,
    pub loudness_range_lu: f64,
    pub true_peak_dbtp: f64,
    pub sample_peak_dbfs: f64,
    pub replay_gain_db: f64,
    pub cues: CueDetection,
    pub waveform: Waveform,
}

const CHUNK_FRAMES: usize = 8192;

/// Analyse complete d'un fichier (scan) : decode via [`AudioDecoderFactory`], alimente en un seul
/// passage le [`LoudnessMeter`], le [`CueDetector`] et le [`WaveformBuilder`]. Hors temps reel.
pub struct AudioAnalyzer {
    decoders: Arc<dyn AudioDecoderFactory>,
    format: AudioFormat,
    cue_options: CueDetectorOptions,
}

impl AudioAnalyzer {
    /// Analyse a 48 kHz stereo, detection des points de montage par defaut.
    pub fn new(decoders: Arc<dyn AudioDecoderFactory>) -> Self {
        Self::with_options(decoders, AudioFormat::STUDIO48, CueDetectorOptions::default())
    }

    pub fn with_options(decoders: Arc<dyn AudioDecoderFactory>, format: AudioFormat, cue_options: CueDetectorOptions) -> Self {
        AudioAnalyzer {
            decoders,
            format,
            cue_options,
        }
    }

    pub fn analyze_file(&self, path: &str, cancel: &CancellationToken) -> Result<AudioAnalysisResult, AudioError> {
        let mut decoder = self.decoders.open(path, self.format)?;
        decoder.seek(TimeSpan::ZERO)?;
        self.analyze_decoder(&mut *decoder, cancel)
    }

    /// Analyse ce qui reste a lire d'un decodeur ouvert au format de l'analyseur.
    pub fn analyze_decoder(&self, decoder: &mut dyn AudioDecoder, cancel: &CancellationToken) -> Result<AudioAnalysisResult, AudioError> {
        let mut pass = self.pass();
        let mut buffer = vec![0f32; CHUNK_FRAMES * self.format.channels];
        loop {
            let got = decoder.read(&mut buffer, CHUNK_FRAMES)?;
            if got == 0 {
                return Ok(pass.build());
            }
            cancel.check()?;
            pass.process(&buffer[..got * self.format.channels], got);
        }
    }

    /// Analyse d'un signal deja decode (tests, voice tracking).
    pub fn analyze_samples(&self, interleaved: &[f32]) -> AudioAnalysisResult {
        let channels = self.format.channels;
        let mut pass = self.pass();
        let frames = interleaved.len() / channels;
        for chunk in interleaved[..frames * channels].chunks(CHUNK_FRAMES * channels) {
            pass.process(chunk, chunk.len() / channels);
        }
        pass.build()
    }

    fn pass(&self) -> Pass {
        let AudioFormat { sample_rate, channels } = self.format;
        Pass {
            meter: LoudnessMeter::new(sample_rate, channels),
            cues: CueDetector::new(sample_rate, channels, self.cue_options),
            wave: WaveformBuilder::new(sample_rate, channels),
        }
    }
}

struct Pass {
    meter: LoudnessMeter,
    cues: CueDetector,
    wave: WaveformBuilder,
}

impl Pass {
    fn process(&mut self, interleaved: &[f32], frames: usize) {
        self.meter.process(interleaved, frames);
        self.cues.process(interleaved, frames);
        self.wave.process(interleaved, frames);
    }

    fn build(mut self) -> AudioAnalysisResult {
        AudioAnalysisResult {
            duration_ms: self.meter.duration().total_milliseconds().round_ties_even() as i32,
            integrated_lufs: round(self.meter.integrated_lufs()),
            loudness_range_lu: round(self.meter.loudness_range_lu()),
            true_peak_dbtp: round(self.meter.true_peak_dbtp()),
            sample_peak_dbfs: round(self.meter.sample_peak_dbfs()),
            replay_gain_db: self.meter.replay_gain_db(),
            cues: self.cues.result(),
            waveform: self.wave.build(),
        }
    }
}

/// Deux decimales (`Math.Round(v, 2)`).
pub(super) fn round(v: f64) -> f64 {
    if v.is_finite() { (v * 100.0).round_ties_even() / 100.0 } else { v }
}
