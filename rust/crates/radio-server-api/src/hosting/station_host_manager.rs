//! Porte de `Hosting/StationHostManager.cs` : hebergement de plusieurs stations dans un processus (ADR-0049, « run --all », RADIO_STATIONS).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use radio_contracts::text::{cmp_ordinal, eq_ignore_case, parse_int, upper};
use radio_contracts::{DateTime, HealthStatus, station_hosting_states as states};
use radio_server_core::CoreError;
use radio_server_core::administration::station_changes;
use radio_server_data::{RadioDb, Station};
use radio_server_encoders::BoxFuture;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::{StationHost, StationHosting, StationHostingStatus, StationRuntime, StationRuntimeObserver, Suspension};
use crate::error::{ApiError, Result, db_error_name};
use crate::support::Lock;

/// Reglages du mode plusieurs stations (ADR-0049).
#[derive(Clone, Debug, PartialEq)]
pub struct StationHostingOptions {
    /// Seulement ces codes (RADIO_STATIONS=A,B, mode « list ») ; `None` : toutes les stations actives (mode « all »).
    pub codes: Option<Vec<String>>,
    /// Limite (RADIO_MAX_STATIONS) : au-dela, une station active reste en attente.
    pub max_stations: i32,
    /// Relecture de la table des stations (creation ou activation par un autre processus, la ligne de commande).
    pub poll_interval: Duration,
    /// Une station dont la sante reste « en panne » (horloge audio figee) aussi longtemps est redemarree seule, sans toucher aux autres ; `None` = jamais.
    pub restart_failed_after: Option<Duration>,
}

impl Default for StationHostingOptions {
    fn default() -> Self {
        StationHostingOptions {
            codes: None,
            max_stations: Self::DEFAULT_MAX_STATIONS,
            poll_interval: Duration::from_secs(3),
            restart_failed_after: Some(Duration::from_secs(60)),
        }
    }
}

impl StationHostingOptions {
    pub const DEFAULT_MAX_STATIONS: i32 = 10;

    /// Lit RADIO_STATIONS : « * » ou « all » = toutes les stations actives ; « A,B » = ces codes ; vide = `None` (mode une station).
    pub fn parse(stations: Option<&str>, max_stations: Option<&str>) -> Result<Option<Self>> {
        let Some(stations) = stations.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        let max = max_stations.and_then(parse_int).unwrap_or(Self::DEFAULT_MAX_STATIONS);
        if max < 1 {
            return Err(ApiError::argument(format!(
                "RADIO_MAX_STATIONS : {} (1 au moins)",
                max_stations.unwrap_or_default()
            )));
        }
        let mut codes: Vec<String> = Vec::new();
        for code in stations.split([',', ';', ' ']).map(str::trim).filter(|c| !c.is_empty()) {
            if !codes.iter().any(|c| eq_ignore_case(c, code)) {
                codes.push(code.to_owned());
            }
        }
        let all = stations == "*" || stations.eq_ignore_ascii_case("all");
        Ok(Some(StationHostingOptions {
            codes: (!all).then_some(codes),
            max_stations: max,
            ..Default::default()
        }))
    }
}

/// Demarre une station de la base ; rend une erreur si elle ne demarre pas. Le jeton tombe a l'arret du processus.
pub type StationStarter = Arc<dyn Fn(Station, CancellationToken) -> BoxFuture<'static, Result<Arc<StationHost>>> + Send + Sync>;

struct Slot {
    code: String,
    station_id: i32,
    state: &'static str,
    reason: Option<String>,
    since_utc: DateTime,
    host: Option<Arc<StationHost>>,
    retry_requested: bool,
    failed_since: Option<Instant>,
}

impl Slot {
    fn set_state(&mut self, state: &'static str, reason: Option<&str>) {
        if self.state != state || self.reason.as_deref() != reason {
            self.since_utc = DateTime::utc_now();
        }
        self.state = state;
        self.reason = reason.map(str::to_owned);
    }

    fn on_air(&self) -> Option<&Arc<StationHost>> {
        self.host.as_ref().filter(|_| self.state == states::ON_AIR)
    }
}

