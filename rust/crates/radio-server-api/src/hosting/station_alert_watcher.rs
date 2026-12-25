//! Porte de `Hosting/StationAlertWatcher.cs` : ce qui alimente les alertes (ADR-0053).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use radio_automation::Subscription;
use radio_contracts::text::{eq_ignore_case, is_blank};
use radio_contracts::{DateTime, EncoderState, EncoderStatusDto, HealthStatus, ProcessingState, station_hosting_states as states};
use radio_server_core::ServerAirState;
use radio_server_core::airchecks::AircheckArchiveStatus;
use radio_server_core::alerts::{AlertEventDefinition, AlertSignal, alert_events};
use radio_server_core::scheduling::auto_generation_service::AutoGenerationSignal;
use radio_server_core::secours::SecoursWatch;
use radio_server_data::{DbError, RadioDb, Station, params};
use radio_server_encoders::BoxFuture;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::{StationHosting, StationRuntime, StationRuntimeObserver};
use crate::support::Lock;

struct HealthEvent {
    check: &'static str,
    at_least: HealthStatus,
    event: &'static AlertEventDefinition,
    subject: &'static str,
    detail: &'static str,
}

/// Controles de sante qui valent un evenement.
static HEALTH_EVENTS: [HealthEvent; 3] = [
    HealthEvent {
        check: "audio",
        at_least: HealthStatus::Failed,
        event: &alert_events::STATION_DOWN,
        subject: "moteur",
        detail: "Le moteur audio de la station est figé : plus aucun son ne sort. La station va être relancée.",
    },
    HealthEvent {
        check: "base",
        at_least: HealthStatus::Degraded,
        event: &alert_events::DATABASE,
        subject: "",
        detail: "La base de données ne répond plus. L'antenne continue, ses écritures attendent.",
    },
    HealthEvent {
        check: "logger",
        at_least: HealthStatus::Degraded,
        event: &alert_events::AIRCHECKS,
        subject: "",
        detail: "L'enregistrement de l'antenne est arrêté ou bloqué : les piges de ce moment manqueront.",
    },
];

/// Incident d'antenne qui vaut un evenement ponctuel.
fn incident_event(kind: &str) -> Option<&'static AlertEventDefinition> {
    (kind == "fichier").then_some(&alert_events::UNREADABLE_FILE)
}

pub type RaiseAlert = Arc<dyn Fn(AlertSignal) + Send + Sync>;
/// Etat du stockage S3 des piges d'une station (ADR-0057), lu en memoire.
pub type ArchiveStatus = Arc<dyn Fn(&str) -> Option<AircheckArchiveStatus> + Send + Sync>;

pub struct StationAlertWatcherOptions {
    pub period: Duration,
    pub health_period: Duration,
    pub hosting_period: Duration,
    pub secours_period: Duration,
    /// Stations couvertes par le flux de secours (RADIO_SECOURS_STATIONS) ; rien a lire sans elles.
    pub secours: Option<SecoursWatch>,
    pub archive: Option<ArchiveStatus>,
}

impl Default for StationAlertWatcherOptions {
    fn default() -> Self {
        StationAlertWatcherOptions {
            period: Duration::from_secs(1),
            health_period: Duration::from_secs(5),
            hosting_period: Duration::from_secs(5),
            secours_period: Duration::from_secs(10),
            secours: None,
            archive: None,
        }
    }
}

/// Un observateur des stations de ce processus, a cote de lui, jamais dedans. Il lit des etats deja publies (silence, sorties, Stereo Tool, sante) une fois par seconde
/// dans sa propre tache : aucun fil d'antenne ne l'attend, et le fil qui joue n'execute jamais son code hors de l'ecriture d'un signal. Seuls les changements d'etat
/// produisent un signal ; le regroupement est l'affaire de [`AlertHub`](radio_server_core::alerts::AlertHub).
pub struct StationAlertWatcher {
    inner: Arc<Inner>,
    tasks: Lock<Vec<JoinHandle<()>>>,
}

struct Inner {
    hosting: Arc<dyn StationHosting>,
    db: RadioDb,
    options: StationAlertWatcherOptions,
    signals: Arc<Signals>,
    watched: Lock<Vec<Arc<Watched>>>,
    seen_on_air: Lock<Vec<String>>,
    stop: CancellationToken,
}

struct Watched {
    runtime: Arc<StationRuntime>,
    incidents: Subscription,
    generation: Subscription,
    on_air_since: Lock<Option<DateTime>>,
    next_health: Lock<Option<Instant>>,
}

