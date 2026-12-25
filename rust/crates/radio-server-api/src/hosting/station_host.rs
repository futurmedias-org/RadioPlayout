//! Porte de `Hosting/StationHost.cs` : une station a l'antenne dans ce processus.

use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use chrono::TimeDelta;
use radio_audio::decoding::AudioDecoderFactory;
use radio_audio::mixing::{LevelMeter, SilenceDetector, SilenceDetectorOptions};
use radio_audio::rendering::FfmpegHookRenderer;
use radio_audio::{
    AudioApi, AudioEngine, AudioEngineOptions, AudioError, AudioFormat, AudioOutputSettings, FfmpegDecoderFactory, MixBus,
    NullAudioBackend, TimeSpan,
};
use radio_automation::actions::{ActionContext, ActionFailure, ActionList};
use radio_automation::{AutomationOptions, Clock, PlayoutMode, SystemClock};
use radio_contracts::{DateTime, HealthStatus, IncidentDto, ProcessingState, StreamCodec, TriggerKind, aircheck_conventions};
use radio_server_core::actions::{EventService, FreeHourOnAir, ServerActionHost, StationActionsOptions, StationActionsRunner};
use radio_server_core::administration::MediaAdminService;
use radio_server_core::encoders::{
    EncoderProfileService, HouseEncoderOutcome, HouseIcecast, HouseIcecastOptions, ListenerPoller, StationEncoderOptions,
    StationEncoderRunner, StereoToolService, StereoToolServiceOptions,
};
use radio_server_core::grid_time::find_time_zone;
use radio_server_core::health::{
    AirFillOptions, AirFillService, AirFillSettings, AirSafetyMonitor, AirSafetyOptions, HealthMonitor, ServerAirSafetyActions,
    describe_level,
};
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::auto_generation_service::AutoGenerationService;
use radio_server_core::scheduling::log_loader::{DEFAULT_HORIZON, LoaderPlaylist, LogLoader};
use radio_server_core::secours::{SecoursCoverage, SecoursWatch};
use radio_server_core::voice_tracking::VoiceTrackService;
use radio_server_core::{
    AirLockService, CoreError, DurableWriter, DurableWriterOptions, ServerAirState, StationPlayoutOptions, StationPlayoutService,
};
use radio_server_data::{Category, RadioDb, ServerSettingsStore, Station, params};
use radio_server_encoders::processing::{SignalRouterOptions, StereoToolEngine};
use radio_server_encoders::{AircheckCatalog, AudioLogger, AudioLoggerOptions, DEFAULT_RETENTION_DAYS, TapPcmSource};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use super::{StationLog, StationRuntime};
use crate::error::{ApiError, Result};

/// Reglages communs a toutes les stations d'un processus « radio-server run » (options de la ligne de commande et variables RADIO_*). `multi_station` ajuste ce qui
/// ne peut pas etre partage : port de l'interface Stereo Tool, categorie de secours de la ligne de commande, dossier de mediatheque par station.
#[derive(Clone)]
pub struct StationHostOptions {
    pub ffmpeg_path: String,
    /// Identite du serveur dans le verrou d'antenne (RADIO_INSTANCE_ID, sinon le nom de la machine).
    pub instance_id: String,
    /// Racine des piges (RADIO_LOGGER_ROOT, --logger-root) : un sous-dossier par code de station.
    pub logger_root: PathBuf,
    /// Racine des voice tracks (RADIO_VT_ROOT) : un sous-dossier par code de station.
    pub voice_track_root: PathBuf,
    /// Racine des presets et licences Stereo Tool (RADIO_STEREOTOOL_DIR) : un sous-dossier par code de station.
    pub stereo_tool_root: PathBuf,
    pub sample_rate: u32,
    pub actions: bool,
    pub encoders: bool,
    pub audio_logger: bool,
    pub auto_load: bool,
    pub auto_generate: bool,
    pub horizon_minutes: i64,
    pub silence_threshold_dbfs: f64,
    pub silence_seconds: i64,
    /// --emergency-category : en mode une station, une categorie inconnue arrete le demarrage ; sinon, elle est ignoree pour cette station.
    pub emergency_category: Option<String>,
    pub logger_days: Option<i32>,
    pub logger_bitrate_kbps: Option<i32>,
    pub voice_track_retention_days: i64,
    /// RADIO_STEREOTOOL_CMD : en mode une station, active le traitement integre ; en mode plusieurs stations, chemin du binaire seulement.
    pub stereo_tool_command: Option<String>,
    /// Icecast maison (RADIO_ICECAST_*) : encodeur « web » automatique vers /<code>.
    pub icecast: Option<HouseIcecastOptions>,
    /// Stations couvertes par le flux de secours (RADIO_SECOURS_STATIONS, ADR-0051) : au redemarrage, une station couverte et alimentee reprend la suite la ou le
    /// secours l'a menee pendant l'arret.
    pub secours_coverage: SecoursCoverage,
    /// Mediatheque montee (RADIO_MEDIA_ROOT) : en mode plusieurs stations, une station sans racine recoit <mediatheque>/<CODE>.
    pub media_root: Option<PathBuf>,
    pub multi_station: bool,
    /// Dossier des extraits a venir rendus par ffmpeg ; `None` = radio-hooks sous le dossier temporaire.
    pub hook_directory: Option<PathBuf>,
    pub status_line_every: Duration,
    /// Tests : moteur audio, lecteur des fichiers, controle de leur presence, delais.
    pub engine: AudioEngineOptions,
    pub decoders: Option<Arc<dyn AudioDecoderFactory>>,
    pub check_files_exist: bool,
    pub encoder_reload_every: Option<Duration>,
    pub encoder_router: SignalRouterOptions,
    pub server_lease: Option<Duration>,
}