/// Un [`StationHost`] par station active, dans l'ordre de creation, jusqu'a la limite. La table des stations est relue toutes les quelques secondes (et tout de suite
/// quand ce processus cree, modifie ou supprime une station) : une station creee ou activee demarre a chaud, desactivee elle s'arrete proprement (verrou rendu,
/// encodeurs fermes), supprimee elle s'arrete puis disparait. Une station qui ne demarre pas reste « en erreur » avec la raison, sans toucher aux autres, jusqu'a un
/// nouvel essai ou un changement de son activation. Au-dela de la limite, une station reste « en attente » et demarre des qu'une place se libere.
pub struct StationHostManager {
    inner: Arc<Inner>,
    background: Lock<Option<JoinHandle<()>>>,
    _changes: station_changes::Subscription,
}

struct Inner {
    db: RadioDb,
    start: StationStarter,
    options: StationHostingOptions,
    /// Un rapprochement, une suspension ou un arret a la fois.
    gate: tokio::sync::Mutex<()>,
    /// Par code en majuscules : la casse est ignoree.
    slots: Lock<HashMap<String, Slot>>,
    suspended: Lock<HashSet<String>>,
    observers: Lock<Vec<Arc<dyn StationRuntimeObserver>>>,
    wake: Arc<Notify>,
    stop: CancellationToken,
    read_failed: AtomicBool,
    reconciliations: AtomicU64,
}

impl StationHostManager {
    pub fn new(db: &RadioDb, start: StationStarter, options: StationHostingOptions) -> Self {
        let wake = Arc::new(Notify::new());
        let changed = Arc::clone(&wake);
        StationHostManager {
            inner: Arc::new(Inner {
                db: db.clone(),
                start,
                options,
                gate: tokio::sync::Mutex::new(()),
                slots: Lock::default(),
                suspended: Lock::default(),
                observers: Lock::default(),
                wake,
                stop: CancellationToken::new(),
                read_failed: AtomicBool::new(false),
                reconciliations: AtomicU64::new(0),
            }),
            background: Lock::default(),
            _changes: station_changes::subscribe(move |_| changed.notify_one()),
        }
    }

    /// Premiere relecture (stations actives demarrees), puis relecture periodique en tache de fond.
    pub async fn start(&self) {
        self.reconcile().await;
        let mut background = self.background.lock();
        if background.is_none() {
            let inner = Arc::clone(&self.inner);
            *background = Some(tokio::spawn(async move {
                while !inner.stop.is_cancelled() {
                    tokio::select! {
                        () = inner.stop.cancelled() => break,
                        () = inner.wake.notified() => {}
                        () = tokio::time::sleep(inner.options.poll_interval) => {}
                    }
                    // A part : une panique d'un tour n'arrete pas la relecture.
                    let turn = Arc::clone(&inner);
                    if let Err(error) = tokio::spawn(async move { turn.reconcile().await }).await {
                        tracing::warn!("Hebergement des stations : relecture en echec : {error}");
                    }
                }
            }));
        }
    }

    /// Relit la table des stations et met l'hebergement en accord.
    pub async fn reconcile(&self) {
        self.inner.reconcile().await;
    }

    /// Tours de relecture faits (tests, diagnostic).
    pub fn reconciliations(&self) -> u64 {
        self.inner.reconciliations.load(Ordering::Relaxed)
    }

    /// Stations qui tournent ici (sante, watchdog).
    pub fn hosts(&self) -> Vec<Arc<StationHost>> {
        self.inner.hosts()
    }

    /// Arret du processus : toutes les stations s'arretent en parallele (positions notees, verrous rendus).
    pub async fn dispose(&self) {
        self.inner.stop.cancel();
        let background = self.background.lock().take();
        if let Some(background) = background {
            _ = background.await;
        }
        let _gate = self.inner.gate.lock().await;
        let running = self.inner.keys(|slot| slot.host.is_some());
        join_all(running.iter().map(|key| self.inner.stop_slot(key, "arrêt du serveur"))).await;
    }
}

impl Drop for StationHostManager {
    fn drop(&mut self) {
        self.inner.stop.cancel();
    }
}

impl Inner {
    fn selected(&self, code: &str) -> bool {
        match &self.options.codes {
            None => true,
            Some(codes) => codes.iter().any(|c| eq_ignore_case(c, code)),
        }
    }

    fn is_suspended(&self, code: &str) -> bool {
        self.suspended.lock().contains(&upper(code))
    }

    fn hosts(&self) -> Vec<Arc<StationHost>> {
        let slots = self.slots.lock();
        let mut hosts: Vec<_> = slots.values().filter_map(|s| Some((s.station_id, s.host.clone()?))).collect();
        hosts.sort_by_key(|(id, _)| *id);
        hosts.into_iter().map(|(_, host)| host).collect()
    }

