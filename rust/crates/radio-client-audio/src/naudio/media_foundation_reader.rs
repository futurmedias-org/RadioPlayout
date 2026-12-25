//! Lecture d'un fichier decode par Windows (`MediaFoundationReader`) : la partie qui n'a pas besoin de Media Foundation.

use std::ops::Range;

use radio_audio::AudioError;

use super::wave_format::WaveFormat;
use super::wave_stream::WaveStream;

pub(crate) const FLAG_END_OF_STREAM: u32 = 0x2;
pub(crate) const FLAG_CURRENT_TYPE_CHANGED: u32 = 0x20;

/// Un fichier ouvert par Media Foundation, decode en PCM.
pub(crate) trait MediaSource: Send {
    /// Format de sortie du moment.
    fn format(&self) -> Result<WaveFormat, AudioError>;
    /// En unites de 100 ns ; `None` : le fichier ne le dit pas.
    fn duration(&self) -> Result<Option<i64>, AudioError>;
    /// En unites de 100 ns.
    fn seek(&mut self, time: i64) -> Result<(), AudioError>;
    /// Lit le bloc suivant dans `block` et rend les indicateurs `MF_SOURCE_READERF_*`. Faux : aucun bloc n'est venu avec.
    fn read_sample(&mut self, block: &mut Vec<u8>) -> Result<(u32, bool), AudioError>;
}

pub(crate) struct MediaFoundationReader {
    source: Box<dyn MediaSource>,
    format: WaveFormat,
    length: i64,
    position: i64,
    /// Position demandee ; appliquee a la lecture suivante.
    reposition_to: Option<i64>,
    /// Bloc decode, et ce qui n'en est pas encore livre.
    block: Vec<u8>,
    left: Range<usize>,
}

const SECOND: i64 = 10_000_000;

impl MediaFoundationReader {
    pub fn new(source: Box<dyn MediaSource>) -> Result<Self, AudioError> {
        let format = source.format()?;
        let length = source.duration()?.unwrap_or(0).wrapping_mul(format.average_bytes_per_second.into()) / SECOND;
        Ok(MediaFoundationReader {
            source,
            format,
            length,
            position: 0,
            reposition_to: None,
            block: Vec::new(),
            left: 0..0,
        })
    }

    fn take(&mut self, buffer: &mut [u8]) -> usize {
        let count = buffer.len().min(self.left.len());
        buffer[..count].copy_from_slice(&self.block[self.left.start..][..count]);
        self.left.start += count;
        count
    }
}

/// Indicateurs tels que .NET les ecrit.
fn flag_names(flags: u32) -> String {
    const NAMES: [(u32, &str); 7] = [
        (0x1, "ERROR"),
        (0x2, "ENDOFSTREAM"),
        (0x4, "NEWSTREAM"),
        (0x10, "NATIVEMEDIATYPECHANGED"),
        (0x20, "CURRENTMEDIATYPECHANGED"),
        (0x100, "STREAMTICK"),
        (0x200, "ALLEFFECTSREMOVED"),
    ];
    let known = NAMES.iter().fold(0, |all, (flag, _)| all | flag);
    if flags & !known != 0 {
        return flags.to_string();
    }
    let names: Vec<_> = NAMES
        .iter()
        .filter(|(flag, _)| flags & flag != 0)
        .map(|(_, name)| format!("MF_SOURCE_READERF_{name}"))
        .collect();
    names.join(", ")
}

impl WaveStream for MediaFoundationReader {
    fn wave_format(&self) -> &WaveFormat {
        &self.format
    }

    fn length(&self) -> i64 {
        self.length
    }

    fn position(&self) -> i64 {
        self.position
    }

    fn set_position(&mut self, position: i64) -> Result<(), AudioError> {
        if position < 0 {
            return Err(AudioError::InvalidArgument(
                "Position cannot be less than 0 (Parameter 'value')".to_owned(),
            ));
        }
        self.reposition_to = Some(position);
        self.position = position;
        Ok(())
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, AudioError> {
        if let Some(position) = self.reposition_to {
            self.source
                .seek(position.wrapping_mul(SECOND) / i64::from(self.format.average_bytes_per_second).max(1))?;
            self.left = 0..0;
            self.reposition_to = None;
        }
        let mut done = self.take(buffer);
        while done < buffer.len() {
            self.left = 0..0; // tout est livre, et le bloc va etre remplace
            let (flags, has_sample) = self.source.read_sample(&mut self.block)?;
            if flags & FLAG_END_OF_STREAM != 0 {
                break;
            }
            if flags & FLAG_CURRENT_TYPE_CHANGED != 0 {
                self.format = self.source.format()?;
            } else if flags != 0 {
                return Err(AudioError::InvalidOperation(format!(
                    "MediaFoundationReadError {}",
                    flag_names(flags)
                )));
            }
            if !has_sample {
                return Err(AudioError::InvalidOperation(
                    "Object reference not set to an instance of an object.".to_owned(),
                ));
            }
            self.left = 0..self.block.len();
            done += self.take(&mut buffer[done..]);
        }
        self.position += done as i64;
        Ok(done)
    }
}
