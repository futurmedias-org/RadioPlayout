//! Hébergement de l'antenne d'une station vu du poste (contrat 1.15, ADR-0049 du serveur). Porte de `StationHostingMonitor.cs`.

use std::fmt;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::TimeSpan;
use radio_automation::{Clock, DateTimeSpans, Event, Subscription, SystemClock};
use radio_contracts::{DateTime, StationStateDto, StationSummaryDto, station_hosting_states, text};
use tokio::sync::Notify;
use tokio::time::timeout;

use super::api_client::ApiClient;
use super::http_station_link::HttpStationLink;
use crate::client_session::ClientSession;
use crate::error::{Error, Result};
use crate::files::lock;
use crate::runtime::{Task, spawn};

pub const DEFAULT_STARTING_INTERVAL: Duration = Duration::from_secs(5);
pub const DEFAULT_IDLE_INTERVAL: Duration = Duration::from_secs(30);

/// État parmi [`station_hosting_states`], la raison en français (vide à l'antenne) et l'adresse publique du flux quand le serveur la connaît.
#[derive(Debug, Clone, PartialEq)]
pub struct StationHostingStatus {
    pub state: String,
    pub reason: Option<String>,
    pub stream_url: Option<String>,
    pub checked_utc: DateTime,
}

impl StationHostingStatus {
    fn new(state: &str, reason: Option<String>, checked_utc: DateTime) -> Self {
        StationHostingStatus {
            state: state.to_owned(),
            reason,
            stream_url: None,
            checked_utc,
        }
    }

    /// L'antenne tourne sur le serveur : état, commandes et WebSocket y répondent.
    pub fn is_on_air(&self) -> bool {
        self.state == station_hosting_states::ON_AIR
    }

    /// État transitoire (démarrage, arrêt) : le suivi regarde plus souvent.
    pub fn is_transient(&self) -> bool {
        matches!(
            self.state.as_str(),
            station_hosting_states::STARTING | station_hosting_states::STOPPING
        )
    }

    /// État porté par une station de la liste (`None` : serveur 1.14, qui ne le dit pas).
    pub fn from_station(station: Option<&StationSummaryDto>, now_utc: DateTime) -> Option<Self> {
        let station = station?;
        let state = station.state.as_deref().filter(|s| !s.is_empty())?;
        Some(StationHostingStatus {
            stream_url: station.stream_url.clone(),
            ..Self::new(state, station.state_reason.clone(), now_utc)
        })
    }

    fn differs_from(&self, other: &Self) -> bool {
        (&self.state, &self.reason, &self.stream_url) != (&other.state, &other.reason, &other.stream_url)
    }
}

/// Ce que le suivi rebranche, et ses réglages ; les champs vides prennent la valeur du poste.
#[derive(Default)]
pub struct StationHostingMonitorOptions {
    pub link: Option<Arc<HttpStationLink>>,
    pub session: Option<Arc<ClientSession>>,
    /// Station telle que la liste l'a donnée à la connexion : son état sert de point de départ (vide ou sans état : antenne supposée à l'antenne).
    pub initial: Option<StationSummaryDto>,
    /// Période de vérification en démarrage, en arrêt, ou sans état connu (5 s).
    pub starting_interval: Option<Duration>,
    /// Période de vérification d'une antenne arrêtée, en attente ou en erreur (30 s).
    pub idle_interval: Option<Duration>,
    pub clock: Option<Arc<dyn Clock>>,
}

