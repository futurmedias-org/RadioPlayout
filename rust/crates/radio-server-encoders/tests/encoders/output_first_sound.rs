//! Retour du serveur (ADR-0051, complement du 2026-11-05) : le retard commun du routeur laissait 2 s de silence aux encodeurs, et la source,
//! connectee aussitot, ramenait les auditeurs sur ce silence (fallback-override). Une sortie ne prend le montage qu'une fois qu'elle a du vrai son
//! a envoyer : jamais de silence fabrique a la connexion, jamais de retard pour le moteur, jamais d'attente sans fin.

use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use radio_audio::TimeSpan;
use radio_contracts::{EncoderProfileDto, EncoderSignalSource, EncoderState, MetadataMode, ProcessingState};
use radio_server_encoders::processing::{SignalRouter, SignalRouterOptions, StereoToolEngineOptions, StereoToolLaunch};
use radio_server_encoders::testing::{ClockedTestSource, FakeProcessingSettings};
use radio_server_encoders::{BoxFuture, PcmSource, SinkError, SinkFactory, StreamEncoder, StreamEncoderOptions, StreamSink};

use crate::common::simulated_stereo_tool_chain::{Signal, SilentSource, SimulatedStereoToolChain};
use crate::common::{TempDir, wait_until};
use crate::{StarvedSource, ffmpeg_or_skip, pause_ms, secs};

const SR: usize = 48000;

fn profile() -> EncoderProfileDto {
    EncoderProfileDto {
        name: "web".to_owned(),
        mount: "/radio".to_owned(),
        metadata_mode: MetadataMode::Off,
        ..crate::profile(8000)
    }
}

/// Faux serveur : l'instant de la connexion et tous les octets recus.
#[derive(Clone, Default)]
struct RecordingSink(Arc<Mutex<Recording>>);

#[derive(Default)]
struct Recording {
    connected: Option<Instant>,
    bytes: Vec<u8>,
}

impl RecordingSink {
    fn connected_at(&self) -> Option<Instant> {
        self.0.lock().unwrap().connected
    }

    fn connected(&self) -> bool {
        self.connected_at().is_some()
    }

    fn length(&self) -> usize {
        self.0.lock().unwrap().bytes.len()
    }

    fn factory(&self) -> SinkFactory {
        let sink = self.clone();
        Arc::new(move || Box::new(sink.clone()))
    }
}

impl StreamSink for RecordingSink {
    fn target(&self) -> String {
        "fake://serveur/radio".to_owned()
    }

    fn connect(&mut self) -> BoxFuture<'_, Result<(), SinkError>> {
        self.0.lock().unwrap().connected = Some(Instant::now());
        Box::pin(std::future::ready(Ok(())))
    }

    fn write<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), SinkError>> {
        self.0.lock().unwrap().bytes.extend_from_slice(data);
        Box::pin(std::future::ready(Ok(())))
    }

    fn update_metadata<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<(), SinkError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn is_connected(&self) -> bool {
        self.connected()
    }

    fn closed(&self) -> BoxFuture<'static, String> {
        Box::pin(std::future::pending())
    }
}

fn no_watchdog() -> StreamEncoderOptions {
    StreamEncoderOptions {
        stall_timeout: TimeSpan::ZERO,
        ..Default::default()
    }
}

fn describe(encoder: &StreamEncoder) -> String {
    let status = encoder.status();
    format!("statut {:?} {:?}", status.state, status.last_error)
}

/// Le MP3 recu, decode par FFmpeg : canal gauche.
fn decode(ffmpeg: &str, mp3: &[u8]) -> Vec<f32> {
    let dir = TempDir::new("radio-premier-son");
    let path = dir.file("recu.mp3");
    std::fs::write(&path, mp3).unwrap();
    let decoded = Command::new(ffmpeg)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-f", "mp3", "-i"])
        .arg(&path)
        .args(["-f", "f32le", "-ac", "2", "-ar", "48000", "pipe:1"])
        .stderr(Stdio::null())
        .output()
        .unwrap();
    decoded
        .stdout
        .as_chunks::<8>()
        .0
        .iter()
        .map(|frame| f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]))
        .collect()
}

