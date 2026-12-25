//! Porte de `Metrics/MetricsExporter.cs`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::http::header::{ALLOW, CACHE_CONTROL, CONTENT_LENGTH};
use axum::http::{Method, StatusCode};
use indexmap::IndexMap;
use radio_automation::{PlayoutMode, Subscription};
use radio_contracts::{DateTime, EncoderState, LevelsDto, LockHolderKind, ProcessingState, contract_version, station_hosting_states, text};
use radio_server_core::scheduling::auto_generation_service::horizon;
use radio_server_core::secours::SecoursWatch;
use radio_server_core::{ServerAirState, StationPlayoutService};
use radio_server_data::{DbError, MediaItem, RadioDb, Station, params};
use radio_server_encoders::BoxFuture;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::PrometheusExposition;
use super::process_stats::ProcessStats;
use crate::Services;
use crate::hosting::{StationRuntime, StationRuntimeObserver};
use crate::http::{Response, empty, set_static, with_type};
use crate::support::Lock;

/// Reglages de l'export (ADR-0052) ; les tests les raccourcissent.
#[derive(Clone)]
pub struct MetricsOptions {
    /// Duree de vie des valeurs lues en base.
    pub database_cache: Duration,
    /// Delai avant un nouvel essai apres une lecture en base ratee.
    pub database_retry: Duration,
    /// Attente maximale d'une lecture en base par un releve : au-dela, il repond avec les dernieres valeurs connues.
    pub database_wait: Duration,
    /// Duree maximale d'une lecture en base.
    pub database_timeout: Duration,
    /// Un releve est calcule au plus une fois par intervalle, quel que soit le nombre de requetes (port sans authentification).
    pub min_render_interval: Duration,
    /// Tests : la base lue par l'export ; `None` = celle de l'API.
    pub database: Option<Arc<dyn Fn() -> RadioDb + Send + Sync>>,
}

impl Default for MetricsOptions {
    fn default() -> Self {
        Self {
            database_cache: Duration::from_secs(60),
            database_retry: Duration::from_secs(15),
            database_wait: Duration::from_secs(2),
            database_timeout: Duration::from_secs(10),
            min_render_interval: Duration::from_secs(1),
            database: None,
        }
    }
}

/// Natures d'incident du code, comptees a 0 des le demarrage : un compteur qui n'existe qu'apres son premier incident cache cet incident a increase().
pub const KNOWN_INCIDENT_KINDS: [&str; 21] = [
    "action",
    "antenne",
    "audio",
    "automation",
    "commande",
    "console",
    "encodeur",
    "evenement-rate",
    "fichier",
    "gpio",
    "hook",
    "logger",
    "playlist",
    "programmation",
    "reprise",
    "silence",
    "silence-action",
    "silence-fin",
    "silence-secours",
    "traitement",
    "voicetrack",
];
const OTHER_INCIDENT_KIND: &str = "autre";
const MAX_INCIDENT_KINDS: usize = 40;
const HORIZON_LOOK_DAYS: i32 = 31;
const WARNING_EVERY: Duration = Duration::from_secs(300);

const HOSTED: &str = "radio_station_hosted";
const HOSTED_HELP: &str =
    "1 si le moteur de la station tourne dans ce processus ; 0 si elle devrait y tourner (démarrage, attente, erreur).";
const ON_AIR: &str = "radio_station_on_air";
const ON_AIR_HELP: &str = "1 si le serveur tient l'antenne de la station.";
const STUDIO_ON_AIR: &str = "radio_station_studio_on_air";
const STUDIO_ON_AIR_HELP: &str = "1 si un poste studio tient l'antenne (serveur en veille chaude).";
const PEAK_HELP: &str = "Crête du bus d'antenne sur la dernière fenêtre de 50 ms au moment du relevé, en dBFS (-200 : silence).";
const RMS_HELP: &str = "RMS du bus d'antenne sur la dernière fenêtre de 50 ms au moment du relevé, en dBFS (-200 : silence).";

struct StationValues {
    horizon_utc: DateTime,
    missing_items: i64,
}

/// Derniere lecture en base reussie.
struct DatabaseValues {
    read_utc: DateTime,
    enabled_stations: Vec<String>,
    stations: IndexMap<String, StationValues>,
    secours_ready: IndexMap<String, bool>,
}

