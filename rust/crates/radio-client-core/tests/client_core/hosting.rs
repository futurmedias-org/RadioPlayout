//! Antenne absente du serveur (contrat 1.15) : code d'erreur, fermeture 1001 du WebSocket, suivi de l'hébergement. Serveur local sur un vrai port, WebSocket compris.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use radio_client_core::ApiError;
use radio_client_core::api::api_client::ApiClient;
use radio_client_core::api::http_station_link::{HttpStationLink, is_not_hosted_close};
use radio_client_core::api::station_hosting_monitor::{StationHostingMonitor, StationHostingMonitorOptions};
use radio_client_core::api::station_sync_feed::SyncSource;
use radio_client_core::api::web_socket::CloseReason;
use radio_client_core::client_session::{ClientSession, ClientSessionOptions};
use radio_contracts::json;
use radio_contracts::{
    AirLockDto, ApiErrorDto, HeartbeatResponse, LoginResponse, PlaylistEntryDto, StationStateDto, StationSummaryDto, UserRole,
    api_error_codes, contract_version, station_hosting_states,
};
use sha1::{Digest, Sha1};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use url::Url;

use super::fake_api::{FakeApi, user};
use super::scratch::Scratch;
use super::until;

#[test]
fn the_websocket_close_1001_station_not_hosted_is_told_apart_from_the_server_shutdown() {
    let closed = |code, description: &str| {
        is_not_hosted_close(&CloseReason {
            code,
            description: description.to_owned(),
        })
    };
    assert!(closed(Some(1001), "station_not_hosted"));
    assert!(!closed(Some(1000), "bye"), "arrêt du serveur : reconnexion habituelle");
    assert!(!closed(Some(1001), ""));
    assert!(!closed(None, ""));
}

