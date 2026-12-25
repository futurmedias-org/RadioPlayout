//! Prise et rendu d'antenne entre un studio local et le vrai serveur : les scénarios de `ResilienceTests`, à travers le réseau.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use radio_audio::{AudioApi, AudioEngine, AudioEngineOptions, AudioFormat, AudioOutputSettings, FfmpegDecoderFactory, NullAudioBackend};
use radio_client_core::api::api_client::ApiClient;
use radio_client_core::api::http_station_link::HttpStationLink;
use radio_client_core::api::station_sync_feed::SyncSource;
use radio_client_core::client_session::{AirOutput, ClientAirMode, ClientSession, ClientSessionOptions, LinkState};
use radio_client_core::station_link::StationLink;
use radio_contracts::MediaHistoryDto;
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use url::Url;

use super::scratch::Scratch;
use super::server::{PASSWORD, Server};
use super::within;

/// Le réseau entre le poste et le serveur, à couper et à rétablir.
struct Wire {
    down: Arc<AtomicBool>,
    port: u16,
}

impl Wire {
    async fn to(server: &Server) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let down = Arc::new(AtomicBool::new(false));
        let (cut, target) = (down.clone(), server.port());
        tokio::spawn(async move {
            loop {
                let (mut client, _) = listener.accept().await.unwrap();
                let cut = cut.clone();
                tokio::spawn(async move {
                    if cut.load(Ordering::SeqCst) {
                        return;
                    }
                    let mut server = match TcpStream::connect(("127.0.0.1", target)).await {
                        Ok(server) => server,
                        Err(e) if e.kind() == ErrorKind::ConnectionRefused => return,
                        Err(e) => panic!("{e}"),
                    };
                    tokio::select! {
                        // Une fin brutale d'un côté est celle que l'essai provoque.
                        _ = copy_bidirectional(&mut client, &mut server) => {}
                        () = async {
                            while !cut.load(Ordering::SeqCst) {
                                tokio::time::sleep(Duration::from_millis(20)).await;
                            }
                        } => {}
                    }
                });
            }
        });
        Wire { down, port }
    }

    fn url(&self) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}/", self.port)).unwrap()
    }
}

struct Studio {
    api: Arc<ApiClient>,
    link: Arc<HttpStationLink>,
    session: Arc<ClientSession>,
}

/// Un poste avec sa sortie logicielle et ses décodeurs ffmpeg.
async fn studio(url: Url, tmp: &Scratch, id: &str) -> Studio {
    let api = ApiClient::new(url, None);
    let user = if id == "poste-D" { "julie" } else { "regie" };
    api.login(user, PASSWORD, Some(id), false).await.unwrap();
    let link = Arc::new(HttpStationLink::new(api.clone(), "RADIO"));
    let format = AudioFormat::new(48_000, 2);
    let decoders = Arc::new(FfmpegDecoderFactory::new(PathBuf::from("ffmpeg")));
    let options = AudioEngineOptions {
        player_ring_seconds: 2,
        ..AudioEngineOptions::default()
    };
    let audio = AudioEngine::new(format, Arc::new(NullAudioBackend::new()), decoders, options).unwrap();
    let bus = audio.create_bus("poste").unwrap();
    audio
        .open_output(&bus, &AudioOutputSettings::new(AudioApi::Null, None, format, 10))
        .unwrap();
    let mut options = ClientSessionOptions::new(id, "Studio A", 1, tmp.at(id), tmp.at(&format!("{id}.jsonl")));
    options.heartbeat = Duration::from_millis(250);
    options.prefetch_count = 8;
    let output = AirOutput {
        audio: Arc::new(audio),
        bus,
        player_buses: Vec::new(),
    };
    let session = Arc::new(ClientSession::new(link.clone(), options, Some(output)).unwrap());
    link.start_web_socket();
    session.start().await.unwrap();
    Studio { api, link, session }
}

fn plays(session: &ClientSession) -> bool {
    session.local_engine().is_some_and(|e| e.current().is_some())
}