impl StationHostOptions {
    pub fn new(ffmpeg_path: &str, instance_id: &str, logger_root: PathBuf, voice_track_root: PathBuf, stereo_tool_root: PathBuf) -> Self {
        StationHostOptions {
            ffmpeg_path: ffmpeg_path.to_owned(),
            instance_id: instance_id.to_owned(),
            logger_root,
            voice_track_root,
            stereo_tool_root,
            sample_rate: 48000,
            actions: true,
            encoders: true,
            audio_logger: true,
            auto_load: true,
            auto_generate: true,
            horizon_minutes: DEFAULT_HORIZON.num_minutes(),
            silence_threshold_dbfs: -50.0,
            silence_seconds: 10,
            emergency_category: None,
            logger_days: None,
            logger_bitrate_kbps: None,
            voice_track_retention_days: 30,
            stereo_tool_command: None,
            icecast: None,
            secours_coverage: SecoursCoverage::default(),
            media_root: None,
            multi_station: false,
            hook_directory: None,
            status_line_every: Duration::from_secs(60),
            engine: AudioEngineOptions::default(),
            decoders: None,
            check_files_exist: true,
            encoder_reload_every: None,
            encoder_router: SignalRouterOptions::default(),
            server_lease: None,
        }
    }

    /// Port par defaut de l'interface web de Stereo Tool : 8091 en mode une station ; 8091 + (id - 1) sinon (un port par station).
    pub fn stereo_tool_default_web_port(&self, station_id: i32) -> i32 {
        if !self.multi_station {
            return 8091;
        }
        let port = 8091i64 + i64::from(station_id) - 1;
        if (1..65536).contains(&port) { port as i32 } else { 0 }
    }
}

/// Une station a l'antenne dans ce processus (ADR-0049) : son propre moteur audio (horloge logicielle, bus ON AIR), service d'antenne et verrou, moteur d'actions,
/// encodeurs et Icecast maison, Stereo Tool, silence et securite d'antenne, logger de piges, sante, chargement du log, generation automatique et purge des voice
/// tracks, avec sa boucle de fond. [`start`](Self::start) : en cas d'echec, tout ce qui avait demarre est arrete et l'erreur remonte. [`dispose`](Self::dispose) :
/// position de la ligne a l'antenne notee, encodeurs fermes, verrou d'antenne rendu. Aucune station n'attend une autre.
pub struct StationHost {
    station: Station,
    runtime: Arc<StationRuntime>,
    health: Arc<HealthMonitor>,
    bus: Arc<MixBus>,
    started_utc: DateTime,
    span: tracing::Span,
    stop: CancellationToken,
    parts: tokio::sync::Mutex<Parts>,
}

/// Ce qui a demarre, dans l'ordre ; s'arrete dans l'ordre inverse, ou presque ([`Parts::stop`]).
#[derive(Default)]
struct Parts {
    audio: Option<Arc<AudioEngine>>,
    writer: Option<Arc<DurableWriter>>,
    service: Option<Arc<StationPlayoutService>>,
    actions: Option<Arc<StationActionsRunner>>,
    encoders: Option<Arc<StationEncoderRunner>>,
    listeners: Option<Arc<ListenerPoller>>,
    stereo_tool: Option<Arc<StereoToolService>>,
    audio_logger: Option<Arc<AudioLogger>>,
    background: Option<JoinHandle<()>>,
}

/// Un journal de plusieurs stations dit laquelle parle : le programme ecrit « [CODE] » devant les lignes de ce contexte. En mode une station, rien ne change.
fn station_span(multi_station: bool, code: &str) -> tracing::Span {
    match multi_station {
        true => tracing::error_span!("station", station = code),
        false => tracing::Span::none(),
    }
}

impl StationHost {
    /// Demarre la station ; en cas d'echec, ou si `stop` tombe pendant le demarrage, arrete ce qui avait demarre (verrou rendu).
    pub async fn start(station: Station, options: StationHostOptions, db: &RadioDb, stop: &CancellationToken) -> Result<Arc<Self>> {
        let span = station_span(options.multi_station, &station.code);
        Self::start_inside(station, options, db.clone(), stop.child_token(), span.clone())
            .instrument(span)
            .await
    }

    async fn start_inside(
        station: Station,
        options: StationHostOptions,
        db: RadioDb,
        stop: CancellationToken,
        span: tracing::Span,
    ) -> Result<Arc<Self>> {
        let started_utc = DateTime::utc_now();
        let mut parts = Parts::default();
        let started = stop.run_until_cancelled(start(&station, &options, &db, &mut parts)).await;
        let started = match started {
            Some(Ok(started)) => started,
            other => {
                parts.stop().await;
                return Err(match other {
                    Some(Err(error)) => error,
                    _ => ApiError::invalid("arrêt du serveur"),
                });
            }
        };
        let background = Background {
            station_id: station.id,
            options,
            db: db.clone(),
            service: Arc::clone(&started.runtime.service),
            writer: parts.writer.clone().expect("cree au demarrage"),
            encoders: parts.encoders.clone(),
            stereo_tool: parts.stereo_tool.clone(),
            audio_logger: parts.audio_logger.clone(),
            safety: started.safety,
            loader: started.loader,
            auto_generation: started.runtime.auto_generation.clone(),
        };
        parts.background = Some(tokio::spawn(background.run(stop.clone()).instrument(span.clone())));
        Ok(Arc::new(StationHost {
            station,
            runtime: started.runtime,
            health: started.health,
            bus: started.bus,
            started_utc,
            span,
            stop,
            parts: tokio::sync::Mutex::new(parts),
        }))
    }

    pub fn station_id(&self) -> i32 {
        self.station.id
    }

    pub fn station_code(&self) -> &str {
        &self.station.code
    }

    pub fn runtime(&self) -> &Arc<StationRuntime> {
        &self.runtime
    }

    pub fn health(&self) -> &Arc<HealthMonitor> {
        &self.health
    }

    pub fn service(&self) -> &Arc<StationPlayoutService> {
        &self.runtime.service
    }