/// Suit l'hébergement de l'antenne de la station ouverte et rebranche le poste tout seul quand elle tourne.
///
/// - Le poste apprend que l'antenne ne tourne pas sur le serveur par le 404 « station_not_hosted » d'un point d'entrée d'antenne ([`ClientSession::air_not_hosted`], sondage, commande :
///   [`report_not_hosted`](Self::report_not_hosted)), par le WebSocket refusé en 404 ou fermé en 1001 ([`HttpStationLink::air_not_hosted`]), ou par la liste des stations à la connexion. Ce
///   n'est pas une panne du serveur.
/// - Tant que l'antenne ne tourne pas, la liste des stations (GET /api/stations : état, raison, flux) est relue toutes les 5 s en démarrage ou en arrêt, toutes les 30 s sinon, et tout de
///   suite sur [`check_now`](Self::check_now) (synchronisation : domaine « settings », ADR-0048 du serveur). Une station absente de la liste (désactivée) est lue par son état d'antenne
///   (GET S/state : 404 « station_not_hosted » et sa raison).
/// - Dès que l'antenne tourne : la session reprend son heartbeat ([`ClientSession::resume_air`]) et le WebSocket se rouvre ([`HttpStationLink::resume_web_socket`]), sans relancer le poste.
///   Un refus juste après une reprise attend 5 s avant la reprise suivante : jamais de boucle rapide. Un refus est vérifié tout de suite (une lecture de la liste).
/// - Serveur injoignable pendant le suivi : [`is_reachable`](Self::is_reachable) passe à faux (la perte du serveur reste une perte du serveur).
///
/// Les événements sont levés hors de tout verrou, sur le thread du suivi ou de l'appel : les abonnés d'interface basculent sur leur fil. Lâcher la valeur arrête le suivi.
pub struct StationHostingMonitor {
    monitor: Arc<Monitor>,
    link_refusal: Option<Subscription>,
    session_refusal: Option<Subscription>,
    work: Mutex<Option<Task<()>>>,
}

struct Monitor {
    api: Arc<ApiClient>,
    code: String,
    link: Option<Arc<HttpStationLink>>,
    session: Option<Arc<ClientSession>>,
    clock: Arc<dyn Clock>,
    starting_interval: Duration,
    idle_interval: Duration,
    view: Mutex<View>,
    wake: Notify,
    checks: AtomicI32,
    changed: Event<StationHostingStatus>,
    reachability_changed: Event<bool>,
}

struct View {
    current: Option<StationHostingStatus>,
    hosted: bool,
    reachable: bool,
    last_resume_utc: Option<DateTime>,
    last_refusal: Option<String>,
    /// Serveur qui ne dit pas l'état (1.14).
    inconclusive: bool,
}

impl fmt::Debug for StationHostingMonitor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StationHostingMonitor({})", self.monitor.code)
    }
}

impl StationHostingMonitor {
    pub fn new(api: Arc<ApiClient>, station_code: &str, options: StationHostingMonitorOptions) -> Self {
        let clock = options.clock.unwrap_or_else(|| Arc::new(SystemClock));
        let current = StationHostingStatus::from_station(options.initial.as_ref(), clock.utc_now());
        let monitor = Arc::new(Monitor {
            api,
            code: station_code.to_owned(),
            link: options.link,
            session: options.session,
            clock,
            starting_interval: options.starting_interval.unwrap_or(DEFAULT_STARTING_INTERVAL),
            idle_interval: options.idle_interval.unwrap_or(DEFAULT_IDLE_INTERVAL),
            view: Mutex::new(View {
                hosted: current.as_ref().is_none_or(StationHostingStatus::is_on_air),
                current,
                reachable: true,
                last_resume_utc: None,
                last_refusal: None,
                inconclusive: false,
            }),
            wake: Notify::new(),
            checks: AtomicI32::new(0),
            changed: Event::new(),
            reachability_changed: Event::new(),
        });
        let weak = Arc::downgrade(&monitor);
        let link_refusal = monitor.link.as_ref().map(|link| {
            link.air_not_hosted().subscribe(move |()| {
                if let Some(monitor) = weak.upgrade() {
                    monitor.report_not_hosted(None);
                }
            })
        });
        let weak = Arc::downgrade(&monitor);
        let session_refusal = monitor.session.as_ref().map(|session| {
            session.air_not_hosted().subscribe(move |refusal| {
                if let Some(monitor) = weak.upgrade() {
                    monitor.report_not_hosted(refusal.not_hosted_reason());
                }
            })
        });
        StationHostingMonitor {
            monitor,
            link_refusal,
            session_refusal,
            work: Mutex::default(),
        }
    }

    pub fn starting_interval(&self) -> Duration {
        self.monitor.starting_interval
    }

    pub fn idle_interval(&self) -> Duration {
        self.monitor.idle_interval
    }

    pub fn station_code(&self) -> &str {
        &self.monitor.code
    }

