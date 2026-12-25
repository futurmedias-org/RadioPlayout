//! Commande `run` : serveur a l'antenne, sans carte son (horloge logicielle), automation AUTO, arbitre du verrou d'antenne.
//!
//! Hebergement (ADR-0049) : `run <code>`, sinon RADIO_STATION, tient une seule station ; `run --all`, sinon RADIO_STATIONS (`*` ou `A,B`), tient les stations
//! actives de la base, demarrees et arretees a chaud. Chaque station garde son propre moteur (`StationHost`).
//!
//! Ordre d'arret : alertes (l'arret n'est pas une panne), versions du poste, piges S3, API, materiel, stations.

mod api;
mod hardware;
mod hosted;
mod memory;

use std::sync::Arc;
use std::time::{Duration, Instant};

use radio_server_api::hosting::{
    AircheckArchiveObserver, StationAlertWatcher, StationAlertWatcherOptions, StationHosting, StationRuntimeObserver,
};
use radio_server_core::airchecks::{AircheckArchiveOptions, AircheckArchiveService};
use radio_server_core::alerts::{AlertHub, AlertHubOptions, DiscordWebhookClient};
use radio_server_core::encoders::HouseIcecastOptions;
use radio_server_core::health::SystemdNotifier;
use radio_server_core::scheduling::auto_generation_service::AutoGenerateSettings;
use radio_server_core::secours::{SecoursCoverage, SecoursWatch};
use radio_server_core::security::ServerSecretBox;
use radio_server_core::updates::{PosteFeedMirror, PosteFeedMirrorOptions};
use tokio_util::sync::CancellationToken;

use self::hardware::Hardware;
use self::hosted::Hosted;
use self::memory::MemoryLine;
use crate::configuration::{Settings, server_version};
use crate::error::Result;
use crate::options::Options;
use crate::signals::stop_requested;

const TICK: Duration = Duration::from_secs(1);

pub async fn run(settings: &Settings, options: &Options, station: Option<&str>) -> Result<u8> {
    let selection = hosted::select(settings, options, station)?;
    crate::commands::wait_for_database(settings).await;
    let db = settings.db()?;
    let row = match &selection {
        hosted::Selection::Single(code) => Some(crate::commands::station(db, code).await?),
        hosted::Selection::Several(_) => None,
    };
    let Some(ffmpeg) = &settings.ffmpeg else {
        tracing::error!("ffmpeg introuvable : impossible de decoder (RADIO_FFMPEG)");
        return Ok(1);
    };
    let icecast = HouseIcecastOptions::from_config(|key| settings.config.owned(key));
    if let Some(icecast) = &icecast {
        tracing::info!("Icecast maison : {icecast}");
    }
    let coverage = SecoursCoverage::parse(settings.config.get("SECOURS_STATIONS"));
    let host_options = hosted::host_options(settings, options, ffmpeg, icecast.clone(), coverage.clone(), row.is_none());
    let hosted = Hosted::start(db, row, selection, host_options).await?;
    let stop = stop_requested(options.int("minutes", 0));

    let on_air = OnAir::start(settings, options, &hosted, icecast, coverage).await;
    let on_air = match on_air {
        Ok(on_air) => on_air,
        Err(error) => {
            // Port deja pris, option refusee : la station rend l'antenne au lieu de la garder jusqu'a la fin de son bail.
            hosted.dispose().await;
            return Err(error);
        }
    };
    let systemd = SystemdNotifier::from_environment();
    watch(settings, options, &hosted, &systemd, &stop).await;
    tracing::info!("Arret demande");
    systemd.stopping();
    on_air.dispose(&hosted).await;
    Ok(0)
}

