//! Calibration de la latence de Stereo Tool par un balayage au demarrage (complement ADR-0041 du 2026-10-03). Sur le staging, la mesure par
//! correlation de la musique (dance, 128 BPM) sautait d'un temps a l'autre (216, 23 159, 46 195 trames…) et chaque « realignement » sautait ou
//! rejouait un temps. Ici : le balayage est retrouve a l'echantillon malgre un traitement brutal, sa sortie n'atteint jamais les encodeurs, la
//! latence ne change jamais en cours de route (dix minutes simulees de musique tres reguliere), un balayage introuvable mene a la mesure sur la
//! musique avec un incident, une entree saturee ou un processeur qui ajoute du silence menent a une recalibration propre.

use std::collections::BTreeSet;
use std::sync::Arc;

use radio_contracts::{EncoderSignalSource, ProcessingState};
use radio_server_encoders::PcmSource;
use radio_server_encoders::processing::{
    CalibrationOutcome, SignalRouter, SignalRouterOptions, StereoToolEngineOptions, StereoToolInstance, StereoToolLaunch,
    latency_calibrator,
};
use radio_server_encoders::testing::{ClockedTestSource, FakeProcessing, FakeProcessingSettings, kick_pattern};

use crate::common::log::ThreadLines;
use crate::common::simulated_stereo_tool_chain::{BLOCK, Signal, SilentSource, SimClock, SimulatedStereoTool, SimulatedStereoToolChain};

const SR: usize = 48000;

fn heavy(delay: usize) -> FakeProcessingSettings {
    FakeProcessingSettings {
        wobble: 0.5,
        ..FakeProcessingSettings::heavy(delay)
    }
}

fn chain(
    signal: Signal,
    options: StereoToolEngineOptions,
    settings: impl Fn(usize) -> FakeProcessingSettings + Send + Sync + 'static,
) -> SimulatedStereoToolChain {
    SimulatedStereoToolChain::new(signal, settings, options, 2000, 10.0)
}

fn no_recheck() -> StereoToolEngineOptions {
    StereoToolEngineOptions {
        recheck_every_ms: 0,
        ..Default::default()
    }
}

fn process_mono(settings: FakeProcessingSettings, mono: &[f32]) -> Vec<f32> {
    let stereo: Vec<f32> = mono.iter().flat_map(|v| [*v, *v]).collect();
    let mut output = vec![0.0; stereo.len()];
    FakeProcessing::new(settings, 2).process(&stereo, &mut output);
    output.as_chunks::<2>().0.iter().map(|[l, r]| (l + r) / 2.0).collect()
}

#[test]
fn the_sweep_is_found_to_the_sample_through_heavy_clipping_compression_and_gain_riding() {
    let signal = latency_calibrator::signal(SR as u32, None);
    // Entree de Stereo Tool : le signal de calibration, puis la musique de l'antenne (tres reguliere, forte).
    let input: Vec<f32> = (0..signal.capture_frames())
        .map(|i| {
            let music = || 1.5 * kick_pattern::sample(i as i64);
            signal.mono().get(i).copied().unwrap_or_else(music)
        })
        .collect();
    for delay in [0, 216, 2400, 23159, 46195, 150_000] {
        let output = process_mono(heavy(delay), &input);
        let exact = delay as i32 - 1..=delay as i32 + 1;

        let result = latency_calibrator::locate(&signal, &output, true);
        assert_eq!(result.outcome, CalibrationOutcome::Found, "{delay} : {}", result.note);
        assert!(
            exact.contains(&result.latency_frames),
            "{delay} : latence exacte malgre l'ecretage, la compression et le gain qui flotte ({})",
            result.latency_frames
        );
        assert!(
            result.peak_ratio > 10.0,
            "{delay} : un balayage n'a pas de pic concurrent a un temps de musique"
        );

        let early = latency_calibrator::locate(&signal, &output[..signal.first_attempt_frames()], false);
        if delay + signal.chirp_end() + SR / 10 <= signal.first_attempt_frames() {
            assert!(
                exact.contains(&early.latency_frames),
                "{delay} : trouvee des le premier essai quand le balayage est deja sorti"
            );
        } else {
            assert_eq!(
                early.outcome,
                CalibrationOutcome::NeedMore,
                "{delay} : balayage pas encore sorti : attendre, ne rien deviner"
            );
        }
    }
}

