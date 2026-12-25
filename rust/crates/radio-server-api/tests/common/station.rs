//! Une vraie station a l'antenne derriere l'API, sans encodeurs ni logger, sur un decodeur synthetique : « const:0.3:480000 » est un signal de dix secondes.

use std::sync::Arc;
use std::time::Duration;

use radio_audio::AudioEngineOptions;
use radio_audio::testing::SyntheticDecoderFactory;
use radio_automation::PlaylistEntry;
use radio_contracts::{CuePointsDto, UserRole};
use radio_server_api::hosting::{SingleStationHosting, StationHost, StationHostOptions, StationHosting, StationRuntime};
use radio_server_api::{ApiContext, ApiOptions, ApiServer};
use radio_server_data::{RadioDb, Station, params};
use tokio_util::sync::CancellationToken;

use super::{Http, TestDatabase, account, context, options};

/// Comptes du banc : (nom, mot de passe, role, stations).
const ACCOUNTS: [(&str, &str, UserRole, &[&str]); 4] = [
    ("admin", "motdepasse1", UserRole::Admin, &[]),
    ("prog", "motdepasse6", UserRole::Programmer, &["RADIO"]),
    ("julie", "motdepasse2", UserRole::Host, &["RADIO"]),
    ("visiteur", "motdepasse3", UserRole::Observer, &[]),
];

/// Avant le demarrage : la base se remplit, les reglages se changent.
pub struct Setup {
    pub database: TestDatabase,
    pub station_id: i32,
    pub station: StationHostOptions,
    pub api: ApiOptions,
    pub context: ApiContext,
}

/// Une station et son API en service.
pub struct Bench {
    pub database: TestDatabase,
    pub station_id: i32,
    pub host: Arc<StationHost>,
    pub api: ApiServer,
}

/// Reglages d'une station de test, ses dossiers sous celui de la base.
pub fn station_options(database: &TestDatabase) -> StationHostOptions {
    let dir = &database.dir;
    StationHostOptions {
        encoders: false,
        audio_logger: false,
        auto_load: false,
        auto_generate: false,
        check_files_exist: false,
        decoders: Some(Arc::new(SyntheticDecoderFactory::new())),
        engine: AudioEngineOptions {
            player_ring_seconds: 1,
            ..Default::default()
        },
        hook_directory: Some(dir.join("hooks")),
        status_line_every: Duration::from_secs(3600),
        ..StationHostOptions::new("ffmpeg", "test", dir.join("logger"), dir.join("vt"), dir.join("stereotool"))
    }
}

pub async fn seed_station(db: &RadioDb, code: &str) -> i32 {
    let mut station = Station {
        code: code.into(),
        name: format!("Radio {code}"),
        time_zone: "Europe/Paris".into(),
        ..Default::default()
    };
    db.context().add(&mut station).await.unwrap();
    station.id
}

pub async fn start_host(db: &RadioDb, station_id: i32, options: StationHostOptions) -> Arc<StationHost> {
    let mut ctx = db.context();
    let row = ctx.query::<Station>().filter("`Id` = ?", params![station_id]).first().await;
    let row = row.unwrap().expect("station absente");
    StationHost::start(row, options, db, &CancellationToken::new()).await.unwrap()
}

/// La meme station, vue autrement par l'API : les champs a changer se changent sur la copie.
pub fn copy(r: &StationRuntime) -> StationRuntime {
    StationRuntime {
        service: r.service.clone(),
        action_host: r.action_host.clone(),
        actions: r.actions.clone(),
        encoders: r.encoders.clone(),
        health: r.health.clone(),
        silence: r.silence.clone(),
        levels: r.levels.clone(),
        log: r.log.clone(),
        audio_logger: r.audio_logger.clone(),
        airchecks: r.airchecks.clone(),
        stereo_tool: r.stereo_tool.clone(),
        stereo_tool_ui_port: r.stereo_tool_ui_port.clone(),
        auto_generation: r.auto_generation.clone(),
        generation_signals: r.generation_signals.clone(),
    }
}

impl Setup {
    /// Base SQLite, stations RADIO (qui sera a l'antenne) et AUTRE (tenue ailleurs), comptes admin, prog, julie et visiteur.
    pub async fn new() -> Self {
        Self::on(TestDatabase::new().await).await
    }

    pub async fn on(database: TestDatabase) -> Self {
        let station_id = seed_station(&database.db, "RADIO").await;
        seed_station(&database.db, "AUTRE").await;
        let users = radio_server_api::security::UserService::new(&database.db);
        for (name, password, role, stations) in ACCOUNTS {
            users.upsert(&account(name, Some(password), role, stations), None).await.unwrap();
        }
        let mut context = context(&database.db);
        context.voice_track_root = database.dir.join("vt");
        Setup {
            station: station_options(&database),
            station_id,
            api: ApiOptions {
                ws_period: Duration::from_millis(100),
                ..options()
            },
            context,
            database,
        }
    }

    pub async fn start(self) -> Bench {
        self.start_with(|_| {}).await
    }

    /// `change` : ce que l'API voit de la station.
    pub async fn start_with(self, change: impl FnOnce(&mut StationRuntime)) -> Bench {
        let host = start_host(&self.database.db, self.station_id, self.station).await;
        let mut runtime = copy(host.runtime());
        change(&mut runtime);
        let mut context = self.context;
        context.hosting = Arc::new(SingleStationHosting::new(Some(Arc::new(runtime)))) as Arc<dyn StationHosting>;
        let api = ApiServer::start(self.api, context).await.unwrap();
        Bench {
            database: self.database,
            station_id: self.station_id,
            host,
            api,
        }
    }
}

impl Bench {
    /// Un poste connecte a un des comptes du banc.
    pub async fn login(&self, name: &str) -> Http {
        let (_, password, ..) = ACCOUNTS.iter().find(|(n, ..)| *n == name).expect("compte du banc");
        self.login_as(name, password).await
    }

    pub async fn login_as(&self, name: &str, password: &str) -> Http {
        let http = Http::new(&self.api);
        let answer = http.login(name, password).await;
        http.bearer(&answer.read("token"))
    }

    pub async fn stop(self) {
        self.api.stop().await;
        self.host.dispose().await;
        self.database.drop().await;
    }
}

/// Signal constant de `seconds` secondes.
pub fn tone(title: &str, seconds: i32) -> PlaylistEntry {
    PlaylistEntry {
        title: title.into(),
        artist: "test".into(),
        file_path: format!("const:0.3:{}", i64::from(seconds) * 48000),
        duration_ms: seconds * 1000,
        cues: CuePointsDto {
            cue_out_ms: Some(seconds * 1000),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub async fn eventually(what: &str, seconds: u64, mut condition: impl AsyncFnMut() -> bool) {
    let limit = std::time::Instant::now() + Duration::from_secs(seconds);
    while !condition().await {
        assert!(std::time::Instant::now() < limit, "delai depasse : {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