/// Une lecture en base, en cours tant que `done` n'est pas annule.
#[derive(Clone)]
struct Refresh {
    started: Instant,
    done: CancellationToken,
}

#[derive(Default)]
struct Refreshes {
    last: Option<Refresh>,
    next: Option<Instant>,
}

/// Incidents par station, puis par nature.
type Incidents = Arc<Lock<IndexMap<String, IndexMap<String, u64>>>>;

/// Metriques du serveur pour Prometheus (ADR-0052), servies par GET /metrics sur leur port dedie (RADIO_METRICS_PORT), sans authentification : les etiquettes ne
/// portent jamais que des codes de station, des noms de sortie choisis par l'exploitant et des constantes du code ; jamais un titre, un artiste, un chemin, un
/// identifiant d'element, une adresse de serveur de flux, un message d'erreur ou un secret.
/// L'antenne n'attend jamais cet export : les valeurs en memoire sont lues directement (les memes lectures que le WebSocket et les sondes) ; les lectures en base
/// partent en tache de fond, une seule a la fois, avec un delai, et leurs valeurs servent ~60 s ; un releve les attend au plus 2 s puis repond avec les dernieres
/// connues, base injoignable comprise. Une section en erreur n'empeche pas les autres de sortir.
pub struct MetricsExporter(Arc<Shared>);

struct Shared {
    services: Arc<Services>,
    options: MetricsOptions,
    refreshes: Lock<Refreshes>,
    database: Lock<Option<Arc<DatabaseValues>>>,
    database_read_failed: AtomicBool,
    /// Tenu pendant le calcul : une rafale n'en lance qu'un, les autres demandes recoivent le meme corps.
    last: tokio::sync::Mutex<Option<(Instant, Vec<u8>)>>,
    collect_errors: AtomicU64,
    next_warning: Lock<Option<Instant>>,
    incidents: Incidents,
    subscriptions: Lock<IndexMap<String, (Arc<StationPlayoutService>, Subscription)>>,
}

impl MetricsExporter {
    pub fn new(services: &Arc<Services>, options: MetricsOptions) -> Self {
        MetricsExporter(Arc::new(Shared {
            services: services.clone(),
            options,
            refreshes: Lock::default(),
            database: Lock::default(),
            database_read_failed: AtomicBool::new(false),
            last: tokio::sync::Mutex::default(),
            collect_errors: AtomicU64::new(0),
            next_warning: Lock::default(),
            incidents: Incidents::default(),
            subscriptions: Lock::default(),
        }))
    }

    /// Le port de l'export ne sert que GET (ou HEAD) /metrics : tout le reste en 404 ou 405, sans passer par le reste du pipeline.
    pub(crate) async fn serve(&self, method: &Method, path: &str) -> Response {
        if !path.eq_ignore_ascii_case("/metrics") {
            return empty(StatusCode::NOT_FOUND);
        }
        let head = *method == Method::HEAD;
        if !head && *method != Method::GET {
            let mut refusal = empty(StatusCode::METHOD_NOT_ALLOWED);
            set_static(&mut refusal, ALLOW, "GET, HEAD");
            return refusal;
        }
        let body = self.render().await;
        let length = body.len();
        let body = if head { Body::empty() } else { Body::from(body) };
        let mut response = with_type(StatusCode::OK, PrometheusExposition::CONTENT_TYPE, body);
        response.headers_mut().insert(CONTENT_LENGTH, length.into());
        set_static(&mut response, CACHE_CONTROL, "no-store");
        response
    }

    pub async fn render(&self) -> Vec<u8> {
        let shared = &self.0;
        let mut last = shared.last.lock().await;
        if let Some((at, body)) = &*last
            && at.elapsed() < shared.options.min_render_interval
        {
            return body.clone();
        }
        shared.wait_for_database_values().await;
        let body = shared.collect().render().into_bytes();
        *last = Some((Instant::now(), body.clone()));
        body
    }

    /// Les incidents ne sont plus comptes.
    pub fn close(&self) {
        let subscriptions = std::mem::take(&mut *self.0.subscriptions.lock());
        for (service, id) in subscriptions.into_values() {
            service.incident_raised().unsubscribe(id);
        }
    }
}

