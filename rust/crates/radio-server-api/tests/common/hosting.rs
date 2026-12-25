//! Banc des tests multi-stations (ADR-0049), porte de `Hosting/HostingTestBed.cs` : base SQLite, Icecast de diagnostic (l'Icecast « maison »), gestionnaire de
//! stations avec de vrais [`StationHost`], API reelle devant eux.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::{AudioEngineOptions, FfmpegDecoderFactory};
use radio_contracts::{UserRole, contract_version};
use radio_server_api::hosting::{
    StationHost, StationHostManager, StationHostOptions, StationHosting, StationHostingOptions, StationStarter,
};
use radio_server_api::security::UserService;
use radio_server_api::{ApiError, ApiServer};
use radio_server_core::CoreError;
use radio_server_core::encoders::HouseIcecastOptions;
use radio_server_data::{Station, params};
use radio_server_encoders::diagnostics::MiniIcecastServer;
use radio_server_encoders::processing::SignalRouterOptions;
use serde_json::{Value, json};
use tokio::net::TcpListener;

use super::station::{eventually, seed_station};
use super::ws::WsClient;
use super::{Http, TestDatabase, account, context, options, port, sql};

pub struct HostingBed {
    pub database: TestDatabase,
    pub icecast: MiniIcecastServer,
    /// Code dont le demarrage echoue (station en panne simulee), avec le texte de l'erreur.
    pub failing: Arc<Mutex<Option<(String, String)>>>,
    /// Port de l'export Prometheus de l'API du banc (ADR-0052) ; 0 = pas d'export.
    pub metrics_port: u16,
    pub ffmpeg: String,
    pub manager: Option<Arc<StationHostManager>>,
    pub api: Option<ApiServer>,
}

impl HostingBed {
    /// `None` sans ffmpeg.
    pub async fn new(codes: &[&str]) -> Option<Self> {
        let Some(ffmpeg) = FfmpegDecoderFactory::locate() else {
            eprintln!("test ignore : ffmpeg introuvable");
            return None;
        };
        let database = TestDatabase::new().await;
        std::fs::create_dir_all(database.dir.join("media")).unwrap();
        for code in codes {
            seed_station(&database.db, code).await;
        }
        let users = UserService::new(&database.db);
        for (name, password, role) in [("admin", "motdepasse1", UserRole::Admin), ("julie", "motdepasse2", UserRole::Host)] {
            users.upsert(&account(name, Some(password), role, &[]), None).await.unwrap();
        }
        let icecast = MiniIcecastServer::new(0, "source", "hackme");
        icecast.start().unwrap();
        Some(HostingBed {
            database,
            icecast,
            failing: Arc::default(),
            metrics_port: 0,
            ffmpeg: ffmpeg.display().to_string(),
            manager: None,
            api: None,
        })
    }

    pub fn media_root(&self) -> PathBuf {
        self.database.dir.join("media")
    }

    pub fn house(&self) -> HouseIcecastOptions {
        HouseIcecastOptions {
            port: i32::from(self.icecast.port()),
            source_password: Some("hackme".into()),
            public_url: Some("https://flux.example.org".into()),
            ..HouseIcecastOptions::new("127.0.0.1")
        }
    }

    pub fn options(&self, multi: bool) -> StationHostOptions {
        let dir = &self.database.dir;
        StationHostOptions {
            audio_logger: false,
            auto_generate: false,
            check_files_exist: false,
            hook_directory: Some(dir.join("hooks")),
            engine: AudioEngineOptions {
                player_ring_seconds: 1,
                ..Default::default()
            },
            // Stations sans playlist : leur sortie n'attend pas un son qui ne vient pas.
            encoder_router: SignalRouterOptions {
                first_sound_grace_ms: 100,
                ..Default::default()
            },
            status_line_every: Duration::from_secs(3600),
            icecast: Some(self.house()),
            media_root: Some(self.media_root()),
            multi_station: multi,
            ..StationHostOptions::new(&self.ffmpeg, "test", dir.join("logger"), dir.join("vt"), dir.join("stereotool"))
        }
    }

    pub fn fail(&self, code: &str, reason: &str) {
        *self.failing.lock().unwrap() = Some((code.to_owned(), reason.to_owned()));
    }

    pub fn repair(&self) {
        *self.failing.lock().unwrap() = None;
    }

    /// Gestionnaire demarre : ses stations actives aussi.
    pub async fn start_manager(&mut self, station: StationHostOptions, hosting: StationHostingOptions) -> Arc<StationHostManager> {
        let (db, failing) = (self.database.db.clone(), self.failing.clone());
        let start: StationStarter = Arc::new(move |row, stop| {
            let (db, station) = (db.clone(), station.clone());
            let failed = failing.lock().unwrap().clone().filter(|(code, _)| row.code == *code);
            Box::pin(async move {
                if let Some((_, reason)) = failed {
                    return Err(ApiError::Core(CoreError::InvalidOperation(reason)));
                }
                StationHost::start(row, station, &db, &stop).await
            })
        });
        let manager = Arc::new(StationHostManager::new(&self.database.db, start, hosting));
        manager.start().await;
        self.manager = Some(manager.clone());
        manager
    }

