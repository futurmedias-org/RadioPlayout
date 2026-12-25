use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use radio_audio::{AudioDecoder, AudioDecoderFactory, AudioError, AudioFormat, TimeSpan};

use super::golden_tests::{golden, signal};
use crate::NAudioDecoderFactory;
use crate::decoding::NAudioDecoder;
use crate::naudio::audio_file_reader::AudioFileReader;
use crate::naudio::media_foundation_reader::{MediaFoundationReader, MediaSource};
use crate::naudio::wave_format::WaveFormat;
use crate::naudio::wave_format_conversion::{Codec, CodecManager, acm_error};
use crate::naudio::wave_stream::WaveStream;

/// Fichier temporaire, efface a la fin du test.
pub(super) struct TempFile(PathBuf);

impl TempFile {
    pub(super) fn new(extension: &str, bytes: &[u8]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "radio-client-audio-{}-{}.{extension}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(name);
        fs::write(&path, bytes).unwrap();
        TempFile(path)
    }

    pub(super) fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        // Au pire, un petit fichier reste dans le dossier temporaire.
        let _ = fs::remove_file(&self.0);
    }
}

fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    [id, &(data.len() as u32).to_le_bytes()[..], data].concat()
}

pub(super) fn wav(format: &WaveFormat, data: &[u8]) -> Vec<u8> {
    let body = [b"WAVE", &chunk(b"fmt ", &format.to_bytes())[..], &chunk(b"data", data)].concat();
    chunk(b"RIFF", &body)
}

fn chunk_be(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    [id, &(data.len() as u32).to_be_bytes()[..], data].concat()
}

/// AIFF mono 48 kHz. `sound` : le contenu du bloc `SSND`, decalage compris.
fn aiff(bits: u16, sound: &[u8]) -> Vec<u8> {
    let common = [
        &1u16.to_be_bytes()[..],
        &1u32.to_be_bytes(),
        &bits.to_be_bytes(),
        &[0x40, 0x0E, 0xBB, 0x80, 0, 0, 0, 0, 0, 0],
    ];
    let body = [b"AIFF", &chunk_be(b"COMM", &common.concat())[..], &chunk_be(b"SSND", sound)].concat();
    chunk_be(b"FORM", &body)
}

pub(super) fn read_all(decoder: &mut dyn AudioDecoder) -> Vec<f32> {
    let channels = decoder.format().channels;
    let mut all = Vec::new();
    loop {
        let mut buffer = vec![0.0; 100 * channels];
        let frames = decoder.read(&mut buffer, 100).unwrap();
        if frames == 0 {
            return all;
        }
        all.extend(&buffer[..frames * channels]);
    }
}

fn decode(extension: &str, bytes: &[u8], channels: usize) -> Result<Vec<f32>, AudioError> {
    let file = TempFile::new(extension, bytes);
    let mut decoder = NAudioDecoderFactory.open(file.path(), AudioFormat::new(48000, channels))?;
    Ok(read_all(&mut *decoder))
}

#[test]
fn supported_extensions_ignore_case() {
    for path in [
        "a.wav",
        "B.WAV",
        "c.aiff",
        "d.AIF",
        "e.mp3",
        "f.mp2",
        "g.m4a",
        "h.aac",
        "i.Mp4",
        "j.wma",
        "/x.y/k.wav",
    ] {
        assert!(NAudioDecoderFactory.supports(path), "{path}");
    }
    for path in ["a.flac", "b.ogg", "c.opus", "wav", "", "d.wav/e", "f."] {
        assert!(!NAudioDecoderFactory.supports(path), "{path}");
    }
}