/// Sujet en probleme : station, evenement, sujet.
type Active = (String, &'static str, String);

/// Sujets en probleme, au-dela du redemarrage d'une station : la reprise d'une station en panne s'annonce alors que c'est une nouvelle instance.
struct Signals {
    raise: RaiseAlert,
    active: Lock<HashSet<Active>>,
}

impl Signals {
    fn remember(&self, event: &'static AlertEventDefinition, code: &str, subject: &str, problem: bool) -> bool {
        let key = (code.to_owned(), event.key, subject.to_owned());
        let mut active = self.active.lock();
        if problem { active.insert(key) } else { active.remove(&key) }
    }

    /// Le signal ne part qu'au changement d'etat.
    fn report(&self, event: &'static AlertEventDefinition, code: &str, subject: &str, problem: bool, detail: Option<&str>) {
        self.report_since(event, code, subject, problem, detail, None);
    }

    fn report_since(
        &self,
        event: &'static AlertEventDefinition,
        code: &str,
        subject: &str,
        problem: bool,
        detail: Option<&str>,
        since_utc: Option<DateTime>,
    ) {
        if self.remember(event, code, subject, problem) {
            (self.raise)(match problem {
                true => AlertSignal::problem(event, Some(code), detail).about(subject).since(since_utc),
                false => AlertSignal::resolved(event, Some(code), detail).about(subject),
            });
        }
    }

    /// Clot sans message ce qui n'a plus de sens.
    fn cancel(&self, ended: impl Fn(&Active) -> bool) {
        let gone: Vec<Active> = self.active.lock().extract_if(|a| ended(a)).collect();
        for (station, event, subject) in gone {
            if let Some(event) = alert_events::find(Some(event)) {
                (self.raise)(AlertSignal::cancelled(event, Some(&station)).about(&subject));
            }
        }
    }

    fn on_generation(&self, code: &str, signal: AutoGenerationSignal, message: &str) {
        let (event, problem) = match signal {
            AutoGenerationSignal::Failed => (&alert_events::GENERATION_FAILED, true),
            AutoGenerationSignal::Succeeded => (&alert_events::GENERATION_FAILED, false),
            AutoGenerationSignal::HorizonLow => (&alert_events::LOW_HORIZON, true),
            AutoGenerationSignal::HorizonOk => (&alert_events::LOW_HORIZON, false),
        };
        if problem {
            (self.raise)(AlertSignal::problem(event, Some(code), Some(message)));
            self.remember(event, code, "", true);
        } else {
            self.report(event, code, "", false, None);
        }
    }
}

impl StationAlertWatcher {
    pub fn new(hosting: Arc<dyn StationHosting>, db: &RadioDb, raise: RaiseAlert, options: StationAlertWatcherOptions) -> Self {
        StationAlertWatcher {
            inner: Arc::new(Inner {
                hosting,
                db: db.clone(),
                options,
                signals: Arc::new(Signals {
                    raise,
                    active: Lock::default(),
                }),
                watched: Lock::default(),
                seen_on_air: Lock::default(),
                stop: CancellationToken::new(),
            }),
            tasks: Lock::default(),
        }
    }

    pub async fn start(&self) {
        let inner = &self.inner;
        inner.hosting.observe(Arc::clone(inner) as Arc<dyn StationRuntimeObserver>).await;
        let mut tasks = vec![tokio::spawn(Arc::clone(inner).every(inner.options.period, |me| {
            Box::pin(async move {
                me.check_runtimes();
                Ok(())
            })
        }))];
        // Mode une station : ce processus ne tient que la sienne, l'etat d'hebergement n'apprend rien de plus que sa sante.
        if inner.hosting.mode() != "single" {
            tasks.push(tokio::spawn(Arc::clone(inner).every(inner.options.hosting_period, |me| {
                Box::pin(async move { me.check_hosting().await })
            })));
        }
        if inner.options.secours.as_ref().is_some_and(|s| !s.coverage().is_empty()) {
            tasks.push(tokio::spawn(Arc::clone(inner).every(inner.options.secours_period, |me| {
                Box::pin(async move { me.check_secours().await })
            })));
        }
        self.tasks.lock().append(&mut tasks);
    }

    pub async fn dispose(&self) {
        self.inner
            .hosting
            .unobserve(&(Arc::clone(&self.inner) as Arc<dyn StationRuntimeObserver>));
        self.inner.stop.cancel();
        let tasks = std::mem::take(&mut *self.tasks.lock());
        for task in tasks {
            _ = task.await;
        }
        let watched = std::mem::take(&mut *self.inner.watched.lock());
        watched.iter().for_each(|w| w.unsubscribe());
    }

    /// Texte d'une sortie en probleme ; jamais son adresse ni l'erreur de ffmpeg, qui peut la contenir.
    pub fn output_problem(s: &EncoderStatusDto) -> Option<String> {
        if let Some(seconds) = s.stalled_seconds {
            return Some(format!("La sortie « {} » n'envoie plus rien depuis {seconds:.0} s.", s.name));
        }
        match s.state {
            EncoderState::Retrying => Some(format!(
                "La sortie « {} » ne joint plus son serveur de diffusion : reconnexion en cours.",
                s.name
            )),
            EncoderState::Failed => Some(format!("La sortie « {} » est en panne.", s.name)),
            _ => None,
        }
    }
}

impl Watched {
    fn unsubscribe(&self) {
        self.runtime.service.incident_raised().unsubscribe(self.incidents);
        self.runtime.generation_signals.unsubscribe(self.generation);
    }
}

impl StationRuntimeObserver for Inner {
    fn on_started(&self, runtime: Arc<StationRuntime>) -> BoxFuture<'_, ()> {
        let code = runtime.station_code().to_owned();
        let (signals, station) = (Arc::clone(&self.signals), code.clone());
        // Seulement ce que le serveur a constate : un poste peut ecrire ce qu'il veut dans ses incidents.
        let incidents = runtime.service.incident_raised().subscribe(move |i| {
            if let Some(event) = incident_event(&i.kind).filter(|_| i.source == "server") {
                (signals.raise)(AlertSignal::occurred(event, Some(&station), Some(&i.message)).at(i.at_utc));
            }
        });
        let (signals, station) = (Arc::clone(&self.signals), code.clone());
        let generation = runtime
            .generation_signals
            .subscribe(move |(signal, message)| signals.on_generation(&station, *signal, message));
        let watched = Arc::new(Watched {
            runtime,
            incidents,
            generation,
            on_air_since: Lock::default(),
            next_health: Lock::default(),
        });
        {
            let mut all = self.watched.lock();
            all.retain(|w| !eq_ignore_case(w.runtime.station_code(), &code));
            all.push(watched);
        }
        self.saw_on_air(&code);
        Box::pin(std::future::ready(()))
    }

    /// On ne suit plus ses sources, et ce qui n'a plus de sens sans elle se clot sans message (son silence ne « revient » pas). Restent les problemes de la station
    /// elle-meme, dont la fin s'annonce quand elle repart.
    fn on_stopping(&self, runtime: Arc<StationRuntime>) -> BoxFuture<'_, ()> {
        let code = runtime.station_code();
        let gone: Vec<_> = self.watched.lock().extract_if(.., |w| Arc::ptr_eq(&w.runtime, &runtime)).collect();
        gone.iter().for_each(|w| w.unsubscribe());
        // Le flux de secours ne suit pas la vie du moteur : une relance de la station ne lui rend pas sa source.
        let lasting = [
            alert_events::STATION_DOWN.key,
            alert_events::STATION_STOPPED.key,
            alert_events::SECOURS_INACTIVE.key,
        ];
        self.signals
            .cancel(|(station, event, _)| eq_ignore_case(station, code) && !lasting.contains(event));
        Box::pin(std::future::ready(()))
    }
}