    /// Dernier état connu ; `None` tant que rien n'est connu (antenne supposée à l'antenne, ou serveur 1.14).
    pub fn current(&self) -> Option<StationHostingStatus> {
        lock(&self.monitor.view).current.clone()
    }

    /// L'antenne est considérée comme tournant sur le serveur : la session et le WebSocket l'interrogent.
    pub fn is_hosted(&self) -> bool {
        lock(&self.monitor.view).hosted
    }

    /// Le serveur a répondu à la dernière vérification (faux : réseau coupé, serveur arrêté).
    pub fn is_reachable(&self) -> bool {
        lock(&self.monitor.view).reachable
    }

    /// Vérifications faites (tests, diagnostic).
    pub fn checks(&self) -> i32 {
        self.monitor.checks.load(Ordering::SeqCst)
    }

    /// État d'hébergement changé (état, raison ou flux).
    pub fn changed(&self) -> &Event<StationHostingStatus> {
        &self.monitor.changed
    }

    /// Le serveur devient injoignable (faux) ou répond de nouveau (vrai) pendant le suivi.
    pub fn reachability_changed(&self) -> &Event<bool> {
        &self.monitor.reachability_changed
    }

    /// Démarre le suivi ; un état de départ connu (liste à la connexion) est publié tout de suite.
    pub fn start(&self) {
        let mut work = lock(&self.work);
        if work.is_some() {
            return;
        }
        if let Some(initial) = self.current() {
            self.monitor.changed.raise(&initial);
        }
        let monitor = self.monitor.clone();
        *work = Some(spawn(async move { monitor.run().await }));
    }

    /// Un point d'entrée d'antenne a répondu 404 « station_not_hosted » (ou le WebSocket a été refusé) : l'antenne n'est plus considérée comme tournant, l'état est relu tout de suite. Sans
    /// effet si c'est déjà connu : le rythme du suivi continue.
    pub fn report_not_hosted(&self, reason: Option<&str>) {
        self.monitor.report_not_hosted(reason);
    }

    /// Relit l'état tout de suite (synchronisation « settings », action de l'opérateur).
    pub fn check_now(&self) {
        self.monitor.wake.notify_one();
    }

    /// Une vérification : liste des stations (état, raison, flux), ou état d'antenne de la station quand la liste ne la donne pas (désactivée, serveur 1.14). Publie l'état lu et rebranche le
    /// poste s'il est à l'antenne. Rend l'état, ou `None` si le serveur n'a pas pu le dire (injoignable, session expirée, serveur trop ancien).
    pub async fn check(&self) -> Result<Option<StationHostingStatus>> {
        self.monitor.check().await
    }
}

impl Drop for StationHostingMonitor {
    fn drop(&mut self) {
        if let (Some(link), Some(id)) = (&self.monitor.link, self.link_refusal) {
            link.air_not_hosted().unsubscribe(id);
        }
        if let (Some(session), Some(id)) = (&self.monitor.session, self.session_refusal) {
            session.air_not_hosted().unsubscribe(id);
        }
        if let Some(work) = lock(&self.work).take() {
            work.cancel();
        }
    }
}

impl Monitor {
    fn report_not_hosted(&self, reason: Option<&str>) {
        {
            let mut view = lock(&self.view);
            if let Some(reason) = reason {
                view.last_refusal = Some(reason.to_owned());
            }
            if !std::mem::replace(&mut view.hosted, false) {
                return;
            }
        }
        self.wake.notify_one();
    }

    async fn run(&self) {
        loop {
            // À l'antenne : rien à relire, on attend un refus ou une demande. Sinon : le rythme de l'état (ou le réveil).
            match self.interval() {
                None => self.wake.notified().await,
                Some(interval) => {
                    let _woken_or_due = timeout(interval, self.wake.notified()).await;
                }
            }
            if let Err(e) = self.check().await {
                tracing::debug!("Hébergement {} : vérification en échec : {e}", self.code);
            }
        }
    }

    fn interval(&self) -> Option<Duration> {
        let view = lock(&self.view);
        if view.hosted {
            return None;
        }
        // Serveur qui ne dit pas l'état (1.14) : pas d'insistance.
        let resting = view.inconclusive || view.current.as_ref().is_some_and(|s| !s.is_transient() && !s.is_on_air());
        Some(if view.reachable && resting {
            self.idle_interval
        } else {
            self.starting_interval
        })
    }