#[test]
fn unusable_files_are_refused_with_the_messages_of_the_csharp() {
    let error = NAudioDecoderFactory.open("/absent.wav", AudioFormat::new(48000, 2)).err().unwrap();
    assert!(matches!(&error, AudioError::FileNotFound { path, .. } if path == "/absent.wav"));
    let refused = |extension, bytes: &[u8]| decode(extension, bytes, 2).unwrap_err().to_string();
    assert_eq!(refused("wav", b"RIFX00000000"), "Not a WAVE file - no RIFF header");
    assert_eq!(refused("wav", b"RIFF\0\0\0\0AVI "), "Not a WAVE file - no WAVE header");
    assert_eq!(refused("wav", b"RIFF\x04\0\0\0WAVE"), "Invalid WAV file - No fmt chunk found");
    assert_eq!(refused("wav", b"RI"), "Unable to read beyond the end of the stream.");
    assert_eq!(refused("aiff", b"RIFF00000000"), "Not an AIFF file - no FORM header.");
    assert_eq!(
        refused("wav", &wav(&WaveFormat::pcm(48000, 16, 4), &[0; 8])),
        "Nombre de canaux non supporte : 4 -> 2"
    );
}

#[test]
fn a_wav_is_read_past_a_short_riff_size_a_missing_pad_byte_and_a_truncated_chunk() {
    let mut bytes = wav(&WaveFormat::pcm(48000, 8, 1), &[128, 192, 64]);
    bytes.extend(b"LIST\xFF\xFF\0\0abc"); // sans octet de bourrage avant, et tronque
    let size = bytes.len() as u32;
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    assert_eq!(decode("wav", &bytes, 1).unwrap(), [0.0, 0.5, -0.5]);
}

#[test]
fn an_rf64_takes_its_length_from_the_ds64_chunk() {
    let sizes = [100i64, 4, 2].map(i64::to_le_bytes).concat();
    let format = chunk(b"fmt ", &WaveFormat::pcm(48000, 16, 1).to_bytes()[..16]);
    let bytes = [
        &b"RF64\xFF\xFF\xFF\xFFWAVE"[..],
        &chunk(b"ds64", &[&sizes[..], &[0; 4]].concat()),
        &format,
        b"data\xFF\xFF\xFF\xFF",
        &[0, 64, 0, 192],
        &[1, 1, 1, 1],
    ]
    .concat();
    assert_eq!(decode("wav", &bytes, 1).unwrap(), [0.5, -0.5]);
}

/// NAudio confie ce format aux codecs de Windows, qui ne le connaissent pas ; c'est celui des WAV 24 bits de beaucoup de logiciels.
#[test]
fn a_wav_with_an_extended_header_is_read_directly() {
    let samples = [0x00, 0x00, 0x40, 0x00, 0x00, 0xC0];
    assert_eq!(
        decode("wav", &wav(&WaveFormat::extensible(48000, 24, 1), &samples), 1).unwrap(),
        [0.5, -0.5]
    );
    let float = 0.25f32.to_le_bytes();
    assert_eq!(
        decode("wav", &wav(&WaveFormat::extensible(48000, 32, 1), &float), 1).unwrap(),
        [0.25]
    );
}

/// En C# : [0.5, -0.5, 0] se lit [-0.5, 0.5, -1].
#[test]
fn an_eight_bit_aiff_is_signed() {
    let sound = [&[0; 8][..], &[64, 0xC0, 0]].concat();
    assert_eq!(decode("aiff", &[aiff(8, &sound), vec![0]].concat(), 1).unwrap(), [0.5, -0.5, 0.0]);
    // Octet de bourrage oublie en fin de fichier : en C#, « No SSND chunk found ».
    assert_eq!(decode("aiff", &aiff(8, &sound), 1).unwrap(), [0.5, -0.5, 0.0]);
}

#[test]
fn an_aiff_offset_is_not_sound() {
    let sound = [&2u32.to_be_bytes()[..], &[0; 4], &[9, 9], &[0x40, 0, 0xC0, 0]].concat();
    assert_eq!(decode("aif", &aiff(16, &sound), 1).unwrap(), [0.5, -0.5]);
}