    /// Cles des places qui conviennent, par code.
    fn keys(&self, wanted: impl Fn(&Slot) -> bool) -> Vec<String> {
        let slots = self.slots.lock();
        let mut keys: Vec<_> = slots.iter().filter(|(_, slot)| wanted(slot)).map(|(key, _)| key.clone()).collect();
        keys.sort_by(|a, b| cmp_ordinal(a, b));
        keys
    }

    fn with_slot<T>(&self, key: &str, action: impl FnOnce(&mut Slot) -> T) -> Option<T> {
        self.slots.lock().get_mut(key).map(action)
    }

    /// Arrets d'abord (places liberees), puis demarrages dans l'ordre de creation.
    async fn reconcile(&self) {
        let _gate = self.gate.lock().await;
        if self.stop.is_cancelled() {
            return;
        }
        let rows = match self.db.context().query::<Station>().order_by("`Id`").to_list().await {
            Ok(rows) => rows,
            Err(error) => {
                // Base coupee : les stations a l'antenne continuent (elles rejouent leurs ecritures) ; rien n'est arrete sur une lecture manquee.
                if !self.read_failed.swap(true, Ordering::Relaxed) {
                    tracing::warn!(
                        "Hebergement des stations : table des stations illisible ({error}) ; les stations a l'antenne continuent"
                    );
                }
                return;
            }
        };
        if self.read_failed.swap(false, Ordering::Relaxed) {
            tracing::info!("Hebergement des stations : base de nouveau lisible");
        }
        self.reconciliations.fetch_add(1, Ordering::Relaxed);
        let wanted = |row: &Station| row.is_enabled && self.selected(&row.code) && !self.is_suspended(&row.code);

        // Desactivee, supprimee (ou recreee sous le meme code), retiree de la liste ; une station en erreur ou en attente qui n'est plus voulue redevient arretee.
        for key in self.keys(|_| true) {
            let Some((code, id, running)) = self.with_slot(&key, |s| (s.code.clone(), s.station_id, s.host.is_some())) else {
                continue;
            };
            let row = rows.iter().find(|r| eq_ignore_case(&r.code, &code)).filter(|r| r.id == id);
            if row.is_some_and(wanted) {
                continue;
            }
            let reason = match row {
                None => "station supprimée",
                Some(row) if !row.is_enabled => "station désactivée",
                Some(_) if self.is_suspended(&code) => "suppression en cours",
                Some(_) => "hors de la liste des stations de ce serveur",
            };
            if running {
                self.stop_slot(&key, reason).await;
            }
            if row.is_none() {
                self.slots.lock().remove(&key);
            } else {
                self.with_slot(&key, |s| s.set_state(states::STOPPED, Some(reason)));
            }
        }

        if let Some(limit) = self.options.restart_failed_after {
            self.restart_failed(limit).await;
        }

        // Dans l'ordre de creation, tant qu'il reste de la place ; au-dela : en attente.
        for row in rows.iter().filter(|r| wanted(r)) {
            if self.stop.is_cancelled() {
                return;
            }
            self.start_wanted(row).await;
        }
    }

    /// Une station dont l'horloge audio reste figee est redemarree seule.
    async fn restart_failed(&self, limit: Duration) {
        for key in self.keys(|slot| slot.on_air().is_some()) {
            let Some(Some(host)) = self.with_slot(&key, |s| s.host.clone()) else {
                continue;
            };
            let failed = host.health().evaluate().status == HealthStatus::Failed;
            let since = self.with_slot(&key, |s| {
                s.failed_since = failed.then(|| s.failed_since.unwrap_or_else(Instant::now));
                s.failed_since
            });
            let Some(elapsed) = since.flatten().map(|s| s.elapsed()).filter(|e| *e >= limit) else {
                continue;
            };
            tracing::error!(
                "Station {} : santé en panne depuis {:.0} s, redémarrage de cette station seulement",
                host.station_code(),
                elapsed.as_secs_f64()
            );
            const REASON: &str = "redémarrage après une panne de santé";
            self.stop_slot(&key, REASON).await;
            self.with_slot(&key, |s| {
                s.failed_since = None;
                s.retry_requested = true;
                s.set_state(states::STOPPED, Some(REASON));
            });
        }
    }

