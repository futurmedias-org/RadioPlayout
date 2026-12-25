//! Les stations tenues par ce processus : une seule, ou toutes celles que l'hebergeur gere.

use std::path::PathBuf;
use std::sync::Arc;

use radio_audio::MixBus;
use radio_contracts::{HealthReportDto, HealthStatus, aircheck_conventions};
use radio_server_api::hosting::{
    SingleStationHosting, StationHost, StationHostManager, StationHostOptions, StationHosting, StationHostingOptions,
};
use radio_server_core::encoders::HouseIcecastOptions;
use radio_server_core::health::SystemdNotifier;
use radio_server_core::secours::SecoursCoverage;
use radio_server_data::{DbProvider, RadioDb, Station};
use radio_server_encoders::DEFAULT_RETENTION_DAYS;
use tokio_util::sync::CancellationToken;

use crate::configuration::{Settings, base_directory};
use crate::error::{HostError, Result};
use crate::options::Options;

pub enum Selection {
    Single(String),
    Several(StationHostingOptions),
}

/// `run <code>`, puis `--all`, puis RADIO_STATIONS non vide, puis RADIO_STATION.
pub fn select(settings: &Settings, options: &Options, station: Option<&str>) -> Result<Selection> {
    let config = &settings.config;
    let max = options.get("max-stations").or(config.get("MAX_STATIONS"));
    if let Some(code) = station {
        return Ok(Selection::Single(code.to_owned()));
    }
    let wanted = if options.has("all") { Some("*") } else { config.get("STATIONS") };
    if let Some(several) = StationHostingOptions::parse(wanted, max)? {
        return Ok(Selection::Several(several));
    }
    match config.get("STATION").filter(|code| !code.is_empty()) {
        Some(code) => Ok(Selection::Single(code.trim().to_owned())),
        None => Err(HostError::argument(
            "Station a tenir : « run <code> », « run --all », ou variable RADIO_STATIONS (* ou A,B) / RADIO_STATION (une station)",
        )),
    }
}

pub fn host_options(
    settings: &Settings,
    options: &Options,
    ffmpeg: &str,
    icecast: Option<HouseIcecastOptions>,
    coverage: SecoursCoverage,
    multi_station: bool,
) -> StationHostOptions {
    let config = &settings.config;
    let logger_root = options
        .get("logger-root")
        .or(config.get("LOGGER_ROOT"))
        .map_or_else(|| base_directory().join("airlog"), PathBuf::from);
    let mut host = StationHostOptions::new(
        ffmpeg,
        &settings.instance_id,
        logger_root,
        settings.voice_track_root.clone(),
        settings.stereo_tool_root.clone(),
    );
    host.sample_rate = options
        .opt_int("rate")
        .and_then(|rate| u32::try_from(rate).ok())
        .unwrap_or(host.sample_rate);
    host.stereo_tool_command = config.owned("STEREOTOOL_CMD");
    host.actions = !options.has("no-actions");
    host.encoders = !options.has("no-encoders");
    host.audio_logger = !options.has("no-logger");
    host.auto_load = !options.has("no-autoload");
    host.auto_generate = !options.has("no-autogenerate");
    host.horizon_minutes = options.opt_int("horizon").map_or(host.horizon_minutes, i64::from);
    host.silence_threshold_dbfs = options.opt_double("silence-dbfs").unwrap_or(host.silence_threshold_dbfs);
    host.silence_seconds = options.opt_int("silence-seconds").map_or(host.silence_seconds, i64::from);
    host.emergency_category = options.owned("emergency-category");
    host.logger_days = options
        .has("logger-days")
        .then(|| options.int("logger-days", DEFAULT_RETENTION_DAYS));
    host.logger_bitrate_kbps = options
        .has("logger-bitrate")
        .then(|| options.int("logger-bitrate", aircheck_conventions::DEFAULT_BITRATE_KBPS));
    host.voice_track_retention_days = options.opt_int("vt-days").map_or(host.voice_track_retention_days, i64::from);
    host.icecast = icecast;
    host.secours_coverage = coverage;
    host.media_root = settings.media_root.clone();
    host.multi_station = multi_station;
    host
}

pub enum Hosted {
    Single(Arc<StationHost>),
    Several(Arc<StationHostManager>),
}

