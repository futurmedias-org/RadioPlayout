//! Porte de `SecoursEndToEndTests.cs`. Le secours au complet, vrai FFmpeg : encodeur permanent, moteur, sondes. Avec un vrai Icecast (RADIO_TEST_ICECAST=hote:port, mot de
//! passe RADIO_TEST_ICECAST_PASSWORD, xml avec le repli de /radio) : le meme cycle, avec le vrai repli, un auditeur et une fausse source principale.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

use radio_audio::{AudioFormat, TimeSpan};
use radio_automation::{DateTimeSpans, SystemClock};
use radio_contracts::{DateTime, EncoderProfileDto, EncoderState};
use radio_server_core::encoders::{EncoderProfileService, HouseIcecastOptions};
use radio_server_core::secours::{SecoursOptions, SecoursService, SecoursState, StreamSecoursFactory};
use radio_server_data::{RadioDb, ReadOnlyCommandGuard};
use radio_server_encoders::diagnostics::MiniIcecastServer;
use radio_server_encoders::{StreamEncoder, TonePcmSource};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::common::playout::{seed, wait_until};
use crate::common::{TestDatabase, add_station, ffmpeg};
use crate::doubles::{FakeMonitor, local, next, on_air};
use crate::secours_playout::options;

const ON_AIR: &str = "Titre à l'antenne";

/// La station RADIO, un titre a l'antenne depuis 15 s, sa sortie locale. Rend l'ancre du titre et la sortie.
async fn station_on(db: &RadioDb, host: &str, port: i32, password: &str) -> (DateTime, EncoderProfileDto) {
    let station = add_station(db, "RADIO").await;
    let output = EncoderProfileDto {
        id: 0,
        station_id: station,
        host: host.into(),
        port,
        password: password.into(),
        ..local()
    };
    let output = EncoderProfileService::new(db).save(&output).await.unwrap();
    let line = on_air(DateTime::utc_now(), ON_AIR, 200_000, 15.0);
    let anchor = line.air_anchor_utc.unwrap();
    seed(db, station, [line, next("Suivant", 0, 200_000)]).await;
    (anchor, output)
}

fn state(secours: &SecoursService) -> Option<SecoursState> {
    secours.stations().first().map(|s| s.state())
}

fn plays(secours: &SecoursService, title: &str) -> bool {
    let current = secours.stations().first().and_then(|s| s.current());
    current.is_some_and(|c| c.title == title)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_real_encoder_stays_connected_in_silence_then_plays_with_the_title_and_goes_back_to_silence() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let icecast = MiniIcecastServer::new(0, "source", "hackme");
    icecast.set_refuse_busy_mount(true);
    icecast.start().unwrap();
    let port = i32::from(icecast.port());
    let database = TestDatabase::new().await;
    let (anchor, _) = station_on(&database.db, "127.0.0.1", port, "hackme").await;

    let options = Arc::new(SecoursOptions {
        ffmpeg_path: ffmpeg.to_str().unwrap().into(),
        icecast: Some(HouseIcecastOptions {
            port,
            ..HouseIcecastOptions::new("127.0.0.1")
        }),
        poll_interval: Duration::from_millis(50),
        snapshot_interval: Duration::from_millis(100),
        stations_interval: Duration::from_millis(200),
        return_delay: TimeSpan::from_millis(200),
        return_fade: TimeSpan::from_millis(200),
        ..options(-3.0)
    });
    let monitor = FakeMonitor::new(Some(&["/radio"]));
    let read_only = database.db.guarded(ReadOnlyCommandGuard::default());
    let factory = StreamSecoursFactory::new(options.clone(), Arc::new(SystemClock));
    let secours = SecoursService::with(&read_only, options, Arc::new(factory), monitor.clone(), Arc::new(SystemClock));
    secours.start();

    wait_until("encodeur connecte au montage de secours", 20.0, || {
        icecast.live_mounts().iter().any(|m| m == "/radio-secours")
    })
    .await;
    assert_eq!(icecast.last_content_type().as_deref(), Some("audio/mpeg"));
    wait_until("du silence encode part en continu", 20.0, || icecast.bytes_received() > 8000).await;
    wait_until("le titre est deja en place sur le montage de secours", 20.0, || {
        icecast.metadata().iter().any(|m| m == "Artiste - Titre à l'antenne")
    })
    .await;
    assert_eq!(state(&secours), Some(SecoursState::Standby));

    monitor.source_on(&[]);
    wait_until("le titre reprend", 15.0, || plays(&secours, ON_AIR)).await;
    let (position, clock) = (
        secours.stations()[0].position().total_seconds(),
        DateTime::utc_now().since(anchor).total_seconds(),
    );
    assert!((position - clock).abs() < 1.5, "a sa position d'horloge : {position}, {clock}");
    let during = icecast.bytes_received();
    wait_until("le flux continue", 10.0, || icecast.bytes_received() > during + 8000).await;
    assert_eq!(icecast.source_connections(), 1, "meme connexion du silence a la musique");

    monitor.source_on(&["/radio"]);
    wait_until("retour au silence", 15.0, || state(&secours) == Some(SecoursState::Standby)).await;
    let after = icecast.bytes_received();
    wait_until("le silence continue", 10.0, || icecast.bytes_received() > after + 4000).await;
    assert_eq!(icecast.source_connections(), 1);
    secours.dispose().await;
}

