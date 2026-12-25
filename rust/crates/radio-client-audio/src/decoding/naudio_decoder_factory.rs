use std::path::Path;

use radio_audio::{AudioDecoder, AudioDecoderFactory, AudioError, AudioFormat, TimeSpan};

use crate::naudio::audio_file_reader::AudioFileReader;
use crate::naudio::sample_providers::{MonoToStereo, Resampled, SampleProvider, StereoToMono};

const EXTENSIONS: [&str; 9] = ["wav", "aiff", "aif", "mp3", "mp2", "m4a", "aac", "mp4", "wma"];

/// Decodeur de secours, quand FFmpeg manque : WAV et AIFF natifs, MP3, AAC, M4A et WMA par Media Foundation (Windows). FLAC, OGG et Opus
/// n'en font pas partie.
#[derive(Clone, Copy, Debug, Default)]
pub struct NAudioDecoderFactory;

/// `Path.GetExtension` du C#, sans le point.
fn extension(path: &str) -> &str {
    let name = path
        .rsplit(|c| c == '/' || (cfg!(windows) && matches!(c, '\\' | ':')))
        .next()
        .unwrap_or(path);
    name.rsplit_once('.').map_or("", |(_, extension)| extension)
}

impl AudioDecoderFactory for NAudioDecoderFactory {
    fn supports(&self, path: &str) -> bool {
        EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(extension(path)))
    }

    fn open(&self, path: &str, target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        if !Path::new(path).is_file() {
            return Err(AudioError::FileNotFound {
                message: "Fichier audio introuvable.".to_owned(),
                path: path.to_owned(),
            });
        }
        Ok(Box::new(NAudioDecoder::new(AudioFileReader::open(path)?, target)?))
    }
}

pub(crate) struct NAudioDecoder {
    reader: AudioFileReader,
    provider: Box<dyn SampleProvider>,
    format: AudioFormat,
}

impl NAudioDecoder {
    pub fn new(reader: AudioFileReader, target: AudioFormat) -> Result<Self, AudioError> {
        let source = reader.clone();
        let mut provider: Box<dyn SampleProvider> = match (reader.channels, target.channels) {
            (1, 2) => Box::new(MonoToStereo { source, mono: Vec::new() }),
            (2, 1) => Box::new(StereoToMono {
                source,
                stereo: Vec::new(),
            }),
            (from, to) if from == to => Box::new(source),
            (from, to) => return Err(AudioError::NotSupported(format!("Nombre de canaux non supporte : {from} -> {to}"))),
        };
        if reader.sample_rate != target.sample_rate {
            provider = Box::new(Resampled::new(provider, target.channels, reader.sample_rate, target.sample_rate));
        }
        Ok(NAudioDecoder {
            reader,
            provider,
            format: target,
        })
    }
}

impl AudioDecoder for NAudioDecoder {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn total_duration(&self) -> Option<TimeSpan> {
        Some(self.reader.total_time())
    }

    /// Deplace la lecture. (En C#, le reechantillonneur rendait encore quelques frames de l'ancienne position.)
    fn seek(&mut self, position: TimeSpan) -> Result<(), AudioError> {
        self.reader.set_current_time(position.max(TimeSpan::ZERO))?;
        self.provider.reset();
        Ok(())
    }

    fn read(&mut self, interleaved: &mut [f32], frames: usize) -> Result<usize, AudioError> {
        let samples = frames * self.format.channels;
        let mut total = 0;
        // Certaines sources rendent moins que demande sans etre en fin de flux : on boucle.
        while total < samples {
            let read = self.provider.read(interleaved, total, samples - total)?;
            if read == 0 {
                break;
            }
            total += read;
        }
        Ok(total / self.format.channels)
    }
}