/// Watchdog et ligne de memoire ; chaque station a sa propre boucle (securite d'antenne, log, generation, ligne d'etat).
async fn watch(settings: &Settings, options: &Options, hosted: &Hosted, systemd: &SystemdNotifier, stop: &CancellationToken) {
    systemd.ready(Some(&hosted.ready_text()));
    if systemd.is_enabled() {
        tracing::info!("Watchdog systemd actif (intervalle {} s)", systemd.feed_interval().as_secs_f64());
    }
    hosted.log_started(settings.provider);
    let mut memory = MemoryLine::new(options);
    let mut next_feed = Instant::now();
    while !stop.is_cancelled() {
        let now = Instant::now();
        if now >= next_feed {
            next_feed = now + systemd.feed_interval();
            hosted.feed(systemd);
        }
        memory.write_when_due(now, hosted);
        tokio::select! {
            () = stop.cancelled() => {}
            () = tokio::time::sleep(TICK) => {}
        }
    }
}

/// Ce qui tourne autour des stations, dans l'ordre de demarrage.
#[derive(Default)]
struct OnAir {
    hardware: Hardware,
    archive: Option<(Arc<AircheckArchiveService>, Arc<dyn StationRuntimeObserver>)>,
    alerts: Option<Arc<AlertHub>>,
    alert_watcher: Option<StationAlertWatcher>,
    poste_feed: Option<Arc<PosteFeedMirror>>,
    api: Option<radio_server_api::ApiServer>,
}

impl OnAir {
    async fn start(
        settings: &Settings,
        options: &Options,
        hosted: &Hosted,
        icecast: Option<HouseIcecastOptions>,
        coverage: SecoursCoverage,
    ) -> Result<Self> {
        let mut on_air = OnAir::default();
        match on_air.start_all(settings, options, hosted, icecast, coverage).await {
            Ok(()) => Ok(on_air),
            Err(error) => {
                on_air.stop_all(hosted).await;
                Err(error)
            }
        }
    }

    async fn start_all(
        &mut self,
        settings: &Settings,
        options: &Options,
        hosted: &Hosted,
        icecast: Option<HouseIcecastOptions>,
        coverage: SecoursCoverage,
    ) -> Result<()> {
        let db = settings.db()?;
        let config = &settings.config;
        // Un essai sur une copie de la base n'envoie ni pige ni alerte : --no-aircheck-s3, --no-alerts, ou la variable a « off ».
        let wanted = |option: &str, variable: &str| {
            !options.has(option) && config.get(variable).and_then(AutoGenerateSettings::parse_switch) != Some(false)
        };
        let hosting = hosted.hosting();
        self.hardware = Hardware::start(options, hosted)?;
        let secrets = Arc::new(ServerSecretBox::from_configuration(
            config.get("SECRETS_KEY"),
            Some(&settings.tls_directory),
        ));

        if wanted("no-aircheck-s3", "AIRCHECK_S3") {
            let archive = Arc::new(AircheckArchiveService::new(
                db,
                Some(secrets.clone()),
                AircheckArchiveOptions::default(),
            ));
            let observer: Arc<dyn StationRuntimeObserver> = Arc::new(AircheckArchiveObserver::new(archive.clone()));
            hosting.observe(observer.clone()).await;
            archive.start();
            self.archive = Some((archive, observer));
        }
        if wanted("no-alerts", "ALERTS") {
            self.start_alerts(db, hosted, &hosting, SecoursWatch::new(db, coverage.clone(), icecast.clone()))
                .await;
        }
        self.poste_feed = poste_feed(settings);
        if !options.has("no-api") {
            api::create_first_account(settings).await?;
            let mut context = radio_server_api::ApiContext::new(db, server_version());
            context.hosting = hosting;
            context.icecast = icecast;
            context.secrets = Some(secrets);
            context.secours_coverage = coverage;
            context.media_root = settings.media_root.clone();
            context.voice_track_root = settings.voice_track_root.clone();
            context.updates_root = Some(settings.updates_root.clone());
            context.poste_feed = self.poste_feed.clone();
            context.stereo_tool_ui_url = settings.stereo_tool_ui_url.clone();
            context.alerts = self.alerts.clone();
            context.aircheck_archive = self.archive.as_ref().map(|(archive, _)| archive.clone());
            context.analyzer = settings.analyzer();
            self.api = Some(radio_server_api::ApiServer::start(api::options(settings, options)?, context).await?);
        }
        if let Some(feed) = &self.poste_feed {
            feed.start();
        }
        Ok(())
    }