impl StationRuntimeObserver for MetricsExporter {
    fn on_started(&self, runtime: Arc<StationRuntime>) -> BoxFuture<'_, ()> {
        let station = runtime.station_code().to_owned();
        self.0.unsubscribe(&station);
        let zeros = KNOWN_INCIDENT_KINDS.iter().map(|kind| ((*kind).to_owned(), 0)).collect();
        self.0.incidents.lock().insert(station.clone(), zeros);
        let (incidents, code) = (self.0.incidents.clone(), station.clone());
        let id = runtime
            .service
            .incident_raised()
            .subscribe(move |i| count_incident(&incidents, &code, &i.kind));
        self.0.subscriptions.lock().insert(station, (runtime.service.clone(), id));
        Box::pin(async {})
    }

    fn on_stopping(&self, runtime: Arc<StationRuntime>) -> BoxFuture<'_, ()> {
        self.0.unsubscribe(runtime.station_code());
        self.0.incidents.lock().shift_remove(runtime.station_code());
        Box::pin(async {})
    }
}

/// Appele par le moteur d'antenne : un verrou court, rien d'autre.
fn count_incident(incidents: &Incidents, station: &str, kind: &str) {
    let known = (1..=32).contains(&kind.len()) && kind.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'));
    let mut label = if known { kind } else { OTHER_INCIDENT_KIND };
    let mut incidents = incidents.lock();
    let Some(kinds) = incidents.get_mut(station) else { return };
    // Cardinalite bornee : une nature hors du code ne cree pas de serie sans fin.
    if !kinds.contains_key(label) && kinds.len() >= MAX_INCIDENT_KINDS {
        label = OTHER_INCIDENT_KIND;
    }
    *kinds.entry(label.to_owned()).or_default() += 1;
}

fn flag(on: bool) -> f64 {
    f64::from(u8::from(on))
}

fn unix_time(at: DateTime) -> f64 {
    at.to_utc().timestamp_millis() as f64 / 1000.0
}

impl Shared {
    fn unsubscribe(&self, station: &str) {
        let known = self.subscriptions.lock().shift_remove(station);
        if let Some((service, id)) = known {
            service.incident_raised().unsubscribe(id);
        }
    }

