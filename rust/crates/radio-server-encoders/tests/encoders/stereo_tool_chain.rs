//! Chaine Stereo Tool integree (ADR-0041) de bout en bout avec un faux stereo_tool_cmd (processus reel, tube stdin / stdout, retard fixe de 2 400
//! trames et gain 0,5 pour reconnaitre le traite) : alignement du traite et du brut a l'echantillon pendant un fondu de bypass, secours brut sur
//! plantage, blocage et binaire absent (incident, relance, jamais de trou), nouveau preset applique sans silence, preset refuse au demarrage,
//! licence passee a chaque demarrage mais jamais ecrite au journal, latence calibree par balayage a travers le vrai tube.
//!
//! Methode : deux prises du routeur abonnees avant son demarrage (« traité » et « brut ») recoivent les memes blocs ; le rapport traite / brut a
//! chaque echantillon vaut 0,5 en TRAITÉ, 1 en brut, et reste entre les deux pendant un fondu seulement si les deux signaux sont alignes
//! (desalignes, c'est du bruit). Un trou se voit comme une fenetre de 10 ms muette cote traite alors que le brut a du son.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::thread::sleep;
use std::time::Duration;

use radio_contracts::{EncoderSignalSource, ProcessingState};
use radio_server_encoders::processing::{
    LatencyWindow, SignalRouter, SignalRouterOptions, StereoToolEngine, StereoToolEngineOptions, StereoToolLaunch, latency_estimator,
    sts_validator,
};
use radio_server_encoders::testing::{ClockedTestSource, FakeProcessingSettings, FakeStereoToolHarness, OutputRecorder};

use crate::common::log::Journal;
use crate::common::wait_blocking;
use crate::{Seen, secs};

fn fast() -> StereoToolEngineOptions {
    StereoToolEngineOptions {
        tick_ms: 20,
        stall_ms: 500,
        startup_grace_ms: 8000,
        initial_backoff_ms: 300,
        max_backoff_ms: 2000,
        missing_retry_ms: 1000,
        measure_window_ms: 1500,
        max_latency_ms: 500,
        measure_every_ms: 400,
        recheck_every_ms: 0,
        hint_after_ms: 5000,
        ..Default::default()
    }
}

struct Chain {
    engine: StereoToolEngine,
    router: Arc<SignalRouter>,
    recorders: Option<(OutputRecorder, OutputRecorder)>,
    incidents: Seen<(String, bool)>,
}

impl Chain {
    fn new() -> Self {
        let router = Arc::new(SignalRouter::new(
            Arc::new(ClockedTestSource::default()),
            SignalRouterOptions::default(),
        ));
        let record = |source| OutputRecorder::new(Arc::new(router.subscribe(source, None)));
        let recorders = (record(EncoderSignalSource::Processed), record(EncoderSignalSource::Dry));
        router.start();
        let engine = StereoToolEngine::new(router.clone(), fast());
        engine.set_output_delay_ms(500);
        let incidents = Seen::new();
        let seen = incidents.clone();
        engine.on_incident(move |i| seen.push((i.message.clone(), i.recovered)));
        Chain {
            engine,
            router,
            recorders: Some(recorders),
            incidents,
        }
    }

    fn launch(&self, launch: StereoToolLaunch) {
        self.engine.configure(Some(launch));
        self.engine.start();
    }

    fn state(&self) -> ProcessingState {
        self.engine.status().state
    }

    fn wait_state(&self, state: ProcessingState, timeout: Duration, why: &str) {
        self.wait(timeout, why, || self.state() == state);
    }

    fn wait(&self, timeout: Duration, why: &str, condition: impl FnMut() -> bool) {
        assert!(
            wait_blocking(timeout, condition),
            "delai depasse : {why} ({:?}, {:?})",
            self.engine.status(),
            self.incidents.all()
        );
    }

    fn has_incident(&self, recovered: bool, parts: &[&str]) -> bool {
        self.incidents
            .all()
            .iter()
            .any(|(m, r)| *r == recovered && parts.iter().all(|p| m.contains(p)))
    }

    /// Echantillons deja recus par la sortie « traité ».
    fn recorded(&self) -> usize {
        self.recorders.as_ref().unwrap().0.count()
    }

    /// Fin de l'enregistrement : le traite et le brut, de meme longueur.
    fn stop(&mut self) -> (Vec<f32>, Vec<f32>) {
        let (processed, dry) = self.recorders.take().unwrap();
        let (mut p, mut d) = (processed.snapshot(), dry.snapshot());
        let n = p.len().min(d.len());
        p.truncate(n);
        d.truncate(n);
        (p, d)
    }
}