#[tokio::test]
async fn the_api_client_reads_the_error_code_and_tells_a_station_not_hosted_apart() {
    use radio_client_core::api::transport::HttpResponse;
    let raw = |status, body: &'static str| Some(Ok(HttpResponse::json(status, body)));
    let server = FakeApi::new(move |_, path, _| match path {
        "/api/stations/TEST-1/state" => raw(
            404,
            r#"{"error":"station non tenue par ce serveur","detail":"TEST-1 : arrêtée — station désactivée","serverContract":"1.15","code":"station_not_hosted"}"#,
        ),
        "/api/stations/AUTRE/state" => raw(404, r#"{"error":"station inconnue","detail":"AUTRE"}"#),
        "/api/stations/RADIO/state" => raw(
            404,
            r#"{"error":"station non tenue par ce serveur","detail":"ce processus tient RADIO, pas TEST","code":"station_not_hosted"}"#,
        ),
        _ => raw(503, "panne"),
    });
    let api = server.client(None);
    let refusal = async |path: &str| api.get::<StationStateDto>(path).await.unwrap_err().api().unwrap().clone();

    let not_hosted = refusal("/api/stations/TEST-1/state").await;
    assert_eq!(not_hosted.code(), Some(api_error_codes::STATION_NOT_HOSTED));
    assert!(not_hosted.is_station_not_hosted());
    assert_eq!(
        not_hosted.not_hosted_reason(),
        Some("station désactivée"),
        "le rappel du code et de l'état est retiré"
    );
    assert_eq!(
        not_hosted.to_string(),
        "station non tenue par ce serveur : TEST-1 : arrêtée — station désactivée"
    );

    let unknown = refusal("/api/stations/AUTRE/state").await;
    assert_eq!(unknown.code(), None, "une station inconnue reste un 404 sans code");
    assert!(!unknown.is_station_not_hosted());
    assert_eq!(unknown.not_hosted_reason(), None);

    let single = refusal("/api/stations/RADIO/state").await;
    assert!(single.is_station_not_hosted());
    assert_eq!(
        single.not_hosted_reason(),
        Some("ce processus tient RADIO, pas TEST"),
        "mode une station : le détail tel quel"
    );

    let outage = refusal("/api/stations/TEST-1/heartbeat").await;
    assert_eq!(outage.code(), None);
    assert!(!outage.is_station_not_hosted(), "une panne n'est pas une station arrêtée");
}

#[test]
fn the_second_factor_is_recognised_only_with_its_code_and_its_challenge() {
    let refusal = |status, code: Option<&str>, challenge: Option<&str>| {
        let error = ApiErrorDto {
            error: "x".to_owned(),
            code: code.map(str::to_owned),
            challenge: challenge.map(str::to_owned),
            ..ApiErrorDto::default()
        };
        ApiError::new(status, Some(error), "").is_second_factor_required()
    };
    assert!(refusal(403, Some(api_error_codes::TOTP_REQUIRED), Some("c")));
    assert!(refusal(403, Some(api_error_codes::TOTP_ENROLLMENT_REQUIRED), Some("c")));
    assert!(!refusal(403, Some(api_error_codes::TOTP_REQUIRED), None));
    assert!(!refusal(403, None, None));
    assert!(!refusal(401, Some(api_error_codes::TOTP_REQUIRED), Some("c")));
}

// ------------------------------------------------------------------ serveur local

const CODE: &str = "TEST-1";

struct Hosting {
    port: u16,
    view: Mutex<View>,
    stopped: Notify,
}

struct View {
    state: &'static str,
    reason: Option<&'static str>,
    listed: bool,
    log: Vec<(String, u16)>,
}

impl Hosting {
    async fn start() -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Arc::new(Hosting {
            port: listener.local_addr().unwrap().port(),
            view: Mutex::new(View {
                state: station_hosting_states::STOPPED,
                reason: Some("station désactivée"),
                listed: true,
                log: Vec::new(),
            }),
            stopped: Notify::new(),
        });
        let accepting = server.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let server = accepting.clone();
                tokio::spawn(async move { server.serve(socket).await });
            }
        });
        server
    }

    fn set(&self, state: &'static str, reason: Option<&'static str>) {
        let mut view = self.view.lock().unwrap();
        (view.state, view.reason) = (state, reason);
    }

    /// La station s'arrête : le WebSocket ouvert reçoit la fermeture 1001 « station_not_hosted ».
    fn stop_station(&self) {
        self.set(station_hosting_states::STOPPED, Some("station désactivée"));
        self.stopped.notify_waiters();
    }

    fn count(&self, ends_with: &str, status: u16) -> usize {
        let view = self.view.lock().unwrap();
        view.log
            .iter()
            .filter(|(line, s)| line.ends_with(ends_with) && *s == status)
            .count()
    }

    fn sent(&self, ends_with: &str) -> usize {
        self.view
            .lock()
            .unwrap()
            .log
            .iter()
            .filter(|(line, _)| line.ends_with(ends_with))
            .count()
    }

    fn route(&self, path: &str) -> (u16, String) {
        let (state, reason, listed) = {
            let view = self.view.lock().unwrap();
            (view.state, view.reason, view.listed)
        };
        let on_air = state == station_hosting_states::ON_AIR;
        let station = StationSummaryDto {
            id: 1,
            code: CODE.to_owned(),
            is_enabled: true,
            hosted: Some(on_air),
            state: Some(state.to_owned()),
            state_reason: reason.map(str::to_owned),
            ..StationSummaryDto::default()
        };
        let stations = if listed { vec![station] } else { Vec::new() };
        let body = match path {
            "/api/auth/login" => json::WEB.to_string(&LoginResponse {
                token: "jeton-essai".to_owned(),
                user: user(UserRole::Host),
                server_contract: contract_version::full(),
                ..LoginResponse::default()
            }),
            "/api/stations" => json::WEB.to_string(&stations),
            _ if !on_air => {
                let refusal = ApiErrorDto {
                    error: "station non tenue par ce serveur".to_owned(),
                    detail: Some(format!("{CODE} : arrêtée — {}", reason.unwrap_or("en démarrage"))),
                    code: Some(api_error_codes::STATION_NOT_HOSTED.to_owned()),
                    ..ApiErrorDto::default()
                };
                return (404, json::WEB.to_string(&refusal).unwrap());
            }
            p if p.ends_with("/heartbeat") => json::WEB.to_string(&HeartbeatResponse {
                accepted: true,
                ..HeartbeatResponse::default()
            }),
            _ => json::WEB.to_string(&StationStateDto {
                station_id: 1,
                station_code: CODE.to_owned(),
                lock: AirLockDto::free(1),
                playlist: vec![PlaylistEntryDto {
                    title: "Titre d'essai".to_owned(),
                    ..PlaylistEntryDto::default()
                }],
                ..StationStateDto::default()
            }),
        };
        (200, body.unwrap())
    }

    async fn serve(self: Arc<Self>, socket: TcpStream) -> Option<()> {
        let mut socket = BufReader::new(socket);
        let mut line = String::new();
        socket.read_line(&mut line).await.ok()?;
        let path = line.split(' ').nth(1)?.split('?').next()?.to_owned();
        let (mut key, mut length, mut chunked) = (String::new(), 0, false);
        loop {
            let mut header = String::new();
            socket.read_line(&mut header).await.ok()?;
            let Some((name, value)) = header.trim_end().split_once(": ") else {
                break;
            };
            match name.to_lowercase().as_str() {
                "sec-websocket-key" => value.clone_into(&mut key),
                "content-length" => length = value.parse().ok()?,
                "transfer-encoding" => chunked = true,
                _ => {}
            }
        }
        if chunked {
            loop {
                let mut size = String::new();
                socket.read_line(&mut size).await.ok()?;
                let size = usize::from_str_radix(size.trim(), 16).ok()?;
                socket.read_exact(&mut vec![0; size + 2]).await.ok()?;
                if size == 0 {
                    break;
                }
            }
        }
        socket.read_exact(&mut vec![0; length]).await.ok()?;
        let (status, body) = self.route(&path);
        let upgrade = path.starts_with("/ws/") && status == 200;
        let status = if upgrade { 101 } else { status };
        self.view.lock().unwrap().log.push((path, status));
        if !upgrade {
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            return socket.write_all((head + &body).as_bytes()).await.ok();
        }
        let stopped = self.stopped.notified();
        let accept = STANDARD.encode(Sha1::digest(key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"));
        let head = format!("HTTP/1.1 101 X\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
        socket.write_all(head.as_bytes()).await.ok()?;
        let state = format!(r#"{{"type":"state","data":{body}}}"#);
        let mut frame = vec![0x81, 126];
        frame.extend(u16::try_from(state.len()).ok()?.to_be_bytes());
        frame.extend(state.as_bytes());
        socket.write_all(&frame).await.ok()?;
        tokio::select! {
            () = stopped => {}
            _ = socket.read_u8() => return None, // le poste est parti
        }
        let reason = api_error_codes::STATION_NOT_HOSTED;
        let mut close = vec![0x88, 2 + reason.len() as u8];
        close.extend(1001u16.to_be_bytes());
        close.extend(reason.as_bytes());
        socket.write_all(&close).await.ok()?;
        let mut rest = Vec::new();
        socket.read_to_end(&mut rest).await.ok().map(drop)
    }
}

struct Post {
    _tmp: Scratch,
    link: Arc<HttpStationLink>,
    session: Arc<ClientSession>,
    hosting: StationHostingMonitor,
}

/// Même montage que le poste : session, liaison et suivi de l'hébergement, périodes raccourcies.
async fn open(server: &Hosting) -> Post {
    let tmp = Scratch::new();
    let api = ApiClient::new(Url::parse(&format!("http://127.0.0.1:{}", server.port)).unwrap(), None);
    api.login("julie", "secret", None, false).await.unwrap();
    let link = Arc::new(HttpStationLink::new(api.clone(), CODE));
    let mut options = ClientSessionOptions::new("poste", "Poste", 1, tmp.at("cache"), tmp.at("asrun.jsonl"));
    options.heartbeat = Duration::from_millis(50);
    let session = Arc::new(ClientSession::new(link.clone(), options, None).unwrap());
    let options = StationHostingMonitorOptions {
        link: Some(link.clone()),
        session: Some(session.clone()),
        starting_interval: Some(Duration::from_millis(200)),
        idle_interval: Some(Duration::from_millis(600)),
        ..StationHostingMonitorOptions::default()
    };
    let hosting = StationHostingMonitor::new(api, CODE, options);
    hosting.start();
    session.start().await.unwrap();
    link.start_web_socket();
    Post {
        _tmp: tmp,
        link,
        session,
        hosting,
    }
}

fn state(post: &Post) -> Option<String> {
    post.hosting.current().map(|s| s.state)
}

/// Du test C# du même nom, sans les textes de la fenêtre.
#[tokio::test(flavor = "multi_thread")]
async fn a_post_opened_on_a_stopped_station_says_so_without_server_lost_alerts_and_without_hammering_the_server() {
    let server = Hosting::start().await;
    let post = open(&server).await;
    until(|| post.session.is_air_not_hosted() && post.link.is_air_suspended()).await;
    tokio::time::sleep(Duration::from_millis(600)).await; // une douzaine de périodes de heartbeat
    let current = post.hosting.current().unwrap();
    assert_eq!(current.state, station_hosting_states::STOPPED);
    assert_eq!(current.reason.as_deref(), Some("station désactivée"));
    assert!(post.hosting.is_reachable(), "un état de la station, pas une panne du serveur");
    assert!(server.sent("/heartbeat") <= 1, "le heartbeat s'arrête au premier refus");
    assert_eq!(
        server.sent(&format!("/ws/stations/{CODE}")),
        1,
        "le WebSocket refusé ne se rouvre pas en boucle"
    );
    assert!(
        server.sent("/api/stations") <= 4,
        "arrêtée : la liste n'est relue qu'à la période lente"
    );
}

/// Du test C# du même nom, sans les textes de la fenêtre.
#[tokio::test(flavor = "multi_thread")]
async fn the_post_plugs_itself_into_the_air_as_soon_as_it_runs_and_a_1001_close_brings_the_stopped_state_back_without_a_reconnect_loop() {
    let server = Hosting::start().await;
    let post = open(&server).await;
    let is = |wanted: &str| state(&post).as_deref() == Some(wanted);
    until(|| is(station_hosting_states::STOPPED) && post.link.is_air_suspended()).await;

    // Activée dans l'administration : démarrage, puis à l'antenne ; le poste se branche tout seul.
    server.set(station_hosting_states::STARTING, None);
    post.hosting.check_now(); // synchronisation « settings »
    until(|| is(station_hosting_states::STARTING)).await;
    server.set(station_hosting_states::ON_AIR, None);
    until(|| post.link.is_web_socket_connected() && !post.session.is_air_not_hosted()).await;
    until(|| post.session.server_state().is_some_and(|s| s.playlist[0].title == "Titre d'essai")).await;
    let ws = format!("/ws/stations/{CODE}");
    assert_eq!(server.count(&ws, 101), 1);
    until(|| server.count("/heartbeat", 200) >= 3).await;

    // Désactivée pendant la connexion : fermeture 1001, puis plus aucune réouverture.
    server.stop_station();
    until(|| is(station_hosting_states::STOPPED) && post.link.is_air_suspended() && post.session.is_air_not_hosted()).await;
    let (opened, beats) = (server.count(&ws, 404), server.sent("/heartbeat"));
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    assert_eq!((opened, server.count(&ws, 404)), (1, 1), "seulement l'ouverture refusée du départ");
    assert_eq!(server.sent("/heartbeat"), beats, "plus de heartbeat vers une antenne arrêtée");

    server.set(station_hosting_states::ON_AIR, None);
    until(|| post.link.is_web_socket_connected()).await;
    assert_eq!(server.count(&ws, 101), 2);
    post.link.close().await;
    post.session.close().await;
}

/// Du test C# du même nom, sans l'écran ni la perte du serveur (`radio-client-presentation`).
#[tokio::test(flavor = "multi_thread")]
async fn a_disabled_station_missing_from_the_list_is_read_from_its_air_state() {
    let server = Hosting::start().await;
    let post = open(&server).await;
    server.view.lock().unwrap().listed = false;
    let status = post.hosting.check().await.unwrap().unwrap();
    assert_eq!(status.state, station_hosting_states::STOPPED);
    assert_eq!(status.reason.as_deref(), Some("station désactivée"), "lue dans le 404 de S/state");
    assert!(post.hosting.checks() >= 1);
}