    pub async fn start(&mut self) {
        self.start_with(StationHostingOptions::default()).await;
    }

    /// Demarre le gestionnaire puis l'API devant lui.
    pub async fn start_with(&mut self, hosting: StationHostingOptions) {
        let hosting = StationHostingOptions {
            poll_interval: Duration::from_millis(300),
            ..hosting
        };
        let manager = self.start_manager(self.options(true), hosting).await;
        self.start_api(manager).await;
    }

    pub async fn start_api(&mut self, hosting: Arc<dyn StationHosting>) {
        let mut options = options();
        options.ws_period = Duration::from_millis(100);
        options.metrics_port = self.metrics_port;
        let mut context = context(&self.database.db);
        context.hosting = hosting;
        context.voice_track_root = self.database.dir.join("vt");
        context.media_root = Some(self.media_root());
        context.icecast = Some(self.house());
        self.api = Some(ApiServer::start(options, context).await.unwrap());
    }

    pub fn manager(&self) -> &Arc<StationHostManager> {
        self.manager.as_ref().unwrap()
    }

    pub fn api(&self) -> &ApiServer {
        self.api.as_ref().unwrap()
    }

    pub async fn admin(&self) -> Admin {
        let http = Http::new(self.api());
        let token = http.login("admin", "motdepasse1").await.read("token");
        Admin {
            http: http.bearer(&token),
            port: port(self.api()),
            token,
        }
    }

    pub fn live(&self, mount: &str) -> bool {
        self.icecast.live_mounts().iter().any(|m| m == mount)
    }

    pub async fn station(&self, code: &str) -> Station {
        let mut db = self.database.db.context();
        let row = db.query::<Station>().filter("`Code` = ?", params![code]).first().await;
        row.unwrap().expect("station absente")
    }

    pub async fn count(&self, query: &str) -> i64 {
        self.database.db.context().scalar(query, &params![]).await.unwrap().unwrap()
    }

    pub async fn sql(&self, text: &str) {
        sql(&self.database.db, text).await;
    }

    pub async fn stop(self) {
        if let Some(api) = self.api {
            api.stop().await;
        }
        if let Some(manager) = self.manager {
            manager.dispose().await;
        }
    }
}

/// L'administrateur, par l'API.
pub struct Admin {
    pub http: Http,
    port: u16,
    token: String,
}

impl Admin {
    pub async fn get(&self, target: &str) -> Value {
        let answer = self.http.get(target).await;
        assert_eq!(answer.status, 200, "{target} : {}", answer.text());
        answer.json()
    }

    pub async fn post(&self, target: &str, body: Value) -> Value {
        let answer = self.http.post(target, body).await;
        assert!([200, 201].contains(&answer.status), "{target} : {}", answer.text());
        answer.json()
    }

    pub async fn put(&self, target: &str, body: Value) -> Value {
        let answer = self.http.put(target, body).await;
        assert_eq!(answer.status, 200, "{target} : {}", answer.text());
        answer.json()
    }

    pub async fn enable(&self, code: &str, enabled: bool) -> Value {
        self.put(&format!("/api/stations/{code}"), json!({ "isEnabled": enabled })).await
    }

    /// Ligne d'une station dans `/api/hosting`.
    pub async fn hosting(&self, code: &str) -> Value {
        let hosting = self.get("/api/hosting").await;
        let stations = hosting["stations"].as_array().unwrap();
        stations.iter().find(|s| s["code"] == code).expect("station absente").clone()
    }

    pub async fn hosted_as(&self, code: &str, state: &str) {
        eventually(&format!("{code} : {state}"), 60, async || {
            self.hosting(code).await["state"] == state
        })
        .await;
    }

    pub async fn on_air(&self, code: &str) {
        let target = format!("/api/stations/{code}/state");
        eventually(&format!("{code} a l'antenne"), 60, async || {
            self.get(&target).await["serverOnAir"] == true
        })
        .await;
    }

    pub async fn socket(&self, code: &str) -> WsClient {
        let target = format!(
            "/ws/stations/{code}?access_token={}&contract={}",
            self.token,
            contract_version::full()
        );
        let opened = WsClient::open(self.port, &target, &[]).await;
        opened.unwrap_or_else(|answer| panic!("WebSocket refuse : {} {}", answer.status, answer.text()))
    }
}

pub async fn free_port() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    listener.local_addr().unwrap().port()
}
