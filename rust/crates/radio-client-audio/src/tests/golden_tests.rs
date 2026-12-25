//! Le meme son que le C#, au bit pres.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use radio_audio::{AudioDecoderFactory, AudioFormat, AudioRenderCallback, TimeSpan};

use crate::NAudioDecoderFactory;
use crate::capture::CapturePipeline;
use crate::naudio::asio::{ChannelKind, write_channel};
use crate::naudio::wasapi_out::WaveProvider;
use crate::naudio::wave_format::{SampleKind, WaveFormat};
use crate::naudio::wdl_resampler::{FeedMode, WdlResampler};
use crate::render::RenderWaveProvider;

pub(super) const BLOCKS: [usize; 6] = [480, 37, 1024, 960, 1, 512];

pub(super) fn golden(name: &str) -> PathBuf {
    [env!("CARGO_MANIFEST_DIR"), "tests", "golden", name].iter().collect()
}

fn bytes(name: &str) -> Vec<u8> {
    fs::read(golden(name)).unwrap()
}

fn floats(name: &str) -> Vec<f32> {
    bytes(name).as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

/// Le `Signal` de l'outil C#.
pub(super) fn signal(frame: usize, channel: usize) -> f32 {
    let mut h = (frame as u32).wrapping_mul(2654435761).wrapping_add(channel as u32 * 40503);
    h ^= h >> 15;
    h = h.wrapping_mul(2246822519);
    h ^= h >> 13;
    let saw = ((frame * (3 + channel)) % 200) as f32 - 100.0;
    saw / 200.0 + ((h & 0xFFFF) as f32 / 65535.0 - 0.5) * 0.25
}

#[track_caller]
fn assert_same(what: &str, got: &[f32], expected: &[f32]) {
    assert_eq!(got.len(), expected.len(), "{what}");
    if let Some(i) = (0..got.len()).find(|&i| got[i].to_bits() != expected[i].to_bits()) {
        panic!("{what} : échantillon {i}, {} au lieu de {}", got[i], expected[i]);
    }
}

#[test]
fn resampler_gives_the_samples_of_naudio() {
    for (feed, rate_in, rate_out, channels) in [
        (FeedMode::Input, 44100, 48000, 2),
        (FeedMode::Input, 48000, 44100, 2),
        (FeedMode::Input, 48000, 16000, 1),
        (FeedMode::Output, 44100, 48000, 2),
        (FeedMode::Output, 96000, 48000, 1),
        (FeedMode::Output, 22050, 48000, 2),
    ] {
        let mode = if feed == FeedMode::Input { "input" } else { "output" };
        let mut resampler = WdlResampler::new(feed, rate_in, rate_out, channels);
        let (mut got, mut position) = (Vec::new(), 0);
        for n in BLOCKS {
            let input = resampler.prepare(n);
            let wanted = input.len() / channels;
            let given = wanted.min(4000 - position);
            for (f, frame) in input.chunks_exact_mut(channels).take(given).enumerate() {
                for (c, v) in frame.iter_mut().enumerate() {
                    *v = signal(position + f, c);
                }
            }
            position += given;
            let max_out = match feed {
                FeedMode::Input => (n as f64 * f64::from(rate_out) / f64::from(rate_in)).ceil() as usize + 64,
                FeedMode::Output => n,
            };
            let mut output = vec![0.0; max_out * channels];
            let produced = resampler.process(&mut output, 0, given, max_out);
            got.extend([wanted as f32, produced as f32]);
            got.extend(&output[..produced * channels]);
        }
        let name = format!("resampler_{mode}_{rate_in}_{rate_out}_{channels}");
        assert_same(&name, &got, &floats(&format!("{name}.f32")));
    }
}

const FILES: [&str; 12] = [
    "pcm8.wav",
    "pcm16.wav",
    "pcm24.wav",
    "pcm32.wav",
    "float32.wav",
    "float64.wav",
    "mono16.wav",
    "cd.wav",
    "mono96.wav",
    "pcm16.aiff",
    "pcm24.aif",
    "pcm32.aiff",
];

#[test]
fn files_are_decoded_like_naudio() {
    let mut durations = String::new();
    for file in FILES {
        for channels in [2, 1] {
            let target = AudioFormat::new(48000, channels);
            let mut decoder = NAudioDecoderFactory.open(golden(file).to_str().unwrap(), target).unwrap();
            durations += &format!("{file} {channels} {}\n", decoder.total_duration().unwrap().ticks());

            let mut expected = &*floats(&format!("decoded_{}_{channels}.f32", file.replace('.', "_")));
            let upsampled = matches!(file, "cd.wav" | "pcm32.aiff");
            let resampled = upsampled || file == "mono96.wav";
            for k in 0.. {
                let (count, rest) = expected.split_first().unwrap();
                let count = *count as usize;
                let (block, rest) = rest.split_at(count * channels);
                expected = rest;
                let wanted = BLOCKS[k % BLOCKS.len()];
                let mut buffer = vec![0.0; wanted * channels];
                assert_eq!(decoder.read(&mut buffer, wanted).unwrap(), count, "{file} {channels}");
                // Dernier bloc d'une frequence montee : NAudio y filtrait deux fois le debut (corrige ici).
                if !(upsampled && count < wanted) {
                    assert_same(
                        &format!("{file} vers {channels} canaux, bloc {k}"),
                        &buffer[..count * channels],
                        block,
                    );
                }
                if count < wanted {
                    break;
                }
            }
            for ticks in [123_456, -50_000] {
                decoder.seek(TimeSpan::from_ticks(ticks)).unwrap();
                let (count, rest) = expected.split_first().unwrap();
                let (block, rest) = rest.split_at(*count as usize * channels);
                expected = rest;
                let mut buffer = vec![0.0; 300 * channels];
                assert_eq!(decoder.read(&mut buffer, 300).unwrap(), 300, "{file}");
                // Apres un deplacement, NAudio rendait encore la fin de l'ancienne position (corrige ici).
                if !resampled {
                    assert_same(&format!("{file} vers {channels} canaux, apres {ticks}"), &buffer, block);
                }
            }
            assert!(expected.is_empty());
        }
    }
    assert_eq!(durations, fs::read_to_string(golden("durations.txt")).unwrap());
}

fn output_values() -> Vec<f32> {
    let mut values = vec![
        0.0,
        1.0,
        -1.0,
        2.0,
        -2.0,
        0.5,
        -0.5,
        1e-9,
        0.99999994,
        -0.99999994,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ];
    for i in 0..500 {
        values.extend([signal(i, 0), signal(i, 1) * 2.5]);
    }
    values
}

fn formats() -> [(&'static str, WaveFormat); 6] {
    [
        ("float32", WaveFormat::ieee_float(48000, 2)),
        ("ext32", WaveFormat::extensible(48000, 32, 2)),
        ("ext24", WaveFormat::extensible(48000, 24, 2)),
        ("ext16", WaveFormat::extensible(48000, 16, 2)),
        ("pcm16", WaveFormat::pcm(48000, 16, 2)),
        ("pcm32", WaveFormat::pcm(48000, 32, 2)),
    ]
}

/// Rend des valeurs fixes, dans l'ordre.
struct Values(Vec<f32>, AtomicUsize);

impl AudioRenderCallback for Values {
    fn render(&self, interleaved: &mut [f32], _frames: usize) {
        let at = self.1.fetch_add(interleaved.len(), Ordering::SeqCst);
        interleaved.copy_from_slice(&self.0[at..at + interleaved.len()]);
    }
}

#[test]
fn device_bytes_are_those_of_the_csharp_output() {
    let values = output_values();
    for (name, format) in formats() {
        let mut provider = RenderWaveProvider::new(format.clone(), Arc::new(Values(values.clone(), AtomicUsize::new(0))));
        let mut buffer = vec![0; values.len() * usize::from(format.bits_per_sample) / 8];
        provider.read(&mut buffer);
        assert!(buffer == bytes(&format!("render_{name}.bin")), "{name}");
    }
}

#[test]
fn wave_formats_have_the_memory_layout_of_naudio_and_read_back() {
    let mut text = String::new();
    for (name, format) in formats().into_iter().chain([("ext8ch", WaveFormat::extensible(96000, 24, 8))]) {
        let bytes = format.to_bytes();
        let hex: String = bytes.iter().map(|b| format!("{b:02X}")).collect();
        text += &format!("{name} {hex}\n");
        assert_eq!(WaveFormat::from_bytes(&bytes), Some(format));
    }
    assert_eq!(text, fs::read_to_string(golden("wave_formats.txt")).unwrap());
}

#[test]
fn asio_channel_buffers_are_those_of_naudio() {
    let values = output_values();
    for (name, code) in [("Int16LSB", 16), ("Int24LSB", 17), ("Int32LSB", 18), ("Float32LSB", 19)] {
        let kind = ChannelKind::of(code).unwrap();
        for channels in [2, 4] {
            let mut got = vec![0; values.len() * kind.bytes()];
            let size = values.len() / channels * kind.bytes();
            for (channel, target) in got.chunks_exact_mut(size).enumerate() {
                write_channel(kind, &values, channels, channel, target);
            }
            assert!(got == bytes(&format!("asio_{name}_{channels}.bin")), "{name} {channels}");
        }
    }
}

/// En C#, un NaN sort en ASIO 32 bits a la pleine echelle negative (constate : -2147483648).
#[test]
fn a_nan_is_silence_in_every_integer_format() {
    for code in [16, 17, 18] {
        let kind = ChannelKind::of(code).unwrap();
        let mut target = vec![9; kind.bytes()];
        write_channel(kind, &[f32::NAN], 1, 0, &mut target);
        assert!(target.iter().all(|&b| b == 0), "{kind:?}");
    }
    for format in [
        WaveFormat::pcm(48000, 32, 1),
        WaveFormat::extensible(48000, 24, 1),
        WaveFormat::pcm(48000, 16, 1),
    ] {
        let mut provider = RenderWaveProvider::new(format.clone(), Arc::new(Values(vec![f32::NAN], AtomicUsize::new(0))));
        let mut target = vec![9; format.bytes_per_frame()];
        provider.read(&mut target);
        assert!(target.iter().all(|&b| b == 0), "{format:?}");
    }
}

fn device_bytes(kind: SampleKind, channels: usize, frames: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    for f in 0..frames {
        for c in 0..channels {
            let v = signal(f, c);
            match kind {
                SampleKind::Float32 => bytes.extend(v.to_le_bytes()),
                SampleKind::Int32 => bytes.extend(((v * 2147483520.0) as i32).to_le_bytes()),
                SampleKind::Int24 => bytes.extend(&((v * 8388607.0) as i32).to_le_bytes()[..3]),
                SampleKind::Int16 => bytes.extend(((v * 32767.0) as i16).to_le_bytes()),
            }
        }
    }
    bytes
}

#[test]
fn captured_audio_is_converted_like_the_csharp_input() {
    use SampleKind::*;
    for (kind, from, rate, to, target_rate, offset, count) in [
        (Float32, 2, 48000, 2, 48000, 0, 0),
        (Float32, 2, 44100, 2, 48000, 0, 0),
        (Float32, 1, 48000, 2, 48000, 0, 0),
        (Float32, 6, 48000, 1, 48000, 0, 0),
        (Float32, 6, 48000, 2, 44100, 0, 0),
        (Float32, 8, 48000, 2, 48000, 4, 2),
        (Float32, 8, 48000, 2, 48000, 5, 1),
        (Float32, 8, 96000, 1, 48000, 2, 2),
        (Int32, 2, 48000, 2, 48000, 0, 0),
        (Int24, 2, 48000, 1, 48000, 0, 0),
        (Int16, 2, 32000, 2, 48000, 0, 0),
    ] {
        let device = match kind {
            Float32 => WaveFormat::ieee_float(rate, from),
            _ => WaveFormat::pcm(rate, kind.bytes() as u16 * 8, from),
        };
        let code = [Float32, Int32, Int24, Int16].iter().position(|k| *k == kind).unwrap();
        let name = format!("capture_{code}_{from}_{rate}_{to}_{target_rate}_{offset}_{count}");
        let selection = (count > 0).then_some((offset, count));
        let mut pipeline = CapturePipeline::new(&device, kind, AudioFormat::new(target_rate, to), selection);
        let raw = device_bytes(kind, from.into(), BLOCKS.iter().sum());
        let (mut got, mut at) = (Vec::new(), 0);
        for n in BLOCKS {
            let size = n * usize::from(device.block_align);
            // Un reste de frame a la fin du bloc est ignore.
            let block = [&raw[at..at + size], &[7]].concat();
            at += size;
            if let Some((samples, frames)) = pipeline.process(&block) {
                got.push(frames as f32);
                got.extend(samples);
            }
        }
        assert_same(&name, &got, &floats(&format!("{name}.f32")));
    }
}
