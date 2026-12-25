//! Pics d'un fichier WAV. Porte de `WavPeakReader.cs`.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use radio_audio::analysis::WaveformBuilder;
use radio_contracts::WaveformDto;

/// Colonne d'onde de la base.
pub const MS_PER_COLUMN: i32 = 20;

/// Échantillons décodés par bloc, tous canaux confondus.
const SAMPLES_PER_BLOCK: usize = 8192;

/// Pics d'un fichier WAV lisible localement (la prise de voice tracking, PCM 16 / 24 / 32 bits ou flottant 32 bits, mono ou multi), au format de la base (un octet par colonne de 20 ms, échelle
/// racine carrée de [`WaveformBuilder`]) : après le STOP, l'onde de la prise dessinée à la volée pendant l'enregistrement est remplacée par des pics propres calculés sur le fichier. Lecture en
/// flux par blocs, sans décodeur externe. `None` si le fichier n'est pas un WAV PCM lisible : la vue garde l'onde en direct.
pub fn try_read(path: &Path, ms_per_column: i32) -> Option<WaveformDto> {
    if path.as_os_str().is_empty() || ms_per_column <= 0 {
        return None;
    }
    read(&mut BufReader::new(File::open(path).ok()?), ms_per_column).ok()?
}

struct Format {
    channels: usize,
    sample_rate: u32,
    bits: u16,
    tag: u16,
}

/// Lit un flux RIFF/WAVE positionné au début ; `None` si l'en-tête n'est pas exploitable.
pub fn read(stream: &mut (impl Read + Seek), ms_per_column: i32) -> io::Result<Option<WaveformDto>> {
    let mut header = [0u8; 12];
    if fill(stream, &mut header)? < header.len() || &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
        return Ok(None);
    }
    let mut format = None;
    let mut chunk = [0u8; 8];
    while fill(stream, &mut chunk)? == chunk.len() {
        let size = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        let padding = i64::from(size & 1);
        match &chunk[..4] {
            b"fmt " => {
                // Taille annoncée fausse (fichier abîmé) : rien n'est réservé d'avance, un bloc trop court n'est pas un format.
                let mut fmt = Vec::new();
                stream.by_ref().take(u64::from(size)).read_to_end(&mut fmt)?;
                if fmt.len() < size as usize || fmt.len() < 16 {
                    return Ok(None);
                }
                format = Some(parse_format(&fmt));
                stream.seek(SeekFrom::Current(padding))?;
            }
            b"data" => {
                let Some(format) = format.filter(|f: &Format| f.channels > 0 && f.sample_rate > 0) else {
                    return Ok(None);
                };
                return if matches!((format.tag, format.bits), (1, 16 | 24 | 32) | (3, 32)) {
                    read_data(stream, size, &format, ms_per_column).map(Some)
                } else {
                    Ok(None)
                };
            }
            // Autre bloc (LIST, fact…) : sauté.
            _ => {
                stream.seek(SeekFrom::Current(i64::from(size) + padding))?;
            }
        }
    }
    Ok(None)
}

fn parse_format(fmt: &[u8]) -> Format {
    let u16_at = |i: usize| u16::from_le_bytes([fmt[i], fmt[i + 1]]);
    let tag = u16_at(0);
    let rate = i32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
    Format {
        channels: usize::from(u16_at(2)),
        sample_rate: u32::try_from(rate).unwrap_or(0),
        bits: u16_at(14),
        // WAVE_FORMAT_EXTENSIBLE : le sous-format.
        tag: if tag == 0xFFFE && fmt.len() >= 26 { u16_at(24) } else { tag },
    }
}

fn read_data(stream: &mut impl Read, data_bytes: u32, format: &Format, ms_per_column: i32) -> io::Result<WaveformDto> {
    let bytes_per_sample = usize::from(format.bits / 8);
    let frame_bytes = bytes_per_sample * format.channels;
    let mut builder = WaveformBuilder::with_resolution(format.sample_rate, format.channels, ms_per_column);
    let block_frames = (SAMPLES_PER_BLOCK / format.channels).max(1);
    let mut bytes = vec![0u8; block_frames * frame_bytes];
    let mut floats = Vec::with_capacity(block_frames * format.channels);
    // Taille absente (fichier non finalisé) : jusqu'à la fin.
    let limit = if matches!(data_bytes, 0 | u32::MAX) {
        u64::MAX
    } else {
        u64::from(data_bytes)
    };
    let mut data = stream.take(limit);
    loop {
        let read = fill(&mut data, &mut bytes)?;
        let frames = read / frame_bytes;
        if frames == 0 {
            break;
        }
        floats.clear();
        floats.extend(
            bytes[..frames * frame_bytes]
                .chunks_exact(bytes_per_sample)
                .map(|s| decode(s, format.tag == 3)),
        );
        builder.process(&floats, frames);
    }
    let wave = builder.build();
    Ok(WaveformDto {
        duration_ms: wave.duration_ms,
        ms_per_column: wave.ms_per_column,
        peaks: wave.peaks,
    })
}

fn decode(sample: &[u8], is_float: bool) -> f32 {
    match *sample {
        [a, b] => f32::from(i16::from_le_bytes([a, b])) / 32_768.0,
        [a, b, c] => (i32::from_le_bytes([0, a, b, c]) >> 8) as f32 / 8_388_608.0,
        [a, b, c, d] if is_float => f32::from_le_bytes([a, b, c, d]),
        [a, b, c, d] => i32::from_le_bytes([a, b, c, d]) as f32 / 2_147_483_648.0,
        _ => 0.0,
    }
}

/// Remplit le tampon ; moins que sa taille = fin du flux.
fn fill(stream: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut done = 0;
    while done < buffer.len() {
        match stream.read(&mut buffer[done..]) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}