impl Inner {
    async fn every(self: Arc<Self>, period: Duration, check: impl Fn(Arc<Self>) -> BoxFuture<'static, Result<(), DbError>>) {
        let stop = self.stop.clone();
        while !stop.is_cancelled() {
            // A part : une panique d'un controle n'arrete pas les suivants.
            let turn = tokio::spawn(check(Arc::clone(&self)));
            match stop.run_until_cancelled(turn).await {
                None => break,
                Some(Ok(Ok(()))) => {}
                Some(Ok(Err(error))) => tracing::debug!("Alertes : contrôle en échec : {}", crate::error::db_error_name(&error)),
                Some(Err(error)) => tracing::warn!("Alertes : contrôle en échec : {error}"),
            }
            _ = stop.run_until_cancelled(tokio::time::sleep(period)).await;
        }
    }

    fn saw_on_air(&self, code: &str) {
        let mut seen = self.seen_on_air.lock();
        if !seen.iter().any(|c| eq_ignore_case(c, code)) {
            seen.push(code.to_owned());
        }
    }

    fn check_runtimes(&self) {
        let watched = self.watched.lock().clone();
        for w in watched {
            self.check_silence(&w);
            self.check_outputs(&w);
            self.check_processing(&w);
            self.check_archive(&w);
            let due = {
                let mut next = w.next_health.lock();
                let due = next.is_none_or(|at| Instant::now() >= at);
                if due {
                    *next = Some(Instant::now() + self.options.health_period);
                }
                due
            };
            if due {
                self.check_health(&w);
            }
        }
    }