    async fn start_wanted(&self, row: &Station) {
        let key = upper(&row.code);
        let max = self.options.max_stations;
        {
            let mut slots = self.slots.lock();
            let running = slots.values().filter(|s| s.host.is_some()).count();
            let slot = slots.entry(key.clone()).or_insert_with(|| Slot {
                code: row.code.clone(),
                station_id: row.id,
                state: states::STOPPED,
                reason: None,
                since_utc: DateTime::utc_now(),
                host: None,
                retry_requested: false,
                failed_since: None,
            });
            slot.station_id = row.id;
            if slot.host.is_some() || (slot.state == states::ERROR && !slot.retry_requested) {
                return;
            }
            slot.retry_requested = false;
            if running >= usize::try_from(max).unwrap_or(0) {
                if slot.state != states::PENDING {
                    tracing::warn!(
                        "Station {} en attente : limite de {max} station(s) atteinte (RADIO_MAX_STATIONS)",
                        row.code
                    );
                }
                slot.set_state(
                    states::PENDING,
                    Some(&format!(
                        "limite de {max} station(s) hébergée(s) atteinte (RADIO_MAX_STATIONS) : elle démarrera dès qu'une place se libère"
                    )),
                );
                return;
            }
            slot.set_state(states::STARTING, None);
        }
        tracing::info!("Station {} : démarrage", row.code);
        // Dans une tache : une panique au demarrage d'une station ne touche pas les autres.
        let started = match tokio::spawn((self.start)(row.clone(), self.stop.clone())).await {
            Ok(started) => started,
            Err(error) => Err(ApiError::invalid(error.to_string())),
        };
        let host = match started {
            Ok(host) => host,
            Err(_) if self.stop.is_cancelled() => {
                self.with_slot(&key, |s| s.set_state(states::STOPPED, Some("arrêt du serveur")));
                return;
            }
            Err(error) => {
                let reason = match &error {
                    ApiError::Core(CoreError::Db(db)) => format!("{} : {db}", db_error_name(db)),
                    error => error.to_string(),
                };
                tracing::error!("Station {} en erreur au démarrage : {reason}", row.code);
                self.with_slot(&key, |s| {
                    s.set_state(states::ERROR, Some(&format!("démarrage en échec : {reason}")))
                });
                return;
            }
        };
        self.with_slot(&key, |s| {
            s.host = Some(Arc::clone(&host));
            s.set_state(states::ON_AIR, None);
        });
        let observers = self.observers.lock().clone();
        for observer in observers {
            observer.on_started(Arc::clone(host.runtime())).await;
        }
        tracing::info!(
            "Station {} à l'antenne ({}/{max} station(s) hébergée(s))",
            row.code,
            self.hosts().len()
        );
    }

    /// Arret propre : WebSocket de la station ferme, puis la station (verrou rendu, encodeurs fermes).
    async fn stop_slot(&self, key: &str, reason: &str) {
        let Some(Some(host)) = self.with_slot(key, |s| {
            if s.host.is_some() {
                s.set_state(states::STOPPING, Some(reason));
            }
            s.host.clone()
        }) else {
            return;
        };
        let code = host.station_code();
        tracing::info!("Station {code} : arrêt ({reason})");
        let observers = self.observers.lock().clone();
        for observer in observers {
            observer.on_stopping(Arc::clone(host.runtime())).await;
        }
        self.with_slot(key, |s| s.host = None);
        host.dispose().await;
        tracing::info!("Station {code} arrêtée");
    }

    fn describe(&self, code: &str, is_enabled: bool) -> StationHostingStatus {
        {
            let slots = self.slots.lock();
            if let Some(slot) = slots.get(&upper(code)).filter(|s| s.state != states::STOPPED) {
                return StationHostingStatus {
                    code: slot.code.clone(),
                    hosted: slot.on_air().is_some(),
                    state: slot.state.to_owned(),
                    reason: slot.reason.clone(),
                    since_utc: Some(slot.since_utc),
                };
            }
        }
        let (state, reason) = if !is_enabled {
            (states::STOPPED, "station désactivée".to_owned())
        } else if !self.selected(code) {
            let codes = self.options.codes.as_deref().unwrap_or_default().join(",");
            (
                states::STOPPED,
                format!("hors de la liste des stations de ce serveur (RADIO_STATIONS={codes})"),
            )
        } else if self.is_suspended(code) {
            (states::STOPPING, "suppression en cours".to_owned())
        } else {
            // Station active que la relecture n'a pas encore vue (creee il y a moins de quelques secondes par un autre processus).
            (states::STARTING, "démarrage dans quelques secondes".to_owned())
        };
        StationHostingStatus {
            code: code.to_owned(),
            hosted: false,
            state: state.to_owned(),
            reason: Some(reason),
            since_utc: None,
        }
    }