    pub fn bus(&self) -> &Arc<MixBus> {
        &self.bus
    }

    pub fn started_utc(&self) -> DateTime {
        self.started_utc
    }

    /// Arret propre ; un second appel attend la fin du premier.
    pub async fn dispose(&self) {
        self.stop.cancel();
        async {
            let mut parts = self.parts.lock().await;
            std::mem::take(&mut *parts).stop().await;
        }
        .instrument(self.span.clone())
        .await;
    }
}

struct Started {
    runtime: Arc<StationRuntime>,
    health: Arc<HealthMonitor>,
    bus: Arc<MixBus>,
    safety: Arc<AirSafetyMonitor>,
    loader: Option<LogLoader>,
}

fn audio_error(error: AudioError) -> ApiError {
    match error {
        AudioError::InvalidArgument(text) => ApiError::argument(text),
        other => ApiError::invalid(other.to_string()),
    }
}

async fn start(st: &Station, o: &StationHostOptions, db: &RadioDb, parts: &mut Parts) -> Result<Started> {
    let tz = find_time_zone(Some(&st.time_zone));
    let ffmpeg = o.ffmpeg_path.as_str();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let format = AudioFormat::new(o.sample_rate, 2);
    let decoders = o.decoders.clone().unwrap_or_else(|| Arc::new(FfmpegDecoderFactory::new(ffmpeg)));
    let audio = Arc::new(AudioEngine::new(format, Arc::new(NullAudioBackend::new()), decoders, o.engine).map_err(audio_error)?);
    parts.audio = Some(Arc::clone(&audio));
    let bus = audio.create_bus("ON AIR").map_err(audio_error)?;
    audio
        .open_output(&bus, &AudioOutputSettings::new(AudioApi::Null, None, format, 20))
        .map_err(audio_error)?;
    let writer = Arc::new(DurableWriter::new(db.clone(), DurableWriterOptions::default()));
    parts.writer = Some(Arc::clone(&writer));
    let secours = secours_held_the_air(st, o, db).await;
    let hooks = o.hook_directory.clone().unwrap_or_else(|| std::env::temp_dir().join("radio-hooks"));
    let hook_renderer = FfmpegHookRenderer::with_options(ffmpeg, hooks, FfmpegHookRenderer::DEFAULT_TIMEOUT).map_err(audio_error)?;
    // Retention des lignes jouees : l'heure locale en cours seulement (fuseau de la station), 40 lignes jouees au plus.
    let defaults = StationPlayoutOptions::default();
    let service = StationPlayoutService::new(
        st.id,
        &st.code,
        db,
        Arc::clone(&audio),
        Arc::clone(&bus),
        AirLockService::new(db),
        Arc::clone(&writer),
        Arc::clone(&clock),
        StationPlayoutOptions {
            server_id: format!("{}:server", o.instance_id),
            server_name: format!("Serveur {}", o.instance_id),
            server_lease: o.server_lease.unwrap_or(defaults.server_lease),
            automation: AutomationOptions {
                check_files_exist: o.check_files_exist,
                hook_renderer: Some(Arc::new(hook_renderer)),
                ..Default::default()
            },
            time_zone: tz,
            secours_covers: secours,
            ..defaults
        },
    );
    parts.service = Some(Arc::clone(&service));
    let span = tracing::Span::current();
    service
        .state_changed()
        .subscribe(move |state| span.in_scope(|| tracing::info!("Etat serveur : {state}")));
    service.start().await?;

    // Icecast maison (ADR-0049) : sortie « web » vers /<code> si la station n'en a pas encore ; avant les encodeurs, qui la lisent au demarrage.
    if let Some(house) = o.icecast.as_ref().filter(|_| o.encoders) {
        ensure_house_encoder(st, house, db).await;
    }
    // Mediatheque propre a la station (ADR-0049, plusieurs stations) : <mediatheque>/<CODE> pour une station qui n'a encore aucune racine.
    if let Some(media_root) = o.media_root.as_ref().filter(|_| o.multi_station) {
        match MediaAdminService::new(db).ensure_station_root(st.id, &st.code, media_root).await {
            Ok(Ok(root)) => tracing::info!("Mediatheque : racine {} creee pour la station", root.path),
            Ok(Err(reason)) if !reason.starts_with("la station a déjà") => {
                tracing::warn!("Mediatheque : pas de dossier par defaut ({reason})")
            }
            Ok(Err(_)) => {}
            Err(error) => tracing::warn!("Mediatheque : dossier par defaut non cree ({error})"),
        }
    }

    // Une heure vide (generee avant la grille) est regeneree juste avant son chargement.
    let raise = {
        let service = Arc::clone(&service);
        Arc::new(move |incident| service.raise_incident(incident)) as Arc<dyn Fn(IncidentDto) + Send + Sync>
    };
    let loader = o.auto_load.then(|| {
        LogLoader::new(db.clone())
            .with_incidents(Arc::clone(&raise))
            .with_scheduling(SchedulingService::new(db.clone()))
    });

    if o.actions {
        parts.actions = Some(start_actions(st, tz, db, &service, loader.as_ref(), &clock).await?);
    }
    let action_engine = parts.actions.as_ref().map(|a| Arc::clone(a.engine()));

    let profiles = EncoderProfileService::new(db);
    if o.encoders {
        let mut options = StationEncoderOptions {
            router: o.encoder_router.clone(),
            ..Default::default()
        };
        if let Some(every) = o.encoder_reload_every {
            options.reload_every = every;
        }
        let runner = StationEncoderRunner::new(Arc::clone(&service), profiles.clone(), ffmpeg, &bus, options).map_err(audio_error)?;
        parts.encoders = Some(Arc::new(runner));
    }
    // Auditeurs (ADR-0031) : sondage des serveurs de flux toutes les 15 s, releve au debut et a la fin de chaque element dans l'as-run. Un relais (ADR-0051) est un
    // auditeur du montage local : pas un auditeur de la radio.
    let (listed, relays, id) = (profiles.clone(), profiles.clone(), st.id);
    let poller = Arc::new(ListenerPoller::new(
        Arc::new(move || {
            let profiles = listed.clone();
            Box::pin(async move { Ok(profiles.get(id).await?) })
        }),
        ListenerPoller::DEFAULT_INTERVAL,
        Some(Arc::new(move || {
            let profiles = relays.clone();
            Box::pin(async move { Ok(profiles.count_active_relays(id).await?) })
        })),
    ));
    parts.listeners = Some(Arc::clone(&poller));
    let counted = Arc::clone(&poller);
    service.set_listener_count(Some(Arc::new(move || counted.current())));
    poller.start();
    if let Some(runner) = parts.encoders.clone() {
        let span = tracing::Span::current();
        runner.manager().on_status_changed(move |s| {
            let error = s.last_error.as_ref().map(|e| format!(" ({e})")).unwrap_or_default();
            span.in_scope(|| tracing::info!("Encodeur {} : {} {}{error}", s.name, s.state, s.target));
        });
        // Traitement Stereo Tool integre (ADR-0041), pose avant le depart du routeur : ses premiers blocs ont ainsi le retard commun et le niveau de la station.
        // Plusieurs stations : RADIO_STEREOTOOL_CMD donne seulement le binaire, chaque station s'active a part et a son propre port d'interface web.
        let mut options = StereoToolServiceOptions::new(&o.stereo_tool_root);
        if o.multi_station {
            if let Some(command) = o.stereo_tool_command.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
                options.default_command = command.to_owned();
            }
            options.default_web_port = o.stereo_tool_default_web_port(st.id);
        } else {
            options.env_command = o.stereo_tool_command.clone();
        }
        let tool = Arc::new(StereoToolService::new(
            st.id,
            &st.code,
            db,
            Arc::clone(runner.router()),
            options,
            Some(Arc::clone(&raise)),
        ));
        parts.stereo_tool = Some(Arc::clone(&tool));
        tool.start().await;
        tracing::info!(
            "Traitement Stereo Tool : {} (presets et licence : {})",
            tool.status().state_label,
            tool.store().station_directory().display()
        );
        runner.start().await?;
        // La premiere prise d'antenne (reprise apres redemarrage comprise) a pu partir avant l'abonnement des encodeurs : titre publie ici.
        if let (ServerAirState::OnAir, Some(entry)) = (service.state(), service.engine().current()) {
            let entry = entry.snapshot();
            let length = i32::try_from(entry.air_length().ticks() / TimeSpan::TICKS_PER_MILLISECOND).unwrap_or(i32::MAX);
            let started = entry.started_at_utc.unwrap_or_else(DateTime::utc_now);
            _ = runner
                .manager()
                .set_now_playing(entry.kind, &entry.artist, &entry.title, length, started);
        }
        tracing::info!("{} encodeur(s) actif(s)", runner.statuses().len());
    }

    // Securite d'antenne : detection de silence sur le bus ON AIR, escalade bornee, declencheur Silence des actions.
    let emergency_category = emergency_category(st, o, db).await?;
    let silence_tap = bus.add_tap("silence", 2.0).map_err(audio_error)?;
    let levels = Arc::new(LevelMeter::new(bus.add_tap("levels", 2.0).map_err(audio_error)?));
    levels.start().map_err(audio_error)?;
    let silence = Arc::new(SilenceDetector::new(
        silence_tap,
        SilenceDetectorOptions {
            threshold_dbfs: o.silence_threshold_dbfs,
            trigger: TimeSpan::from_secs(o.silence_seconds),
            ..Default::default()
        },
    ));
    // Reglages serveur lus a chaque demande (station set) ; --emergency-category l'emporte sur « emergencyCategory:<STATION> ».
    let fill = Arc::new(AirFillService::new(
        st.id,
        &st.code,
        Arc::clone(service.store().playlist()),
        db,
        AirFillOptions {
            emergency_category_id: emergency_category,
            ..Default::default()
        },
    ));
    let safety_actions = ServerAirSafetyActions::new(Arc::clone(&service), Arc::clone(&fill), action_engine.clone());
    let safety = Arc::new(AirSafetyMonitor::new(Arc::new(safety_actions), AirSafetyOptions::default()));
    // Trou avant une heure fixe : comblages courts, musique de l'heure, secours ; plusieurs titres si besoin, le dernier coupe en fondu par l'heure fixe.
    service.engine().set_gap_filler(Some(fill.gap_filler()));
    let launched = o.emergency_category.as_deref().filter(|_| emergency_category.is_some());
    match AirFillSettings::describe(db, st, launched).await {
        Ok(lines) => lines.iter().for_each(|line| tracing::info!("Bouche-trous {} : {line}", st.code)),
        Err(error) => tracing::warn!("Reglages des bouche-trous illisibles pour l'instant : {error}"),
    }
    let (monitor, span) = (Arc::clone(&safety), tracing::Span::current());
    silence.on_silence_started(move |since| {
        let since = DateTime::from(chrono::DateTime::<chrono::Utc>::from(since));
        monitor.on_silence_started(since);
        span.in_scope(|| tracing::warn!("SILENCE a l'antenne depuis {} UTC", since.naive().format("%H:%M:%S")));
    });
    let (monitor, span) = (Arc::clone(&safety), tracing::Span::current());
    silence.on_silence_ended(move |_, duration| {
        monitor.on_silence_ended(duration);
        span.in_scope(|| tracing::info!("Retour du son apres {} de silence", minutes_seconds(duration)));
    });
    silence.start().map_err(audio_error)?;

    let (retention_days, bitrate_kbps) = logger_settings(st, o, db).await?;
    if o.audio_logger {
        let tap = bus.add_tap("logger", 4.0).map_err(audio_error)?;
        let mut options = AudioLoggerOptions::new(&o.logger_root, &st.code);
        options.bitrate_kbps = bitrate_kbps;
        options.retention_days = retention_days;
        options.time_zone = tz;
        let logger = AudioLogger::new(options, ffmpeg, Arc::new(TapPcmSource::new(tap))).map_err(CoreError::from)?;
        let air = Arc::clone(&service);
        logger.on_incident(move |message| {
            air.raise_incident(IncidentDto {
                at_utc: DateTime::utc_now(),
                kind: "logger".to_owned(),
                message: message.to_owned(),
                entry_id: None,
                source: "server".to_owned(),
            });
        });
        let logger = Arc::new(logger);
        parts.audio_logger = Some(Arc::clone(&logger));
        // Dossiers, purge et ffmpeg : sur un fil fait pour attendre.
        let starting = Arc::clone(&logger);
        blocking(move || starting.start()).await?.map_err(CoreError::from)?;
        tracing::info!(
            "Logger d'antenne : {} (retention {retention_days} jours, {bitrate_kbps} kb/s)",
            logger.status().current_file.unwrap_or_default()
        );
    }
    // Catalogue des piges : lisible meme sans logger (fichiers des lancements precedents) ; l'heure en cours vient du logger.
    let current = parts.audio_logger.clone();
    let airchecks = Arc::new(AircheckCatalog::new(
        &o.logger_root,
        &st.code,
        tz,
        StreamCodec::Mp3,
        Some(Arc::new(move || current.as_ref().map(|logger| logger.status()))),
    ));

    let health = Arc::new(health(&bus, &writer, &service, &silence, parts, &clock));

    // Heure libre : la marque des heures deja chargees entre en memoire au demarrage. Base injoignable : la garde la lira plus tard.
    if let Some(loader) = &loader {
        let store: &dyn LoaderPlaylist = &**service.store();
        if let Err(error) = loader.warm_free_hours(st.id, store).await {
            tracing::warn!("Heures libres non lues au demarrage : {error}");
        }
    }
    let mut runtime = StationRuntime::new(Arc::clone(&service), Arc::new(ServerActionHost::new(Arc::clone(&service), db)));
    // Generation automatique de la programmation (complement ADR-0011 du 2026-09-30) : tache de fond, jamais dans la boucle de l'antenne.
    if o.auto_generate {
        let signals = Arc::clone(&runtime.generation_signals);
        let service = AutoGenerationService::new(st.id, &st.code, tz, db.clone(), SchedulingService::new(db.clone()))
            .with_incidents(raise)
            .with_signal(Arc::new(move |signal, message| signals.raise(&(signal, message.to_owned()))));
        runtime.auto_generation = Some(Arc::new(service));
    }
    runtime.actions = action_engine;
    runtime.encoders = parts.encoders.clone();
    runtime.stereo_tool = parts.stereo_tool.clone();
    runtime.health = Some(Arc::clone(&health));
    runtime.silence = Some(silence);
    runtime.levels = Some(levels);
    runtime.log = loader.clone().map(|loader| StationLog::new(loader, Arc::clone(&service), tz));
    runtime.audio_logger = parts.audio_logger.clone();
    runtime.airchecks = Some(airchecks);
    Ok(Started {
        runtime: Arc::new(runtime),
        health,
        bus,
        safety,
        loader,
    })
}