    fn section(&self, name: &str, collect: impl FnOnce()) {
        if let Err(panic) = catch_unwind(AssertUnwindSafe(collect)) {
            self.collect_errors.fetch_add(1, Ordering::Relaxed);
            let error = panic
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| panic.downcast_ref::<&str>().copied())
                .unwrap_or("panique");
            self.warn(format_args!("Export Prometheus : section {name} en erreur ({error})"));
        }
    }

    /// Au plus un avertissement toutes les 5 minutes : Prometheus releve toutes les 15 a 60 s.
    fn warn(&self, message: std::fmt::Arguments) {
        let mut next = self.next_warning.lock();
        if next.is_some_and(|next| Instant::now() < next) {
            return;
        }
        *next = Some(Instant::now() + WARNING_EVERY);
        drop(next);
        tracing::warn!("{message}");
    }

    // ------------------------------------------------------------------ lectures en base

    async fn wait_for_database_values(self: &Arc<Self>) {
        let refresh = {
            let mut refreshes = self.refreshes.lock();
            let now = Instant::now();
            match &refreshes.last {
                Some(running) if !running.done.is_cancelled() => running.clone(),
                Some(last) if refreshes.next.is_some_and(|next| now < next) => last.clone(),
                _ => {
                    let refresh = Refresh {
                        started: now,
                        done: CancellationToken::new(),
                    };
                    refreshes.next = Some(now + self.options.database_cache);
                    refreshes.last = Some(refresh.clone());
                    let (shared, done) = (self.clone(), refresh.done.clone().drop_guard());
                    tokio::spawn(async move {
                        shared.refresh_database().await;
                        drop(done);
                    });
                    refresh
                }
            }
        };
        // Une lecture qui traine n'est attendue qu'une fois : au releve suivant, le delai est deja ecoule et la reponse part tout de suite.
        let _ = tokio::time::timeout_at(refresh.started + self.options.database_wait, refresh.done.cancelled()).await;
    }

    /// Lecture ratee, ou encore en cours apres le delai d'attente d'un releve : la base n'est pas consideree comme accessible.
    fn database_read_ok(&self) -> bool {
        let slow = |r: &Refresh| !r.done.is_cancelled() && r.started.elapsed() >= self.options.database_wait;
        !self.refreshes.lock().last.as_ref().is_some_and(slow) && !self.database_read_failed.load(Ordering::Acquire)
    }

    async fn refresh_database(&self) {
        let error = match tokio::time::timeout(self.options.database_timeout, self.read_database()).await {
            Ok(Ok(values)) => {
                *self.database.lock() = Some(Arc::new(values));
                self.database_read_failed.store(false, Ordering::Release);
                return;
            }
            Ok(Err(error)) => error.to_string(),
            Err(_) => "délai dépassé".to_owned(),
        };
        self.database_read_failed.store(true, Ordering::Release);
        self.refreshes.lock().next = Some(Instant::now() + self.options.database_retry);
        self.warn(format_args!(
            "Export Prometheus : base illisible ({error}), dernieres valeurs servies"
        ));
    }

    async fn read_database(&self) -> Result<DatabaseValues, DbError> {
        let context = &self.services.context;
        let db = self
            .options
            .database
            .as_ref()
            .map_or_else(|| context.db.clone(), |database| database());
        let now = DateTime::utc_now();
        let enabled: Vec<Station> = db.context().query().filter("`IsEnabled` = ?", params![true]).to_list().await?;
        let enabled: Vec<(i32, String)> = enabled.into_iter().map(|s| (s.id, s.code)).collect();
        let hosted = context.hosting.runtimes();
        let mut stations = IndexMap::new();
        for runtime in &hosted {
            let id = runtime.station_id();
            let horizon_utc = horizon(&db, id, now, HORIZON_LOOK_DAYS).await?;
            let mut ctx = db.context();
            let missing = ctx
                .query::<MediaItem>()
                .filter("`StationId` = ? AND `IsMissing` = ?", params![id, true]);
            let values = StationValues {
                horizon_utc,
                missing_items: missing.count().await?,
            };
            stations.insert(runtime.station_code().to_owned(), values);
        }
        // En mode une station, les autres stations de la base sont tenues ailleurs, comme pour « hors antenne ».
        let own: Vec<_> = hosted.iter().map(|r| (r.station_id(), r.station_code().to_owned())).collect();
        let covered = if context.hosting.mode() == "single" { &own } else { &enabled };
        let secours = SecoursWatch::new(&db, context.secours_coverage.clone(), context.icecast.clone());
        let secours = secours.read(covered).await?;
        Ok(DatabaseValues {
            read_utc: now,
            enabled_stations: enabled.into_iter().map(|(_, code)| code).collect(),
            stations,
            secours_ready: secours.into_iter().map(|(code, s)| (code, s.can_take_over())).collect(),
        })
    }

    // ------------------------------------------------------------------ releve

    fn collect(&self) -> PrometheusExposition {
        let mut x = PrometheusExposition::default();
        let x = &mut x;
        let now = DateTime::utc_now();
        let database = self.database.lock().clone();
        let database = database.as_deref();
        let database_ok = self.database_read_ok();
        self.section("processus", || self.collect_process(x, now, database));
        let mut runtimes = Vec::new();
        self.section("stations", || runtimes = self.services.context.hosting.runtimes());
        for runtime in &runtimes {
            self.section("station", || self.collect_station(x, runtime, now, database, database_ok));
        }
        self.section("hebergement", || self.collect_not_hosted(x, &runtimes, database));
        self.section("secours", || collect_secours(x, database));
        self.section("incidents", || self.collect_incidents(x));
        x.counter(
            "radio_metrics_collect_errors_total",
            "Sections de l'export en erreur depuis le démarrage (leurs valeurs manquent au relevé).",
            self.collect_errors.load(Ordering::Relaxed) as f64,
            &[],
        );
        std::mem::take(x)
    }

    /// Les series `dotnet_*` de la version C# (tas gere, ramasse-miettes, pool de threads) n'ont pas d'equivalent ici : elles n'existent pas, plutot qu'a zero.
    fn collect_process(&self, x: &mut PrometheusExposition, now: DateTime, database: Option<&DatabaseValues>) {
        let context = &self.services.context;
        x.gauge(
            "radio_server_info",
            "Version du serveur et contrat de l'API du poste (toujours 1).",
            1.0,
            &[("version", &context.server_version), ("contract", &contract_version::full())],
        );
        x.gauge(
            "radio_server_uptime_seconds",
            "Durée de fonctionnement du serveur.",
            (now - context.started_utc).as_seconds_f64(),
            &[],
        );
        if let Some(database) = database {
            x.gauge(
                "radio_server_database_cache_age_seconds",
                "Âge des valeurs lues en base par l'export (monte quand la base ne répond plus).",
                (now - database.read_utc).as_seconds_f64(),
                &[],
            );
        }
        let Some(process) = ProcessStats::read() else { return };
        x.gauge(
            "process_start_time_seconds",
            "Démarrage du processus, en secondes depuis l'époque Unix.",
            process.start_time_seconds,
            &[],
        );
        x.counter(
            "process_cpu_seconds_total",
            "Temps processeur consommé par le processus.",
            process.cpu_seconds,
            &[],
        );
        x.gauge(
            "process_resident_memory_bytes",
            "Mémoire résidente du processus.",
            process.resident_bytes as f64,
            &[],
        );
        x.gauge("process_num_threads", "Fils du processus.", process.threads as f64, &[]);
    }

    fn collect_station(
        &self,
        x: &mut PrometheusExposition,
        r: &StationRuntime,
        now: DateTime,
        database: Option<&DatabaseValues>,
        database_ok: bool,
    ) {
        let code = r.station_code();
        let station = ("station", code);
        let service = &r.service;
        let server_on_air = service.state() == ServerAirState::OnAir;
        let lock = service.last_known_lock();
        let studio = lock.holder_kind == LockHolderKind::Client && lock.is_held_at(now);
        x.gauge(HOSTED, HOSTED_HELP, 1.0, &[station]);
        x.gauge(ON_AIR, ON_AIR_HELP, flag(server_on_air), &[station]);
        x.gauge(STUDIO_ON_AIR, STUDIO_ON_AIR_HELP, flag(studio), &[station]);

        let snapshot = service.engine().snapshot();
        for mode in PlayoutMode::ALL {
            x.gauge(
                "radio_station_mode",
                "Mode d'automation : 1 pour le mode en cours.",
                flag(snapshot.mode == *mode),
                &[station, ("mode", &mode.to_string().to_ascii_lowercase())],
            );
        }
        let remaining = snapshot
            .current
            .as_ref()
            .map_or(0.0, |_| snapshot.current_remaining.total_seconds().max(0.0));
        x.gauge(
            "radio_station_item_remaining_seconds",
            "Reste de l'élément à l'antenne ; 0 si rien ne joue.",
            remaining,
            &[station],
        );
        x.gauge(
            "radio_station_schedule_offset_seconds",
            "Décalage du départ de l'élément à l'antenne sur la grille (positif : en retard).",
            snapshot.offset_from_schedule.total_seconds(),
            &[station],
        );
        x.gauge(
            "radio_station_pending_items",
            "Éléments à venir dans la playlist.",
            snapshot.entries.iter().filter(|e| e.is_pending()).count() as f64,
            &[station],
        );
        if let Some(listeners) = service.listeners_now() {
            x.gauge(
                "radio_station_listeners",
                "Auditeurs connectés aux flux, quand le sondage les connaît.",
                listeners.into(),
                &[station],
            );
        }

        if let Some(health) = &r.health {
            let report = health.evaluate();
            x.gauge(
                "radio_station_health_status",
                "Santé de la station : 0 ok, 1 dégradée, 2 en panne.",
                report.status.value().into(),
                &[station],
            );
            for check in &report.checks {
                x.gauge(
                    "radio_station_health_check_status",
                    "Santé par contrôle : 0 ok, 1 dégradé, 2 en panne.",
                    check.status.value().into(),
                    &[station, ("check", &check.name)],
                );
            }
        }
        if let Some(silence) = &r.silence {
            // Comme le controle de sante : en veille chaude, un studio tient l'antenne et le bus du serveur est muet, ce n'est pas un silence d'antenne.
            let silent = silence.is_silent() && server_on_air;
            x.gauge(
                "radio_station_silence_active",
                "1 si le serveur tient l'antenne et que son bus est en silence.",
                flag(silent),
                &[station],
            );
            let duration = if silent {
                silence.current_silence_duration().total_seconds()
            } else {
                0.0
            };
            x.gauge(
                "radio_station_silence_duration_seconds",
                "Durée du silence d'antenne en cours ; 0 sinon.",
                duration,
                &[station],
            );
        }
        if let Some(levels) = &r.levels {
            let l = levels.snapshot();
            for (name, help, left, right) in [
                ("radio_station_air_peak_dbfs", PEAK_HELP, l.peak_left_dbfs, l.peak_right_dbfs),
                ("radio_station_air_rms_dbfs", RMS_HELP, l.rms_left_dbfs, l.rms_right_dbfs),
            ] {
                x.gauge(name, help, LevelsDto::clamp(left), &[station, ("channel", "left")]);
                x.gauge(name, help, LevelsDto::clamp(right), &[station, ("channel", "right")]);
            }
        }

        let writer = service.writer();
        x.gauge(
            "radio_station_database_up",
            "1 si la base répond : écritures différées de la station à jour et dernière lecture de l'export réussie.",
            flag(!writer.is_degraded() && database_ok),
            &[station],
        );
        x.gauge(
            "radio_station_database_pending_writes",
            "Écritures différées en attente de la base.",
            writer.pending_count() as f64,
            &[station],
        );
        if let Some(read) = database.and_then(|d| d.stations.get(code)) {
            x.gauge(
                "radio_station_scheduled_ahead_seconds",
                "Programmation générée d'avance, sans trou, sur la liste principale (lue en base, ~60 s).",
                (read.horizon_utc - now).as_seconds_f64().max(0.0),
                &[station],
            );
            x.gauge(
                "radio_station_media_missing_items",
                "Éléments de la médiathèque dont le fichier manque (lu en base, ~60 s).",
                read.missing_items as f64,
                &[station],
            );
        }

        if let Some(encoders) = &r.encoders {
            collect_encoders(x, station, encoders);
        }
        if let Some(stereo_tool) = &r.stereo_tool {
            let engine = stereo_tool.engine().status();
            for state in ProcessingState::ALL {
                x.gauge(
                    "radio_processing_state",
                    "État du traitement Stereo Tool : 1 pour l'état en cours.",
                    flag(engine.state == *state),
                    &[station, ("state", &state.to_string().to_ascii_lowercase())],
                );
            }
            x.gauge(
                "radio_processing_output_level_db",
                "Niveau du traité servi aux sorties, en dB (0 à -24).",
                stereo_tool.output_gain_db(),
                &[station],
            );
            x.counter(
                "radio_processing_restarts_total",
                "Relances de Stereo Tool.",
                engine.restarts.into(),
                &[station],
            );
        }
        self.collect_aircheck_archive(x, station, now);
    }

    /// Stockage S3 des piges (ADR-0057), lu en memoire. Series seulement si l'envoi est actif ; jamais d'adresse, de bucket ni de cle dans les etiquettes.
    fn collect_aircheck_archive(&self, x: &mut PrometheusExposition, station: (&'static str, &str), now: DateTime) {
        let archive = self.services.context.aircheck_archive.as_ref();
        let Some(archive) = archive.and_then(|a| a.status_of(station.1)).filter(|a| a.active && a.uploads) else {
            return;
        };
        let oldest = archive.oldest_pending_utc.map_or(0.0, |at| (now - at).as_seconds_f64().max(0.0));
        for (name, help, value) in [
            (
                "radio_aircheck_s3_pending_files",
                "Piges fermées en attente d'envoi vers S3.",
                archive.pending_files.into(),
            ),
            (
                "radio_aircheck_s3_pending_bytes",
                "Octets en attente d'envoi vers S3.",
                archive.pending_bytes as f64,
            ),
            (
                "radio_aircheck_s3_oldest_pending_age_seconds",
                "Âge de la plus ancienne pige en attente ; 0 sans attente.",
                oldest,
            ),
            (
                "radio_aircheck_s3_late",
                "1 si l'envoi vers S3 est en retard significatif.",
                flag(archive.late),
            ),
            (
                "radio_aircheck_s3_low_disk",
                "1 si l'espace libre baisse avec des piges en attente d'envoi.",
                flag(archive.low_disk),
            ),
            (
                "radio_aircheck_s3_remote_files",
                "Heures de piges connues dans le bucket.",
                archive.remote_hours.into(),
            ),
            (
                "radio_aircheck_s3_missing_files",
                "Heures envoyées absentes du dernier inventaire du bucket.",
                archive.missing_hours.into(),
            ),
        ] {
            x.gauge(name, help, value, &[station]);
        }
        for (name, help, value) in [
            (
                "radio_aircheck_s3_uploaded_files_total",
                "Piges envoyées et vérifiées depuis le démarrage.",
                archive.uploaded_files,
            ),
            (
                "radio_aircheck_s3_uploaded_bytes_total",
                "Octets envoyés et vérifiés depuis le démarrage.",
                archive.uploaded_bytes,
            ),
            (
                "radio_aircheck_s3_failures_total",
                "Échecs d'envoi, de vérification ou d'inventaire depuis le démarrage.",
                archive.failures,
            ),
        ] {
            x.counter(name, help, value as f64, &[station]);
        }
        if let Some(last) = archive.last_upload_utc {
            x.gauge(
                "radio_aircheck_s3_last_upload_timestamp_seconds",
                "Dernier envoi vérifié, en secondes depuis l'époque Unix.",
                unix_time(last),
                &[station],
            );
        }
        if archive.free_bytes >= 0 {
            x.gauge(
                "radio_aircheck_local_free_bytes",
                "Espace libre du volume des piges.",
                archive.free_bytes as f64,
                &[station],
            );
        }
    }

    /// Plusieurs stations (ADR-0049) : une station active qui ne tourne pas ici (en erreur, en attente) sort a 0 au lieu de disparaitre, sinon son alerte
    /// « hors antenne » s'eteindrait d'elle-meme. En mode une station, les autres stations de la base sont tenues ailleurs : rien.
    fn collect_not_hosted(&self, x: &mut PrometheusExposition, runtimes: &[Arc<StationRuntime>], database: Option<&DatabaseValues>) {
        let hosting = &self.services.context.hosting;
        let Some(database) = database.filter(|_| hosting.mode() != "single") else {
            return;
        };
        for code in &database.enabled_stations {
            if runtimes.iter().any(|r| text::eq_ignore_case(r.station_code(), code))
                || hosting.describe(code, true).state == station_hosting_states::STOPPED
            {
                continue;
            }
            let station = [("station", code.as_str())];
            x.gauge(HOSTED, HOSTED_HELP, 0.0, &station);
            x.gauge(ON_AIR, ON_AIR_HELP, 0.0, &station);
            x.gauge(STUDIO_ON_AIR, STUDIO_ON_AIR_HELP, 0.0, &station);
        }
    }

    fn collect_incidents(&self, x: &mut PrometheusExposition) {
        for (station, kinds) in self.incidents.lock().iter() {
            for (kind, count) in kinds {
                x.counter(
                    "radio_incidents_total",
                    "Incidents d'antenne par nature, depuis le démarrage de l'API ou de la station.",
                    *count as f64,
                    &[("station", station), ("kind", kind)],
                );
            }
        }
    }
}