    /// Le silence ne compte que si le serveur tient l'antenne : en veille chaude, le bus du serveur est muet par construction.
    fn check_silence(&self, w: &Watched) {
        let Some(silence) = &w.runtime.silence else { return };
        let on_air = w.runtime.service.state() == ServerAirState::OnAir;
        let on_air_since = {
            let mut since = w.on_air_since.lock();
            *since = on_air.then(|| since.unwrap_or_else(DateTime::utc_now));
            *since
        };
        let code = w.runtime.station_code();
        if on_air && silence.is_silent() {
            // Un silence commence au plus tot quand le serveur prend l'antenne.
            let silent = silence
                .silent_since()
                .map(|at| DateTime::from(chrono::DateTime::<chrono::Utc>::from(at)));
            let since = silent.max(on_air_since);
            self.signals
                .report_since(&alert_events::SILENCE, code, "", true, Some("Plus aucun son à l'antenne."), since);
        } else {
            let detail = (!on_air).then_some("Un studio a repris l'antenne.");
            self.signals.report(&alert_events::SILENCE, code, "", false, detail);
        }
    }

    fn check_outputs(&self, w: &Watched) {
        let Some(encoders) = &w.runtime.encoders else { return };
        let code = w.runtime.station_code();
        let event = &alert_events::OUTPUT_DOWN;
        let statuses = encoders.statuses();
        for s in &statuses {
            if let Some(problem) = StationAlertWatcher::output_problem(s) {
                self.signals.report(event, code, &s.name, true, Some(&problem));
            } else if s.state == EncoderState::Streaming {
                self.signals.report(event, code, &s.name, false, None);
            } else if s.state == EncoderState::Stopped {
                let detail = format!("La sortie « {} » a été arrêtée.", s.name);
                self.signals.report(event, code, &s.name, false, Some(&detail));
            }
            // Connexion en cours : ni l'un ni l'autre, on attend de voir.
        }
        let gone: Vec<String> = {
            let active = self.signals.active.lock();
            let here = active
                .iter()
                .filter(|(station, key, _)| *key == event.key && eq_ignore_case(station, code));
            here.map(|(_, _, name)| name.clone())
                .filter(|name| !statuses.iter().any(|s| s.name == *name))
                .collect()
        };
        for name in gone {
            let detail = format!("La sortie « {name} » a été retirée ou désactivée.");
            self.signals.report(event, code, &name, false, Some(&detail));
        }
    }

    fn check_processing(&self, w: &Watched) {
        let Some(tool) = &w.runtime.stereo_tool else { return };
        let status = tool.engine().status();
        let (problem, detail) = match status.state {
            ProcessingState::Failsafe => {
                let cause = status.last_error.filter(|e| !is_blank(Some(e)));
                let cause = cause.map(|e| format!(" Cause : {e}")).unwrap_or_default();
                (
                    true,
                    Some(format!(
                        "Stereo Tool ne traite plus le son : les sorties traitées passent le son brut.{cause}"
                    )),
                )
            }
            ProcessingState::Bypass => (true, Some("Bypass demandé : les sorties traitées passent le son brut.".to_owned())),
            ProcessingState::Processed => (false, None),
            ProcessingState::Off => (false, Some("Le traitement intégré a été désactivé.".to_owned())),
            // Demarrage ou redemarrage voulu : on attend le verdict.
            _ => return,
        };
        self.signals
            .report(&alert_events::PROCESSING, w.runtime.station_code(), "", problem, detail.as_deref());
    }