/// Travail bloquant (disque) hors des fils du serveur.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    let span = tracing::Span::current();
    tokio::task::spawn_blocking(move || span.in_scope(work))
        .await
        .map_err(|error| ApiError::invalid(error.to_string()))
}

async fn ensure_house_encoder(st: &Station, house: &HouseIcecastOptions, db: &RadioDb) {
    match HouseIcecast::new(db, house.clone()).ensure_encoder(st.id, &st.code, &st.name).await {
        Ok((HouseEncoderOutcome::Created, Some(p))) => {
            tracing::info!("Icecast maison : sortie « {} » creee vers {}:{}{}", p.name, p.host, p.port, p.mount);
        }
        Ok((HouseEncoderOutcome::Refreshed, Some(p))) => {
            tracing::info!("Icecast maison : sortie « {} » mise a jour ({}:{})", p.name, p.host, p.port);
        }
        Ok((HouseEncoderOutcome::NoPassword, _)) => {
            tracing::warn!(
                "Icecast maison {house} : aucun mot de passe source (RADIO_ICECAST_SOURCE_PASSWORD), sortie automatique non creee"
            );
        }
        Ok(_) => {}
        Err(error) => tracing::warn!("Icecast maison : sortie automatique non verifiee ({error})"),
    }
}

async fn start_actions(
    st: &Station,
    tz: radio_contracts::TimeZone,
    db: &RadioDb,
    service: &Arc<StationPlayoutService>,
    loader: Option<&LogLoader>,
    clock: &Arc<dyn Clock>,
) -> Result<Arc<StationActionsRunner>> {
    // Heure libre : un evenement tire a son heure ne la coupe jamais.
    let free_hour: Option<FreeHourOnAir> = loader.map(|loader| {
        let (loader, store, id) = (loader.clone(), Arc::clone(service.store()), st.id);
        Arc::new(move || {
            let (loader, store) = (loader.clone(), Arc::clone(&store));
            Box::pin(async move { loader.free_hour_on_air(id, &*store).await.map_err(ActionFailure::from) })
                as radio_server_encoders::BoxFuture<'static, _>
        }) as FreeHourOnAir
    });
    let runner = Arc::new(StationActionsRunner::new(
        Arc::clone(service),
        EventService::new(db),
        Arc::new(ServerActionHost::new(Arc::clone(service), db)),
        tz,
        Arc::clone(clock),
        StationActionsOptions {
            free_hour_on_air: free_hour,
            ..Default::default()
        },
    ));
    let span = tracing::Span::current();
    runner.engine().executed().subscribe(move |r| {
        let name = r.list_name.as_ref().or(r.context.source_name.as_ref());
        let name = name.map(String::as_str).unwrap_or_default();
        let errors = match r.errors.is_empty() {
            true => String::new(),
            false => format!(" ; erreurs : {}", r.errors.join(" | ")),
        };
        span.in_scope(|| {
            tracing::info!(
                "Actions {name} ({} {}) : {} executee(s){errors}",
                r.context.trigger,
                r.context.key,
                r.executed
            );
        });
    });
    // Lignes « Commande » de la playlist (ADR-0030) : le texte d'actions passe par le meme moteur que les evenements, sur le fil que le moteur d'antenne donne.
    let (engine, runtime): (Weak<_>, _) = (Arc::downgrade(runner.engine()), Handle::current());
    service.engine().set_command_runner(Some(Arc::new(move |text| {
        let Some(engine) = engine.upgrade() else { return Ok(()) };
        let list = ActionList::parse_text(text, Some("commande"))?;
        let now = DateTime::utc_now();
        let context = ActionContext {
            trigger: TriggerKind::ItemStart,
            key: "commande".to_owned(),
            fired_utc: now,
            nominal_utc: now,
            source_name: Some("commande de playlist".to_owned()),
            on_schedule: false,
        };
        runtime.block_on(engine.run(&list, &context));
        Ok(())
    })));
    if let Err(error) = runner.start().await {
        runner.dispose().await;
        return Err(error.into());
    }
    for next in runner.engine().upcoming().iter().take(3) {
        let fire = next
            .fire_utc
            .map(|at| at.naive().format("%H:%M:%S").to_string())
            .unwrap_or_default();
        tracing::info!("Prochain evenement : {} a {fire} UTC", next.event.name);
    }
    Ok(runner)
}

