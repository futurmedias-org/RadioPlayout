//! Fichier audio lu en float (`AudioFileReader`) : WAV et AIFF ici, le reste par Media Foundation.

use std::sync::{Arc, Mutex};

use radio_audio::{AudioError, TimeSpan};

use super::aiff_file_reader::AiffFileReader;
use super::block_align_reduction_stream::BlockAlignReductionStream;
use super::sample_providers::{SampleProvider, SourceKind, WaveToSample};
use super::wave_file_reader::WaveFileReader;
use super::wave_format::{IEEE_FLOAT, PCM, WaveFormat};
use super::wave_format_conversion::{CodecManager, WaveFormatConversionStream};
use super::wave_stream::WaveStream;
use crate::{lock, system};

/// Le fichier et sa conversion en float ; partage entre la chaine de lecture et le positionnement.
struct Reader {
    stream: Box<dyn WaveStream>,
    convert: WaveToSample,
}

#[derive(Clone)]
pub(crate) struct AudioFileReader {
    reader: Arc<Mutex<Reader>>,
    pub sample_rate: u32,
    pub channels: usize,
    source_frame_bytes: i64,
    /// Octets par seconde du float rendu : positions et durees s'expriment dans ce format.
    average_bytes_per_second: i64,
    length: i64,
}

fn has_extension(path: &str, extension: &str) -> bool {
    let (path, extension) = (path.as_bytes(), extension.as_bytes());
    path.len() >= extension.len() && path[path.len() - extension.len()..].eq_ignore_ascii_case(extension)
}

fn open_stream(path: &str, codecs: &dyn CodecManager) -> Result<Box<dyn WaveStream>, AudioError> {
    if has_extension(path, ".wav") {
        let mut reader = WaveFileReader::open(path)?;
        // PCM ou float ranges dans l'en-tete etendu (24 bits, multicanal) : NAudio les confiait aux codecs, qui ne le connaissent pas.
        reader.format = reader.format.to_standard();
        if matches!(reader.wave_format().tag, PCM | IEEE_FLOAT) {
            return Ok(Box::new(reader));
        }
        let pcm = WaveFormatConversionStream::to_pcm(Box::new(reader), codecs)?;
        Ok(Box::new(BlockAlignReductionStream::new(Box::new(pcm))))
    } else if has_extension(path, ".aiff") || has_extension(path, ".aif") {
        Ok(Box::new(AiffFileReader::open(path)?))
    } else {
        system::open_media_file(path)
    }
}

impl AudioFileReader {
    pub fn open(path: &str) -> Result<Self, AudioError> {
        Self::open_with(path, system::codecs())
    }

    pub fn open_with(path: &str, codecs: &dyn CodecManager) -> Result<Self, AudioError> {
        let stream = open_stream(path, codecs)?;
        let format = stream.wave_format().clone();
        let convert = WaveToSample::new(SourceKind::of(&format)?);
        let output = WaveFormat::ieee_float(format.sample_rate, format.channels);
        let source_frame_bytes = i64::from(format.bits_per_sample / 8) * i64::from(format.channels);
        if source_frame_bytes == 0 {
            return Err(AudioError::InvalidData("Attempted to divide by zero.".to_owned()));
        }
        let length = i64::from(output.block_align) * (stream.length() / source_frame_bytes);
        Ok(AudioFileReader {
            reader: Arc::new(Mutex::new(Reader { stream, convert })),
            sample_rate: format.sample_rate,
            channels: format.channels.into(),
            source_frame_bytes,
            average_bytes_per_second: output.average_bytes_per_second.into(),
            length,
        })
    }

    pub fn total_time(&self) -> TimeSpan {
        TimeSpan::from_secs_f64(self.length as f64 / self.average_bytes_per_second as f64)
    }

    pub fn set_current_time(&self, time: TimeSpan) -> Result<(), AudioError> {
        let position = (time.total_seconds() * self.average_bytes_per_second as f64) as i64;
        let frame = position / (4 * self.channels as i64);
        lock(&self.reader)
            .stream
            .set_position(self.source_frame_bytes.saturating_mul(frame))
    }
}

impl SampleProvider for AudioFileReader {
    fn read(&mut self, buffer: &mut [f32], offset: usize, count: usize) -> Result<usize, AudioError> {
        let Reader { stream, convert } = &mut *lock(&self.reader);
        convert.read(&mut **stream, &mut buffer[offset..offset + count])
    }
}
