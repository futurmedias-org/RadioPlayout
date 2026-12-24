use std::f64::consts::PI;
use std::sync::Arc;

use radio_audio::CancellationToken;
use radio_audio::analysis::{AudioAnalysisResult, AudioAnalyzer, LoudnessMeter};
use radio_audio::testing::SyntheticDecoderFactory;

const RATE: usize = 48000;

fn sine_with(seconds: f64, amplitude: f32, freq: f64, envelope: impl Fn(f64) -> f64) -> Vec<f32> {
    (0..(RATE as f64 * seconds) as usize)
        .flat_map(|n| {
            let t = n as f64 / RATE as f64;
            [((2.0 * PI * freq * t).sin() * f64::from(amplitude) * envelope(t)) as f32; 2]
        })
        .collect()
}

fn sine(seconds: f64, amplitude: f32) -> Vec<f32> {
    sine_with(seconds, amplitude, 997.0, |_| 1.0)
}

fn silence(seconds: usize) -> Vec<f32> {
    vec![0.0; RATE * 2 * seconds]
}

fn measure(stereo: &[f32]) -> LoudnessMeter {
    let mut m = LoudnessMeter::new(RATE as u32, 2);
    m.process(stereo, stereo.len() / 2);
    m
}

fn analyzer() -> AudioAnalyzer {
    AudioAnalyzer::new(Arc::new(SyntheticDecoderFactory::new()))
}

fn analyze(stereo: &[f32]) -> AudioAnalysisResult {
    analyzer().analyze_samples(stereo)
}

#[test]
fn stereo_997hz_sine_at_minus_20_dbfs_reads_minus_20_lufs() {
    // BS.1770 : 0 dBFS sur un canal = -3,01 LUFS ; sur les deux canaux l'energie double : -20 dBFS -> -20,0 LUFS.
    let m = measure(&sine(10.0, 0.1));
    assert_close!(m.integrated_lufs(), -20.0, 0.3);
    assert_close!(m.sample_peak_dbfs(), -20.0, 0.1);
    assert!((-20.1..=-19.6).contains(&m.true_peak_dbtp()));
    assert_close!(m.replay_gain_db(), 2.0, 0.3, "reference -18 LUFS");
}

#[test]
fn silence_is_minus_infinity_and_replaygain_is_zero() {
    let m = measure(&silence(3));
    assert_eq!(m.integrated_lufs(), f64::NEG_INFINITY);
    assert_eq!(m.replay_gain_db(), 0.0);
}

#[test]
fn relative_gate_ignores_quiet_passages() {
    // 10 s a -20 dBFS puis 10 s a -60 dBFS : la partie faible est sous le gate relatif (-10 LU) et n'abaisse pas la mesure.
    let m = measure(&[sine(10.0, 0.1), sine(10.0, 0.001)].concat());
    assert_close!(m.integrated_lufs(), -20.0, 0.5);
}

#[test]
fn absolute_gate_excludes_near_silence_from_integration() {
    // -20 dBFS pendant 5 s puis quasi-silence (-90 dBFS) 20 s : l'integree reste -20 (le silence est hors gate absolu -70).
    let m = measure(&[sine(5.0, 0.1), sine(20.0, 0.00003)].concat());
    assert_close!(m.integrated_lufs(), -20.0, 0.5);
}

#[test]
fn loudness_range_grows_with_dynamic_contrast() {
    let flat = measure(&sine(20.0, 0.1));
    let dynamic = measure(&[sine(10.0, 0.1), sine(10.0, 0.02)].concat()); // -20 puis -34 dBFS : ecart 14 dB
    assert!(flat.loudness_range_lu() < 1.0);
    assert!((8.0..=15.0).contains(&dynamic.loudness_range_lu()));
}

#[test]
fn k_weighting_attenuates_low_frequencies() {
    let low = measure(&sine_with(10.0, 0.1, 40.0, |_| 1.0));
    let mid = measure(&sine(10.0, 0.1));
    assert!(
        mid.integrated_lufs() - low.integrated_lufs() > 5.0,
        "passe-haut (-3 dB a 38 Hz) + plateau (+4 dB dans le medium) : environ 6 dB d'ecart a 40 Hz"
    );
}

#[test]
fn true_peak_exceeds_sample_peak_on_intersample_overs() {
    // Sinus a fs/4 dephase : les echantillons tombent a +-0,707 alors que la crete reelle vaut 1,0.
    let samples: Vec<f32> = (0..RATE * 2)
        .flat_map(|n| [(2.0 * PI * n as f64 / 4.0 + PI / 4.0).sin() as f32; 2])
        .collect();
    let m = measure(&samples);
    assert_close!(m.sample_peak_dbfs(), -3.01, 0.05);
    assert!(
        m.true_peak_dbtp() > -1.0,
        "le sur-echantillonnage retrouve la crete inter-echantillons"
    );
}

#[test]
fn cue_points_are_detected_on_a_song_with_silence_and_fade_out() {
    // 1 s silence | 6 s plateau | 4 s fondu lineaire | 1 s silence
    let song = [
        silence(1),
        sine(6.0, 0.3),
        sine_with(4.0, 0.3, 997.0, |t| 1.0 - t / 4.0),
        silence(1),
    ]
    .concat();
    let r = analyze(&song);

    assert_eq!(r.duration_ms, 12_000);
    assert!((990..=1020).contains(&r.cues.cue_in_ms));
    assert!(
        (10_800..=11_010).contains(&r.cues.cue_out_ms),
        "la queue du fondu passe sous -50 dBFS juste avant 11 s"
    );
    assert!((8_000..=10_800).contains(&r.cues.outro_start_ms.expect("un outro")));
    assert_eq!(r.cues.segue_ms, r.cues.outro_start_ms);
    assert_eq!(r.cues.fade_in_end_ms, None, "depart franc");
    assert!((-13.0..=-9.0).contains(&r.integrated_lufs));
}

#[test]
fn fade_in_is_detected_and_long_outros_are_clamped() {
    let song = [
        sine_with(3.0, 0.3, 997.0, |t| t / 3.0), // fondu d'entree 3 s
        sine(10.0, 0.3),
        sine_with(30.0, 0.3, 997.0, |t| 1.0 - t / 30.0), // tres long fondu de sortie
    ]
    .concat();
    let r = analyze(&song);
    assert!((1_000..=4_000).contains(&r.cues.fade_in_end_ms.expect("un fondu d'entree")));
    assert!(
        r.cues.cue_out_ms - r.cues.outro_start_ms.expect("un outro") <= 15_000,
        "outro borne a 15 s"
    );
}

#[test]
fn full_silence_yields_zero_length_cue_window() {
    let r = analyze(&silence(2));
    assert_eq!(r.cues.cue_in_ms, 0);
    assert_eq!(r.cues.segue_ms, None);
    assert_eq!(r.integrated_lufs, f64::NEG_INFINITY);
}

#[test]
fn a_file_is_analyzed_like_its_samples_and_the_scan_can_be_canceled() {
    let cancel = CancellationToken::new();
    let from_file = analyzer().analyze_file("const:0.1:96000", &cancel).unwrap();
    assert_eq!(from_file, analyze(&vec![0.1; 96000 * 2]));
    assert!(analyzer().analyze_file("bad", &cancel).is_err());
    cancel.cancel();
    assert!(matches!(
        analyzer().analyze_file("const:0.1:96000", &cancel),
        Err(radio_audio::AudioError::Canceled)
    ));
}
