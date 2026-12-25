//! Incident du 2026-10-06 (complement ADR-0013 du 2026-10-08) : au bout de 53 h 22 min de service, le flux Icecast et le logger d'antenne ont
//! cesse de recevoir du son au meme instant, sans un mot. Cause : « (maintenant - depart) * 48000 / frequence » deborde un long quand la
//! frequence vaut 10^9 (Linux). Regression de la cause (le calcul lui-meme est verifie dans `radio-audio`), puis chiens de garde : flux bloque
//! relance, fermeture par le serveur detectee, titres refuses verifies, logger bloque relance, prise du routeur saturee signalee.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::ThreadId;
use std::time::Instant;

use radio_audio::{AudioFormat, MonotonicClock, TimeSpan};
use radio_contracts::{
    AudioLoggerStatusDto, DateTime, EncoderProfileDto, EncoderSignalSource, EncoderState, EncoderStatusDto, HealthStatus, MetadataMode,
};
use radio_server_encoders::diagnostics::MiniIcecastServer;
use radio_server_encoders::processing::{SignalRouter, SignalRouterOptions};
use radio_server_encoders::{
    AudioLogger, AudioLoggerOptions, BoxFuture, PcmPump, PcmPumpOptions, PcmSource, PcmWriter, SinkError, SinkFactory, StreamEncoder,
    StreamEncoderOptions, StreamSink, TonePcmSource,
};

use crate::common::{TempDir, wait_until};
use crate::{Seen, StarvedSource, ffmpeg_or_skip, format, pause_ms, secs};

const LINUX_FREQUENCY: i64 = 1_000_000_000;
/// Instant du debordement de l'ancien calcul sous Linux : 2^63 / 48000 ns = 192 153,58 s (53 h 22 min 33 s).
const OVERFLOW_UPTIME_NS: i64 = i64::MAX / 48000;
const SECOND_NS: i64 = 1_000_000_000;

fn profile(port: u16, metadata_mode: MetadataMode) -> EncoderProfileDto {
    EncoderProfileDto {
        name: "icecast".to_owned(),
        metadata_mode,
        ..crate::profile(port)
    }
}

fn icecast() -> MiniIcecastServer {
    MiniIcecastServer::new(0, "source", "hackme")
}

fn describe(encoder: &StreamEncoder) -> String {
    let status = encoder.status();
    format!("statut {:?} {:?} {:?}", status.state, status.last_error, status.stalled_seconds)
}

/// Horloge en nanosecondes (comme sous Linux) qu'on peut avancer d'un coup : 53 h de service en un instant.
struct JumpClock {
    offset_ns: Arc<AtomicI64>,
    clock: MonotonicClock,
}

impl JumpClock {
    fn new() -> Self {
        let offset_ns = Arc::new(AtomicI64::new(5_000_000_000));
        let (offset, start) = (offset_ns.clone(), Instant::now());
        let clock = MonotonicClock::new(
            move || start.elapsed().as_nanos() as i64 + offset.load(Ordering::Acquire),
            LINUX_FREQUENCY,
        );
        JumpClock { offset_ns, clock }
    }

    fn jump(&self, by_ns: i64) {
        self.offset_ns.fetch_add(by_ns, Ordering::AcqRel);
    }
}

/// Sinus rendu au rythme reel, comme la prise du routeur (au plus 4 s d'avance gardees) ; gele : vivant mais plus rien a lire, comme une prise
/// dont le lecteur ne recoit plus rien.
struct PacedToneSource {
    start: Instant,
    tone: TonePcmSource,
    consumed: Mutex<i64>,
    frozen: AtomicBool,
}

impl PacedToneSource {
    fn new() -> Arc<Self> {
        Arc::new(PacedToneSource {
            start: Instant::now(),
            tone: TonePcmSource::new(format()),
            consumed: Mutex::new(0),
            frozen: AtomicBool::new(false),
        })
    }
}

impl PcmSource for PacedToneSource {
    fn format(&self) -> AudioFormat {
        format()
    }

    fn is_live(&self) -> bool {
        true
    }

