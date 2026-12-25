//! Lecteur AIFF (`AiffFileReader`) : PCM entier, AIFC seulement sans compression.

use std::fs::File;
use std::io::{BufReader, Seek};

use radio_audio::AudioError;

use super::wave_format::WaveFormat;
use super::wave_stream::{DataChunk, WaveStream, header_bytes};

pub(crate) struct AiffFileReader {
    format: WaveFormat,
    data: DataChunk,
}

fn invalid(message: &str) -> AudioError {
    AudioError::InvalidData(message.to_owned())
}

impl AiffFileReader {
    pub fn open(path: &str) -> Result<Self, AudioError> {
        let file = File::open(path)?;
        let file_length = i64::try_from(file.metadata()?.len()).unwrap_or(i64::MAX);
        let mut reader = BufReader::new(file);
        let (format, start, length) = read_header(&mut reader, file_length)?;
        let data = DataChunk::new(reader.into_inner(), start, length, &format)?;
        Ok(AiffFileReader { format, data })
    }
}

fn read_u32(reader: &mut BufReader<File>) -> Result<u32, AudioError> {
    Ok(u32::from_be_bytes(header_bytes(reader)?))
}

fn read_u16(reader: &mut BufReader<File>) -> Result<u16, AudioError> {
    Ok(u16::from_be_bytes(header_bytes(reader)?))
}

fn position(reader: &mut BufReader<File>) -> Result<i64, AudioError> {
    Ok(i64::try_from(reader.stream_position()?).unwrap_or(i64::MAX))
}

fn read_header(reader: &mut BufReader<File>, file_length: i64) -> Result<(WaveFormat, i64, i64), AudioError> {
    if &header_bytes::<4>(reader)? != b"FORM" {
        return Err(invalid("Not an AIFF file - no FORM header."));
    }
    read_u32(reader)?; // taille du fichier
    let compressible = match &header_bytes::<4>(reader)? {
        b"AIFC" => true,
        b"AIFF" => false,
        _ => return Err(invalid("Not an AIFF file - no AIFF/AIFC header.")),
    };

    let mut format = None;
    let mut data = None;
    while position(reader)? < file_length {
        let start = position(reader)?;
        let name = header_bytes::<4>(reader)?;
        let length = read_u32(reader)?;
        let content = i64::from(length);
        let after = position(reader)?;
        if &name == b"\0\0\0\0" || after + content > file_length {
            break;
        }
        // Un octet complete les blocs impairs ; certains logiciels l'oublient a la fin du fichier (NAudio ignorait alors le bloc).
        let length = (content + content % 2).min(file_length - after);
        let rest = match &name {
            b"COMM" => {
                let channels = read_u16(reader)?;
                read_u32(reader)?; // nombre de frames
                let bits = read_u16(reader)?;
                let rate = from_ieee_extended(header_bytes(reader)?) as u32;
                if channels == 0 || channels > i16::MAX as u16 {
                    return Err(AudioError::InvalidArgument(
                        "Channels must be 1 or greater (Parameter 'channels')".to_owned(),
                    ));
                }
                format = Some(WaveFormat::pcm(rate, bits, channels));
                if length > 18 && compressible {
                    // Dans un AIFC, le nom de la compression suit.
                    if !header_bytes::<4>(reader)?.eq_ignore_ascii_case(b"none") {
                        return Err(invalid("Compressed AIFC is not supported."));
                    }
                    length - 22
                } else {
                    length - 18
                }
            }
            b"SSND" => {
                let offset = read_u32(reader)?;
                read_u32(reader)?; // taille de bloc
                // Ni le decalage ni l'octet de bourrage ne sont du son (NAudio les jouait).
                data = Some((start + 16 + i64::from(offset), (content - 8 - i64::from(offset)).max(0)));
                length - 8
            }
            _ => length,
        };
        if rest < 0 {
            return Err(invalid("Non-negative number required."));
        }
        reader.seek_relative(rest)?;
    }
    let format = format.ok_or_else(|| invalid("Invalid AIFF file - No COMM chunk found."))?;
    let (start, length) = data.ok_or_else(|| invalid("Invalid AIFF file - No SSND chunk found."))?;
    Ok((format, start, length))
}

/// Nombre flottant de 80 bits (frequence d'un AIFF).
fn from_ieee_extended(bytes: [u8; 10]) -> f64 {
    let exponent = i32::from(bytes[0] & 0x7F) << 8 | i32::from(bytes[1]);
    let high = u32::from_be_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]);
    let low = u32::from_be_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]);
    let value = match (exponent, high, low) {
        (0, 0, 0) => 0.0,
        (0x7FFF, ..) => f64::NAN,
        _ => f64::from(high) * 2f64.powi(exponent - 16383 - 31) + f64::from(low) * 2f64.powi(exponent - 16383 - 63),
    };
    if bytes[0] & 0x80 != 0 { -value } else { value }
}

impl WaveStream for AiffFileReader {
    fn wave_format(&self) -> &WaveFormat {
        &self.format
    }

    fn length(&self) -> i64 {
        self.data.length()
    }

    fn position(&self) -> i64 {
        self.data.position()
    }

    fn set_position(&mut self, position: i64) -> Result<(), AudioError> {
        self.data.set_position(position)
    }

    /// Les octets de l'AIFF sont dans l'ordre inverse de celui du PC, et ses 8 bits sont signes (ceux du WAV ne le sont pas).
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, AudioError> {
        let read = self.data.read(buffer)?;
        let bytes = usize::from(self.format.bits_per_sample / 8);
        if !matches!(self.format.bits_per_sample, 8 | 16 | 24 | 32) {
            return Err(invalid("Unsupported PCM format."));
        }
        for sample in buffer[..read].chunks_exact_mut(bytes) {
            sample.reverse();
            if bytes == 1 {
                sample[0] ^= 0x80;
            }
        }
        Ok(read)
    }
}