    /// Stockage S3 des piges : un seul evenement, trois sujets ; la fin s'annonce quand les trois sont revenus. S3 desactive : plus rien a suivre, ce qui etait en
    /// cours se clot sans alarme.
    fn check_archive(&self, w: &Watched) {
        let code = w.runtime.station_code();
        let Some(s) = self.options.archive.as_ref().and_then(|archive| archive(code)) else {
            return;
        };
        let event = &alert_events::AIRCHECK_ARCHIVE;
        let late = match (s.late, s.active) {
            (true, _) => s.problem.clone(),
            (false, true) => None,
            (false, false) => Some("L'envoi vers S3 a été désactivé.".to_owned()),
        };
        self.signals.report(event, code, "retard", s.late, late.as_deref());
        let disk = s.low_disk.then(|| {
            format!(
                "Plus que {} Go libres avec {} fichier(s) en attente d'envoi : le logger s'arrêtera sous son minimum d'espace libre.",
                s.free_bytes / (1024 * 1024 * 1024),
                s.pending_files
            )
        });
        self.signals.report(event, code, "disque", s.low_disk, disk.as_deref());
        let missing = (s.active && s.missing_hours > 0).then(|| {
            format!(
                "{} heure(s) envoyée(s) ne sont plus dans le bucket (bucket changé, ou objets effacés).",
                s.missing_hours
            )
        });
        self.signals.report(event, code, "absentes", missing.is_some(), missing.as_deref());
    }

    fn check_health(&self, w: &Watched) {
        let Some(health) = &w.runtime.health else { return };
        let report = health.evaluate();
        for e in &HEALTH_EVENTS {
            if let Some(result) = report.checks.iter().find(|c| c.name == e.check) {
                let problem = result.status >= e.at_least;
                self.signals
                    .report(e.event, w.runtime.station_code(), e.subject, problem, problem.then_some(e.detail));
            }
        }
    }

    /// Plusieurs stations : celles qui ne tournent pas alors qu'elles devraient, celles qu'on a arretees.
    async fn check_hosting(&self) -> Result<(), DbError> {
        let stations: Vec<(String, bool)> = self.db.context().query::<Station>().columns("`Code`, `IsEnabled`").await?;
        let (down, stopped) = (&alert_events::STATION_DOWN, &alert_events::STATION_STOPPED);
        for (code, enabled) in &stations {
            let h = self.hosting.describe(code, *enabled);
            match h.state.as_str() {
                states::ON_AIR => {
                    self.saw_on_air(code);
                    self.signals.report(down, code, "demarrage", false, None);
                    self.signals.report(stopped, code, "", false, None);
                }
                states::PENDING => {
                    let detail = "La station attend une place libre : la limite de stations de ce serveur est atteinte.";
                    self.signals.report(down, code, "demarrage", true, Some(detail));
                }
                states::ERROR => {
                    let detail = format!("La station ne démarre pas. {}", h.reason.unwrap_or_default());
                    self.signals.report(down, code, "demarrage", true, Some(&detail));
                }
                states::STOPPED if self.seen_on_air.lock().iter().any(|c| eq_ignore_case(c, code)) => {
                    let detail = format!("La station a quitté l'antenne de ce serveur ({}).", h.reason.unwrap_or_default());
                    self.signals.report(stopped, code, "", true, Some(&detail));
                }
                // Demarrage ou arret en cours : transitoire.
                _ => {}
            }
        }
        // Station supprimee : elle a disparu de la table, sa fin d'antenne s'annonce une fois.
        let gone: Vec<String> = self
            .seen_on_air
            .lock()
            .extract_if(.., |seen| !stations.iter().any(|(code, _)| eq_ignore_case(code, seen)))
            .collect();
        for code in gone {
            self.signals.report(stopped, &code, "", true, Some("La station a été supprimée."));
        }
        Ok(())
    }

    /// Une station couverte sans sortie locale active : le secours ne peut plus prendre le relais. Lu en base (les sorties se reglent aussi d'un autre processus), jamais
    /// dans un fil d'antenne ; une base muette ne change rien a ce qu'on sait deja. Une station qui n'est plus couverte n'a plus de secours a attendre : son suivi se
    /// clot sans message.
    async fn check_secours(&self) -> Result<(), DbError> {
        let Some(secours) = &self.options.secours else { return Ok(()) };
        let stations: Vec<(i32, String)> = if self.hosting.mode() == "single" {
            let runtimes = self.hosting.runtimes();
            runtimes.iter().map(|r| (r.station_id(), r.station_code().to_owned())).collect()
        } else {
            let mut db = self.db.context();
            let enabled = db.query::<Station>().filter("`IsEnabled` = ?", params![true]);
            enabled.columns("`Id`, `Code`").await?
        };
        let states = secours.read(&stations).await?;
        let event = &alert_events::SECOURS_INACTIVE;
        for state in states.values() {
            self.signals
                .report(event, &state.station_code, "", !state.can_take_over(), state.problem.as_deref());
        }
        self.signals
            .cancel(|(station, key, _)| *key == event.key && !states.values().any(|s| eq_ignore_case(&s.station_code, station)));
        Ok(())
    }
}