/// Un auditeur brut : compte les octets, et dit si le serveur l'a renvoye.
struct Listener {
    bytes: Arc<AtomicI64>,
    closed: Arc<AtomicBool>,
    reader: tokio::task::JoinHandle<()>,
}

impl Listener {
    async fn open(host: &str, port: u16, mount: &str) -> Self {
        let mut client = tokio::net::TcpStream::connect((host, port)).await.unwrap();
        let request = format!("GET {mount} HTTP/1.0\r\nHost: {host}\r\nUser-Agent: test\r\n\r\n");
        client.write_all(request.as_bytes()).await.unwrap();
        let (bytes, closed) = (Arc::<AtomicI64>::default(), Arc::<AtomicBool>::default());
        let (count, end) = (Arc::clone(&bytes), Arc::clone(&closed));
        let reader = tokio::spawn(async move {
            let mut buffer = vec![0; 8192];
            while let Ok(read) = client.read(&mut buffer).await
                && read > 0
            {
                count.fetch_add(read as i64, Ordering::SeqCst);
            }
            end.store(true, Ordering::SeqCst);
        });
        Listener { bytes, closed, reader }
    }

    fn bytes(&self) -> i64 {
        self.bytes.load(Ordering::SeqCst)
    }

    fn closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn with_a_real_icecast_the_listener_survives_the_loss_of_the_source() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let Some(spec) = std::env::var("RADIO_TEST_ICECAST").ok().filter(|s| !s.trim().is_empty()) else {
        eprintln!("test ignore : RADIO_TEST_ICECAST est absente (hote:port)");
        return;
    };
    let (host, port) = spec.split_once(':').unwrap();
    let port: u16 = port.parse().unwrap();
    let password = std::env::var("RADIO_TEST_ICECAST_PASSWORD").unwrap_or_else(|_| "hackme".into());
    let database = TestDatabase::new().await;
    let (_, output) = station_on(&database.db, host, i32::from(port), &password).await;

    // Fausse source principale : un sinus par un vrai encodeur, comme le ferait le serveur.
    let source = || {
        let tone = Arc::new(TonePcmSource::new(AudioFormat::STUDIO48));
        let encoder = StreamEncoder::new(output.clone(), ffmpeg.to_str().unwrap(), tone, Default::default());
        encoder.start().unwrap();
        encoder
    };
    let main = source();
    wait_until("source principale connectee", 15.0, || {
        main.status().state == EncoderState::Streaming
    })
    .await;

    let options = SecoursOptions {
        ffmpeg_path: ffmpeg.to_str().unwrap().into(),
        icecast: Some(HouseIcecastOptions {
            port: i32::from(port),
            ..HouseIcecastOptions::new(host)
        }),
        return_delay: TimeSpan::from_millis(500),
        ..options(0.0)
    };
    let secours = SecoursService::new(&database.db.guarded(ReadOnlyCommandGuard::default()), options);
    secours.start();
    wait_until("en veille", 20.0, || state(&secours) == Some(SecoursState::Standby)).await;
    let target = secours.stations()[0].output_status().unwrap().target;
    assert!(target.ends_with("/radio-secours"), "{target}");

    let listener = Listener::open(host, port, "/radio").await;
    wait_until("l'auditeur recoit", 15.0, || listener.bytes() > 20_000).await;

    main.dispose().await; // la source tombe
    wait_until("le secours prend le relais", 10.0, || state(&secours) == Some(SecoursState::OnAir)).await;
    wait_until("le titre reprend", 10.0, || plays(&secours, ON_AIR)).await;
    let mid = listener.bytes();
    // Icecast publie le montage sans source (fallback en route) une seconde plus tard : le secours ne doit pas s'y tromper.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!listener.closed(), "Icecast a passe l'auditeur au montage de secours");
    assert!(listener.bytes() > mid + 20_000);
    assert_eq!(
        state(&secours),
        Some(SecoursState::OnAir),
        "le montage republie sans source n'est pas un retour"
    );

    let back = source();
    wait_until("retour au silence", 20.0, || state(&secours) == Some(SecoursState::Standby)).await;
    assert!(!listener.closed(), "fallback-override ramene l'auditeur sur la source");
    secours.dispose().await;
    back.dispose().await;
}
