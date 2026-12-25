//! Lecteur WAV (`WaveFileReader`), RF64 compris.

use std::fs::File;
use std::io::{BufReader, Seek, SeekFrom};

use radio_audio::AudioError;

use super::wave_format::WaveFormat;
use super::wave_stream::{DataChunk, WaveStream, header_bytes, read_full};

/// Octets de codage que NAudio garde au plus derriere l'en-tete du format.
const MAX_EXTRA: usize = 100;

pub(crate) struct WaveFileReader {
    pub format: WaveFormat,
    data: DataChunk,
}

fn invalid(message: &str) -> AudioError {
    AudioError::InvalidData(message.to_owned())
}

impl WaveFileReader {
    pub fn open(path: &str) -> Result<Self, AudioError> {
        let file = File::open(path)?;
        let file_length = file.metadata()?.len();
        let mut reader = BufReader::new(file);
        let header = read_header(&mut reader, file_length)?;
        let data = DataChunk::new(reader.into_inner(), header.data_start, header.data_length, &header.format)?;
        Ok(WaveFileReader {
            format: header.format,
            data,
        })
    }
}

struct Header {
    format: WaveFormat,
    data_start: i64,
    data_length: i64,
}

type Source = BufReader<File>;

fn read_u32(reader: &mut Source) -> Result<u32, AudioError> {
    Ok(u32::from_le_bytes(header_bytes(reader)?))
}

fn read_i64(reader: &mut Source) -> Result<i64, AudioError> {
    Ok(i64::from_le_bytes(header_bytes(reader)?))
}

fn read_header(reader: &mut Source, file_length: u64) -> Result<Header, AudioError> {
    let is_rf64 = match &header_bytes::<4>(reader)? {
        b"RF64" => true,
        b"RIFF" => false,
        _ => return Err(invalid("Not a WAVE file - no RIFF header")),
    };
    let mut riff_size = i64::from(read_u32(reader)?);
    if &header_bytes::<4>(reader)? != b"WAVE" {
        return Err(invalid("Not a WAVE file - no WAVE header"));
    }
    let file_length = i64::try_from(file_length).unwrap_or(i64::MAX);
    let mut data_length = 0;
    if is_rf64 {
        if &header_bytes::<4>(reader)? != b"ds64" {
            return Err(invalid("Invalid RF64 WAV file - No ds64 chunk found"));
        }
        let chunk_size = i64::from(read_u32(reader)? as i32);
        riff_size = read_i64(reader)?;
        data_length = read_i64(reader)?;
        read_i64(reader)?; // nombre d'echantillons
        if chunk_size < 24 {
            return Err(invalid("Non-negative number required."));
        }
        skip(reader, chunk_size - 24)?;
    }

    let mut format = None;
    let mut data_start = None;
    // Le fichier a parfois plus de donnees que n'en annonce l'en-tete RIFF. Il faut au moins 8 octets pour un en-tete de bloc.
    let stop = riff_size.saturating_add(8).min(file_length);
    while position(reader)? <= stop - 8 {
        let id = header_bytes::<4>(reader)?;
        let length = read_u32(reader)?;
        match &id {
            b"data" => {
                data_start = Some(position(reader)?);
                if !is_rf64 {
                    data_length = length.into(); // en RF64, deja lue
                }
                skip(reader, length.into())?;
            }
            b"fmt " => format = Some(read_format(reader, length)?),
            _ => {
                // Bloc tronque : tolere si le format et les donnees sont deja connus.
                if i64::from(length) > file_length - position(reader)? {
                    break;
                }
                skip(reader, length.into())?;
            }
        }
        // Les blocs sont alignes sur deux octets ; certains logiciels oublient l'octet de bourrage.
        if length % 2 != 0 && peek(reader)? == Some(0) {
            skip(reader, 1)?;
        }
    }
    Ok(Header {
        format: format.ok_or_else(|| invalid("Invalid WAV file - No fmt chunk found"))?,
        data_start: data_start.ok_or_else(|| invalid("Invalid WAV file - No data chunk found"))?,
        data_length,
    })
}

fn position(reader: &mut Source) -> Result<i64, AudioError> {
    Ok(i64::try_from(reader.stream_position()?).unwrap_or(i64::MAX))
}

fn skip(reader: &mut Source, bytes: i64) -> Result<(), AudioError> {
    reader.seek_relative(bytes)?;
    Ok(())
}

fn peek(reader: &mut Source) -> Result<Option<u8>, AudioError> {
    let here = reader.stream_position()?;
    let mut byte = [0];
    let read = read_full(reader, &mut byte)?;
    reader.seek(SeekFrom::Start(here))?;
    Ok((read == 1).then_some(byte[0]))
}

fn read_format(reader: &mut Source, length: u32) -> Result<WaveFormat, AudioError> {
    if length < 16 {
        return Err(invalid("Invalid WaveFormat Structure"));
    }
    let mut format = WaveFormat::from_header(&header_bytes(reader)?);
    if length > 16 {
        // La taille annoncee ne compte pas : seule celle du bloc fait foi.
        header_bytes::<2>(reader)?;
        let extra = usize::try_from(length.saturating_sub(18)).unwrap_or(usize::MAX);
        if extra > MAX_EXTRA {
            return Err(AudioError::InvalidArgument(format!(
                "Format WAV illisible : {extra} octets de codage, {MAX_EXTRA} au plus."
            )));
        }
        format.extra = vec![0; extra];
        read_full(reader, &mut format.extra)?;
    }
    Ok(format)
}

impl WaveStream for WaveFileReader {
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

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, AudioError> {
        self.data.read(buffer)
    }
}