fn collect_encoders(
    x: &mut PrometheusExposition,
    station: (&'static str, &str),
    encoders: &radio_server_core::encoders::StationEncoderRunner,
) {
    for s in encoders.statuses() {
        let labels = [station, ("encoder", s.name.as_str())];
        x.gauge(
            "radio_encoder_connected",
            "1 si la sortie est connectée et que ses octets avancent.",
            flag(s.state == EncoderState::Streaming && s.stalled_seconds.is_none()),
            &labels,
        );
        x.counter(
            "radio_encoder_sent_bytes_total",
            "Octets envoyés au serveur de flux depuis le démarrage de la sortie.",
            s.bytes_sent as f64,
            &labels,
        );
        x.counter(
            "radio_encoder_reconnects_total",
            "Reconnexions de la sortie.",
            s.reconnects.into(),
            &labels,
        );
        x.counter(
            "radio_encoder_restarts_total",
            "Relances de la sortie par son chien de garde.",
            s.restarts.into(),
            &labels,
        );
        x.counter(
            "radio_encoder_dropped_blocks_total",
            "Blocs audio perdus par la sortie.",
            s.dropped_blocks as f64,
            &labels,
        );
    }
}

/// Par station couverte seulement : sans flux de secours, la serie n'existe pas. Lu en base (~60 s) ; base muette : la derniere valeur connue.
fn collect_secours(x: &mut PrometheusExposition, database: Option<&DatabaseValues>) {
    for (code, ready) in database.iter().flat_map(|d| &d.secours_ready) {
        x.gauge(
            "radio_station_secours_ready",
            "1 si le flux de secours peut prendre le relais de cette station couverte (une sortie locale active l'alimente) ; 0 s'il n'a pas de source.",
            flag(*ready),
            &[("station", code)],
        );
    }
}