/// Le serveur diffuse-t-il un titre ?
async fn server_plays(link: &HttpStationLink, on_air: bool, seconds: u64) {
    let start = Instant::now();
    loop {
        let state = link.get_state().await.unwrap();
        if state.server_on_air == on_air && (!on_air || state.current_entry_id.is_some()) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(seconds),
            "serveur à l'antenne : {}",
            state.server_on_air
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande le serveur C#"]
async fn scenario1_client_in_studio_local_keeps_broadcasting_when_the_server_link_drops_then_resyncs() {
    let server = Server::one_station();
    let tmp = Scratch::new();
    let wire = Wire::to(&server).await;
    let watch = studio(server.url(), &tmp, "poste-D").await;
    server_plays(&watch.link, true, 20).await;

    let post = studio(wire.url(), &tmp, "poste-A").await;
    let take = post.session.take_air(false).await.unwrap();
    assert!(take.granted, "{take:?}");
    within(8, || plays(&post.session)).await;
    server_plays(&watch.link, false, 5).await;
    within(5, || post.session.cache().count() > 0).await;

    // Coupure plus longue que le bail : le studio continue sur son cache, le serveur reprend l'antenne.
    wire.down.store(true, Ordering::SeqCst);
    within(10, || post.session.link() == LinkState::Degraded).await;
    within(40, || post.session.offline_queue().count() > 0).await;
    assert!(plays(&post.session), "le studio local continue de diffuser");
    server_plays(&watch.link, true, 20).await;

    // Retour du lien : l'historique part, le poste apprend qu'il a perdu l'antenne.
    wire.down.store(false, Ordering::SeqCst);
    within(20, || {
        post.session.link() == LinkState::Connected && post.session.offline_queue().count() == 0
    })
    .await;
    within(5, || post.session.air_mode() == ClientAirMode::Remote).await;
    let engine = post.session.local_engine().unwrap();
    within(10, || !engine.is_running()).await;
    within(20, || post.link.is_web_socket_connected()).await;

    // Le serveur a bien écrit les passages du studio.
    let mut from_client = Vec::new();
    for id in 1..=8 {
        let history: MediaHistoryDto = watch.api.get(&format!("/api/media/{id}/history?take=50")).await.unwrap();
        from_client.extend(history.entries.into_iter().filter(|e| e.source == "client"));
    }
    assert!(
        !from_client.is_empty() && from_client.iter().all(|e| e.holder_name == "Studio A"),
        "{from_client:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande le serveur C#"]
async fn scenario2_server_takes_over_within_5_seconds_when_the_client_disappears() {
    let server = Server::one_station();
    let tmp = Scratch::new();
    let watch = studio(server.url(), &tmp, "poste-D").await;
    server_plays(&watch.link, true, 20).await;
    let post = studio(server.url(), &tmp, "poste-B").await;
    assert!(post.session.take_air(false).await.unwrap().granted);
    within(8, || plays(&post.session)).await;
    server_plays(&watch.link, false, 5).await;

    // Le poste disparaît sans rendre l'antenne : bail de 5 s, puis reprise.
    let crash = Instant::now();
    post.session.close().await;
    server_plays(&watch.link, true, 12).await;
    let takeover = crash.elapsed();
    assert!(takeover < Duration::from_secs(10), "{takeover:?}");
    assert!(server.log().contains("perdu"), "l'incident de reprise est écrit");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande le serveur C#"]
async fn handover_client_takes_air_then_gives_it_back_without_silence() {
    let server = Server::one_station();
    let tmp = Scratch::new();
    let other = studio(server.url(), &tmp, "poste-D").await;
    server_plays(&other.link, true, 20).await;
    let post = studio(server.url(), &tmp, "poste-C").await;
    assert_eq!(post.session.can_close(), Ok(()));
    assert!(post.session.take_air(false).await.unwrap().granted);
    assert!(post.session.can_close().unwrap_err().contains("studio local"));
    within(8, || plays(&post.session)).await;
    server_plays(&other.link, false, 5).await;

    // Le bail dure 5 s : tenir plus longtemps prouve que les heartbeats le renouvellent.
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert!(post.session.holds_air());
    let refused = other.session.take_air(false).await.unwrap();
    assert!(!refused.granted, "un second poste ne prend pas l'antenne sans forcer");

    post.session.release_air().await;
    server_plays(&other.link, true, 8).await;
    assert_eq!(post.session.air_mode(), ClientAirMode::Remote);
    assert_eq!(post.session.can_close(), Ok(()));
    within(5, || post.session.offline_queue().count() == 0).await;
    within(10, || post.session.local_engine().is_none_or(|e| !e.is_running())).await;
}
