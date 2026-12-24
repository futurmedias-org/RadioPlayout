//! Chaine voix : gate (seuil, attaque, maintien, relachement), compresseur (ratio, seuil), limiteur (plafond), contrat RT.

use std::f64::consts::PI;

use radio_audio::DspStage;
use radio_audio::recording::{VoiceProcessor, VoiceProcessorSettings};

use crate::alloc_counter::assert_no_heap_call;
use crate::common::{FMT, assert_all};

const BYPASS: VoiceProcessorSettings = VoiceProcessorSettings::BYPASS;

fn sine_at(dbfs: f64, frames: usize, hz: f64) -> Vec<f32> {
    let amplitude = 10f64.powf(dbfs / 20.0) as f32;
    (0..frames)
        .flat_map(|f| [amplitude * (2.0 * PI * hz * f as f64 / f64::from(FMT.sample_rate)).sin() as f32; 2])
        .collect()
}

fn sine(dbfs: f64, frames: usize) -> Vec<f32> {
    sine_at(dbfs, frames, 1000.0)
}

fn peak_db(samples: &[f32]) -> f64 {
    let peak = samples.iter().fold(0f32, |peak, v| peak.max(v.abs()));
    if peak <= 0.0 {
        f64::NEG_INFINITY
    } else {
        20.0 * f64::from(peak).log10()
    }
}

/// Position dans un bloc stereo.
fn at(ms: usize) -> usize {
    frames(ms) * 2
}

fn frames(ms: usize) -> usize {
    FMT.sample_rate as usize * ms / 1000
}

fn processor(settings: VoiceProcessorSettings) -> VoiceProcessor {
    let p = VoiceProcessor::new(settings);
    p.prepare(FMT);
    p
}

fn process(p: &VoiceProcessor, mut samples: Vec<f32>) -> Vec<f32> {
    let frames = samples.len() / 2;
    p.process(&mut samples, frames).unwrap();
    samples
}

#[test]
fn gate_closes_below_threshold_and_opens_above_with_attack_hold_and_release() {
    let p = processor(VoiceProcessorSettings {
        gate_enabled: true,
        gate_threshold_dbfs: -40.0,
        gate_attack_ms: 5.0,
        gate_hold_ms: 50.0,
        gate_release_ms: 50.0,
        gate_floor_db: -40.0,
        ..BYPASS
    });

    // Sous le seuil : gate ferme, signal attenue au plancher (-40 dB).
    let quiet = process(&p, sine(-60.0, frames(200)));
    assert!(!p.gate_open());
    assert!(peak_db(&quiet[at(150)..]) < -95.0);

    // Au-dessus : le gate s'ouvre. Attaque : la premiere milliseconde est encore attenuee, apres 50 ms le signal passe entier.
    let loud = process(&p, sine(-20.0, frames(300)));
    assert!(p.gate_open());
    assert!(peak_db(&loud[..at(1)]) < -30.0, "l'attaque de 5 ms lisse l'ouverture");
    assert_close!(peak_db(&loud[at(50)..]), -20, 0.2);

    // Retour au silence : maintien 50 ms (toujours ouvert, gain plein), puis relachement vers le plancher.
    let tail = process(&p, sine(-70.0, frames(30)));
    assert!(p.gate_open(), "le maintien de 50 ms n'est pas ecoule");
    assert_close!(peak_db(&tail), -70, 0.5);

    let later = process(&p, sine(-70.0, frames(400)));
    assert!(!p.gate_open());
    // Fermeture vers 80 ms (detecteur puis maintien), puis relachement de 50 ms : a 300 ms le gain est sous -30 dB.
    assert!(peak_db(&later[at(300)..]) < -100.0, "-70 dBFS attenue vers le plancher de -40 dB");
}

#[test]
fn gate_floor_minus_infinity_mutes_completely() {
    let p = processor(VoiceProcessorSettings {
        gate_enabled: true,
        gate_threshold_dbfs: -40.0,
        gate_floor_db: f64::NEG_INFINITY,
        gate_release_ms: 10.0,
        ..BYPASS
    });
    let quiet = process(&p, sine(-60.0, frames(200)));
    assert_all(&quiet[at(150)..], "coupure totale", |v| v == 0.0);
}