/// Duree du silence en tete, par fenetres de 10 ms sous −60 dBFS (RMS).
fn leading_silence_seconds(left: &[f32]) -> f64 {
    let window = SR / 100;
    let silent = left.chunks_exact(window).take_while(|w| {
        let sum: f64 = w.iter().map(|v| f64::from(v * v)).sum();
        (sum / window as f64).sqrt() <= 0.001
    });
    silent.count() as f64 * 0.01
}

// ------------------------------------------------------------------ routeur, en temps simule

/// Faux Stereo Tool ordinaire (2400 trames de retard, gain 0,5), sans verification sur la musique.
fn chain(signal: Signal, output_delay_ms: i32) -> SimulatedStereoToolChain {
    let options = StereoToolEngineOptions {
        recheck_every_ms: 0,
        ..Default::default()
    };
    SimulatedStereoToolChain::new(signal, |_| FakeProcessingSettings::new(2400, 0.5), options, output_delay_ms, 10.0)
}

#[test]
fn nothing_reaches_the_outputs_before_the_delayed_sound_and_the_first_frame_served_is_the_first_of_the_bus() {
    let mut chain = chain(ClockedTestSource::sample, 2000);
    let (mut p, mut d) = (Vec::new(), Vec::new());
    chain.run_with(
        1.95,
        |_| {},
        |processed, dry| {
            p.extend_from_slice(processed);
            d.extend_from_slice(dry);
        },
    );
    assert!(
        p.is_empty(),
        "2 s de retard : aucune trame de silence fabriquee pour la sortie « traité »"
    );
    assert!(d.is_empty(), "ni pour la sortie « brut »");

    chain.run_with(
        0.5,
        |_| {},
        |processed, dry| {
            p.extend_from_slice(processed);
            d.extend_from_slice(dry);
        },
    );
    assert!(!p.is_empty(), "le son arrive au bout du retard");
    assert!(
        (2 * SR * 40 / 100..=2 * SR * 55 / 100).contains(&d.len()),
        "les trames du bus depuis son debut, sans en sauter : {}",
        d.len()
    );
    assert_eq!(
        d[0],
        ClockedTestSource::sample(0),
        "la premiere trame servie est la premiere du bus"
    );
    assert_eq!(d[1], 0.8 * ClockedTestSource::sample(0));
    assert_eq!(d[2000], ClockedTestSource::sample(1000));
}

#[test]
fn a_silent_bus_is_held_back_and_the_first_sound_opens_the_outputs() {
    // Le moteur met du temps a rendre du son (decodage, verrou d'antenne) : le silence du bus n'est pas non plus du « vrai son ».
    fn late_sound(n: i64) -> f32 {
        if n < 3 * SR as i64 { 0.0 } else { ClockedTestSource::sample(n) }
    }
    let mut chain = chain(late_sound, 500);
    let mut d = Vec::new();
    chain.run_with(3.4, |_| {}, |_, dry| d.extend_from_slice(dry));
    assert!(d.is_empty(), "le bus se tait encore, retard compris");

    chain.run_with(0.3, |_| {}, |_, dry| d.extend_from_slice(dry));
    assert!(!d.is_empty(), "le premier son du bus, au bout du retard");
    assert_ne!(d[0], 0.0);
    assert!(d[..2 * SR / 100].iter().any(|v| v.abs() > 0.01), "du son des le premier bloc servi");
}