impl Drop for Chain {
    fn drop(&mut self) {
        self.recorders = None;
        self.engine.dispose();
        self.router.dispose();
    }
}

fn pause(ms: u64) {
    sleep(Duration::from_millis(ms));
}

/// Rapport traite / brut la ou le brut est franc ; hors de [gain, 1] = desalignement.
fn ratios(p: &[f32], d: &[f32]) -> Vec<(usize, f32)> {
    let both = p.iter().zip(d).enumerate();
    both.filter(|(_, (_, d))| d.abs() > 0.03).map(|(i, (p, d))| (i, p / d)).collect()
}

fn assert_aligned(p: &[f32], d: &[f32], gain: f32, why: &str) {
    let ratios = ratios(p, d);
    assert!(ratios.len() > 48000, "{why} : assez de son analyse ({})", ratios.len());
    let outside: Vec<_> = ratios.iter().filter(|(_, r)| *r < gain - 0.02 || *r > 1.02).collect();
    assert!(
        outside.is_empty(),
        "{why} : traite et brut alignes a l'echantillon ({} ecarts, premiers : {:?})",
        outside.len(),
        &outside[..outside.len().min(5)]
    );
}

/// Aucune fenetre de 10 ms ou le traite se tait alors que le brut a du son.
fn assert_no_gap(p: &[f32], d: &[f32], gain: f64, why: &str) {
    let rms = |w: &[f32]| (w.iter().map(|v| f64::from(v * v)).sum::<f64>() / 480.0).sqrt();
    let windows = p.as_chunks::<480>().0.iter().zip(d.as_chunks::<480>().0);
    let gaps = windows
        .filter(|(p, d)| {
            let dry = rms(*d);
            dry > 0.05 && rms(*p) < 0.5 * gain * dry
        })
        .count();
    assert_eq!(gaps, 0, "{why} : jamais de trou dans le flux traite");
}

#[test]
fn bypass_crossfades_between_time_aligned_processed_and_dry_signals_while_stereo_tool_keeps_running() {
    let fake = FakeStereoToolHarness::default();
    let mut chain = Chain::new();
    chain.launch(fake.launch());
    chain.wait_state(ProcessingState::Processed, secs(25), "passage au traite apres mesure de la latence");
    let status = chain.engine.status();
    assert_eq!(status.latency_frames, Some(2400), "la latence du faux est calibree a l'echantillon");
    pause(800);
    let bypass_at = chain.recorded();
    chain.engine.set_bypass(true);
    chain.wait(secs(3), "bypass", || {
        chain.state() == ProcessingState::Bypass && chain.router.gain() == 0.0
    });
    pause(800);
    let bypassed = chain.engine.status();
    assert_eq!(
        bypassed.process_id, status.process_id,
        "Stereo Tool continue de tourner pendant le bypass"
    );
    assert!(bypassed.running);
    chain.engine.set_bypass(false);
    chain.wait_state(ProcessingState::Processed, secs(3), "retour immediat au traite");
    pause(500);
    let (p, d) = chain.stop();

    assert_aligned(&p, &d, 0.5, "bypass aller-retour");
    assert_no_gap(&p, &d, 0.5, "bypass aller-retour");
    assert_eq!(
        chain.router.snapshot().hard_switches,
        0,
        "toujours un fondu, jamais une coupure franche"
    );
    let ratios = ratios(&p, &d);
    let near = |value: f32| ratios.iter().filter(|(_, r)| (r - value).abs() < 0.01).count();
    assert!(near(0.5) > 48000, "du traite avant et apres le bypass");
    assert!(near(1.0) > 24000, "du brut pendant le bypass");
    // Duree du fondu de bypass : du premier echantillon qui quitte 0,5 au premier qui atteint 1 (300 ms, courbe en S).
    let left = ratios.iter().find(|(i, r)| i + 24000 > bypass_at && *r > 0.52).unwrap().0;
    let arrived = ratios.iter().find(|(i, r)| *i > left && *r > 0.98).unwrap().0;
    assert!(
        (48000 * 15 / 100..=48000 * 45 / 100).contains(&(arrived - left)),
        "fondu de bypass entre 200 et 500 ms (mesure entre 2 % et 98 %) : {} trames",
        arrived - left
    );
    assert_eq!(fake.starts().len(), 1, "le bypass ne redemarre pas Stereo Tool");
}

