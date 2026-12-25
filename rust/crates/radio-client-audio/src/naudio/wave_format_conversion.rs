//! Fichiers WAV compresses (ADPCM, A-law, mu-law, GSM...) : decodes par les codecs ACM de Windows (`WaveFormatConversionStream`).

use radio_audio::AudioError;

use super::wave_format::{G723, WaveFormat};
use super::wave_stream::WaveStream;

/// Gestionnaire des codecs de Windows (ACM).
pub(crate) trait CodecManager {
    /// Format PCM que Windows propose pour ce codage.
    fn suggest_pcm(&self, compressed: &WaveFormat) -> Result<WaveFormat, AudioError>;
    fn open(&self, source: &WaveFormat, target: &WaveFormat, source_bytes: usize) -> Result<Box<dyn Codec>, AudioError>;
}

/// Conversion ouverte, avec son tampon d'entree et son tampon de sortie.
pub(crate) trait Codec: Send {
    fn source(&mut self) -> &mut [u8];
    fn target(&self) -> &[u8];
    /// Convertit le debut du tampon d'entree. Rend les octets consommes et les octets produits.
    fn convert(&mut self, bytes: usize, first: bool) -> Result<(usize, usize), AudioError>;
}

/// Erreur d'une fonction ACM, avec le nom que NAudio donne au code (`MmException`).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn acm_error(code: u32, function: &str) -> AudioError {
    let name = match code {
        1 => "UnspecifiedError",
        2 => "BadDeviceId",
        3 => "NotEnabled",
        4 => "AlreadyAllocated",
        5 => "InvalidHandle",
        6 => "NoDriver",
        7 => "MemoryAllocationError",
        8 => "NotSupported",
        9 => "BadErrorNumber",
        10 => "InvalidFlag",
        11 => "InvalidParameter",
        12 => "HandleBusy",
        512 => "AcmNotPossible",
        513 => "AcmBusy",
        514 => "AcmHeaderUnprepared",
        515 => "AcmCancelled",
        other => return AudioError::InvalidOperation(format!("{other} calling {function}")),
    };
    AudioError::InvalidOperation(format!("{name} calling {function}"))
}

pub(crate) struct WaveFormatConversionStream {
    source: Box<dyn WaveStream>,
    codec: Box<dyn Codec>,
    target_format: WaveFormat,
    length: i64,
    position: i64,
    read_size: usize,
    /// Sortie deja convertie et pas encore livree, dans le tampon du codec.
    leftover_target: std::ops::Range<usize>,
    /// Entree que le codec n'a pas consommee, au debut de son tampon.
    leftover_source: usize,
    first: bool,
}

impl WaveFormatConversionStream {
    pub fn to_pcm(source: Box<dyn WaveStream>, codecs: &dyn CodecManager) -> Result<Self, AudioError> {
        let source_format = source.wave_format();
        let mut target_format = codecs.suggest_pcm(source_format)?;
        if target_format.sample_rate < 8000 {
            if source_format.tag != G723 {
                return Err(AudioError::InvalidOperation(
                    "Invalid suggested output format, please explicitly provide a target format".to_owned(),
                ));
            }
            target_format = WaveFormat::pcm(8000, 16, 1);
        }
        let block_align = usize::from(source_format.block_align).max(1);
        let rate = source_format.average_bytes_per_second as usize;
        let buffer_size = rate.max(65536) / block_align * block_align;
        let mut codec = codecs.open(source_format, &target_format, buffer_size)?;
        let mut stream = WaveFormatConversionStream {
            read_size: rate.min(codec.source().len()) / block_align * block_align,
            length: 0,
            position: 0,
            leftover_target: 0..0,
            leftover_source: 0,
            first: true,
            source,
            codec,
            target_format,
        };
        stream.length = stream.source_to_target(stream.source.length());
        Ok(stream)
    }

    fn rates(&self) -> (i64, i64) {
        let source = self.source.wave_format().average_bytes_per_second;
        (
            i64::from(source).max(1),
            i64::from(self.target_format.average_bytes_per_second).max(1),
        )
    }

    fn source_to_target(&self, bytes: i64) -> i64 {
        let (source, target) = self.rates();
        let estimate = bytes.saturating_mul(target) / source;
        estimate - estimate % i64::from(self.target_format.block_align).max(1)
    }

    fn target_to_source(&self, bytes: i64) -> i64 {
        let (source, target) = self.rates();
        let estimate = bytes.saturating_mul(source) / target;
        estimate - estimate % i64::from(self.source.wave_format().block_align).max(1)
    }
}

impl WaveStream for WaveFormatConversionStream {
    fn wave_format(&self) -> &WaveFormat {
        &self.target_format
    }

    fn length(&self) -> i64 {
        self.length
    }

    fn position(&self) -> i64 {
        self.position
    }

    fn set_position(&mut self, position: i64) -> Result<(), AudioError> {
        let position = position - position % i64::from(self.target_format.block_align).max(1);
        self.source.set_position(self.target_to_source(position))?;
        self.position = self.source_to_target(self.source.position());
        self.leftover_target = 0..0;
        self.leftover_source = 0;
        self.first = true;
        Ok(())
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, AudioError> {
        let block_align = usize::from(self.target_format.block_align).max(1);
        let count = buffer.len() / block_align * block_align;
        let mut done = 0;
        while done < count {
            let ready = self.leftover_target.len().min(count - done);
            if ready > 0 {
                let from = self.leftover_target.start;
                buffer[done..done + ready].copy_from_slice(&self.codec.target()[from..from + ready]);
                self.leftover_target.start += ready;
                done += ready;
                if done >= count {
                    break;
                }
            }

            let held = self.leftover_source;
            let size = self.read_size.min(self.codec.source().len() - held);
            let available = held + self.source.read(&mut self.codec.source()[held..held + size])?;
            if available == 0 {
                break; // fin du fichier
            }
            let whole = available - available % usize::from(self.source.wave_format().block_align).max(1);
            let (consumed, produced) = self.codec.convert(whole, self.first)?;
            self.first = false;
            if consumed == 0 {
                break; // le codec n'en fera rien de plus
            }
            self.leftover_source = available - consumed;
            self.codec.source().copy_within(consumed..available, 0);
            if produced == 0 {
                break;
            }
            self.leftover_target = 0..produced;
        }
        self.position += done as i64;
        Ok(done)
    }
}