/// Lit `frames` frames a partir de `ticks`.
fn after_seek(decoder: &mut dyn AudioDecoder, ticks: i64, frames: usize) -> Vec<f32> {
    decoder.seek(TimeSpan::from_ticks(ticks)).unwrap();
    let mut buffer = vec![0.0; frames * 2];
    assert_eq!(decoder.read(&mut buffer, frames).unwrap(), frames);
    buffer
}

/// En C#, le reechantillonneur gardait la fin de l'ancienne position et l'etat de ses filtres.
#[test]
fn seeking_a_resampled_file_leaves_nothing_of_the_old_position() {
    for file in ["cd.wav", "mono96.wav"] {
        let open = || {
            NAudioDecoderFactory
                .open(golden(file).to_str().unwrap(), AudioFormat::new(48000, 2))
                .unwrap()
        };
        let expected = after_seek(&mut *open(), 100_000, 300);
        let mut used = open();
        read_all(&mut *used);
        assert_eq!(after_seek(&mut *used, 100_000, 300), expected, "{file}");
        assert_eq!(after_seek(&mut *used, 100_000, 300), expected, "{file}");
    }
}

/// En C#, le dernier bloc d'une frequence montee etait filtre deux fois a son debut.
#[test]
fn the_end_of_an_upsampled_file_does_not_depend_on_the_block_size() {
    let path = golden("cd.wav");
    let open = || {
        NAudioDecoderFactory
            .open(path.to_str().unwrap(), AudioFormat::new(48000, 2))
            .unwrap()
    };
    let small = read_all(&mut *open());
    let mut large = vec![0.0; 2 * 3000];
    let frames = open().read(&mut large, 3000).unwrap();
    let common = small.len().min(frames * 2);
    assert!(common > 2 * 2100, "2000 frames a 44,1 kHz");
    for (i, (a, b)) in small.iter().zip(&large[..common]).enumerate() {
        assert!((a - b).abs() < 1e-6, "échantillon {i} : {a} et {b}");
    }
}

// ---------------------------------------------------------------- codecs ACM

/// Faux codec : chaque octet compresse donne deux echantillons de cette valeur.
struct Doubler {
    source: Vec<u8>,
    target: Vec<u8>,
    starts: usize,
}

impl Codec for Doubler {
    fn source(&mut self) -> &mut [u8] {
        &mut self.source
    }

    fn target(&self) -> &[u8] {
        &self.target
    }

    fn convert(&mut self, bytes: usize, first: bool) -> Result<(usize, usize), AudioError> {
        self.starts += usize::from(first);
        for (out, b) in self.target.as_chunks_mut::<4>().0.iter_mut().zip(&self.source[..bytes]) {
            out.copy_from_slice(&[0, *b, 0, *b]);
        }
        Ok((bytes, bytes * 4))
    }
}

struct FakeCodecs(u32);

impl CodecManager for FakeCodecs {
    fn suggest_pcm(&self, compressed: &WaveFormat) -> Result<WaveFormat, AudioError> {
        if self.0 != 0 {
            return Err(acm_error(self.0, "acmFormatSuggest"));
        }
        Ok(WaveFormat::pcm(compressed.sample_rate, 16, compressed.channels))
    }

    fn open(&self, _: &WaveFormat, _: &WaveFormat, source_bytes: usize) -> Result<Box<dyn Codec>, AudioError> {
        Ok(Box::new(Doubler {
            source: vec![0; source_bytes],
            target: vec![0; source_bytes * 4],
            starts: 0,
        }))
    }
}

