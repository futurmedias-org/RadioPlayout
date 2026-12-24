//! Ce que la bibliotheque de tags ne donne pas comme TagLibSharp : l'en-tete MPEG (duree et debit), les fichiers ASF (WMA), le nom des formats WAV.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use super::tag_reader::{Fields, Format};

const LIST_SEPARATOR: &str = "; ";

pub(super) fn join<S: AsRef<str>>(values: impl IntoIterator<Item = S>) -> Option<String> {
    let mut values = values.into_iter();
    let mut text = values.next()?.as_ref().to_owned();
    for value in values {
        text.push_str(LIST_SEPARATOR);
        text.push_str(value.as_ref());
    }
    Some(text)
}

/// Liste rangee dans un seul texte (MP4, ASF) : « A ;B » → « A; B ».
pub(super) fn split_list(text: &str) -> Option<String> {
    join(text.split(';').map(str::trim))
}

/// Nom d'un format WAV (`WAVE_FORMAT_…`), tel que TagLibSharp l'ecrit.
pub(super) fn wave_format(tag: u16) -> String {
    let name = include_str!("wave_formats.txt")
        .lines()
        .filter_map(|l| l.split_once(' '))
        .find(|(code, _)| u16::from_str_radix(code, 16) == Ok(tag));
    name.map_or_else(|| format!("Unknown Audio ({tag})"), |(_, name)| name.to_owned())
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn u16_le(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn u64_le(b: &[u8], at: usize) -> u64 {
    u64::from(u32_le(b, at)) | u64::from(u32_le(b, at + 4)) << 32
}

fn u32_be(b: &[u8], at: usize) -> u32 {
    u32_le(b, at).swap_bytes()
}

// ------------------------------------------------------------------ MPEG

/// Octets lus pour trouver la premiere trame apres les tags.
const MPEG_SEARCH: u64 = 64 * 1024;

const BITRATES: [[[u16; 16]; 3]; 2] = [
    [
        [0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448, 0],
        [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 0],
        [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0],
    ],
    [
        [0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256, 0],
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0],
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0],
    ],
];

/// Duree et debit d'un fichier MPEG, lus dans sa premiere trame. Comme TagLibSharp : l'en-tete « Info » d'un debit constant n'est pas lu, la duree se deduit
/// alors de la taille du fichier.
pub(super) fn mpeg(file: &mut File) -> io::Result<Format> {
    let mut end = file.seek(SeekFrom::End(0))?;
    let start = id3v2_size(file)?;
    if end >= 128 && read_at(file, end - 128, 3)? == b"TAG" {
        end -= 128;
    }
    if end >= 32 {
        let footer = read_at(file, end - 32, 32)?;
        if footer.starts_with(b"APETAGEX") {
            let header = if u32_le(&footer, 20) & 0x8000_0000 != 0 { 32 } else { 0 };
            end = end.saturating_sub(u64::from(u32_le(&footer, 12)) + header);
        }
    }
    let data = read_at(file, start, MPEG_SEARCH.min(end.saturating_sub(start)))?;
    let (at, frame) = (0..data.len().saturating_sub(3))
        .find_map(|at| MpegFrame::parse(&data[at..]).map(|f| (at, f)))
        .ok_or_else(|| invalid("aucune trame MPEG"))?;

    let sample_rate = f64::from(frame.sample_rate);
    let of_frames = |frames: u32| f64::from(frame.samples) / sample_rate * f64::from(frames);
    let of_size = |size: u32, seconds: f64| (f64::from(size) * 8.0 / seconds / 1000.0).round_ties_even() as i32;
    let at_offset = |offset: usize, length: usize| data.get(at + offset..at + offset + length);

    let mut bitrate = frame.bitrate as i32;
    let mut seconds = 0.0;
    let mut variable = true;
    if let Some(xing) = at_offset(frame.xing_offset, 16).filter(|x| x.starts_with(b"Xing")) {
        let (flags, mut next) = (u32_be(xing, 4), 8);
        if flags & 1 != 0 {
            seconds = of_frames(u32_be(xing, next));
            next += 4;
        }
        if flags & 2 != 0 && seconds > 0.0 {
            bitrate = of_size(u32_be(xing, next), seconds);
        }
    } else if let Some(vbri) = at_offset(36, 24).filter(|x| x.starts_with(b"VBRI")) {
        seconds = of_frames(u32_be(vbri, 14));
        if seconds > 0.0 {
            bitrate = of_size(u32_be(vbri, 10), seconds);
        }
    } else {
        variable = false;
    }
    if seconds <= 0.0 {
        let frames = (end - start) / u64::from(frame.length) + 1;
        seconds = (u64::from(frame.length) * frames) as f64 / (f64::from(frame.bitrate) * 125.0);
    }
    Ok(Format {
        duration_ms: (seconds * 1000.0).round_ties_even() as i32,
        sample_rate: Some(frame.sample_rate as i32),
        channels: Some(frame.channels),
        bitrate_kbps: Some(bitrate).filter(|b| *b > 0),
        codec: Some(format!(
            "MPEG Version {} Audio, Layer {}{}",
            frame.version,
            frame.layer,
            if variable { " VBR" } else { "" }
        )),
    })
}