async fn emergency_category(st: &Station, o: &StationHostOptions, db: &RadioDb) -> Result<Option<i32>> {
    let Some(code) = &o.emergency_category else { return Ok(None) };
    let id = db
        .context()
        .query::<Category>()
        .filter("`StationId` = ? AND `Code` = ?", params![st.id, code])
        .column::<i32>("`Id`")
        .await?;
    if id.is_none() {
        if !o.multi_station {
            return Err(ApiError::argument(format!("Catégorie de secours inconnue : {code}")));
        }
        tracing::warn!("--emergency-category {code} : categorie inconnue pour cette station, reglage de la station utilise");
    }
    Ok(id)
}

/// Retention et qualite des piges : l'option du lancement l'emporte et initialise le reglage s'il manque ; sinon la valeur en base ; sinon le defaut. Ensuite le client
/// les regle (Piges) ; le fichier suivant prend la nouvelle qualite, jamais celui en cours.
async fn logger_settings(st: &Station, o: &StationHostOptions, db: &RadioDb) -> Result<(i32, i32)> {
    use aircheck_conventions::{
        BITRATE_CHOICES, DEFAULT_BITRATE_KBPS, MAX_RETENTION_DAYS, MIN_RETENTION_DAYS, is_valid_bitrate, is_valid_retention,
    };
    let settings = ServerSettingsStore::new(db);
    let key = ServerSettingsStore::logger_retention_key(&st.code);
    let stored = settings.get_int(&key).await.unwrap_or_else(|error| {
        tracing::warn!("Retention du logger illisible en base ({error}) : valeur de la ligne de commande ou par defaut");
        None
    });
    let days = o.logger_days.or(stored).unwrap_or(DEFAULT_RETENTION_DAYS);
    if !is_valid_retention(days) {
        return Err(ApiError::argument(format!(
            "Rétention du logger hors bornes : {days} ({MIN_RETENTION_DAYS} à {MAX_RETENTION_DAYS} jours)"
        )));
    }
    if stored.is_none()
        && let Err(error) = settings.set_int(&key, days).await
    {
        tracing::warn!("Retention du logger non enregistree en base : {error}");
    }
    let key = ServerSettingsStore::logger_bitrate_key(&st.code);
    let stored = settings.get_int(&key).await.unwrap_or_else(|error| {
        tracing::warn!("Qualite du logger illisible en base ({error}) : valeur de la ligne de commande ou par defaut");
        None
    });
    let kbps = o.logger_bitrate_kbps.or(stored).unwrap_or(DEFAULT_BITRATE_KBPS);
    if !is_valid_bitrate(kbps) {
        let choices: Vec<String> = BITRATE_CHOICES.iter().map(i32::to_string).collect();
        return Err(ApiError::argument(format!(
            "Qualité du logger inconnue : {kbps} kb/s (choix : {})",
            choices.join(", ")
        )));
    }
    if stored.is_none()
        && let Err(error) = settings.set_int(&key, kbps).await
    {
        tracing::warn!("Qualite du logger non enregistree en base : {error}");
    }
    Ok((days, kbps))
}