    fn read(&self, destination: &mut [f32]) -> usize {
        let produced = (self.start.elapsed().as_secs_f64() * 48000.0) as i64;
        let mut consumed = self.consumed.lock().unwrap();
        *consumed = (*consumed).max(produced - 4 * 48000);
        if self.frozen.load(Ordering::Acquire) {
            *consumed = produced;
            return 0;
        }
        let frames = (destination.len() as i64 / 2).min(produced - *consumed);
        if frames <= 0 {
            return 0;
        }
        *consumed += frames;
        self.tone.read(&mut destination[..frames as usize * 2])
    }
}

/// Faux serveur : la premiere connexion n'avale plus rien (ecriture suspendue pour toujours), les suivantes comptent les octets.
struct FakeSink {
    connections: Arc<AtomicI32>,
    hang: bool,
    bytes: Arc<AtomicI64>,
}

impl StreamSink for FakeSink {
    fn target(&self) -> String {
        "fake://serveur/live".to_owned()
    }

    fn connect(&mut self) -> BoxFuture<'_, Result<(), SinkError>> {
        self.hang = self.connections.fetch_add(1, Ordering::AcqRel) == 0;
        Box::pin(std::future::ready(Ok(())))
    }

    fn write<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), SinkError>> {
        Box::pin(async move {
            if self.hang {
                std::future::pending::<()>().await;
            }
            self.bytes.fetch_add(data.len() as i64, Ordering::AcqRel);
            Ok(())
        })
    }

    fn update_metadata<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<(), SinkError>> {
        Box::pin(std::future::ready(Ok(())))
    }

    fn is_connected(&self) -> bool {
        true
    }

    fn closed(&self) -> BoxFuture<'static, String> {
        Box::pin(std::future::pending())
    }
}

fn pump(source: Arc<dyn PcmSource>, write: PcmWriter, clock: &JumpClock) -> PcmPump {
    let options = PcmPumpOptions {
        read_frames: 3840,
        silence_frames: 960,
        sleep_ms: 10,
        clock: clock.clock.clone(),
        before_tick: None,
        on_error: None,
    };
    PcmPump::new("test", source, write, options)
}

// ------------------------------------------------------------------ cause : debordement a 53 h 22 min

#[tokio::test(flavor = "multi_thread")]
async fn pump_keeps_feeding_ffmpeg_past_53_hours_of_uptime() {
    // Regression de la cause, sans FFmpeg : la pompe commune (flux et logger) continue d'ecrire apres 53 h 22 min.
    let clock = JumpClock::new();
    let written = Arc::new(AtomicI64::new(0));
    let count = written.clone();
    let write: PcmWriter = Box::new(move |pcm| {
        count.fetch_add(pcm.len() as i64, Ordering::AcqRel);
    });
    let pump = pump(PacedToneSource::new(), write, &clock);
    pump.start().unwrap();
    assert!(wait_until(secs(5), || written.load(Ordering::Acquire) > 0).await);

    clock.jump(OVERFLOW_UPTIME_NS - SECOND_NS);
    pause_ms(300).await;
    clock.jump(10 * SECOND_NS); // au-dela du debordement : l'ancien calcul rendait des trames dues negatives
    let before = written.load(Ordering::Acquire);
    pause_ms(1000).await;
    let fed = written.load(Ordering::Acquire) - before;
    assert!(
        fed > 48000 * 2 * 4 * 6 / 10,
        "le son continue d'arriver au rythme reel apres 53 h 22 min : {fed} octets"
    );
    assert_eq!(pump.resyncs(), 0, "aucune relance : la pompe n'a jamais cale");
}

#[tokio::test(flavor = "multi_thread")]
async fn encoder_keeps_streaming_past_53_hours_of_uptime_without_any_watchdog_help() {
    let ffmpeg = ffmpeg_or_skip!();
    // Le scenario de l'incident de bout en bout : vrai FFmpeg, mini Icecast, horloge Linux avancee de 53 h 22 min, chien de garde coupe.
    let server = icecast();
    server.start().unwrap();
    let clock = JumpClock::new();
    let options = StreamEncoderOptions {
        connect_timeout: TimeSpan::from_secs(3),
        stall_timeout: TimeSpan::ZERO,
        clock: clock.clock.clone(),
        ..Default::default()
    };
    let enc = StreamEncoder::new(profile(server.port(), MetadataMode::Off), &ffmpeg, PacedToneSource::new(), options);
    enc.start().unwrap();
    assert!(wait_until(secs(10), || server.bytes_received() > 5000).await, "{}", describe(&enc));

    clock.jump(OVERFLOW_UPTIME_NS + 5 * SECOND_NS);
    let (fed, received) = (enc.pcm_bytes_fed(), server.bytes_received());
    pause_ms(2500).await;
    assert!(
        enc.pcm_bytes_fed() - fed > 48000 * 2 * 4,
        "FFmpeg reste alimente (plus d'une seconde de son en 2,5 s)"
    );
    assert!(
        server.bytes_received() - received > 12_000,
        "le flux continue d'arriver au serveur (96 kb/s)"
    );
    assert_eq!(enc.status().state, EncoderState::Streaming);
    assert_eq!(enc.status().restarts, 0);
    enc.dispose().await;
}