struct MpegFrame {
    version: &'static str,
    layer: usize,
    bitrate: u32,
    sample_rate: u32,
    channels: i32,
    /// Echantillons et octets d'une trame.
    samples: u32,
    length: u32,
    xing_offset: usize,
}

impl MpegFrame {
    fn parse(b: &[u8]) -> Option<Self> {
        if b[0] != 0xFF || b[1] & 0xE0 != 0xE0 {
            return None;
        }
        let (version, divider, first) = match b[1] >> 3 & 3 {
            3 => ("1", 1, true),
            2 => ("2", 2, false),
            0 => ("2.5", 4, false),
            _ => return None,
        };
        let layer = 4 - usize::from(b[1] >> 1 & 3);
        let bitrate = u32::from(*BITRATES[usize::from(!first)].get(layer - 1)?.get(usize::from(b[2] >> 4))?);
        let sample_rate = [44_100, 48_000, 32_000].get(usize::from(b[2] >> 2 & 3))? / divider;
        if bitrate == 0 {
            return None;
        }
        let padding = u32::from(b[2] >> 1 & 1);
        let mono = b[3] >> 6 == 3;
        let samples = match layer {
            1 => 384,
            3 if !first => 576,
            _ => 1152,
        };
        let length = if layer == 1 {
            48_000 * bitrate / sample_rate + 4 * padding
        } else {
            samples * 125 * bitrate / sample_rate + padding
        };
        let xing_offset = match (first, mono) {
            (true, false) => 36,
            (true, true) | (false, false) => 21,
            (false, true) => 13,
        };
        Some(Self {
            version,
            layer,
            bitrate,
            sample_rate,
            channels: if mono { 1 } else { 2 },
            samples,
            length,
            xing_offset,
        })
    }
}

/// Fin du tag ID3v2 pose en tete du fichier ; 0 : aucun.
fn id3v2_size(file: &mut File) -> io::Result<u64> {
    let header = read_at(file, 0, 10)?;
    if header.len() < 10 || !header.starts_with(b"ID3") {
        return Ok(0);
    }
    let size = header[6..10].iter().fold(0, |size, b| size << 7 | u64::from(b & 0x7F));
    Ok(size + if header[5] & 0x10 != 0 { 20 } else { 10 })
}

fn read_at(file: &mut File, position: u64, length: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(position))?;
    let mut data = Vec::new();
    file.take(length).read_to_end(&mut data)?;
    Ok(data)
}

// ------------------------------------------------------------------ MP4

/// Duree inscrite dans l'en-tete du film (`moov/mvhd`) : celle de la piste y ajoute l'amorce de l'encodeur.
pub(super) fn mp4_duration_ms(file: &mut File) -> io::Result<Option<i32>> {
    let end = file.seek(SeekFrom::End(0))?;
    let (mut at, mut end) = (0, end);
    while at < end {
        let header = read_at(file, at, 16)?;
        if header.len() < 8 {
            break;
        }
        let size = match u32_be(&header, 0) {
            0 => end - at,
            1 if header.len() == 16 => u64_le(&header, 8).swap_bytes(),
            size => size.into(),
        };
        let content = at + if u32_be(&header, 0) == 1 { 16 } else { 8 };
        match &header[4..8] {
            b"moov" => (at, end) = (content, end.min(at.saturating_add(size))),
            b"mvhd" => {
                let b = read_at(file, content, 32)?;
                if b.len() < 32 {
                    break;
                }
                let (scale, length) = if b[0] == 1 {
                    (u32_be(&b, 20), u64_le(&b, 24).swap_bytes())
                } else {
                    (u32_be(&b, 12), u32_be(&b, 16).into())
                };
                return Ok((scale > 0).then(|| (length as f64 / f64::from(scale) * 1000.0).round_ties_even() as i32));
            }
            _ if size < 8 => break,
            _ => at = at.saturating_add(size),
        }
    }
    Ok(None)
}

// ------------------------------------------------------------------ ASF