/// Sante de la station (sondes, /api/health).
fn health(
    bus: &Arc<MixBus>,
    writer: &Arc<DurableWriter>,
    service: &Arc<StationPlayoutService>,
    silence: &Arc<SilenceDetector>,
    parts: &Parts,
    clock: &Arc<dyn Clock>,
) -> HealthMonitor {
    let health = HealthMonitor::new();
    let counted = Arc::clone(bus);
    health.register_check(
        "audio",
        HealthMonitor::progress(
            "audio",
            move || counted.stats().snapshot().callbacks,
            TimeSpan::from_secs(5),
            Arc::clone(clock),
        ),
    );
    let writer = Arc::clone(writer);
    health.register("base", move || {
        if writer.is_degraded() {
            return (
                HealthStatus::Degraded,
                format!("dégradée, {} écriture(s) en attente", writer.pending_count()),
            );
        }
        (
            HealthStatus::Ok,
            match writer.dropped() {
                0 => "ok".to_owned(),
                n => format!("ok, {n} écriture(s) refusée(s) depuis le démarrage (voir le journal)"),
            },
        )
    });
    let (silence, air) = (Arc::clone(silence), Arc::clone(service));
    health.register("silence", move || {
        let silent = silence.is_silent();
        let status = match silent && air.state() == ServerAirState::OnAir {
            true => HealthStatus::Degraded,
            false => HealthStatus::Ok,
        };
        (
            status,
            match silent {
                true => format!("silence depuis {}", minutes_seconds(silence.current_silence_duration())),
                false => describe_level(silence.level_dbfs()),
            },
        )
    });
    // Sorties (complement ADR-0013 du 2026-10-08) : un flux BLOQUÉ, en reconnexion ou une prise du routeur saturee degradent la sante.
    if let Some(encoders) = parts.encoders.clone() {
        health.register("encodeurs", move || encoders.health());
    }
    if let Some(tool) = parts.stereo_tool.clone() {
        health.register("traitement", move || {
            let s = tool.engine().status();
            // Secours brut = degrade (l'antenne continue, sans traitement) ; bypass voulu par un operateur = ok, mais ecrit.
            let status = match s.state {
                ProcessingState::Failsafe => HealthStatus::Degraded,
                _ => HealthStatus::Ok,
            };
            (status, format!("{} : {}", StereoToolEngine::label(s.state), s.detail))
        });
    }
    if let Some(logger) = parts.audio_logger.clone() {
        health.register("logger", move || AudioLogger::health(&logger.status()));
    }
    health
}

