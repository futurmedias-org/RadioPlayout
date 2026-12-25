use std::f64::consts::PI;
use std::sync::Arc;

use radio_audio::analysis::{AudioAnalyzer, Waveform, WaveformBuilder};
use radio_audio::testing::SyntheticDecoderFactory;

const RATE: u32 = 48000;

fn stereo(seconds: f64, f: impl Fn(f64) -> f32) -> Vec<f32> {
    let frames = (f64::from(RATE) * seconds) as usize;
    (0..frames).flat_map(|n| [f(n as f64 / f64::from(RATE)); 2]).collect()
}

fn build(samples: &[f32]) -> Waveform {
    let mut builder = WaveformBuilder::new(RATE, 2);
    builder.process(samples, samples.len() / 2);
    builder.build()
}

#[test]
fn one_column_per_20ms_and_duration_is_reported() {
    let w = build(&stereo(2.0, |_| 0.5));
    assert_eq!(w.columns(), 100);
    assert_eq!(w.ms_per_column, 20);
    assert_eq!(w.duration_ms, 2000);
}

#[test]
fn peaks_follow_the_envelope_with_square_root_scale() {
    // 1 s silence, 1 s a 0.25, 1 s a 1.0
    let w = build(&stereo(3.0, |t| {
        if t < 1.0 {
            0.0
        } else if t < 2.0 {
            0.25
        } else {
            1.0
        }
    }));
    assert!(w.peaks[..50].iter().all(|&p| p == 0));
    assert_eq!(w.peaks[75], WaveformBuilder::encode(0.25));
    assert_eq!(WaveformBuilder::encode(0.25), 128, "racine carree : 0,25 -> 0,5 -> 128");
    assert_eq!(w.peaks[125], 255);
    assert_close!(WaveformBuilder::decode(w.peaks[75]), 0.25, 0.01);
}

#[test]
fn streaming_in_odd_chunks_gives_the_same_result_as_one_shot() {
    let s = stereo(1.3, |t| (2.0 * PI * 3.0 * t).sin() as f32 * 0.8);
    let mut chunked = WaveformBuilder::new(RATE, 2);
    let mut rest = &s[..];
    for size in (0..).map(|i| 1 + (i * 7919) % 699) {
        let (chunk, tail) = rest.split_at(rest.len().min(size * 2));
        chunked.process(chunk, chunk.len() / 2);
        rest = tail;
        if rest.is_empty() {
            break;
        }
    }
    assert_eq!(chunked.build().peaks, build(&s).peaks);
}

#[test]
fn reduce_keeps_maxima_and_scales_resolution() {
    let w = Waveform {
        duration_ms: 2000,
        ms_per_column: 20,
        peaks: (0..100).map(|i| if i % 4 == 0 { 200 } else { 10 }).collect(),
    };
    let r = w.reduce(25);
    assert_eq!(r.columns(), 25);
    assert_eq!(r.ms_per_column, 80);
    assert!(r.peaks.iter().all(|&p| p == 200), "chaque groupe de 4 contient un pic");
    assert_eq!(w.reduce(1000), w);
    assert_close!(r.peak_at(1999), 200.0 / 255.0, 1e-6);
}

#[test]
fn analyzer_returns_the_waveform_alongside_loudness() {
    let r = AudioAnalyzer::new(Arc::new(SyntheticDecoderFactory::new())).analyze_samples(&stereo(1.0, |_| 0.1));
    assert_eq!(r.waveform.columns(), 50);
    assert_eq!(r.waveform.duration_ms, 1000);
    assert_eq!(r.duration_ms, 1000);
}