fn logger_options(root: &TempDir) -> AudioLoggerOptions {
    AudioLoggerOptions {
        bitrate_kbps: 64,
        retention_days: 7,
        min_free_bytes: 0,
        ..AudioLoggerOptions::new(root.path(), "RADIO")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn audio_logger_keeps_writing_past_53_hours_of_uptime() {
    let ffmpeg = ffmpeg_or_skip!();
    let root = TempDir::new("radio-watchdog");
    let clock = JumpClock::new();
    let options = AudioLoggerOptions {
        stall_timeout: TimeSpan::ZERO,
        clock: clock.clock.clone(),
        ..logger_options(&root)
    };
    let logger = AudioLogger::new(options, &ffmpeg, PacedToneSource::new()).unwrap();
    logger.start().unwrap();
    assert!(wait_until(secs(10), || logger.status().bytes_written > 2000).await);
    clock.jump(OVERFLOW_UPTIME_NS + 5 * SECOND_NS);
    let before = logger.status().bytes_written;
    pause_ms(2500).await;
    assert!(
        logger.status().bytes_written - before > 8000,
        "le fichier de l'heure grossit encore (64 kb/s = 8 ko/s)"
    );
    logger.dispose().await;
}

// ------------------------------------------------------------------ chien de garde des encodeurs

#[tokio::test(flavor = "multi_thread")]
async fn stalled_stream_is_detected_restarted_with_a_new_connection_and_counted() {
    let ffmpeg = ffmpeg_or_skip!();
    let connections = Arc::new(AtomicI32::new(0));
    // Octets recus par chaque connexion, dans l'ordre.
    let sinks: Seen<Arc<AtomicI64>> = Seen::new();
    let (count, made) = (connections.clone(), sinks.clone());
    let factory: SinkFactory = Arc::new(move || {
        let bytes = Arc::new(AtomicI64::new(0));
        made.push(bytes.clone());
        Box::new(FakeSink {
            connections: count.clone(),
            hang: false,
            bytes,
        })
    });
    let options = StreamEncoderOptions {
        stall_timeout: TimeSpan::from_secs(1),
        watchdog_period: TimeSpan::from_millis(200),
        ..Default::default()
    };
    let source = Arc::new(TonePcmSource::new(format()));
    let enc = StreamEncoder::with_sinks(profile(0, MetadataMode::Off), &ffmpeg, source, factory, options);
    let statuses: Seen<EncoderStatusDto> = Seen::new();
    let seen = statuses.clone();
    enc.on_status_changed(move |s| seen.push(s.clone()));
    enc.start().unwrap();

    // Premier serveur : connecte, mais plus aucun octet ne part (comme un flux dont FFmpeg ne recoit plus rien) -> BLOQUÉ, relance.
    assert!(wait_until(secs(10), || enc.restarts() >= 1).await, "{}", describe(&enc));
    let blocked = |s: &EncoderStatusDto| s.last_error.as_deref().is_some_and(|e| e.contains("BLOQUÉ"));
    assert!(wait_until(secs(2), || statuses.all().iter().any(blocked)).await);
    let stalled = statuses.all().into_iter().find(blocked).unwrap();
    assert_eq!(
        stalled.state,
        EncoderState::Retrying,
        "l'hote leve l'incident « flux coupé » sur ce passage"
    );
    let error = stalled.last_error.unwrap();
    assert!(error.contains("aucun octet envoyé") && error.contains("relance n° 1"), "{error}");
    assert!(stalled.stalled_seconds.unwrap() >= 1.0);
    assert_eq!(stalled.restarts, 1);

    // Nouvelle connexion, nouvel FFmpeg : le flux repart et le blocage s'efface.
    let back = wait_until(secs(10), || {
        let status = enc.status();
        status.state == EncoderState::Streaming
            && status.stalled_seconds.is_none()
            && sinks.all().last().unwrap().load(Ordering::Acquire) > 5000
    });
    assert!(back.await, "{}", describe(&enc));
    assert_eq!(connections.load(Ordering::Acquire), 2);
    assert_eq!(enc.status().restarts, 1, "une seule relance a suffi");
    enc.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ffmpeg_starved_by_its_pump_is_detected_even_when_nothing_is_connected() {
    let ffmpeg = ffmpeg_or_skip!();
    // Serveur injoignable (port ferme) et source vivante qui ne rend plus rien : FFmpeg n'est plus alimente -> incident, relance.
    let incidents: Seen<String> = Seen::new();
    let options = StreamEncoderOptions {
        connect_timeout: TimeSpan::from_secs(1),
        stall_timeout: TimeSpan::from_secs(1),
        watchdog_period: TimeSpan::from_millis(200),
        ..Default::default()
    };
    let enc = StreamEncoder::new(profile(1, MetadataMode::Off), &ffmpeg, Arc::new(StarvedSource), options);
    let seen = incidents.clone();
    enc.on_incident(move |i| seen.push(i.to_owned()));
    enc.start().unwrap();
    assert!(
        wait_until(secs(10), || enc.restarts() >= 1 && !incidents.all().is_empty()).await,
        "{}",
        describe(&enc)
    );
    let first = &incidents.all()[0];
    assert!(
        first.contains("icecast") && first.contains("BLOQUÉ") && first.contains("FFmpeg n'est plus alimenté"),
        "{first}"
    );
    pause_ms(2500).await;
    let incidents = incidents.all();
    assert_eq!(
        incidents.len(),
        1,
        "un seul incident par blocage, les relances suivantes sont espacees et silencieuses : {incidents:?}"
    );
    enc.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn server_closing_a_silent_source_is_detected_and_the_encoder_reconnects() {
    let ffmpeg = ffmpeg_or_skip!();
    // Le cas du 06/10 : Icecast deconnecte une source muette (« socket timeout ») ; sans rien a ecrire, l'encodeur ne le voyait jamais (socket en
    // CLOSE-WAIT deux jours). Chien de garde des octets coupe : seule la detection de la fermeture agit.
    let server = icecast();
    server.set_source_timeout(Some(TimeSpan::from_millis(800)));
    server.start().unwrap();
    let options = StreamEncoderOptions {
        connect_timeout: TimeSpan::from_secs(3),
        max_backoff: TimeSpan::from_secs(2),
        stall_timeout: TimeSpan::ZERO,
        first_bytes_timeout: TimeSpan::from_millis(100),
        ..Default::default()
    };
    let enc = StreamEncoder::new(profile(server.port(), MetadataMode::Off), &ffmpeg, Arc::new(StarvedSource), options);
    let statuses: Seen<EncoderStatusDto> = Seen::new();
    let seen = statuses.clone();
    enc.on_status_changed(move |s| seen.push(s.clone()));
    enc.start().unwrap();
    assert!(
        wait_until(secs(8), || server.source_connections() >= 2).await,
        "reconnexion attendue ; {}",
        describe(&enc)
    );
    assert_eq!(
        server.bytes_received(),
        0,
        "rien n'a jamais ete ecrit : la fermeture est vue par la lecture en attente, pas par une ecriture"
    );
    let closed = |s: &EncoderStatusDto| {
        let error = s.last_error.as_deref().unwrap_or_default();
        s.state == EncoderState::Retrying && (error.contains("fermé la connexion source") || error.contains("connexion source interrompue"))
    };
    assert!(statuses.all().iter().any(closed));
    assert!(enc.status().reconnects >= 1);
    enc.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn titles_refused_for_a_source_the_server_forgot_trigger_a_reconnect() {
    let ffmpeg = ffmpeg_or_skip!();
    // Le seul symptome au journal pendant deux jours : « metadonnees refusees (HTTP 400) », Icecast disant « metadata on non-existent source ».
    let server = icecast();
    server.set_reject_metadata_without_source(true);
    server.start().unwrap();
    let options = StreamEncoderOptions {
        connect_timeout: TimeSpan::from_secs(3),
        ..Default::default()
    };
    let source = Arc::new(TonePcmSource::new(format()));
    let enc = StreamEncoder::new(profile(server.port(), MetadataMode::Immediate), &ffmpeg, source, options);
    enc.start().unwrap();
    assert!(
        wait_until(secs(10), || enc.status().state == EncoderState::Streaming
            && server.bytes_received() > 5000)
        .await
    );
    let has_title = |title: &str| server.metadata().iter().any(|m| m == title);
    enc.set_metadata("Avant");
    assert!(wait_until(secs(5), || has_title("Avant")).await, "source connue : titre accepte");

    server.forget_sources(); // le serveur ne connait plus la source, la connexion reste ouverte
    enc.set_metadata("Après l'oubli");
    assert!(
        wait_until(secs(8), || server.source_connections() == 2).await,
        "reconnexion attendue ; {}",
        describe(&enc)
    );
    assert!(
        wait_until(secs(8), || has_title("Après l'oubli")).await,
        "le titre est renvoye apres la reconnexion"
    );
    assert_eq!(enc.status().reconnects, 1);
    assert_eq!(enc.status().state, EncoderState::Streaming);
    enc.dispose().await;
}

// ------------------------------------------------------------------ chien de garde du logger d'antenne

#[tokio::test(flavor = "multi_thread")]
async fn logger_whose_hour_file_stops_growing_raises_an_incident_restarts_and_recovers() {
    let ffmpeg = ffmpeg_or_skip!();
    let root = TempDir::new("radio-watchdog");
    let source = PacedToneSource::new();
    let incidents: Seen<String> = Seen::new();
    let options = AudioLoggerOptions {
        stall_timeout: TimeSpan::from_secs(1),
        watchdog_period: TimeSpan::from_millis(200),
        ..logger_options(&root)
    };
    let logger = AudioLogger::new(options, &ffmpeg, source.clone()).unwrap();
    let seen = incidents.clone();
    logger.on_incident(move |i| seen.push(i.to_owned()));
    logger.start().unwrap();
    assert!(wait_until(secs(10), || logger.status().bytes_written > 2000).await);
    assert_eq!(AudioLogger::health(&logger.status()).0, HealthStatus::Ok);

    source.frozen.store(true, Ordering::Release); // la prise ne rend plus rien : le fichier de l'heure n'avance plus (les fichiers de 0 octet du 06/10)
    assert!(
        wait_until(secs(10), || logger.restarts() >= 1 && logger.status().stalled_seconds.is_some()).await,
        "etat {:?}",
        logger.status().last_error
    );
    let blocked = || incidents.all().into_iter().filter(|i| i.contains("BLOQUÉ")).collect::<Vec<_>>();
    // L'incident part juste apres le compteur de relances.
    assert!(wait_until(secs(2), || !blocked().is_empty()).await);
    let raised = blocked();
    assert_eq!(raised.len(), 1);
    assert!(
        raised[0].contains("n'avance plus") && raised[0].contains("relance n° 1"),
        "{}",
        raised[0]
    );
    let (health, message) = AudioLogger::health(&logger.status());
    assert_eq!(health, HealthStatus::Degraded);
    assert!(message.starts_with("BLOQUÉ (") && message.contains("immobile depuis"), "{message}");

    source.frozen.store(false, Ordering::Release);
    assert!(
        wait_until(secs(10), || logger.status().stalled_seconds.is_none()).await,
        "le fichier avance de nouveau"
    );
    let recovered = wait_until(secs(2), || {
        incidents.all().iter().any(|i| i.starts_with("Logger d'antenne rétabli"))
    });
    assert!(recovered.await);
    assert_eq!(AudioLogger::health(&logger.status()).0, HealthStatus::Ok);
    assert_eq!(blocked().len(), 1, "un incident par blocage, pas un par relance");
    logger.dispose().await;
}

// ------------------------------------------------------------------ pompe, routeur, sante

#[tokio::test(flavor = "multi_thread")]
async fn pump_thread_stuck_in_a_write_is_replaced_and_the_old_one_never_reads_again() {
    #[derive(Default)]
    struct Stuck {
        thread: Mutex<Option<ThreadId>>,
        released: Mutex<bool>,
        release: Condvar,
        writes_from_stuck: AtomicI32,
        written: AtomicI64,
    }
    let clock = JumpClock::new();
    let stuck = Arc::new(Stuck::default());
    let s = stuck.clone();
    let write: PcmWriter = Box::new(move |pcm| {
        let id = std::thread::current().id();
        let first = *s.thread.lock().unwrap().get_or_insert(id) == id;
        let mut released = s.released.lock().unwrap();
        if first && !*released {
            // Premiere ecriture : coincee (tube plein).
            while !*released {
                released = s.release.wait(released).unwrap();
            }
            return;
        }
        drop(released);
        if first {
            s.writes_from_stuck.fetch_add(1, Ordering::AcqRel);
        }
        s.written.fetch_add(pcm.len() as i64, Ordering::AcqRel);
    });
    let pump = pump(PacedToneSource::new(), write, &clock);
    pump.start().unwrap();
    assert!(
        wait_until(secs(5), || pump.beat_age_ms() > 400).await,
        "le thread de pompe ne tourne plus"
    );
    pump.replace_thread().unwrap();
    assert!(
        wait_until(secs(5), || stuck.written.load(Ordering::Acquire) > 48000 * 2 * 4 / 10).await,
        "le nouveau thread alimente de nouveau"
    );
    assert!(pump.beat_age_ms() < 400);
    *stuck.released.lock().unwrap() = true;
    stuck.release.notify_all();
    pause_ms(200).await;
    assert_eq!(
        stuck.writes_from_stuck.load(Ordering::Acquire),
        0,
        "l'ancien thread se reveille, voit qu'il est remplace et sort sans lire ni ecrire"
    );
}

#[test]
fn router_output_whose_reader_stops_reports_the_overflow_and_its_end() {
    let options = SignalRouterOptions {
        output_ring_seconds: 0.5,
        ..Default::default()
    };
    let router = SignalRouter::new(Arc::new(StarvedSource), options);
    let output = router.subscribe(EncoderSignalSource::Processed, Some("icecast"));
    router.open_outputs_for_tests(); // les blocs du test sont muets : comme apres l'attente bornee du premier son
    assert_eq!(output.name(), "icecast");
    let outputs = router.outputs();
    assert!(outputs.len() == 1 && Arc::ptr_eq(&outputs[0], &output));
    let block = [0.0; 480 * 2];
    for _ in 0..100 {
        router.process_for_tests(&block); // 1 s sans lecteur : anneau de 0,5 s plein
    }
    assert!(output.is_overflowing());
    assert_eq!(output.overflow_episodes(), 1);
    assert!(output.dropped_frames() > 0);

    let mut buffer = vec![0.0; 48000 * 2];
    while output.read(&mut buffer) > 0 {}
    assert!(output.consumer_idle_ms() < 1000);
    router.process_for_tests(&block);
    assert!(!output.is_overflowing(), "le lecteur a vide l'anneau : fin de l'episode");
    assert_eq!(output.overflow_episodes(), 1);
}

#[test]
fn logger_problems_are_written_for_health_and_the_onair_line() {
    let logger = AudioLoggerStatusDto {
        is_recording: true,
        current_file: Some("/var/lib/radio-server/logger/RADIO/2026-10-06/05.mp3".to_owned()),
        current_file_started_utc: Some(DateTime::utc_now()),
        bytes_written: 0,
        files_kept: 10,
        free_disk_bytes: 1 << 40,
        last_error: None,
        restarts: 1,
        stalled_seconds: Some(12.0),
    };
    assert_eq!(
        AudioLogger::problem(&logger).as_deref(),
        Some("BLOQUÉ (05.mp3 immobile depuis 12 s, relance n° 1)")
    );
    let moving = AudioLoggerStatusDto {
        stalled_seconds: None,
        ..logger
    };
    assert_eq!(AudioLogger::health(&moving), (HealthStatus::Ok, "enregistre".to_owned()));
    let paused = AudioLoggerStatusDto {
        is_recording: false,
        last_error: Some("Logger d'antenne suspendu : 900 Mo libres".to_owned()),
        ..moving
    };
    assert_eq!(AudioLogger::health(&paused).0, HealthStatus::Degraded);
}