/// Le flux de secours a-t-il pu tenir l'antenne pendant l'arret de ce processus (complement ADR-0051 du 2026-11-08) ? Station couverte, sortie locale qui l'alimente, et
/// le secours en marche : sa source tient son montage sur l'Icecast local (1,5 s au plus). Dans le doute (base illisible, Icecast muet), non : la regle d'avant.
async fn secours_held_the_air(st: &Station, o: &StationHostOptions, db: &RadioDb) -> bool {
    if !o.secours_coverage.covers(&st.code) {
        return false;
    }
    let watch = SecoursWatch::new(db, o.secours_coverage.clone(), o.icecast.clone());
    let (held, why) = watch.held_the_air(st.id, &st.code, Duration::from_millis(1500)).await;
    if held {
        tracing::info!("Flux de secours en marche ({why}) : apres un arret, la suite reprend la ou elle en est");
    } else {
        tracing::warn!("Flux de secours sans effet sur la reprise ({why}) : apres un arret, la suite repart de maintenant");
    }
    held
}

/// `mm\:ss`.
fn minutes_seconds(span: TimeSpan) -> String {
    let seconds = span.ticks().abs() / TimeSpan::TICKS_PER_SECOND;
    format!("{:02}:{:02}", seconds / 60 % 60, seconds % 60)
}

impl Parts {
    /// Arret propre : boucle et generation automatique arretees (une generation en cours est annulee, transaction non validee), moteur arrete avant les encodeurs (la
    /// ligne a l'antenne garde la position du dernier son diffuse, complement ADR-0008 du 2026-10-03), logger, Stereo Tool, encodeurs et actions fermes, verrou
    /// d'antenne rendu, ecritures en attente rejouees, moteur audio libere.
    async fn stop(self) {
        if let Some(background) = self.background {
            _ = background.await;
        }
        if let Some(service) = &self.service {
            service.prepare_shutdown().await;
        }
        // Moteur arrete, bus muet : les sources se ferment tout de suite, Icecast passe les auditeurs au flux de secours (ADR-0051) sans attendre la vidange du logger.
        if let Some(encoders) = &self.encoders {
            encoders.close_outputs().await;
        }
        if let Some(logger) = &self.audio_logger {
            logger.dispose().await;
        }
        if let Some(tool) = &self.stereo_tool {
            tool.dispose().await;
        }
        if let Some(encoders) = &self.encoders {
            encoders.dispose().await;
        }
        if let Some(actions) = &self.actions {
            actions.dispose().await;
        }
        if let Some(listeners) = &self.listeners {
            listeners.dispose().await;
        }
        if let Some(service) = &self.service {
            service.engine().set_command_runner(None);
            service.engine().set_gap_filler(None);
            service.set_listener_count(None);
            service.dispose().await;
        }
        if let Some(writer) = &self.writer {
            writer.dispose().await;
        }
        if let Some(audio) = self.audio {
            _ = tokio::task::spawn_blocking(move || audio.dispose()).await;
        }
    }
}

/// Boucle de fond de la station : securite d'antenne (1 s), purge des voice tracks (par jour), chargement du log (30 s), generation automatique (30 s, tache a part)
/// et ligne d'etat (1 min : chaque titre a deja sa ligne, le temps reel passe par l'API et /metrics).
struct Background {
    station_id: i32,
    options: StationHostOptions,
    db: RadioDb,
    service: Arc<StationPlayoutService>,
    writer: Arc<DurableWriter>,
    encoders: Option<Arc<StationEncoderRunner>>,
    stereo_tool: Option<Arc<StereoToolService>>,
    audio_logger: Option<Arc<AudioLogger>>,
    safety: Arc<AirSafetyMonitor>,
    loader: Option<LogLoader>,
    auto_generation: Option<Arc<AutoGenerationService>>,
}

impl Background {
    async fn run(self, stop: CancellationToken) {
        let me = Arc::new(self);
        let generation = me
            .auto_generation
            .clone()
            .map(|service| tokio::spawn(generate(service, stop.clone()).instrument(tracing::Span::current())));
        while !stop.is_cancelled() {
            // Une panique d'un tour ne prive pas l'antenne de sa garde : la boucle repart.
            let turns = Arc::clone(&me).turns(stop.clone()).instrument(tracing::Span::current());
            if let Err(error) = tokio::spawn(turns).await {
                tracing::error!("Boucle de la station : {error}");
                _ = stop.run_until_cancelled(tokio::time::sleep(Duration::from_secs(1))).await;
            }
        }
        if let Some(generation) = generation {
            _ = tokio::time::timeout(Duration::from_secs(5), generation).await;
        }
    }

