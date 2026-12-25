//! Relais (ADR-0051), repris de `tests/Radio.Server.Tests/Secours/RelayTests.cs` (les tests qui n'ont besoin que du relais) : il recopie sans
//! fermer sa connexion quand son entree tombe, et ne prend la cible que quand il a des octets.

use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use radio_audio::TimeSpan;
use radio_contracts::{EncoderProfileDto, EncoderState, StreamCodec};
use radio_server_encoders::diagnostics::MiniIcecastServer;
use radio_server_encoders::{IcecastSink, Relay, SinkOptions, StreamRelay, StreamRelayOptions, StreamSink};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

use crate::common::{TempDir, wait_until};
use crate::{ffmpeg_or_skip, secs};

fn external(target: &MiniIcecastServer) -> EncoderProfileDto {
    EncoderProfileDto {
        id: 2,
        station_id: 7,
        name: "externe".to_owned(),
        mount: "/flux".to_owned(),
        bitrate_kbps: 128,
        stream_name: Some("Ma radio".to_owned()),
        description: None,
        genre: None,
        url: None,
        is_public: true,
        ..crate::profile(target.port())
    }
}

fn restart_fast() -> StreamRelayOptions {
    StreamRelayOptions {
        input_restart: TimeSpan::from_millis(100),
        ..Default::default()
    }
}

#[test]
fn the_arguments_copy_without_reencoding_and_hold_no_secret() {
    let mp3 = StreamRelay::build_arguments("http://icecast-local:8000/radio", StreamCodec::Mp3).unwrap();
    for part in ["-i http://icecast-local:8000/radio", "-c copy", "-f mp3"] {
        assert!(mp3.contains(part), "{mp3}");
    }
    assert!(mp3.ends_with("pipe:1") && !mp3.contains("libmp3lame"), "{mp3}");
    assert!(
        StreamRelay::build_arguments("http://h/m", StreamCodec::Aac)
            .unwrap()
            .contains("-f adts")
    );
    assert!(StreamRelay::build_arguments("http://h/m", StreamCodec::Opus).is_err());
}

// ------------------------------------------------------------------ avec un vrai ffmpeg

/// Sert un fichier MP3 a chaque connexion, a la vitesse du fichier, puis coupe : une source qui tombe, comme un Icecast relance. L'abandonner
/// arrete tout.
struct FileMount {
    url: String,
    connections: Arc<AtomicI32>,
    _server: JoinSet<()>,
}

impl FileMount {
    async fn start(file: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/radio", listener.local_addr().unwrap());
        let connections = Arc::new(AtomicI32::new(0));
        let count = connections.clone();
        let mut server = JoinSet::new();
        server.spawn(async move {
            let file = Arc::new(file);
            let mut clients = JoinSet::new();
            while let Ok((client, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::AcqRel);
                let file = file.clone();
                // Le client peut couper quand il veut : l'erreur n'interesse personne.
                clients.spawn(async move { drop(Self::serve(client, &file).await) });
            }
        });
        FileMount {
            url,
            connections,
            _server: server,
        }
    }