#[test]
fn a_destroyed_or_absent_sweep_is_reported_as_not_found_never_guessed() {
    let signal = latency_calibrator::signal(SR as u32, None);
    let input: Vec<f32> = (0..signal.capture_frames())
        .map(|i| signal.mono().get(i).copied().unwrap_or_else(|| kick_pattern::sample(i as i64)))
        .collect();
    let settings = FakeProcessingSettings {
        mute_frames: 4 * SR as i64,
        ..FakeProcessingSettings::heavy(2400)
    };
    let muted = process_mono(settings, &input);
    let locate = |output: &[f32]| latency_calibrator::locate(&signal, output, true);
    assert_eq!(
        locate(&muted).outcome,
        CalibrationOutcome::NotFound,
        "sortie muette pendant le balayage"
    );
    // Bruit blanc de -0,5 a 0,5 (xorshift).
    let mut state = 7u64;
    let noise: Vec<f32> = (0..signal.capture_frames())
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            ((state >> 11) as f64 / (1u64 << 53) as f64 - 0.5) as f32
        })
        .collect();
    let result = locate(&noise);
    assert_eq!(result.outcome, CalibrationOutcome::NotFound, "du bruit sans balayage");
    assert!(result.peak_ratio < 2.0, "{}", result.peak_ratio);
    let silence = vec![0.0; signal.capture_frames()];
    assert_eq!(locate(&silence).outcome, CalibrationOutcome::NotFound, "silence");
}

#[test]
fn the_calibration_output_never_reaches_the_encoders_even_when_processed_is_wanted_from_the_first_block() {
    let clock = SimClock::new();
    let router = SignalRouter::new(Arc::new(SilentSource), SignalRouterOptions::default());
    let processed_out = router.subscribe(EncoderSignalSource::Processed, None);
    let dry_out = router.subscribe(EncoderSignalSource::Dry, None);
    let (delay, latency, live_silence) = (2 * SR, 2400, 6 * SR);
    router.set_output_delay_frames(delay as i64);
    router.open_outputs_for_tests(); // prises ouvertes des le debut, antenne muette comprise : tout echantillon non nul trahirait le balayage
    let signal = latency_calibrator::signal(SR as u32, None);
    let launch = StereoToolLaunch::new("faux", None, None, 0);
    let tool = SimulatedStereoTool::new(launch, &clock, FakeProcessingSettings::new(latency, 0.5), 10.0);
    tool.start().unwrap();
    tool.link().set_calibration(signal.clone());
    // Pire cas : latence connue et traite voulu des le premier bloc. Seule la garde du routeur empeche le balayage de sortir.
    tool.link().set_latency_frames(Some(latency as i32));
    router.attach(Some(tool.link().clone()));
    router.set_want_processed(true);

    let (mut p, mut d) = (Vec::<f32>::new(), Vec::<f32>::new());
    let mut block = [0.0; BLOCK * 2];
    let mut buffer = vec![0.0; 48000 * 2];
    let mut max_gain_during_silence: f64 = 0.0;
    for b in 0..1200 {
        for (n, frame) in (b * BLOCK..).zip(block.as_chunks_mut::<2>().0) {
            // Antenne muette pendant 6 s, puis du son : tout echantillon non nul servi avant vient forcement du balayage.
            *frame = [if n < live_silence {
                0.0
            } else {
                ClockedTestSource::sample(n as i64)
            }; 2];
        }
        router.process_for_tests(&block);
        tool.pump();
        let n = processed_out.read(&mut buffer);
        p.extend(buffer[..n].iter().step_by(2));
        let n = dry_out.read(&mut buffer);
        d.extend(buffer[..n].iter().step_by(2));
        if (b + 1) * BLOCK < live_silence + delay {
            max_gain_during_silence = max_gain_during_silence.max(router.gain());
        }
    }

    assert_eq!(
        tool.link().calibration_recorded(),
        signal.capture_frames(),
        "le balayage est bien passe dans Stereo Tool et revenu"
    );
    let recorded = tool.link().calibration_output(signal.capture_frames());
    assert!(
        recorded.iter().any(|v| v.abs() > 0.05),
        "la sortie de la calibration contient le balayage"
    );
    assert_eq!(
        max_gain_during_silence, 1.0,
        "le traite (de l'antenne muette) est servi bien avant la fin du silence : la garde ne bloque que la calibration"
    );
    let silent_outputs = live_silence + delay; // sortie j = brut d'index j − retard
    assert!(p.len() > silent_outputs + SR);
    assert!(
        p[..silent_outputs].iter().all(|v| *v == 0.0),
        "aucun echantillon du balayage dans le flux « traité » des encodeurs"
    );
    assert!(d[..silent_outputs].iter().all(|v| *v == 0.0), "ni dans le flux « brut »");
    // Ensuite : du traite aligne (gain 0,5 du faux) sur la musique.
    let mut aligned = 0;
    for j in silent_outputs + SR / 2..p.len().min(d.len()) {
        if d[j].abs() >= 0.03 {
            let ratio = p[j] / d[j];
            assert!((ratio - 0.5).abs() <= 0.01, "traite aligne a l'echantillon (#{j}) : {ratio}");
            aligned += 1;
        }
    }
    assert!(aligned > SR / 2);
}

