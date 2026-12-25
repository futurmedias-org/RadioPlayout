//! Lecture et decoupe des fichiers de piges, sans decodeur : MP3 (trames MPEG Layer III lues une a une : duree exacte, debit constant ou variable, balise ID3v2
//! et trame Xing / Info ignorees) et WAV PCM (morceau « data »). Un extrait garde le format de la pige : trames MP3 entieres recopiees telles quelles,
//! echantillons WAV a l'octet pres.

use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
};

use radio_client_core::{Error, Result};

const BUFFER: usize = 1 << 16;
const BITRATES_V1: [i32; 16] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0];
const BITRATES_V2: [i32; 16] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0];

/// Une trame MP3 : position et longueur dans le fichier, debut et duree en ms.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mp3Frame {
    pub offset: u64,
    pub length: u64,
    pub start_ms: f64,
    pub duration_ms: f64,
}

/// Lit jusqu'a remplir `buffer`, ou la fin du fichier.
fn fill(from: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut read = 0;
    while read < buffer.len() {
        match from.read(&mut buffer[read..]) {
            Ok(0) => break,
            Ok(count) => read += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(read)
}

pub fn is_wav(path: &Path) -> io::Result<bool> {
    let mut head = [0; 12];
    let read = fill(&mut File::open(path)?, &mut head)?;
    Ok(read == 12 && head.starts_with(b"RIFF") && head.ends_with(b"WAVE"))
}

/// Duree du fichier en millisecondes ; 0 s'il est illisible.
pub fn duration_ms(path: &Path) -> i32 {
    let read = || -> io::Result<i32> {
        if is_wav(path)? {
            return Ok(Wav::read(path)?.map_or(0, |wav| wav.duration_ms(wav.data_bytes)));
        }
        let mut end = 0.0;
        for frame in Mp3Frames::open(path)? {
            let frame = frame?;
            end = frame.start_ms + frame.duration_ms;
        }
        Ok(end.round_ties_even() as i32)
    };
    read().unwrap_or(0)
}

/// Extension a garder pour un extrait.
pub fn extension_of(path: &Path) -> &'static str {
    if is_wav(path).unwrap_or(false) { ".wav" } else { ".mp3" }
}

/// Ecrit [`start_ms`, `end_ms`[ de la pige dans `target`, d'un coup (« .part » puis renommage). Rend la duree ecrite en ms, au plus pres des trames.
pub fn write_excerpt(source: &Path, start_ms: i32, end_ms: i32, target: &Path) -> Result<i32> {
    if end_ms <= start_ms {
        return Err(Error::InvalidArgument("la fin de l'extrait doit suivre son début".to_owned()));
    }
    if let Some(folder) = target.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut temporary = target.as_os_str().to_owned();
    temporary.push(".part");
    let mut input = File::open(source)?;
    let mut output = BufWriter::with_capacity(BUFFER, File::create(&temporary)?);
    let written = match Wav::read(source)? {
        Some(wav) => {
            let from = wav.at(start_ms);
            let count = wav.at(end_ms).min(wav.data_bytes).saturating_sub(from);
            output.write_all(&wav.header(count))?;
            input.seek(SeekFrom::Start(wav.data_offset + from))?;
            io::copy(&mut input.take(count), &mut output)?;
            wav.duration_ms(count)
        }
        None => {
            let mut span: Option<(f64, f64)> = None;
            for frame in Mp3Frames::open(source)? {
                let frame = frame?;
                let middle = frame.start_ms + frame.duration_ms / 2.0;
                if middle < f64::from(start_ms) {
                    continue;
                }
                if middle >= f64::from(end_ms) {
                    break;
                }
                let first = span.map_or(frame.start_ms, |(first, _)| first);
                span = Some((first, frame.start_ms + frame.duration_ms));
                input.seek(SeekFrom::Start(frame.offset))?;
                io::copy(&mut (&mut input).take(frame.length), &mut output)?;
            }
            span.map_or(0, |(first, last)| (last - first).round_ties_even() as i32)
        }
    };
    output.into_inner().map_err(io::IntoInnerError::into_error)?;
    std::fs::rename(&temporary, target)?;
    Ok(written)
}

// ---- WAV

struct Wav {
    format: Vec<u8>,
    data_offset: u64,
    data_bytes: u64,
    byte_rate: u64,
    block: u64,
}

impl Wav {
    /// `None` : ce n'est pas un WAV, ou il est abime.
    fn read(path: &Path) -> io::Result<Option<Self>> {
        if !is_wav(path)? {
            return Ok(None);
        }
        let mut file = BufReader::new(File::open(path)?);
        let length = file.get_ref().metadata()?.len();
        let mut at = file.seek(SeekFrom::Start(12))?;
        let mut format: Option<Vec<u8>> = None;
        let mut chunk = [0; 8];
        while fill(&mut file, &mut chunk)? == 8 {
            at += 8;
            let size = u64::from(u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]));
            match &chunk[..4] {
                b"fmt " => {
                    if size > length - at {
                        return Ok(None);
                    }
                    let mut bytes = vec![0; size as usize];
                    file.read_exact(&mut bytes)?;
                    format = Some(bytes);
                }
                b"data" => {
                    let Some(format) = format.filter(|format| format.len() >= 16) else {
                        return Ok(None);
                    };
                    let byte_rate = i32::from_le_bytes([format[8], format[9], format[10], format[11]]);
                    let block = i16::from_le_bytes([format[12], format[13]]);
                    return Ok(Some(Self {
                        data_offset: at,
                        data_bytes: size.min(length.saturating_sub(at)),
                        byte_rate: byte_rate.max(1) as u64,
                        block: block.max(1) as u64,
                        format,
                    }));
                }
                _ => {}
            }
            at = file.seek(SeekFrom::Start(at + size + (size & 1)))?;
        }
        Ok(None)
    }

    /// Octet d'un instant, sur un echantillon entier.
    fn at(&self, ms: i32) -> u64 {
        ms.max(0) as u64 * self.byte_rate / 1000 / self.block * self.block
    }

    fn duration_ms(&self, bytes: u64) -> i32 {
        i32::try_from(bytes * 1000 / self.byte_rate).unwrap_or(i32::MAX)
    }

    fn header(&self, data_bytes: u64) -> Vec<u8> {
        let mut header = Vec::with_capacity(28 + self.format.len());
        let size = |bytes: u64| (bytes as u32).to_le_bytes();
        header.extend(b"RIFF");
        header.extend(size(20 + self.format.len() as u64 + data_bytes));
        header.extend(b"WAVEfmt ");
        header.extend(size(self.format.len() as u64));
        header.extend(&self.format);
        header.extend(b"data");
        header.extend(size(data_bytes));
        header
    }
}