    async fn retry(self: &Arc<Self>, code: &str) -> Result<StationHostingStatus> {
        let rows = self.db.context().query::<Station>().to_list().await?;
        let Some(row) = rows.into_iter().find(|s| eq_ignore_case(&s.code, code.trim())) else {
            return Err(ApiError::invalid(format!("Station inconnue : {code}")));
        };
        if !row.is_enabled {
            return Err(ApiError::invalid(format!(
                "La station {} est désactivée : activez-la pour la démarrer.",
                row.code
            )));
        }
        if !self.selected(&row.code) {
            return Err(ApiError::invalid(format!(
                "La station {} n'est pas dans la liste des stations de ce serveur (RADIO_STATIONS).",
                row.code
            )));
        }
        {
            let _gate = self.gate.lock().await;
            let running = self.with_slot(&upper(&row.code), |slot| {
                slot.retry_requested = slot.host.is_none();
                slot.host.is_some()
            });
            if running == Some(true) {
                return Err(ApiError::invalid(format!("La station {} est déjà à l'antenne.", row.code)));
            }
        }
        tracing::info!("Station {} : nouvel essai demandé", row.code);
        // Dans une tache : un navigateur ferme pendant l'essai n'interrompt pas le demarrage de la station.
        let me = Arc::clone(self);
        _ = tokio::spawn(async move { me.reconcile().await }).await;
        Ok(self.describe(&row.code, row.is_enabled))
    }

    async fn suspend(self: &Arc<Self>, code: &str) -> Suspension {
        let key = upper(code);
        let (me, held) = (Arc::clone(self), key.clone());
        let release = Suspension::new(Box::pin(async move {
            {
                let _gate = me.gate.lock().await;
                me.suspended.lock().remove(&held);
            }
            me.reconcile().await;
        }));
        let _gate = self.gate.lock().await;
        self.suspended.lock().insert(key.clone());
        const REASON: &str = "suppression en cours";
        self.stop_slot(&key, REASON).await;
        self.with_slot(&key, |s| s.set_state(states::STOPPING, Some(REASON)));
        release
    }
}

impl StationHosting for StationHostManager {
    fn mode(&self) -> &str {
        if self.inner.options.codes.is_some() { "list" } else { "all" }
    }

    fn max_stations(&self) -> i32 {
        self.inner.options.max_stations
    }

    fn runtimes(&self) -> Vec<Arc<StationRuntime>> {
        let slots = self.inner.slots.lock();
        let mut hosts: Vec<_> = slots.values().filter_map(|s| Some((s.station_id, s.on_air()?))).collect();
        hosts.sort_by_key(|(id, _)| *id);
        hosts.into_iter().map(|(_, host)| Arc::clone(host.runtime())).collect()
    }

    fn get(&self, code: &str) -> Option<Arc<StationRuntime>> {
        let slots = self.inner.slots.lock();
        slots.get(&upper(code))?.on_air().map(|host| Arc::clone(host.runtime()))
    }

    fn describe(&self, code: &str, is_enabled: bool) -> StationHostingStatus {
        self.inner.describe(code, is_enabled)
    }

    fn observe(&self, observer: Arc<dyn StationRuntimeObserver>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let _gate = self.inner.gate.lock().await;
            self.inner.observers.lock().push(Arc::clone(&observer));
            for runtime in self.runtimes() {
                observer.on_started(runtime).await;
            }
        })
    }

    fn unobserve(&self, observer: &Arc<dyn StationRuntimeObserver>) {
        self.inner.observers.lock().retain(|o| !Arc::ptr_eq(o, observer));
    }

    fn retry<'a>(&'a self, code: &'a str) -> BoxFuture<'a, Result<StationHostingStatus>> {
        Box::pin(self.inner.retry(code))
    }

    fn suspend<'a>(&'a self, code: &'a str) -> BoxFuture<'a, Result<Suspension>> {
        Box::pin(async move { Ok(self.inner.suspend(code).await) })
    }

    fn refresh(&self) {
        self.inner.wake.notify_one();
    }
}