#[test]
fn crash_falls_back_to_dry_with_a_short_crossfade_raises_an_incident_and_restarts() {
    let fake = FakeStereoToolHarness::default();
    let mut chain = Chain::new();
    chain.launch(fake.launch());
    chain.wait_state(ProcessingState::Processed, secs(25), "traite");
    let pid = chain.engine.status().process_id;
    pause(500);
    fake.set_control("crash");
    chain.wait(secs(5), "incident de plantage", || chain.has_incident(false, &["s'est arrêté"]));
    fake.set_control("run");
    let status = chain.engine.status();
    assert_eq!(status.state, ProcessingState::Failsafe, "secours brut pendant la relance");
    assert!(status.detail.contains("Son brut"), "{}", status.detail);
    chain.wait_state(ProcessingState::Processed, secs(25), "relance puis retour au traite");
    let status = chain.engine.status();
    assert_ne!(status.process_id, pid, "un nouveau processus");
    assert_eq!(status.restarts, 1);
    chain.wait(secs(1), "le retour est signale", || chain.has_incident(true, &["rétabli"]));
    pause(300);
    let (p, d) = chain.stop();
    assert_aligned(&p, &d, 0.5, "plantage et relance");
    assert_no_gap(&p, &d, 0.5, "plantage et relance");
    assert_eq!(
        chain.router.snapshot().hard_switches,
        0,
        "le secours fond sur ce qui reste de traite en avance"
    );
}

#[test]
fn stall_without_output_for_half_a_second_falls_back_to_dry_and_restarts() {
    let fake = FakeStereoToolHarness::default();
    let mut chain = Chain::new();
    chain.launch(fake.launch());
    chain.wait_state(ProcessingState::Processed, secs(25), "traite");
    let pid = chain.engine.status().process_id;
    fake.set_control("stall");
    chain.wait(secs(5), "blocage detecte", || chain.has_incident(false, &["ne répond plus"]));
    fake.set_control("run");
    chain.wait(secs(25), "processus tue, relance, traite", || {
        let status = chain.engine.status();
        status.state == ProcessingState::Processed && status.process_id != pid
    });
    pause(300);
    let (p, d) = chain.stop();
    assert_aligned(&p, &d, 0.5, "blocage");
    assert_no_gap(&p, &d, 0.5, "blocage");
}

#[test]
fn missing_binary_keeps_the_dry_signal_on_the_processed_outputs_with_a_single_incident() {
    let fake = FakeStereoToolHarness::default();
    let mut chain = Chain::new();
    chain.launch(StereoToolLaunch {
        executable: fake.work_dir().join("absent/stereo_tool_cmd").to_string_lossy().into_owned(),
        ..fake.launch()
    });
    chain.wait_state(ProcessingState::Failsafe, secs(3), "secours brut");
    pause(2500);
    let status = chain.engine.status();
    assert!(!status.binary_found);
    assert!(status.detail.contains("introuvable"), "{}", status.detail);
    assert_eq!(chain.incidents.all().len(), 1, "un incident, pas un par nouvelle tentative");
    let (p, d) = chain.stop();
    let ratios = ratios(&p, &d);
    assert!(
        !ratios.is_empty() && ratios.iter().all(|(_, r)| (r - 1.0).abs() < 0.001),
        "les sorties traitees passent le brut"
    );
    assert_no_gap(&p, &d, 1.0, "binaire absent");
}

#[test]
fn a_new_preset_restarts_stereo_tool_through_the_dry_signal_without_silence_and_the_licence_is_never_logged() {
    let fake = FakeStereoToolHarness::default();
    let log = Journal::start();
    let mut chain = Chain::new();
    let key = "<ABCD-EFGH-IJKL-5678>";
    let a = fake.write_preset("a.sts", "[Stereo Tool]\nPreset=A\n");
    let b = fake.write_preset("b.sts", "[Stereo Tool]\nPreset=B\n");
    chain.launch(fake.launch_with(Some(&a), Some(key), 8091));
    chain.wait_state(ProcessingState::Processed, secs(25), "traite avec le preset A");
    let pid = chain.engine.status().process_id;
    pause(500);
    chain.engine.configure(Some(fake.launch_with(Some(&b), Some(key), 8091)));
    chain.wait_state(ProcessingState::Starting, secs(2), "redemarrage voulu");
    chain.wait(secs(25), "traite avec le preset B", || {
        let status = chain.engine.status();
        status.state == ProcessingState::Processed && status.process_id != pid
    });
    pause(300);
    let (p, d) = chain.stop();
    assert_aligned(&p, &d, 0.5, "changement de preset");
    assert_no_gap(&p, &d, 0.5, "changement de preset");
    assert_eq!(chain.router.snapshot().hard_switches, 0);
    let incidents = chain.incidents.all();
    assert!(
        incidents.is_empty(),
        "un changement de preset voulu n'est pas une panne : {incidents:?}"
    );

    let starts = fake.starts();
    assert_eq!(starts.len(), 2);
    assert_eq!(
        starts[0],
        [
            "-", "-", "-b", "32f", "-r", "48000", "-s", &a, "-k", key, "-w", "8091", "-l", "1024", "-q"
        ]
    );
    assert!(
        starts[1].contains(&b) && starts[1].iter().any(|s| s == key),
        "la licence est passee a chaque demarrage (Stereo Tool ne la garde pas)"
    );
    assert!(log.matching("ABCD-EFGH").is_empty(), "la licence n'apparait jamais au journal");
    assert!(!log.matching("<…5678>").is_empty(), "seule sa fin est ecrite");
    let command = chain.engine.status().command.unwrap();
    assert!(!command.contains("ABCD") && command.contains("-k <…5678>"), "{command}");
}