#[test]
fn a_missing_or_late_stereo_tool_does_not_hold_the_outputs_back() {
    let root = TempDir::new("radio-absent");
    let mut absent = chain(ClockedTestSource::sample, 1000);
    let missing = root.file("absent/stereo_tool_cmd").to_string_lossy().into_owned();
    absent.engine.configure(Some(StereoToolLaunch::new(missing, None, None, 0)));
    let mut served = 0;
    absent.run_with(1.5, |_| {}, |processed, _| served += processed.len());
    assert_eq!(absent.engine.status().state, ProcessingState::Failsafe, "binaire absent");
    assert!(served > SR / 2, "le brut part au bout du retard, sans Stereo Tool");

    let mut late = chain(ClockedTestSource::sample, 1000);
    late.run(0.1);
    late.current().unwrap().set_pause_reading(true); // lance, mais il ne lit plus rien et ne rend plus rien
    let mut from_late = 0;
    late.run_with(1.4, |_| {}, |processed, _| from_late += processed.len());
    let state = late.engine.status().state;
    assert!(
        matches!(state, ProcessingState::Starting | ProcessingState::Failsafe),
        "pas de traite a servir : {state:?}"
    );
    assert!(late.router.outputs_open());
    assert!(from_late > SR / 2, "le brut part au bout du retard, Stereo Tool suivra");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_output_added_later_does_not_wait_and_the_bounded_wait_opens_the_outputs_for_good() {
    // Le son est deja la : une sortie ajoutee a chaud demarre tout de suite.
    let router = SignalRouter::new(Arc::new(SilentSource), SignalRouterOptions::default());
    let block: Vec<f32> = (0..480 * 2).map(ClockedTestSource::sample).collect();
    router.process_for_tests(&block);
    assert!(router.outputs_open(), "retard nul et du son dans le bloc");
    let added = router.subscribe(EncoderSignalSource::Processed, Some("ajoutee"));
    assert!(added.wait_for_sound().is_none());

    // Le bus se tait : la premiere attente finit par ouvrir les prises, les suivantes n'attendent plus (station en veille, sortie modifiee).
    let quiet = SignalRouter::new(Arc::new(SilentSource), grace(150));
    let first = quiet.subscribe(EncoderSignalSource::Processed, Some("premiere"));
    assert!(!quiet.outputs_open());
    let waited = Instant::now();
    first.wait_for_sound().unwrap().await;
    assert!(waited.elapsed() >= Duration::from_millis(140));
    assert!(quiet.outputs_open());
    let second = quiet.subscribe(EncoderSignalSource::Processed, Some("seconde"));
    assert!(second.wait_for_sound().is_none());

    let silence = [0.0; 480 * 2];
    quiet.process_for_tests(&silence);
    assert_eq!(
        second.read(&mut [0.0; 480 * 2]),
        silence.len(),
        "ouvertes, les prises recoivent le silence du bus : le flux reste vivant"
    );
}

fn grace(first_sound_grace_ms: i32) -> SignalRouterOptions {
    SignalRouterOptions {
        first_sound_grace_ms,
        ..Default::default()
    }
}

// ------------------------------------------------------------------ vrai FFmpeg, faux serveur

#[tokio::test(flavor = "multi_thread")]
async fn without_any_sound_the_output_still_takes_its_mount_after_the_bounded_wait() {
    let ffmpeg = ffmpeg_or_skip!();
    let router = SignalRouter::new(Arc::new(SilentSource), grace(500));
    router.set_output_delay_frames(SR as i64 / 2);
    router.start();
    let output = Arc::new(router.subscribe(EncoderSignalSource::Processed, Some("web")));
    let sink = RecordingSink::default();
    let enc = StreamEncoder::with_sinks(profile(), &ffmpeg, output, sink.factory(), no_watchdog());

    let started = Instant::now();
    enc.start().unwrap();
    pause_ms(600).await;
    assert!(!sink.connected(), "le delai borne n'est pas ecoule");
    assert!(
        wait_until(secs(10), || sink.connected()).await,
        "une sortie ne reste jamais muette a cause de l'attente ; {}",
        describe(&enc)
    );
    let waited = sink.connected_at().unwrap() - started;
    assert!(waited.as_secs_f64() >= 0.95, "retard de 0,5 s + 0,5 s de delai : {waited:?}");
    assert!(
        wait_until(secs(10), || enc.status().state == EncoderState::Streaming && sink.length() > 4000).await,
        "le flux vit, en silence, comme avant"
    );
    assert!(router.outputs_open());
    enc.dispose().await;
    router.dispose();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_encoder_stopped_while_it_waits_for_the_sound_never_starts() {
    let ffmpeg = ffmpeg_or_skip!();
    let router = SignalRouter::new(Arc::new(SilentSource), grace(60_000));
    let output = Arc::new(router.subscribe(EncoderSignalSource::Processed, Some("web")));
    let sink = RecordingSink::default();
    let enc = StreamEncoder::with_sinks(profile(), &ffmpeg, output, sink.factory(), StreamEncoderOptions::default());
    enc.start().unwrap();
    assert_eq!(enc.status().state, EncoderState::Connecting);
    assert_eq!(enc.status().last_error, None, "attendre le son n'est pas une panne");

    let stop = Instant::now();
    enc.dispose().await;
    assert!(stop.elapsed() < secs(1));
    assert_eq!(enc.status().state, EncoderState::Stopped);
    assert_eq!(enc.pcm_bytes_fed(), 0);
    assert!(!sink.connected());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_connection_waits_for_the_first_bytes_of_ffmpeg_within_a_bound() {
    let ffmpeg = ffmpeg_or_skip!();
    // Source vivante qui ne rend rien : FFmpeg reste muet, la connexion part quand meme au bout du delai (le chien de garde des octets prend la
    // suite).
    let sink = RecordingSink::default();
    let options = StreamEncoderOptions {
        first_bytes_timeout: TimeSpan::from_millis(500),
        ..no_watchdog()
    };
    let enc = StreamEncoder::with_sinks(profile(), &ffmpeg, Arc::new(StarvedSource), sink.factory(), options);
    let started = Instant::now();
    enc.start().unwrap();
    pause_ms(300).await;
    assert!(!sink.connected(), "aucun octet a envoyer");
    assert!(wait_until(secs(5), || sink.connected()).await);
    let waited = sink.connected_at().unwrap() - started;
    assert!(waited >= Duration::from_millis(480), "{waited:?}");
    enc.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_source_connects_when_the_delayed_sound_arrives_and_its_stream_starts_on_that_sound() {
    let ffmpeg = ffmpeg_or_skip!();
    let delay = 1.5;
    let router = SignalRouter::new(Arc::new(ClockedTestSource::default()), SignalRouterOptions::default());
    router.set_output_delay_frames((delay * SR as f64) as i64);
    let started = Instant::now();
    router.start();
    let output = Arc::new(router.subscribe(EncoderSignalSource::Processed, Some("web")));
    let sink = RecordingSink::default();
    let enc = StreamEncoder::with_sinks(profile(), &ffmpeg, output, sink.factory(), no_watchdog());

    let call = Instant::now();
    enc.start().unwrap();
    assert!(
        call.elapsed() < Duration::from_millis(500),
        "l'hote attend cet appel : il n'attend pas le son"
    );
    pause_ms(300).await;
    assert!(!sink.connected(), "le montage reste au flux de secours tant qu'il n'y a pas de son");
    assert_eq!(enc.status().state, EncoderState::Connecting);

    assert!(wait_until(secs(10), || sink.connected()).await, "{}", describe(&enc));
    let connected = (sink.connected_at().unwrap() - started).as_secs_f64();
    assert!(connected >= delay - 0.05, "pas de connexion avant la fin du retard : {connected}");
    assert!(wait_until(secs(10), || sink.length() > 16_000).await, "le son part");

    let mp3 = sink.0.lock().unwrap().bytes.clone();
    let left = decode(&ffmpeg, &mp3);
    assert!(left.len() > SR / 2);
    let silence = leading_silence_seconds(&left);
    assert!(silence < 0.1, "seul le delai propre du codec MP3 precede le son : {silence} s");
    enc.dispose().await;
    router.dispose();
}