#[test]
fn compressor_reduces_above_threshold_by_the_ratio_and_passes_below() {
    let p = processor(VoiceProcessorSettings {
        compressor_enabled: true,
        compressor_threshold_dbfs: -20.0,
        compressor_ratio: 4.0,
        compressor_knee_db: 0.0,
        compressor_attack_ms: 5.0,
        compressor_release_ms: 50.0,
        makeup_gain_db: 0.0,
        ..BYPASS
    });

    // 12 dB au-dessus du seuil a 4:1 -> 3 dB au-dessus en sortie (-17 dBFS), une fois l'attaque passee.
    let hot = process(&p, sine(-8.0, frames(500)));
    assert_close!(peak_db(&hot[at(400)..]), -17, 0.5);
    assert_close!(p.gain_reduction_db(), 9, 0.5);

    // Sous le seuil : intact une fois le relachement passe.
    let soft = process(&p, sine(-30.0, frames(600)));
    assert_close!(peak_db(&soft[at(500)..]), -30, 0.2);
    assert!(p.gain_reduction_db() < 0.2);
}

#[test]
fn compressor_makeup_gain_applies_and_soft_knee_is_gentle_at_threshold() {
    let p = processor(VoiceProcessorSettings {
        compressor_enabled: true,
        compressor_threshold_dbfs: -20.0,
        compressor_ratio: 4.0,
        compressor_knee_db: 6.0,
        makeup_gain_db: 6.0,
        compressor_attack_ms: 1.0,
        compressor_release_ms: 10.0,
        ..BYPASS
    });
    // Pile au seuil avec un genou de 6 dB : reduction = (1/4 - 1) * 3^2 / 12 = -0.5625 dB, plus 6 dB de compensation.
    let at_threshold = process(&p, sine(-20.0, frames(300)));
    assert_close!(peak_db(&at_threshold[at(200)..]), -20.0 - 0.5625 + 6.0, 0.3);
}

#[test]
fn limiter_never_exceeds_its_ceiling() {
    let p = processor(VoiceProcessorSettings {
        limiter_enabled: true,
        limiter_ceiling_dbfs: -3.0,
        ..BYPASS
    });
    // Carre a 0 dBFS
    let square = (0..at(100)).map(|i| if (i / 2 / 48) % 2 == 0 { 1.0 } else { -1.0 }).collect();
    let limited = process(&p, square);
    let ceiling = 10f64.powf(-3.0 / 20.0) as f32;
    assert_all(&limited, "sous le plafond", |v| v.abs() <= ceiling + 1e-6);
    assert_close!(p.gain_reduction_db(), 3, 0.5);
}

#[test]
fn high_pass_removes_rumble_and_keeps_voice_band() {
    let p = processor(VoiceProcessorSettings {
        high_pass_hz: 80.0,
        ..BYPASS
    });
    let rumble = process(&p, sine_at(-20.0, frames(1000), 20.0));
    assert!(
        peak_db(&rumble[at(800)..]) < -40.0,
        "20 Hz est 2 octaves sous la coupure, -24 dB au moins"
    );
    let voice = process(&p, sine(-20.0, frames(500)));
    assert_close!(peak_db(&voice[at(400)..]), -20, 0.3);
}

#[test]
fn full_chain_reports_input_peak_and_defaults_are_sane_on_speech_level() {
    let p = processor(VoiceProcessorSettings::DEFAULT);
    let voice = process(&p, sine(-18.0, frames(500)));
    assert_close!(p.peak_dbfs(), -18, 0.1);
    assert!(p.gate_open());
    // -18 dBFS = seuil du compresseur, genou 6 dB (-0.67 dB), +4 dB de compensation : un peu au-dessus de -15 dBFS, sous le plafond.
    assert!((-16.0..=-1.0).contains(&peak_db(&voice[at(400)..])));

    process(&p, vec![0.0; at(100)]);
    assert_eq!(p.peak_dbfs(), f64::NEG_INFINITY);
}

#[test]
fn process_allocates_zero_bytes() {
    let p = processor(VoiceProcessorSettings::DEFAULT);
    let block = sine(-18.0, 480);
    let mut work = block.clone();
    assert_no_heap_call("le traitement voix est soumis au contrat RT", || {
        for _ in 0..500 {
            work.copy_from_slice(&block);
            p.process(&mut work, 480).unwrap();
        }
    });
    // Reglages changes a chaud : l'ancien jeu de coefficients n'est pas libere par le thread audio.
    p.configure(BYPASS);
    assert_no_heap_call("apres un changement de reglages", || p.process(&mut work, 480).unwrap());
}