#[test]
fn a_preset_refused_by_stereo_tool_at_start_leaves_the_dry_signal_and_says_why() {
    let fake = FakeStereoToolHarness::default();
    let mut chain = Chain::new();
    let bad = fake.write_preset("casse.sts", "[Stereo Tool]\nFAIL\n");
    chain.launch(fake.launch_with(Some(&bad), None, 0));
    chain.wait(secs(8), "refus du preset au demarrage", || {
        chain.has_incident(false, &["code 2", "Cannot load sts"])
    });
    assert_eq!(chain.state(), ProcessingState::Failsafe);
    let (p, d) = chain.stop();
    assert_no_gap(&p, &d, 1.0, "preset refuse");
}

#[test]
fn without_integrated_processing_both_outputs_carry_the_bus_without_delay() {
    let source = Arc::new(ClockedTestSource::default());
    let router = Arc::new(SignalRouter::new(source, SignalRouterOptions::default()));
    let processed = OutputRecorder::new(Arc::new(router.subscribe(EncoderSignalSource::Processed, None)));
    let dry = OutputRecorder::new(Arc::new(router.subscribe(EncoderSignalSource::Dry, None)));
    router.start();
    let engine = StereoToolEngine::new(router.clone(), fast());
    engine.configure(None);
    engine.start();
    pause(1500);
    assert_eq!(engine.status().state, ProcessingState::Off);
    assert_eq!(router.output_delay_frames(), 0);
    let (p, d) = (processed.snapshot(), dry.snapshot());
    let n = p.len().min(d.len());
    assert!(n > 48000);
    assert!(p[..n] == d[..n]);
    // Sans retard : la premiere trame servie est la trame 0 du bus.
    assert_eq!(p[0], ClockedTestSource::sample(0));
    assert_eq!(p[1000], ClockedTestSource::sample(1000));
    engine.dispose();
    router.dispose();
}

#[test]
fn latency_estimator_finds_a_fixed_delay_to_the_sample_through_processing_and_refuses_silence() {
    let (max_lag, window, delay) = (24000, 72000, 1234);
    let input: Vec<f32> = (0..window + max_lag).map(|i| ClockedTestSource::sample(i + 5000)).collect();
    // y[j] = traitement(x[j + max_lag - delay]) : ecretage doux et gain, comme un processeur d'antenne.
    let output: Vec<f32> = (0..window)
        .map(|j| f64::from(3.0 * input[(j + max_lag - delay) as usize]).tanh() as f32 * 0.7)
        .collect();
    let estimate = |input, output| {
        latency_estimator::estimate(&LatencyWindow {
            input,
            output,
            max_lag: max_lag as usize,
            sample_rate: 48000,
        })
    };
    let (silent_input, silent_output) = (vec![0.0; input.len()], vec![0.0; output.len()]);
    let found = estimate(input, output).unwrap();
    assert_eq!(found.latency_frames, delay as i32);
    assert!(found.sample_accurate);
    assert!(estimate(silent_input, silent_output).is_none(), "le silence ne se mesure pas");
}