#[test]
fn ten_minutes_of_128_bpm_music_never_change_the_calibrated_latency_even_when_the_music_check_is_fooled() {
    let delay = 9600;
    let log = ThreadLines::start();
    let options = StereoToolEngineOptions {
        recheck_every_ms: 10_000,
        ..Default::default()
    };
    let mut chain = chain(kick_pattern::sample, options, move |_| heavy(delay));
    let mut latency = None;
    let mut processed_since = -1.0;
    let mut min_gain: f64 = 1.0;
    let mut changes = Vec::new();
    let mut left_processed = Vec::new();
    chain.run_with(
        600.0,
        |chain| {
            let s = chain.engine.status();
            let now = chain.simulated_seconds();
            if latency.is_none() && s.state == ProcessingState::Processed {
                latency = s.latency_frames;
                processed_since = now;
            }
            if latency.is_none() {
                return;
            }
            if s.state != ProcessingState::Processed {
                left_processed.push((now, s.state));
            }
            if s.latency_frames != latency {
                changes.push((now, s.latency_frames));
            }
            if now > processed_since + 0.5 {
                min_gain = min_gain.min(chain.router.gain());
            }
        },
        |_, _| {},
    );

    let status = chain.engine.status();
    println!(
        "latence {latency:?} trames, traite a {processed_since:.1} s, verifications {}, contradictions {}, derive {:?} trames",
        status.latency_rechecks, status.latency_mismatches, status.sample_drift_frames
    );
    let latency = latency.expect("traite atteint apres la calibration");
    assert!((latency - delay as i32).abs() <= 1, "latence calibree exacte : {latency}");
    assert!(processed_since < 10.0, "calibration en quelques secondes");
    assert!(status.latency_calibrated);
    assert!(status.detail.contains("latence calibrée"), "{}", status.detail);
    assert!(changes.is_empty(), "la latence ne change jamais pendant l'antenne : {changes:?}");
    assert!(
        left_processed.is_empty(),
        "toujours TRAITÉ, jamais de passage par le brut : {left_processed:?}"
    );
    assert_eq!(min_gain, 1.0, "aucun fondu vers le brut pendant dix minutes");
    assert_eq!(chain.router.snapshot().hard_switches, 0);
    assert_eq!(chain.instances().len(), 1, "jamais redemarre");
    assert_eq!(status.recalibrations, 0);
    assert_eq!(status.restarts, 0);
    assert!(chain.incidents().is_empty());
    // La verification sur la musique s'est bien trompee (comme l'ancien estimateur sur le staging), sans consequence.
    assert!(status.latency_rechecks > 50);
    assert!(
        status.latency_mismatches > 0,
        "la musique tres reguliere trompe la correlation d'au moins un temps"
    );
    let fooled = ["verification sur la musique (diagnostic)", "forme d'onde", "latence inchangee"];
    assert!(
        log.lines().iter().any(|l| fooled.iter().all(|part| l.contains(part))),
        "une mesure fausse mais donnee a l'echantillon : l'ancien superviseur aurait realigne"
    );
    assert!(!log.joined().contains("realignement"));
}