const ASF_HEADER: [u8; 16] = [
    0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C,
];
const ASF_FILE_PROPERTIES: [u8; 16] = [
    0xA1, 0xDC, 0xAB, 0x8C, 0x47, 0xA9, 0xCF, 0x11, 0x8E, 0xE4, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
const ASF_STREAM_PROPERTIES: [u8; 16] = [
    0x91, 0x07, 0xDC, 0xB7, 0xB7, 0xA9, 0xCF, 0x11, 0x8E, 0xE6, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
const ASF_AUDIO_STREAM: [u8; 16] = [
    0x40, 0x9E, 0x69, 0xF8, 0x4D, 0x5B, 0xCF, 0x11, 0xA8, 0xFD, 0x00, 0x80, 0x5F, 0x5C, 0x44, 0x2B,
];
const ASF_CONTENT: [u8; 16] = [
    0x33, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C,
];
const ASF_EXTENDED_CONTENT: [u8; 16] = [
    0x40, 0xA4, 0xD0, 0xD2, 0x07, 0xE3, 0xD2, 0x11, 0x97, 0xF0, 0x00, 0xA0, 0xC9, 0x5E, 0xA8, 0x50,
];
/// Un en-tete ASF tient dans quelques Ko, pochette comprise dans quelques Mo.
const ASF_MAX_HEADER: u64 = 32 << 20;

/// Tags et format d'un fichier ASF (WMA). TagLibSharp n'y lit ni l'editeur, ni l'ISRC, ni la tonalite.
pub(super) fn asf(file: &mut File) -> io::Result<(Fields, Format)> {
    let start = read_at(file, 0, 30)?;
    if start.len() < 30 || start[..16] != ASF_HEADER {
        return Err(invalid("en-tete ASF absent"));
    }
    let data = read_at(file, 30, u64_le(&start, 16).saturating_sub(30).min(ASF_MAX_HEADER))?;
    let (mut fields, mut format) = (Fields::default(), Format::default());
    let mut rest = data.as_slice();
    while rest.len() >= 24 {
        let size = usize::try_from(u64_le(rest, 16)).unwrap_or(usize::MAX);
        if size < 24 || size > rest.len() {
            break;
        }
        let (object, next) = rest.split_at(size);
        let content = &object[24..];
        if object.starts_with(&ASF_FILE_PROPERTIES) && content.len() >= 64 {
            let ticks = u64_le(content, 40).saturating_sub(u64_le(content, 56).saturating_mul(10_000));
            format.duration_ms = (ticks as f64 / 10_000.0).round_ties_even() as i32;
        } else if object.starts_with(&ASF_STREAM_PROPERTIES)
            && content.starts_with(&ASF_AUDIO_STREAM)
            && content.len() >= 66
            && format.codec.is_none()
        {
            let wave = &content[54..];
            format.codec = Some(wave_format(u16_le(wave, 0)));
            format.channels = Some(u16_le(wave, 2).into());
            format.sample_rate = Some(u32_le(wave, 4) as i32);
            format.bitrate_kbps = Some((f64::from(u32_le(wave, 8)) * 8.0 / 1000.0).round_ties_even() as i32);
        } else if object.starts_with(&ASF_CONTENT) && content.len() >= 10 {
            let mut text = &content[10..];
            let mut next = |i: usize| {
                let (value, rest) = text.split_at_checked(u16_le(content, i * 2).into())?;
                text = rest;
                Some(utf16(value))
            };
            fields.title = next(0);
            fields.performers = next(1).as_deref().and_then(split_list);
        } else if object.starts_with(&ASF_EXTENDED_CONTENT) && content.len() >= 2 {
            extended_content(&content[2..], u16_le(content, 0), &mut fields);
        }
        rest = next;
    }
    Ok((fields, format))
}

/// Descripteurs « nom, type, valeur » d'un objet ASF etendu.
fn extended_content(mut data: &[u8], count: u16, fields: &mut Fields) {
    /// Une longueur sur deux octets, puis autant d'octets.
    fn block<'d>(data: &mut &'d [u8]) -> Option<&'d [u8]> {
        let (length, rest) = data.split_at_checked(2)?;
        let (value, rest) = rest.split_at_checked(u16_le(length, 0).into())?;
        *data = rest;
        Some(value)
    }
    for _ in 0..count {
        let Some(name) = block(&mut data) else { return };
        let Some((kind, rest)) = data.split_at_checked(2) else { return };
        data = rest;
        let Some(value) = block(&mut data) else { return };
        let text = match u16_le(kind, 0) {
            0 => utf16(value),
            3 if value.len() >= 4 => u32_le(value, 0).to_string(),
            _ => continue,
        };
        let list = || split_list(&text);
        match utf16(name).as_str() {
            "WM/AlbumTitle" => fields.album = Some(text),
            "WM/AlbumArtist" => fields.album_artists = list(),
            "WM/Composer" => fields.composers = list(),
            "WM/Genre" => fields.genres = list(),
            "WM/Text" => fields.comment = Some(text),
            "WM/Year" => fields.year = super::tag_reader::year(&text),
            "WM/BeatsPerMinute" => fields.bpm = text.parse().unwrap_or(0),
            _ => {}
        }
    }
}

fn utf16(bytes: &[u8]) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|c| u16_le(c, 0));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect::<String>()
        .trim_end_matches('\0')
        .to_owned()
}