#[test]
fn sts_check_is_lenient_but_refuses_what_cannot_be_a_preset() {
    let check = |bytes: &[u8], name| sts_validator::check(bytes, bytes.len() as i64, Some(name));
    let text = "[Stereo Tool Configuration]\nVersion=11.05\n[Input]\nGain=0\n".as_bytes();
    let ok = check(text, "preset principal 2024.sts");
    assert!(ok.accepted && ok.warnings.is_empty() && ok.looks_like_stereo_tool);

    let other = check(text, "preset.txt");
    assert!(other.accepted, "indulgent : l'extension n'est qu'un avertissement");
    assert!(
        other.warnings.len() == 1 && other.warnings[0].contains(".txt"),
        "{:?}",
        other.warnings
    );

    let mut binary = [0; 256];
    binary[10] = 1;
    assert!(check(&binary, "protege.sts").accepted, "un preset protege peut etre binaire");

    let refused = |bytes: &[u8], word: &str| {
        let refusal = check(bytes, "x.sts").refusal.unwrap();
        assert!(refusal.contains(word), "{refusal}");
    };
    refused(b"\x7FELF\0\0\0\0\x01\x02\x03\x04\x05\x06\x07\x08\x09", "programme Linux");
    refused(b"<!DOCTYPE html><html><body>404</body></html>", "page web");
    refused(b"PK\x03\x04\0\0\0\0\0\0\0\0\0\0\0\0\0", "ZIP");
    refused(b"ID3xxxxxxxxxxxxxxxxxxx", "MP3");
    refused(&[0; 4], "vide");
    let huge = sts_validator::check(text, sts_validator::MAX_BYTES + 1, Some("x.sts"));
    assert!(huge.refusal.unwrap().contains("trop gros"));
}

#[test]
fn launch_follows_the_stereo_tool_cmd_usage_and_masks_the_key() {
    let sts = "/var/lib/radio-server/stereotool/RADIO/sts/a.sts";
    let launch = StereoToolLaunch::new(
        "/opt/stereotool/stereo_tool_cmd",
        Some(sts.to_owned()),
        Some("<ABCD EFGH 1234>".to_owned()),
        8091,
    );
    assert_eq!(
        launch.arguments(),
        [
            "-",
            "-",
            "-b",
            "32f",
            "-r",
            "48000",
            "-s",
            sts,
            "-k",
            "<ABCD EFGH 1234>",
            "-w",
            "8091",
            "-q"
        ],
        "-l n'est plus passe par defaut (complement ADR-0041 du 2026-10-03)"
    );
    let low_latency = StereoToolLaunch {
        low_latency_samples: 2048,
        ..launch.clone()
    };
    assert!(
        low_latency.arguments().windows(2).any(|w| w == ["-l", "2048"]),
        "toujours possible si on le demande"
    );
    let shown = launch.describe();
    assert!(!shown.contains("ABCD") && shown.contains("-k <…1234>"), "{shown}");
    assert_eq!(StereoToolLaunch::key_suffix("<ABCD EFGH 1234>"), "1234");
    let bare = StereoToolLaunch::new("x", None, None, 0);
    assert_eq!(bare.arguments(), ["-", "-", "-b", "32f", "-r", "48000", "-q"]);
    assert_eq!(launch.signature(), launch.clone().signature());
    let other_key = StereoToolLaunch {
        licence_key: Some("<AUTRE>".to_owned()),
        ..launch.clone()
    };
    assert_ne!(launch.signature(), other_key.signature(), "une autre licence redemarre");
    assert!(
        !launch.signature().contains("ABCD"),
        "la signature ne contient pas la licence en clair"
    );
}

#[test]
fn the_latency_is_calibrated_through_the_real_pipe_to_the_sample_despite_heavy_processing() {
    // Faux binaire avec un traitement brutal (attaque x6, compresseur 8:1, ecretage dur, gain qui flotte) : la calibration par balayage passe par
    // le vrai tube stdin / stdout et retrouve le retard a l'echantillon, sans jamais diffuser le balayage.
    let delay = 3000;
    let environment: BTreeMap<String, String> = FakeProcessingSettings {
        wobble: 0.5,
        ..FakeProcessingSettings::heavy(delay)
    }
    .to_environment();
    let fake = FakeStereoToolHarness::new(delay, 0.9, environment);
    let chain = Chain::new();
    chain.launch(fake.launch());
    chain.wait_state(ProcessingState::Processed, secs(25), "passage au traite apres calibration");
    let status = chain.engine.status();
    let latency = status.latency_frames.unwrap();
    assert!((latency - delay as i32).abs() <= 1, "latence calibree a l'echantillon : {latency}");
    assert!(status.latency_calibrated);
    assert!(status.detail.contains("latence calibrée"), "{}", status.detail);
    assert!(
        status.latency_note.as_ref().unwrap().contains("balayage retrouve"),
        "{:?}",
        status.latency_note
    );
    assert_eq!(chain.router.snapshot().hard_switches, 0);
    assert!(chain.incidents.all().is_empty());
}