    async fn turns(self: Arc<Self>, stop: CancellationToken) {
        stop.run_until_cancelled(async {
            let purge = VoiceTrackService::new(self.db.clone(), &self.options.voice_track_root);
            let mut next_purge = Instant::now() + Duration::from_secs(5 * 60);
            let mut next_load = Instant::now();
            let mut next_status = Instant::now();
            let mut guarded = None;
            // Horizon de chargement : l'heure suivante entre dans la playlist peu avant son debut.
            let horizon = TimeDelta::minutes(self.options.horizon_minutes.clamp(1, 180));
            let store = Arc::clone(self.service.store()) as Arc<dyn LoaderPlaylist>;
            loop {
                self.safety.tick(DateTime::utc_now()).await;
                if Instant::now() >= next_purge {
                    next_purge = Instant::now() + Duration::from_secs(24 * 3600);
                    let older = TimeDelta::days(self.options.voice_track_retention_days);
                    match purge.purge(self.station_id, older).await {
                        Ok(0) => {}
                        Ok(n) => tracing::info!("{n} voice track(s) purge(s)"),
                        Err(error) => tracing::warn!("Purge des voice tracks impossible : {error}"),
                    }
                }
                if let Some(loader) = &self.loader {
                    if Instant::now() >= next_load {
                        next_load = Instant::now() + Duration::from_secs(30);
                        if let Err(error) = loader.load_due_hours(self.station_id, &store, DateTime::utc_now(), horizon).await {
                            tracing::warn!("Chargement du log impossible pour l'instant : {error}");
                        }
                        // La garde de l'heure libre passe aussi a chaque chargement.
                        guarded = None;
                    }
                    self.guard_free_hours(loader, &store, &mut guarded).await;
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
                if Instant::now() >= next_status {
                    next_status = Instant::now() + self.options.status_line_every;
                    self.status_line();
                }
            }
        })
        .await;
    }

    /// Garde de l'heure libre (relecture du 2026-11-11) : peu apres chaque changement de la playlist et a chaque chargement, en AUTO, hors pause, quand le serveur tient
    /// l'antenne. Sans heure libre connue dans la playlist : une lecture en memoire. Le verrou du chargeur n'est jamais attendu ici : pris, la garde repasse au tour
    /// suivant.
    async fn guard_free_hours(&self, loader: &LogLoader, store: &Arc<dyn LoaderPlaylist>, guarded: &mut Option<i32>) {
        let (playlist, engine) = (self.service.store().playlist(), self.service.engine());
        let due = *guarded != Some(playlist.version())
            && self.service.state() == ServerAirState::OnAir
            && engine.mode() == PlayoutMode::Auto
            && !engine.is_paused();
        if !due {
            return;
        }
        *guarded = Some(playlist.version());
        match loader.realign_after_free_hours(self.station_id, store, DateTime::utc_now()).await {
            Ok(None) => *guarded = None,
            Ok(Some(0)) => {}
            Ok(Some(_)) => *guarded = Some(playlist.version()),
            Err(error) => tracing::warn!("Recalage de l'heure libre impossible pour l'instant : {error}"),
        }
    }

    fn status_line(&self) {
        let snap = self.service.engine().snapshot();
        let current = match &snap.current {
            Some(e) => format!("{} - {}", e.artist, e.title),
            None => "—".to_owned(),
        };
        let sign = if snap.offset_from_schedule.is_negative() { "-" } else { "+" };
        let conflicts = match snap.conflicts.is_empty() {
            true => String::new(),
            false => {
                let first: Vec<_> = snap.conflicts.iter().take(2).map(|c| c.message.as_str()).collect();
                format!(" | conflits : {}", first.join(" ; "))
            }
        };
        // Sorties : « flux : icecast BLOQUÉ (aucun octet depuis 12 s) », et le logger seulement quand il ne va pas (complement ADR-0013 du 2026-10-08).
        let outputs = self.encoders.as_ref().map(|e| e.outputs_line()).unwrap_or_default();
        let logger = self.audio_logger.as_ref().and_then(|l| AudioLogger::problem(&l.status()));
        let logger = logger.map(|problem| format!(" | logger : {problem}")).unwrap_or_default();
        let processing = self.stereo_tool.as_ref().map(|t| t.status_line()).filter(|line| !line.is_empty());
        let processing = processing.map(|line| format!(" | {line}")).unwrap_or_default();
        tracing::info!(
            "{} | {} | {current} reste {} | decalage {sign}{} | a venir {} | base {} ({} en attente){conflicts}{outputs}{logger}{processing}",
            self.service.state(),
            snap.mode,
            minutes_seconds(snap.current_remaining),
            minutes_seconds(snap.offset_from_schedule),
            snap.entries.iter().filter(|e| e.is_pending()).count(),
            if self.writer.is_degraded() { "DEGRADEE" } else { "ok" },
            self.writer.pending_count()
        );
    }
}

/// Generation automatique : jamais dans la boucle de l'antenne, qui demarre d'abord.
async fn generate(service: Arc<AutoGenerationService>, stop: CancellationToken) {
    stop.run_until_cancelled(async {
        tokio::time::sleep(Duration::from_secs(20)).await;
        loop {
            let turn = Arc::clone(&service);
            // Une tache par tour : une panique n'arrete pas les suivants. Abandonnee a l'arret, elle annule sa transaction.
            let turn = AbortOnDrop(tokio::spawn(async move { turn.tick().await }.instrument(tracing::Span::current())));
            match turn.wait().await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!("Generation automatique : {error}"),
                Err(error) => tracing::warn!("Generation automatique : {error}"),
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    })
    .await;
}

struct AbortOnDrop<T>(JoinHandle<T>);

impl<T> AbortOnDrop<T> {
    async fn wait(mut self) -> std::result::Result<T, tokio::task::JoinError> {
        (&mut self.0).await
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}