#[test]
fn a_long_output_delay_waits_for_the_live_audio_after_calibration_without_a_late_output_incident() {
    // Retard de 5 s : apres la calibration, la sortie retardee sert encore pendant plusieurs secondes des index dont l'entree de Stereo Tool
    // etait le balayage ; c'est une attente normale, pas une sortie « trop tard ».
    let settings = |_| FakeProcessingSettings::new(2400, 0.5);
    let mut chain = SimulatedStereoToolChain::new(ClockedTestSource::sample, settings, no_recheck(), 5000, 10.0);
    let mut processed_at = None;
    chain.run_with(
        15.0,
        |chain| {
            if processed_at.is_none() && chain.engine.status().state == ProcessingState::Processed {
                processed_at = Some(chain.simulated_seconds());
            }
        },
        |_, _| {},
    );
    let processed_at = processed_at.unwrap();
    assert!(
        (7.0..=9.0).contains(&processed_at),
        "2,4 s de calibration + 5 s de retard, puis le fondu : {processed_at}"
    );
    assert!(chain.incidents().is_empty(), "aucune alerte de marge pendant l'attente");
    let status = chain.engine.status();
    assert_eq!(status.state, ProcessingState::Processed);
    assert!(status.margin_ms.unwrap() > 4000.0);
}

#[test]
fn a_sweep_that_never_comes_back_is_retried_once_then_the_music_estimate_is_used_with_an_incident() {
    let delay = 2400;
    let options = StereoToolEngineOptions {
        measure_window_ms: 1500,
        max_latency_ms: 500,
        measure_every_ms: 400,
        hint_after_ms: 5000,
        ..no_recheck()
    };
    // Chaque instance rend 4,5 s de silence au demarrage : le balayage n'en ressort jamais.
    let mut chain = chain(ClockedTestSource::sample, options, move |_| FakeProcessingSettings {
        mute_frames: 9 * SR as i64 / 2,
        ..FakeProcessingSettings::new(delay, 0.5)
    });
    let mut instances_when_fallback = None;
    chain.run_with(
        30.0,
        |chain| {
            if instances_when_fallback.is_none() && !chain.incidents().is_empty() {
                instances_when_fallback = Some(chain.instances().len());
            }
        },
        |_, _| {},
    );

    assert_eq!(instances_when_fallback, Some(2), "un seul nouvel essai, avec un processus neuf");
    assert_eq!(chain.instances().len(), 2);
    let incidents = chain.incidents();
    let uncalibrated = incidents.iter().filter(|(m, recovered)| !recovered && m.contains("non calibrée"));
    assert_eq!(uncalibrated.count(), 1, "{incidents:?}");
    let status = chain.engine.status();
    assert_eq!(
        status.state,
        ProcessingState::Processed,
        "la mesure sur la musique, nette, prend le relais"
    );
    assert!(!status.latency_calibrated);
    assert_eq!(status.latency_frames, Some(delay as i32));
    assert!(status.detail.contains("non calibrée"), "{}", status.detail);
    assert_eq!(status.restarts, 0, "un balayage introuvable n'est pas une panne de Stereo Tool");
}