    async fn start_alerts(
        &mut self,
        db: &radio_server_data::RadioDb,
        hosted: &Hosted,
        hosting: &Arc<dyn StationHosting>,
        secours: SecoursWatch,
    ) {
        let hub = Arc::new(AlertHub::new(
            db,
            Arc::new(DiscordWebhookClient::new(DiscordWebhookClient::DEFAULT_TIMEOUT)),
            AlertHubOptions::default(),
        ));
        hub.start().await;
        let raise = {
            let hub = hub.clone();
            Arc::new(move |signal| hub.raise(signal))
        };
        let watcher_options = StationAlertWatcherOptions {
            secours: Some(secours),
            archive: self.archive.as_ref().map(|(archive, _)| {
                let archive = archive.clone();
                Arc::new(move |code: &str| archive.status_of(code)) as _
            }),
            ..Default::default()
        };
        let watcher = StationAlertWatcher::new(hosting.clone(), db, raise, watcher_options);
        watcher.start().await;
        let (started, code, stations) = (hub.clone(), hosted.single_code(), hosting.runtimes().len());
        tokio::spawn(async move { started.raise_server_started(code.as_deref(), server_version(), stations).await });
        self.alert_watcher = Some(watcher);
        self.alerts = Some(hub);
    }

    async fn dispose(self, hosted: &Hosted) {
        let alerts = self.stop_all(hosted).await;
        hosted.dispose().await;
        if let Some(alerts) = alerts {
            _ = alerts.await;
        }
    }

    /// Rend l'arret des alertes, qui se termine a son rythme : Discord ne retient jamais l'arret de l'antenne.
    async fn stop_all(self, hosted: &Hosted) -> Option<tokio::task::JoinHandle<()>> {
        if let Some(watcher) = &self.alert_watcher {
            watcher.dispose().await;
        }
        if let Some(feed) = &self.poste_feed {
            feed.dispose().await;
        }
        // Piges S3 : l'envoi en cours s'interrompt, il reprendra au prochain demarrage.
        if let Some((archive, observer)) = &self.archive {
            hosted.hosting().unobserve(observer);
            archive.dispose().await;
        }
        let alerts = self.alerts.map(|hub| tokio::spawn(async move { hub.dispose().await }));
        if let Some(api) = self.api {
            api.begin_stopping();
            api.stop().await;
        }
        self.hardware.stop().await;
        alerts
    }
}

/// Versions du poste (ADR-0055), reprises de RADIO_UPDATES_SOURCE. Un reglage invalide n'empeche pas l'antenne.
fn poste_feed(settings: &Settings) -> Option<Arc<PosteFeedMirror>> {
    let config = &settings.config;
    let source = config.get("UPDATES_SOURCE").filter(|source| !source.is_empty())?;
    let mut options = PosteFeedMirrorOptions::new(source, &settings.updates_root);
    options.user = config.owned("UPDATES_SOURCE_USER");
    options.password = config.owned("UPDATES_SOURCE_PASSWORD");
    if let Some(minutes) = config
        .int("UPDATES_SOURCE_MINUTES")
        .and_then(|m| u64::try_from(m).ok())
        .filter(|m| *m > 0)
    {
        options.interval = Duration::from_secs(minutes * 60);
    }
    match PosteFeedMirror::new(options) {
        Ok(feed) => {
            tracing::info!("Versions du poste : reprises de {}", feed.source_label());
            Some(Arc::new(feed))
        }
        Err(error) => {
            tracing::warn!("RADIO_UPDATES_SOURCE ignorée : {error}");
            None
        }
    }
}