    async fn serve(mut client: TcpStream, file: &[u8]) -> std::io::Result<()> {
        let _request = client.read(&mut [0; 4096]).await?;
        client
            .write_all(b"HTTP/1.0 200 OK\r\nContent-Type: audio/mpeg\r\nServer: Icecast 2.4.4\r\n\r\n")
            .await?;
        for chunk in file.chunks(8192) {
            client.write_all(chunk).await?;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(())
    }
}

fn make_mp3(ffmpeg: &str, seconds: u32) -> Vec<u8> {
    let dir = TempDir::new("radio-relais");
    let file = dir.file("sinus.mp3");
    let status = Command::new(ffmpeg)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i"])
        .arg(format!("sine=frequency=440:sample_rate=48000:duration={seconds}"))
        .args(["-ac", "2", "-c:a", "libmp3lame", "-b:a", "128k", "-f", "mp3"])
        .args(["-write_xing", "0", "-id3v2_version", "0"])
        .arg(&file)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::read(file).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_relay_copies_the_mount_to_the_target_keeps_its_connection_when_the_input_falls_and_sends_titles() {
    let ffmpeg = ffmpeg_or_skip!();
    let mount = FileMount::start(make_mp3(&ffmpeg, 2)).await;
    let target = MiniIcecastServer::new(0, "source", "hackme");
    target.start().unwrap();
    let relay = StreamRelay::new(external(&target), &mount.url, &ffmpeg, restart_fast());
    relay.set_metadata("Artiste - Avant");
    relay.start();

    assert!(
        wait_until(secs(15), || target.bytes_received() > 4000).await,
        "octets arrives a la cible"
    );
    assert_eq!(target.last_mount().as_deref(), Some("/flux"));
    assert_eq!(target.last_content_type().as_deref(), Some("audio/mpeg"));
    assert!(!target.first_bytes().is_empty());
    let status = relay.status();
    assert_eq!(status.state, EncoderState::Streaming);
    assert!(
        status.format.contains("relais") && status.format.contains("MP3"),
        "{}",
        status.format
    );

    // L'entree tombe (fin du fichier : ffmpeg sort) puis revient : ffmpeg relance, meme connexion vers la cible.
    assert!(
        wait_until(secs(15), || mount.connections.load(Ordering::Acquire) >= 2).await,
        "ffmpeg relance sur son entree"
    );
    assert_eq!(
        target.source_connections(),
        1,
        "la cible n'a qu'une connexion source, elle ne tombe pas"
    );
    assert!(relay.input_restarts() > 0);

    // Titres : le meme appel de metadonnees que les encodeurs (un envoi a la connexion, puis a chaque titre).
    relay.set_metadata("Artiste - Après");
    assert!(
        wait_until(secs(10), || target.metadata().iter().any(|m| m == "Artiste - Après")).await,
        "titre recu par la cible"
    );
    relay.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_target_is_not_taken_while_the_input_gives_nothing() {
    let ffmpeg = ffmpeg_or_skip!();
    let target = MiniIcecastServer::new(0, "source", "hackme");
    target.start().unwrap();
    let relay = StreamRelay::new(external(&target), "http://127.0.0.1:1/radio", &ffmpeg, restart_fast());
    relay.start();
    assert!(
        wait_until(secs(15), || relay.input_restarts() >= 1).await,
        "ffmpeg en echec sur son entree"
    );
    assert_eq!(
        target.source_connections(),
        0,
        "une source muette ne prend pas le montage de la cible"
    );
    relay.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_target_is_retried_until_the_previous_source_is_gone() {
    let ffmpeg = ffmpeg_or_skip!();
    let mount = FileMount::start(make_mp3(&ffmpeg, 20)).await;
    let target = MiniIcecastServer::new(0, "source", "hackme");
    target.set_refuse_busy_mount(true);
    target.start().unwrap();
    // Le serveur tient encore la sortie : l'activation du relais ne se fait pas en meme temps des deux cotes.
    let mut previous = IcecastSink::new(SinkOptions::from_profile(&external(&target)), None);
    previous.connect().await.unwrap();
    let options = StreamRelayOptions {
        max_backoff: TimeSpan::from_secs(1),
        ..restart_fast()
    };
    let relay = StreamRelay::new(external(&target), &mount.url, &ffmpeg, options);
    relay.start();
    assert!(
        wait_until(secs(10), || relay.status().state == EncoderState::Retrying).await,
        "refus : montage occupe"
    );
    let error = relay.status().last_error.unwrap();
    assert!(error.contains("403"), "{error}");

    drop(previous);
    assert!(
        wait_until(secs(10), || relay.status().state == EncoderState::Streaming).await,
        "le relais prend la suite"
    );
    let before = target.bytes_received();
    assert!(
        wait_until(secs(5), || target.bytes_received() > before + 1000).await,
        "octets recus"
    );
    relay.dispose().await;
}
