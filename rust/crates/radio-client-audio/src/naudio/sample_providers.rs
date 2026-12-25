//! Chaine de conversion des fichiers : octets vers float, mono et stereo, frequence.

use radio_audio::AudioError;

use super::wave_format::{IEEE_FLOAT, PCM, WaveFormat};
use super::wave_stream::WaveStream;
use super::wdl_resampler::{FeedMode, WdlResampler};

/// Source d'echantillons float entrelaces (`ISampleProvider`).
pub(crate) trait SampleProvider: Send {
    /// Ecrit au plus `count` echantillons a partir de `offset` et rend leur nombre ; 0 en fin de flux.
    fn read(&mut self, buffer: &mut [f32], offset: usize, count: usize) -> Result<usize, AudioError>;
    /// La source vient d'etre deplacee : ce qui reste de l'ancienne position est oublie.
    fn reset(&mut self) {}
}

/// Codage des echantillons d'un fichier.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceKind {
    Pcm8,
    Pcm16,
    Pcm24,
    Pcm32,
    Float32,
    Float64,
}

impl SourceKind {
    pub fn of(format: &WaveFormat) -> Result<Self, AudioError> {
        Ok(match (format.tag, format.bits_per_sample) {
            (PCM, 8) => SourceKind::Pcm8,
            (PCM, 16) => SourceKind::Pcm16,
            (PCM, 24) => SourceKind::Pcm24,
            (PCM, 32) => SourceKind::Pcm32,
            (PCM, _) => return Err(AudioError::InvalidOperation("Unsupported bit depth".to_owned())),
            (IEEE_FLOAT, 64) => SourceKind::Float64,
            (IEEE_FLOAT, _) => SourceKind::Float32,
            _ => return Err(AudioError::InvalidArgument("Unsupported source encoding".to_owned())),
        })
    }

    fn bytes(self) -> usize {
        match self {
            SourceKind::Pcm8 => 1,
            SourceKind::Pcm16 => 2,
            SourceKind::Pcm24 => 3,
            SourceKind::Pcm32 | SourceKind::Float32 => 4,
            SourceKind::Float64 => 8,
        }
    }

    fn decode(self, b: &[u8]) -> f32 {
        match self {
            SourceKind::Pcm8 => f32::from(b[0]) / 128.0 - 1.0,
            SourceKind::Pcm16 => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0,
            SourceKind::Pcm24 => (i32::from_le_bytes([0, b[0], b[1], b[2]]) >> 8) as f32 / 8388608.0,
            SourceKind::Pcm32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2147483648.0,
            SourceKind::Float32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            SourceKind::Float64 => f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) as f32,
        }
    }
}

/// Lit des echantillons d'un flux d'octets.
pub(crate) struct WaveToSample {
    kind: SourceKind,
    bytes: Vec<u8>,
}

impl WaveToSample {
    pub fn new(kind: SourceKind) -> Self {
        WaveToSample { kind, bytes: Vec::new() }
    }

    pub fn read(&mut self, source: &mut dyn WaveStream, target: &mut [f32]) -> Result<usize, AudioError> {
        let size = self.kind.bytes();
        self.bytes.resize(self.bytes.len().max(target.len() * size), 0);
        let read = source.read(&mut self.bytes[..target.len() * size])? / size;
        for (out, sample) in target.iter_mut().zip(self.bytes.chunks_exact(size)).take(read) {
            *out = self.kind.decode(sample);
        }
        Ok(read)
    }
}

pub(crate) struct MonoToStereo<S> {
    pub source: S,
    pub mono: Vec<f32>,
}

impl<S: SampleProvider> SampleProvider for MonoToStereo<S> {
    fn read(&mut self, buffer: &mut [f32], offset: usize, count: usize) -> Result<usize, AudioError> {
        let wanted = count / 2;
        self.mono.resize(self.mono.len().max(wanted), 0.0);
        let read = self.source.read(&mut self.mono, 0, wanted)?;
        for (frame, &v) in buffer[offset..].as_chunks_mut::<2>().0.iter_mut().zip(&self.mono[..read]) {
            frame.fill(v);
        }
        Ok(read * 2)
    }
}

pub(crate) struct StereoToMono<S> {
    pub source: S,
    pub stereo: Vec<f32>,
}

impl<S: SampleProvider> SampleProvider for StereoToMono<S> {
    fn read(&mut self, buffer: &mut [f32], offset: usize, count: usize) -> Result<usize, AudioError> {
        let wanted = count * 2;
        self.stereo.resize(self.stereo.len().max(wanted), 0.0);
        let read = self.source.read(&mut self.stereo, 0, wanted)?;
        for (out, frame) in buffer[offset..].iter_mut().zip(self.stereo[..read].as_chunks::<2>().0) {
            *out = frame[0] * 0.5 + frame[1] * 0.5;
        }
        Ok(read / 2)
    }
}

/// Conversion de frequence menee par la sortie (`WdlResamplingSampleProvider`).
pub(crate) struct Resampled<S> {
    source: S,
    channels: usize,
    resampler: WdlResampler,
}

impl<S: SampleProvider> Resampled<S> {
    pub fn new(source: S, channels: usize, rate_in: u32, rate_out: u32) -> Self {
        Resampled {
            source,
            channels,
            resampler: WdlResampler::new(FeedMode::Output, rate_in, rate_out, channels),
        }
    }
}

impl<S: SampleProvider> SampleProvider for Resampled<S> {
    fn read(&mut self, buffer: &mut [f32], offset: usize, count: usize) -> Result<usize, AudioError> {
        let frames = count / self.channels;
        let input = self.resampler.prepare(frames);
        let wanted = input.len();
        let provided = self.source.read(input, 0, wanted)? / self.channels;
        Ok(self.resampler.process(buffer, offset, provided, frames) * self.channels)
    }

    fn reset(&mut self) {
        self.resampler.reset();
    }
}

impl SampleProvider for Box<dyn SampleProvider> {
    fn read(&mut self, buffer: &mut [f32], offset: usize, count: usize) -> Result<usize, AudioError> {
        (**self).read(buffer, offset, count)
    }

    fn reset(&mut self) {
        (**self).reset();
    }
}