    async fn check(&self) -> Result<Option<StationHostingStatus>> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        let status = match self.read().await {
            Ok(status) => {
                lock(&self.view).inconclusive = status.is_none();
                self.set_reachable(true);
                status
            }
            // La session le dit déjà (SESSION EXPIRÉE).
            Err(Error::Api(e)) if e.is_session_expired || e.is_unauthorized() => return Ok(None),
            Err(Error::Api(e)) => {
                // Le serveur a répondu (erreur passagère) : joignable, état inchangé.
                self.set_reachable(true);
                tracing::debug!("Hébergement {} : liste des stations refusée : {e}", self.code);
                return Ok(None);
            }
            Err(e) if e.is_transport() || matches!(e, Error::Json(_)) => {
                self.set_reachable(false);
                tracing::debug!("Hébergement {} : serveur injoignable : {e}", self.code);
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        if let Some(status) = &status {
            self.publish(status);
        }
        Ok(status)
    }

    async fn read(&self) -> Result<Option<StationHostingStatus>> {
        let list = self.api.fetch_stations().await?;
        let mine = list.iter().find(|s| text::eq_ignore_case(&s.code, &self.code));
        match StationHostingStatus::from_station(mine, self.clock.utc_now()) {
            Some(status) => Ok(Some(status)),
            None => self.probe().await,
        }
    }

    /// État d'une station que la liste ne décrit pas : GET S/state (200 = à l'antenne ; 404 « station_not_hosted » = arrêtée, avec la raison).
    async fn probe(&self) -> Result<Option<StationHostingStatus>> {
        let answer = self.api.get::<StationStateDto>(&format!("/api/stations/{}/state", self.code)).await;
        let now = self.clock.utc_now();
        let stopped = |reason| Ok(Some(StationHostingStatus::new(station_hosting_states::STOPPED, reason, now)));
        match answer {
            Ok(_) => Ok(Some(StationHostingStatus::new(station_hosting_states::ON_AIR, None, now))),
            Err(Error::Api(e)) if e.is_station_not_hosted() => stopped(
                e.not_hosted_reason()
                    .map(str::to_owned)
                    .or_else(|| lock(&self.view).last_refusal.clone()),
            ),
            Err(Error::Api(e)) if e.status == 404 => match &e.error {
                Some(error) if error.code.is_none() && error.error == "station inconnue" => {
                    stopped(Some("station inconnue sur ce serveur (supprimée ?)".to_owned()))
                }
                // Serveur 1.14 : 404 sans code, rien de sûr ; on ne décide rien.
                _ => Ok(None),
            },
            Err(e) => Err(e),
        }
    }

    fn set_reachable(&self, reachable: bool) {
        if std::mem::replace(&mut lock(&self.view).reachable, reachable) != reachable {
            self.reachability_changed.raise(&reachable);
        }
    }

    fn publish(&self, status: &StationHostingStatus) {
        let mut resume = false;
        let changed = {
            let mut view = lock(&self.view);
            let previous = view.current.replace(status.clone());
            if status.is_on_air() {
                // Refus juste après une reprise alors que la liste dit « à l'antenne » (WebSocket ouvert avant que le serveur ne l'enregistre…) : la reprise suivante attend
                // `starting_interval`, la vérification suivante la refera (jamais de boucle rapide).
                let now = self.clock.utc_now();
                let pause = TimeSpan::from_ticks((self.starting_interval.as_nanos() / 100) as i64);
                if !view.hosted && view.last_resume_utc.is_none_or(|last| now.since(last) >= pause) {
                    resume = true;
                    view.hosted = true;
                    view.last_resume_utc = Some(now);
                }
            } else {
                view.hosted = false;
            }
            previous.is_none_or(|p| p.differs_from(status))
        };
        if resume {
            tracing::info!("Hébergement {} : l'antenne tourne, le poste s'y rebranche", self.code);
            if let Some(session) = &self.session {
                session.resume_air();
            }
            if let Some(link) = &self.link {
                link.resume_web_socket();
            }
        }
        if changed {
            self.changed.raise(status);
        }
    }
}