#[test]
fn a_feed_overflow_breaks_the_bookkeeping_and_triggers_a_clean_recalibration_never_a_live_realignment() {
    let delay = 3000;
    // Anneau d'entree minuscule (environ 20 ms) : quelques blocs non lus suffisent a perdre des trames.
    let settings = move |_| FakeProcessingSettings::heavy(delay);
    let mut chain = SimulatedStereoToolChain::new(kick_pattern::sample, settings, no_recheck(), 2000, 0.02);
    chain.run(8.0);
    assert_eq!(chain.engine.status().state, ProcessingState::Processed);
    let first = chain.current().unwrap();
    assert_eq!(first.link().latency_frames(), Some(delay as i32));

    let mut min_gain: f64 = 1.0;
    let mut latencies = BTreeSet::new();
    first.set_pause_reading(true);
    chain.run_with(
        0.05,
        |_| {
            latencies.insert(first.link().latency_frames());
        },
        |_, _| {},
    );
    first.set_pause_reading(false);
    assert!(first.link().feed_dropped() > 0);
    chain.run_with(
        12.0,
        |chain| {
            min_gain = min_gain.min(chain.router.gain());
            latencies.insert(first.link().latency_frames());
        },
        |_, _| {},
    );

    assert_eq!(min_gain, 0.0, "fondu vers le brut pendant la recalibration");
    assert_eq!(
        latencies,
        BTreeSet::from([Some(delay as i32)]),
        "la latence de l'instance d'origine n'a jamais ete touchee, ni effacee, ni realignee"
    );
    assert_eq!(chain.instances().len(), 2, "instance neuve, calibree");
    assert!(first.disposed());
    let status = chain.engine.status();
    assert_eq!(status.state, ProcessingState::Processed);
    assert_eq!(status.latency_frames, Some(delay as i32));
    assert!(status.latency_calibrated);
    assert_eq!(status.recalibrations, 1);
    assert_eq!(status.restarts, 0, "pas une panne : une recalibration");
    assert_eq!(chain.router.snapshot().hard_switches, 0, "toujours un fondu");
}

#[test]
fn a_processor_that_pads_with_silence_when_fed_late_is_caught_by_the_sample_count_check_and_recalibrated() {
    let delay = 2400;
    let options = StereoToolEngineOptions {
        drift_window_ms: 2000,
        drift_limit_ms: 100,
        ..no_recheck()
    };
    // Premiere instance : complete par 1024 trames de silence des que son entree a 30 ms de retard (soupcon sur -l) ; la suivante non.
    let mut chain = chain(ClockedTestSource::sample, options, move |i| {
        let plain = FakeProcessingSettings::new(delay, 0.5);
        if i > 0 {
            return plain;
        }
        FakeProcessingSettings {
            pad_late_ms: 30,
            pad_frames: 1024,
            ..plain
        }
    });
    chain.run(8.0);
    assert_eq!(chain.engine.status().state, ProcessingState::Processed);
    chain.run(3.0);
    for _ in 0..15 {
        if chain.instances().len() > 1 {
            break;
        }
        // Le bus a 60 ms de retard une fois par seconde (les blocs arrivent ensuite d'un coup).
        chain.hold_input = true;
        chain.run(0.06);
        chain.hold_input = false;
        chain.run(0.94);
    }
    assert!(chain.instances()[0].padded_frames() > 0);
    chain.run(10.0);

    assert_eq!(chain.instances().len(), 2, "recalibration sur une instance neuve");
    let incidents = chain.incidents();
    assert!(incidents.iter().any(|(m, _)| m.contains("rend plus de trames")), "{incidents:?}");
    let status = chain.engine.status();
    assert_eq!(status.recalibrations, 1);
    assert_eq!(status.state, ProcessingState::Processed);
    assert!(status.latency_calibrated);
    assert_eq!(status.latency_frames, Some(delay as i32));
}