impl Hosted {
    pub async fn start(db: &RadioDb, row: Option<Station>, selection: Selection, options: StationHostOptions) -> Result<Self> {
        if let Some(row) = row {
            return Ok(Hosted::Single(
                StationHost::start(row, options, db, &CancellationToken::new()).await?,
            ));
        }
        let Selection::Several(hosting) = selection else {
            return Err(HostError::invalid("Station sans ligne en base"));
        };
        let mode = match &hosting.codes {
            Some(codes) => format!("liste {}", codes.join(",")),
            None => "toutes les stations actives".to_owned(),
        };
        let max = hosting.max_stations;
        // Une station qui ne demarre pas reste « en erreur » (raison ecrite) sans empecher les autres.
        let own_db = db.clone();
        let starter = move |row: Station, stop: CancellationToken| {
            let (db, options) = (own_db.clone(), options.clone());
            Box::pin(async move { StationHost::start(row, options, &db, &stop).await }) as _
        };
        let manager = StationHostManager::new(db, Arc::new(starter), hosting);
        tracing::info!("Hebergement de plusieurs stations : {mode}, {max} au plus (RADIO_MAX_STATIONS)");
        manager.start().await;
        Ok(Hosted::Several(Arc::new(manager)))
    }

    pub fn single(&self) -> Option<&Arc<StationHost>> {
        match self {
            Hosted::Single(host) => Some(host),
            Hosted::Several(_) => None,
        }
    }

    pub fn single_code(&self) -> Option<String> {
        self.single().map(|host| host.station_code().to_owned())
    }

    pub fn hosting(&self) -> Arc<dyn StationHosting> {
        match self {
            Hosted::Single(host) => Arc::new(SingleStationHosting::new(Some(host.runtime().clone()))),
            Hosted::Several(manager) => manager.clone(),
        }
    }

    pub fn buses(&self) -> Vec<Arc<MixBus>> {
        match self {
            Hosted::Single(host) => vec![host.bus().clone()],
            Hosted::Several(manager) => manager.hosts().iter().map(|host| host.bus().clone()).collect(),
        }
    }

    pub fn ready_text(&self) -> String {
        match self {
            Hosted::Single(host) => format!("Station {} : {}", host.station_code(), host.service().state()),
            Hosted::Several(manager) => format!("{} station(s) a l'antenne", manager.hosts().len()),
        }
    }

    pub fn log_started(&self, provider: DbProvider) {
        match self {
            Hosted::Single(host) => tracing::info!(
                "Station {} : automation demarree ({provider:?}). Ctrl+C pour arreter.",
                host.station_code()
            ),
            Hosted::Several(manager) => tracing::info!(
                "{} station(s) a l'antenne ({provider:?}) ; les autres demarrent des qu'elles sont actives. Ctrl+C pour arreter.",
                manager.hosts().len()
            ),
        }
    }

    /// Watchdog nourri seulement si la sante n'est pas en panne. Avec plusieurs stations, le processus n'est en panne que si toutes le sont : une station seule est
    /// redemarree a part.
    pub fn feed(&self, systemd: &SystemdNotifier) {
        match self {
            Hosted::Single(host) => {
                let report = host.health().evaluate();
                if report.is_healthy() {
                    systemd.watchdog();
                } else {
                    tracing::error!("Sante en panne : watchdog non nourri ({})", failures(&report));
                }
                let checks: Vec<_> = report.checks.iter().map(|c| format!("{}={:?}", c.name, c.status)).collect();
                systemd.status(&format!("{} | {:?} | {}", host.service().state(), report.status, checks.join(", ")));
            }
            Hosted::Several(manager) => {
                let reports: Vec<_> = manager
                    .hosts()
                    .iter()
                    .map(|host| (host.station_code().to_owned(), host.health().evaluate()))
                    .collect();
                if reports.is_empty() || reports.iter().any(|(_, report)| report.is_healthy()) {
                    systemd.watchdog();
                } else {
                    tracing::error!("Sante en panne sur toutes les stations : watchdog non nourri");
                }
                let states: Vec<_> = reports.iter().map(|(code, report)| format!("{code}={:?}", report.status)).collect();
                systemd.status(&format!("{} station(s) | {}", reports.len(), states.join(", ")));
            }
        }
    }

    pub async fn dispose(&self) {
        match self {
            Hosted::Single(host) => host.dispose().await,
            Hosted::Several(manager) => manager.dispose().await,
        }
    }
}

fn failures(report: &HealthReportDto) -> String {
    let failed = report.checks.iter().filter(|c| c.status == HealthStatus::Failed);
    failed
        .map(|c| format!("{} : {}", c.name, c.message))
        .collect::<Vec<_>>()
        .join(" ; ")
}