// ---- MP3

/// Trames MPEG Layer III du fichier, dans l'ordre.
struct Mp3Frames {
    file: BufReader<File>,
    length: u64,
    /// Ou reprendre, et ou en est la lecture.
    next: u64,
    at: u64,
    time_ms: f64,
    is_first: bool,
}

/// Ce que dit l'en-tete d'une trame : longueur, duree en ms, octets avant une balise Xing.
struct Header {
    length: u64,
    duration_ms: f64,
    side_info: usize,
}

impl Mp3Frames {
    fn open(path: &Path) -> io::Result<Self> {
        let mut file = BufReader::with_capacity(BUFFER, File::open(path)?);
        let length = file.get_ref().metadata()?.len();
        let mut head = [0; 10];
        let read = fill(&mut file, &mut head)?;
        let mut next = 0;
        if read == 10 && head.starts_with(b"ID3") {
            let size = head[6..].iter().fold(0, |size, byte| size << 7 | u64::from(byte & 0x7F));
            let footer = if head[5] & 0x10 != 0 { 10 } else { 0 };
            next = 10 + size + footer;
        }
        Ok(Self {
            file,
            length,
            next,
            at: read as u64,
            time_ms: 0.0,
            is_first: true,
        })
    }

    fn read(&mut self) -> io::Result<Option<Mp3Frame>> {
        let mut bytes = [0; 40];
        while self.next + 4 <= self.length {
            // Le tampon reste : une trame n'est lue qu'a son debut.
            self.file.seek_relative(self.next as i64 - self.at as i64)?;
            let read = fill(&mut self.file, &mut bytes)?;
            self.at = self.next + read as u64;
            if read < 4 {
                break;
            }
            let Some(header) = Header::read([bytes[0], bytes[1], bytes[2], bytes[3]]) else {
                // Synchronisation perdue : on cherche la trame suivante.
                self.next += 1;
                continue;
            };
            let offset = self.next;
            self.next += header.length;
            if std::mem::take(&mut self.is_first) {
                let tag = 4 + header.side_info;
                if read >= tag + 4 && matches!(&bytes[tag..tag + 4], b"Xing" | b"Info") {
                    continue;
                }
            }
            let start_ms = self.time_ms;
            self.time_ms += header.duration_ms;
            return Ok(Some(Mp3Frame {
                offset,
                length: header.length.min(self.length - offset),
                start_ms,
                duration_ms: header.duration_ms,
            }));
        }
        Ok(None)
    }
}

impl Iterator for Mp3Frames {
    type Item = io::Result<Mp3Frame>;

    fn next(&mut self) -> Option<Self::Item> {
        self.read().transpose()
    }
}

impl Header {
    fn read(bytes: [u8; 4]) -> Option<Self> {
        if bytes[0] != 0xFF || bytes[1] & 0xE0 != 0xE0 || (bytes[1] >> 1) & 3 != 1 {
            return None;
        }
        let rates = match (bytes[1] >> 3) & 3 {
            0 => [11025, 12000, 8000],
            2 => [22050, 24000, 16000],
            3 => [44100, 48000, 32000],
            _ => return None,
        };
        let is_v1 = (bytes[1] >> 3) & 3 == 3;
        let rate = *rates.get(usize::from(bytes[2] >> 2 & 3))?;
        let kbps = (if is_v1 { BITRATES_V1 } else { BITRATES_V2 })[usize::from(bytes[2] >> 4)];
        if kbps == 0 {
            return None;
        }
        let is_mono = bytes[3] >> 6 == 3;
        let (samples, side_info) = match (is_v1, is_mono) {
            (true, false) => (1152, 32),
            (true, true) => (1152, 17),
            (false, false) => (576, 17),
            (false, true) => (576, 9),
        };
        let length = samples / 8 * kbps * 1000 / rate + i32::from(bytes[2] >> 1 & 1);
        (length > 4).then(|| Self {
            length: length as u64,
            duration_ms: f64::from(samples) * 1000.0 / f64::from(rate),
            side_info,
        })
    }
}