#[test]
fn a_compressed_wav_goes_through_the_codec_and_seeks() {
    let format = WaveFormat {
        tag: 0x11,
        average_bytes_per_second: 24000,
        block_align: 4,
        bits_per_sample: 4,
        ..WaveFormat::pcm(48000, 16, 1)
    };
    let data: Vec<u8> = (0..40_000u32).map(|i| (i / 4 % 100) as u8).collect();
    let file = TempFile::new("wav", &wav(&format, &data));
    let reader = AudioFileReader::open_with(file.path(), &FakeCodecs(0)).unwrap();
    let mut decoder = NAudioDecoder::new(reader, AudioFormat::new(48000, 1)).unwrap();
    let expected: Vec<f32> = data.iter().flat_map(|&b| [f32::from(b) / 128.0; 2]).collect();
    assert_eq!(decoder.total_duration().unwrap().ticks(), 16_666_666);
    assert!(read_all(&mut decoder) == expected);
    decoder.seek(TimeSpan::from_ticks(5_000_000)).unwrap();
    assert!(read_all(&mut decoder) == expected[24000..]);

    let error = AudioFileReader::open_with(file.path(), &FakeCodecs(512)).err().unwrap();
    assert_eq!(error.to_string(), "AcmNotPossible calling acmFormatSuggest");
}

// ---------------------------------------------------------------- Media Foundation

#[derive(Default)]
struct FakeMedia {
    samples: VecDeque<(u32, Option<Vec<u8>>)>,
    seeks: std::sync::Arc<std::sync::Mutex<Vec<i64>>>,
}

impl MediaSource for FakeMedia {
    fn format(&self) -> Result<WaveFormat, AudioError> {
        Ok(WaveFormat::pcm(48000, 16, 2))
    }

    fn duration(&self) -> Result<Option<i64>, AudioError> {
        Ok(Some(15_000_000))
    }

    fn seek(&mut self, time: i64) -> Result<(), AudioError> {
        crate::lock(&self.seeks).push(time);
        Ok(())
    }

    fn read_sample(&mut self, block: &mut Vec<u8>) -> Result<(u32, bool), AudioError> {
        let (flags, sample) = self.samples.pop_front().unwrap_or((2, None));
        *block = sample.clone().unwrap_or_default();
        Ok((flags, sample.is_some()))
    }
}

#[test]
fn a_media_foundation_file_keeps_what_was_decoded_ahead_until_a_seek() {
    let media = FakeMedia {
        samples: [(0, Some((0..10).collect())), (32, Some(vec![20; 6])), (0, Some(vec![30; 4]))].into(),
        ..Default::default()
    };
    let seeks = media.seeks.clone();
    let mut reader = MediaFoundationReader::new(Box::new(media)).unwrap();
    assert_eq!(reader.length(), 288_000);
    let mut buffer = [0; 12];
    assert_eq!(reader.read(&mut buffer).unwrap(), 12);
    assert_eq!(buffer, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 20, 20]);
    reader.set_position(192_000).unwrap();
    assert_eq!(reader.position(), 192_000);
    assert!(crate::lock(&seeks).is_empty(), "applique a la lecture suivante");
    assert_eq!(reader.read(&mut buffer).unwrap(), 4, "le reste de l'ancien bloc est oublie");
    assert_eq!(buffer[..4], [30; 4]);
    assert_eq!(*crate::lock(&seeks), [10_000_000]);
    assert_eq!(reader.read(&mut buffer).unwrap(), 0);
    assert!(reader.set_position(-1).is_err());
}

#[test]
fn a_media_foundation_failure_names_the_flags() {
    let media = FakeMedia {
        samples: [(0x101, None)].into(),
        ..Default::default()
    };
    let error = MediaFoundationReader::new(Box::new(media)).unwrap().read(&mut [0; 4]).unwrap_err();
    assert_eq!(
        error.to_string(),
        "MediaFoundationReadError MF_SOURCE_READERF_ERROR, MF_SOURCE_READERF_STREAMTICK"
    );
}

/// Le vrai signal : le lecteur rend bien le fichier de reference, et pas seulement des nombres egaux a ceux du C#.
#[test]
fn a_float_file_is_read_as_is() {
    let mut decoder = NAudioDecoderFactory
        .open(golden("float32.wav").to_str().unwrap(), AudioFormat::new(48000, 2))
        .unwrap();
    let samples = read_all(&mut *decoder);
    assert_eq!(samples.len(), 4000);
    assert!((0..2000).all(|f| samples[2 * f] == signal(f, 0) && samples[2 * f + 1] == signal(f, 1)));
}
