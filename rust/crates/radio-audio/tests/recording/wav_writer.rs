//! `WavWriter` : en-tete relisible, echantillons fideles, nombre de frames, renommage atomique.

use std::f64::consts::PI;
use std::fs;

use radio_audio::recording::{WavSampleFormat, WavWriter};
use radio_audio::{AudioDecoderFactory, AudioError, AudioFormat, FfmpegDecoderFactory};

use crate::common::{FMT, TempDir};

fn ramp(frames: usize) -> Vec<f32> {
    (0..frames)
        .flat_map(|f| {
            let v = (2.0 * PI * 440.0 * f as f64 / 48000.0).sin() as f32;
            [v * 0.5, v * -0.25]
        })
        .collect()
}

fn u32_at(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}

fn u16_at(bytes: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap()))
}

#[test]
fn written_file_has_a_valid_header_and_exact_samples() {
    let dir = TempDir::new("radio-wav-header");
    let data = ramp(3000);
    for (sample_format, bits, tag, header_bytes, tolerance) in [
        (WavSampleFormat::Pcm16, 16, 1, 44, 1e-4),
        (WavSampleFormat::Pcm24, 24, 1, 44, 1e-6),
        (WavSampleFormat::Float32, 32, 3, 58, 0.0),
    ] {
        let path = dir.file(&format!("test-{sample_format:?}.wav"));
        let temp = dir.file(&format!("test-{sample_format:?}.wav.tmp"));
        let mut w = WavWriter::create(&path, FMT, sample_format).unwrap();
        assert_eq!(w.header_bytes(), header_bytes);
        w.write(&data[..2000], 1000).unwrap();
        w.write(&data[2000..], 2000).unwrap();
        assert_eq!(w.frames_written(), 3000);
        assert!(!path.exists(), "le fichier final n'apparait qu'a la fermeture");
        assert!(temp.exists());
        w.close().unwrap();
        assert!(path.exists());
        assert!(!temp.exists(), "renommage atomique");

        let bytes = fs::read(&path).unwrap();
        let block_align = 2 * bits / 8;
        assert_eq!(bytes.len(), header_bytes + 3000 * block_align);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(u32_at(&bytes, 4), bytes.len() - 8);
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(u16_at(&bytes, 20), tag);
        assert_eq!(u16_at(&bytes, 22), 2);
        assert_eq!(u32_at(&bytes, 24), 48000);
        assert_eq!(u32_at(&bytes, 28), 48000 * block_align);
        assert_eq!(u16_at(&bytes, 32), block_align);
        assert_eq!(u16_at(&bytes, 34), bits);
        if sample_format == WavSampleFormat::Float32 {
            assert_eq!(&bytes[38..42], b"fact");
            assert_eq!(u32_at(&bytes, 46), 3000);
        }
        assert_eq!(&bytes[header_bytes - 8..header_bytes - 4], b"data");
        assert_eq!(u32_at(&bytes, header_bytes - 4), 3000 * block_align);

        // Relecture des echantillons.
        for (i, (raw, expected)) in bytes[header_bytes..].chunks_exact(bits / 8).zip(&data).enumerate() {
            let v = match *raw {
                [a, b] => f32::from(i16::from_le_bytes([a, b])) / 32767.0,
                [a, b, c] => (i32::from_le_bytes([0, a, b, c]) >> 8) as f32 / 8_388_607.0,
                [a, b, c, d] => f32::from_le_bytes([a, b, c, d]),
                _ => unreachable!(),
            };
            assert!((v - expected).abs() <= tolerance, "echantillon {i} : {v} attendu {expected}");
        }
    }
}

#[test]
fn ffmpeg_can_decode_the_written_file() {
    let Some(ffmpeg) = FfmpegDecoderFactory::locate() else { return };
    let dir = TempDir::new("radio-wav-ffmpeg");
    let path = dir.file("ffmpeg.wav");
    let data = ramp(48000);
    let mut w = WavWriter::create(&path, FMT, WavSampleFormat::Pcm24).unwrap();
    w.write(&data, 48000).unwrap();
    drop(w); // le `drop` finalise aussi

    let mut decoder = FfmpegDecoderFactory::new(ffmpeg).open(path.to_str().unwrap(), FMT).unwrap();
    let mut read = Vec::new();
    let mut block = vec![0f32; 4096 * 2];
    loop {
        let n = decoder.read(&mut block, 4096).unwrap();
        if n == 0 {
            break;
        }
        read.extend_from_slice(&block[..n * 2]);
    }
    assert_eq!(read.len(), 48000 * 2);
    for (v, expected) in read.iter().zip(&data).take(2000) {
        assert_close!(*v, *expected, 1e-4);
    }
}

#[test]
fn abort_leaves_no_file_and_close_is_idempotent() {
    let dir = TempDir::new("radio-wav-abort");
    let path = dir.file("abort.wav");
    let mut w = WavWriter::create(&path, AudioFormat::new(48000, 1), WavSampleFormat::Pcm16).unwrap();
    w.write(&[0.0; 100], 100).unwrap();
    w.abort();
    assert!(!path.exists());
    assert!(!dir.file("abort.wav.tmp").exists());
    assert!(!w.is_open());
    w.close().unwrap(); // sans effet
    assert!(matches!(w.write(&[0.0; 10], 10), Err(AudioError::Disposed(_))));
}

#[test]
fn existing_file_is_replaced_atomically_and_missing_directory_is_created() {
    let dir = TempDir::new("radio-wav-replace");
    let path = dir.path().join("sub").join("dir").join("replace.wav");
    let write = |frames: usize| {
        let mut w = WavWriter::create(&path, AudioFormat::new(44100, 1), WavSampleFormat::Pcm16).unwrap();
        w.write(&vec![0.0; frames], frames).unwrap();
        w.close().unwrap();
        fs::metadata(&path).unwrap().len()
    };
    let first = write(10);
    assert_eq!(write(500), first + 490 * 2);
}

#[test]
fn an_empty_path_or_format_is_refused() {
    let dir = TempDir::new("radio-wav-refused");
    assert!(matches!(
        WavWriter::create("  ", FMT, WavSampleFormat::Pcm16),
        Err(AudioError::InvalidArgument(_))
    ));
    let bad = WavWriter::create(dir.file("a.wav"), AudioFormat::new(0, 2), WavSampleFormat::Pcm16);
    assert!(matches!(bad, Err(AudioError::InvalidArgument(_))));
}
