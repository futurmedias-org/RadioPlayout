//! Session d'un poste client sur une antenne. Porte de `ClientSession.cs`.

use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use radio_audio::{AudioEngine, MixBus, TimeSpan};
use radio_automation::{
    AutomationEngine, AutomationOptions, Clock, DateTimeSpans, EntryEvent, EntryEventKind, Event, OverlayEvent, Playlist, PlaylistEntry,
    PlayoutMode, Subscription, SystemClock, playlist_dto_mapping, playlist_retention,
};
use radio_contracts::{AirLockDto, AsRunDto, DateTime, HeartbeatRequest, LockResult, StationStateDto, TimeZone, contract_version};
use tokio::time::sleep;
use uuid::Uuid;

use crate::error::{ApiError, Error, Result};
use crate::files::lock;
use crate::local_media_cache::LocalMediaCache;
use crate::media_store::PathMapping;
use crate::offline_as_run_queue::OfflineAsRunQueue;
use crate::runtime::{Task, blocking, spawn};
use crate::station_link::StationLink;

/// Refus du studio local quand l'antenne ne tourne pas sur le serveur (aucun verrou à prendre).
pub const NOT_HOSTED_REFUSAL: &str =
    "l'antenne de cette station ne tourne pas sur le serveur : elle démarre depuis l'administration (Stations)";
const HOLDS_AIR_REFUSAL: &str = "Ce poste tient l'antenne en studio local : rendez d'abord la main au serveur.";
const NO_OUTPUT_REFUSAL: &str = "Ce poste n'a pas de sortie audio configuree";

/// Laissé au moteur local après le début d'un fondu, avant son arrêt.
const AFTER_FADE: TimeSpan = TimeSpan::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    Connected,
    Degraded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientAirMode {
    Remote,
    StudioLocal,
}

#[derive(Clone)]
pub struct ClientSessionOptions {
    pub client_id: String,
    pub client_name: String,
    pub station_id: i32,
    pub cache_directory: PathBuf,
    pub offline_queue_file: PathBuf,
    pub cache_bytes: i64,
    pub prefetch_count: usize,
    pub heartbeat: Duration,
    pub path_mapping: Option<PathMapping>,
    /// Réglages imposés à l'automation du studio local, fuseau compris ; `None` = ceux du poste, à l'heure de `time_zone`.
    pub automation: Option<AutomationOptions>,
    /// Fuseau de l'heure locale pour la rétention des lignes jouées, les notes et les incidents du studio local ; `None` = celui du poste (le studio est chez la station).
    pub time_zone: Option<TimeZone>,
}

impl ClientSessionOptions {
    pub fn new(
        client_id: impl Into<String>,
        client_name: impl Into<String>,
        station_id: i32,
        cache_directory: impl Into<PathBuf>,
        offline_queue_file: impl Into<PathBuf>,
    ) -> Self {
        ClientSessionOptions {
            client_id: client_id.into(),
            client_name: client_name.into(),
            station_id,
            cache_directory: cache_directory.into(),
            offline_queue_file: offline_queue_file.into(),
            cache_bytes: 2 * 1024 * 1024 * 1024,
            prefetch_count: 5,
            heartbeat: Duration::from_secs(1),
            path_mapping: None,
            automation: None,
            time_zone: None,
        }
    }
}

/// Sortie son du studio local.
#[derive(Clone)]
pub struct AirOutput {
    pub audio: Arc<AudioEngine>,
    pub bus: Arc<MixBus>,
    /// Bus par player ; vide = tous sur `bus`.
    pub player_buses: Vec<Arc<MixBus>>,
}

/// Session d'un poste client sur UNE antenne (une session = une antenne, par conception).
///
/// - Télécommande (défaut) : suit l'état serveur par heartbeat, ne produit aucun son à l'antenne.
/// - Studio local : prend le verrou, joue depuis sa carte son via un [`AutomationEngine`] local, journalise l'as-run localement puis le pousse au serveur ; en cas de perte du lien, continue
///   sur le cache.
///
/// Changer d'antenne = fermer la session (refusé si le poste tient l'antenne : [`can_close`](Self::can_close)).
///
/// Les événements sont levés sur le thread de l'appel ou du heartbeat, hors de tout verrou. Lâcher la valeur arrête la session et l'automation locale (attente bornée) ;
/// [`close`](Self::close) attend aussi le heartbeat.
pub struct ClientSession {
    core: Arc<Core>,
    pushed: Option<Subscription>,
    heartbeat: Mutex<Option<Task<()>>>,
}

struct Core {
    link: Arc<dyn StationLink>,
    options: ClientSessionOptions,
    time_zone: TimeZone,
    output: Option<AirOutput>,
    clock: Arc<dyn Clock>,
    cache: LocalMediaCache,
    offline_queue: OfflineAsRunQueue,
    mirror: Playlist,
    state: Mutex<State>,
    link_changed: Event<LinkState>,
    air_mode_changed: Event<ClientAirMode>,
    notice: Event<str>,
    air_not_hosted: Event<ApiError>,
    me: Weak<Core>,
}

struct State {
    link: LinkState,
    air_mode: ClientAirMode,
    /// Bail de l'antenne, dès que le serveur l'accorde.
    token: Option<Uuid>,
    engine: Option<Arc<AutomationEngine>>,
    server_state: Option<Arc<StationStateDto>>,
    last_contact_utc: DateTime,
    consecutive_failures: u32,
    link_suspended: bool,
    air_absent: bool,
    next_server_call_utc: DateTime,
    unauthorized_streak: u32,
    next_prune_utc: DateTime,
}

impl State {
    fn holds_air(&self) -> bool {
        self.air_mode == ClientAirMode::StudioLocal && self.token.is_some()
    }
}

impl fmt::Debug for ClientSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ClientSession({})", self.core.options.client_id)
    }
}

impl ClientSession {
    /// Crée le dossier du cache et celui de la file d'attente. `output` : `None` pour un poste sans sortie son, qui reste en télécommande.
    pub fn new(link: Arc<dyn StationLink>, options: ClientSessionOptions, output: Option<AirOutput>) -> Result<Self> {
        Self::with_clock(link, options, output, Arc::new(SystemClock))
    }

    pub fn with_clock(
        link: Arc<dyn StationLink>,
        options: ClientSessionOptions,
        output: Option<AirOutput>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        let cache = LocalMediaCache::new(&options.cache_directory, options.cache_bytes)?;
        let offline_queue = OfflineAsRunQueue::new(&options.offline_queue_file)?;
        let core = Arc::new_cyclic(|me| Core {
            link,
            time_zone: options.time_zone.unwrap_or_else(local_time_zone),
            options,
            output,
            clock,
            cache,
            offline_queue,
            mirror: Playlist::new(),
            state: Mutex::new(State {
                link: LinkState::Connected,
                air_mode: ClientAirMode::Remote,
                token: None,
                engine: None,
                server_state: None,
                last_contact_utc: DateTime::MIN,
                consecutive_failures: 0,
                link_suspended: false,
                air_absent: false,
                next_server_call_utc: DateTime::MIN,
                unauthorized_streak: 0,
                next_prune_utc: DateTime::MIN,
            }),
            link_changed: Event::new(),
            air_mode_changed: Event::new(),
            notice: Event::new(),
            air_not_hosted: Event::new(),
            me: me.clone(),
        });
        // État poussé par le WebSocket (4 Hz) : il tient le miroir à jour, le heartbeat ne relit plus l'état complet tant que le WebSocket vit.
        let me = core.me.clone();
        let pushed = core.link.state_received().map(|event| {
            event.subscribe(move |state| {
                if let Some(core) = me.upgrade().filter(|c| !lock(&c.state).link_suspended) {
                    core.apply_server_state(state.clone());
                }
            })
        });
        Ok(ClientSession {
            core,
            pushed,
            heartbeat: Mutex::default(),
        })
    }

    pub fn client_id(&self) -> &str {
        &self.core.options.client_id
    }

    pub fn cache(&self) -> &LocalMediaCache {
        &self.core.cache
    }

    pub fn offline_queue(&self) -> &OfflineAsRunQueue {
        &self.core.offline_queue
    }

    /// Playlist telle que vue du serveur (télécommande) ; en studio local, voir [`local_engine`](Self::local_engine).
    pub fn mirror(&self) -> &Playlist {
        &self.core.mirror
    }

    /// Automation du studio local ; elle reste, arrêtée, après le rendu de l'antenne.
    pub fn local_engine(&self) -> Option<Arc<AutomationEngine>> {
        lock(&self.core.state).engine.clone()
    }

    pub fn link(&self) -> LinkState {
        lock(&self.core.state).link
    }

    pub fn air_mode(&self) -> ClientAirMode {
        lock(&self.core.state).air_mode
    }

    pub fn holds_air(&self) -> bool {
        lock(&self.core.state).holds_air()
    }

    pub fn server_state(&self) -> Option<Arc<StationStateDto>> {
        lock(&self.core.state).server_state.clone()
    }

    pub fn last_contact_utc(&self) -> DateTime {
        lock(&self.core.state).last_contact_utc
    }

    /// Session expirée : plus aucune requête vers le serveur (heartbeat, état, as-run) ; le studio local continue de jouer.
    pub fn is_server_link_suspended(&self) -> bool {
        lock(&self.core.state).link_suspended
    }

    pub fn link_changed(&self) -> &Event<LinkState> {
        &self.core.link_changed
    }

    pub fn air_mode_changed(&self) -> &Event<ClientAirMode> {
        &self.core.air_mode_changed
    }

    /// Phrase à montrer à l'opérateur.
    pub fn notice(&self) -> &Event<str> {
        &self.core.notice
    }

    /// L'antenne de la station ne tourne pas sur le serveur (contrat 1.15 : 404 « station_not_hosted » sur l'état, le heartbeat, le verrou ou l'as-run). Le serveur a répondu : le lien reste
    /// [`LinkState::Connected`], et la session n'interroge plus l'antenne jusqu'à [`resume_air`](Self::resume_air) (aucune requête refusée par seconde). Levé une fois par passage.
    pub fn air_not_hosted(&self) -> &Event<ApiError> {
        &self.core.air_not_hosted
    }

    /// L'antenne ne tourne pas sur le serveur : heartbeat, état et as-run sont en pause.
    pub fn is_air_not_hosted(&self) -> bool {
        lock(&self.core.state).air_absent
    }

    /// L'antenne tourne de nouveau sur le serveur (suivi de l'hébergement) : le heartbeat repart au tic suivant et relit l'état tant que le WebSocket ne le pousse pas encore.
    pub fn resume_air(&self) {
        let mut state = lock(&self.core.state);
        if std::mem::take(&mut state.air_absent) {
            state.next_server_call_utc = DateTime::MIN;
            tracing::info!("Antenne de nouveau sur le serveur : heartbeat repris");
        }
    }

    /// Premier état puis heartbeat. Le heartbeat démarre même si le serveur ne répond pas encore (redémarrage du serveur, pod en cours de relance) : il relit l'état dès que le lien revient ;
    /// l'erreur du premier essai est rendue à l'appelant. Une antenne qui ne tourne pas sur le serveur (contrat 1.15) n'est pas une erreur : la session le note
    /// ([`air_not_hosted`](Self::air_not_hosted)) et attend [`resume_air`](Self::resume_air).
    pub async fn start(&self) -> Result<()> {
        let _always = StartHeartbeat(self);
        match self.core.refresh().await {
            Err(Error::Api(e)) if e.is_station_not_hosted() => {
                self.core.mark_air_not_hosted(&e);
                Ok(())
            }
            first => first,
        }
    }

    /// Passe en studio local : prend le verrou, démarre l'automation locale à l'heure courante avec fondu. Un échec ou un abandon après l'accord du serveur rend le verrou aussitôt.
    pub async fn take_air(&self, force: bool) -> Result<LockResult> {
        self.core.take_air(force).await
    }

    /// Rend l'antenne au serveur : fondu local, libération du verrou. Serveur injoignable : le poste s'arrête quand même, le bail expirera.
    pub async fn release_air(&self) {
        self.core.release_air().await;
    }

    /// Fermeture de session (changement d'antenne) : refusée, avec sa raison, si le poste tient l'antenne.
    pub fn can_close(&self) -> std::result::Result<(), &'static str> {
        if self.holds_air() { Err(HOLDS_AIR_REFUSAL) } else { Ok(()) }
    }

    /// Session expirée (jeton refusé et non renouvelable, ADR-0016) : le heartbeat, la relecture de l'état et l'envoi des as-run s'arrêtent, plus aucune requête ne part ; en studio local
    /// l'automation du poste continue de jouer (le serveur reprendra à la fin du bail).
    pub fn suspend_server_link(&self) {
        self.core.suspend_server_link();
    }

    /// Reconnexion réussie : le heartbeat repart au tic suivant.
    pub fn resume_server_link(&self) {
        let mut state = lock(&self.core.state);
        state.unauthorized_streak = 0;
        state.next_server_call_utc = DateTime::MIN;
        state.link_suspended = false;
    }

    /// Studio local : retire de la playlist locale les lignes jouées des heures précédentes (début de l'heure locale en cours dans le fuseau des options) et borne les lignes jouées gardées
    /// dans l'heure. Rien en télécommande (le serveur tient sa playlist). `now_utc` : `None` = l'heure de la session.
    pub fn prune_played(&self, now_utc: Option<DateTime>) -> usize {
        self.core.prune_played(now_utc.unwrap_or_else(|| self.core.clock.utc_now()))
    }

    /// Arrête le heartbeat, puis l'automation locale.
    pub async fn close(&self) {
        self.detach();
        let heartbeat = lock(&self.heartbeat).take();
        if let Some(heartbeat) = heartbeat {
            heartbeat.cancel();
            let _cancelled = heartbeat.join().await;
        }
        let engine = lock(&self.core.state).engine.take();
        if let Some(engine) = engine {
            blocking(move || engine.stop()).await;
        }
    }

    fn detach(&self) {
        if let (Some(event), Some(id)) = (self.core.link.state_received(), self.pushed) {
            event.unsubscribe(id);
        }
    }
}

impl Drop for ClientSession {
    fn drop(&mut self) {
        self.detach();
        if let Some(heartbeat) = lock(&self.heartbeat).take() {
            heartbeat.cancel();
        }
        let engine = lock(&self.core.state).engine.take();
        if let Some(engine) = engine {
            engine.stop();
        }
    }
}

/// Le heartbeat démarre quoi que devienne le premier essai : réponse, erreur, ou appel abandonné.
struct StartHeartbeat<'a>(&'a ClientSession);

impl Drop for StartHeartbeat<'_> {
    fn drop(&mut self) {
        let mut heartbeat = lock(&self.0.heartbeat);
        if heartbeat.is_none() {
            let core = self.0.core.clone();
            *heartbeat = Some(spawn(async move { core.heartbeat_loop().await }));
        }
    }
}

/// Verrou accordé, studio local pas encore à l'antenne : si la prise échoue ou est abandonnée, le verrou est rendu tout de suite, sans quoi l'antenne resterait muette jusqu'à la fin du bail.
struct GrantedLock<'a> {
    core: &'a Core,
    token: Uuid,
    on_air: bool,
}

impl Drop for GrantedLock<'_> {
    fn drop(&mut self) {
        let Some(core) = self.core.me.upgrade().filter(|_| !self.on_air) else {
            return;
        };
        let token = self.token;
        {
            let mut state = lock(&core.state);
            if state.token == Some(token) {
                state.token = None;
            }
        }
        spawn(async move {
            if let Err(e) = core.link.release_control(&core.options.client_id, token).await {
                tracing::warn!("Prise d'antenne abandonnée, verrou non rendu ({e}) ; le bail expirera");
            }
        });
    }
}

impl Core {
    /// Note l'antenne absente du serveur (404 « station_not_hosted »).
    fn mark_air_not_hosted(&self, refusal: &ApiError) {
        let first = {
            let mut state = lock(&self.state);
            state.last_contact_utc = self.clock.utc_now();
            state.consecutive_failures = 0;
            !std::mem::replace(&mut state.air_absent, true)
        };
        self.set_link(LinkState::Connected);
        if first {
            tracing::info!("Antenne absente du serveur : {refusal}");
            self.air_not_hosted.raise(refusal);
        }
    }

    // ------------------------------------------------------------------ prise / rendu d'antenne

    async fn take_air(&self, force: bool) -> Result<LockResult> {
        let refused = |lock: AirLockDto, why: &str| {
            Ok(LockResult {
                granted: false,
                lock,
                token: None,
                message: Some(why.to_owned()),
            })
        };
        let (station_id, client_id) = (self.options.station_id, &self.options.client_id);
        let Some(output) = self.output.clone() else {
            let known = lock(&self.state).server_state.as_ref().map(|s| s.lock.clone());
            return refused(known.unwrap_or_else(|| AirLockDto::free(station_id)), NO_OUTPUT_REFUSAL);
        };
        // Antenne absente du serveur (contrat 1.15) : pas de verrou à prendre, le poste reste en télécommande.
        if lock(&self.state).air_absent {
            return refused(AirLockDto::free(station_id), NOT_HOSTED_REFUSAL);
        }
        let result = match self.link.request_control(client_id, &self.options.client_name, force).await {
            Err(Error::Api(e)) if e.is_station_not_hosted() => {
                self.mark_air_not_hosted(&e);
                return refused(AirLockDto::free(station_id), NOT_HOSTED_REFUSAL);
            }
            answer => answer?,
        };
        if !result.granted {
            self.notice.raise(result.message.as_deref().unwrap_or("Antenne refusee"));
            return Ok(result);
        }
        let mut granted = result.token.map(|token| GrantedLock {
            core: self,
            token,
            on_air: false,
        });
        let known = {
            let mut state = lock(&self.state);
            state.token = result.token;
            state.last_contact_utc = self.clock.utc_now();
            state.server_state.clone()
        };

        // Playlist locale = copie de l'état serveur, chemins traduits, premiers éléments mis en cache.
        let server = match known {
            Some(server) => server,
            None => Arc::new(self.link.get_state().await?),
        };
        let mut entries: Vec<PlaylistEntry> = server.playlist.iter().map(playlist_dto_mapping::from_dto).collect();
        if let Some(mapping) = &self.options.path_mapping {
            for entry in &mut entries {
                entry.file_path = mapping.map(&entry.file_path);
                // Voix posée pendant la ligne (contrat 1.6) : son fichier suit la même traduction de chemin et le même cache que la ligne.
                if let Some(overlay) = &mut entry.overlay {
                    overlay.file_path = mapping.map(&overlay.file_path);
                }
            }
        }
        let pending = || entries.iter().filter(|e| e.is_pending());
        let files = pending().map(|e| e.file_path.clone());
        let voices = pending().filter_map(|e| Some(e.overlay.as_ref()?.file_path.clone()));
        let wanted: Vec<String> = files.chain(voices).take(self.options.prefetch_count).collect();
        self.cache.prefetch(wanted, self.options.prefetch_count).await;
        for entry in entries.iter_mut().filter(|e| e.is_pending()) {
            self.use_cached(&mut entry.file_path);
            if let Some(overlay) = &mut entry.overlay {
                self.use_cached(&mut overlay.file_path);
            }
        }
        let playlist = Arc::new(Playlist::new());
        playlist.mutate(|list| list.extend(entries.into_iter().map(Into::into)));

        let previous = lock(&self.state).engine.take();
        let mode = PlayoutMode::from_value(server.mode);
        let engine = self.local_engine(&output, playlist, mode, previous).await?;
        lock(&self.state).engine = Some(engine);
        if let Some(granted) = &mut granted {
            granted.on_air = true;
        }
        self.set_air_mode(ClientAirMode::StudioLocal);
        self.notice.raise("Antenne prise : studio local");
        Ok(result)
    }

    fn use_cached(&self, path: &mut String) {
        if self.cache.is_cached(path) {
            *path = self.cache.local_path_for(path).to_string_lossy().into_owned();
        }
    }

    /// Automation locale lancée à l'heure courante ; la précédente rend ses players d'abord. Hors des threads du réseau : le moteur attend ses threads à l'arrêt.
    async fn local_engine(
        &self,
        output: &AirOutput,
        playlist: Arc<Playlist>,
        mode: PlayoutMode,
        previous: Option<Arc<AutomationEngine>>,
    ) -> Result<Arc<AutomationEngine>> {
        let output = output.clone();
        let clock = self.clock.clone();
        let mut options = self.options.automation.clone().unwrap_or_else(|| AutomationOptions {
            time_zone: self.time_zone,
            ..AutomationOptions::default()
        });
        if !output.player_buses.is_empty() {
            options.player_buses.clone_from(&output.player_buses);
        }
        let (entries, overlays) = (self.me.clone(), self.me.clone());
        let started = blocking(move || {
            if let Some(previous) = previous {
                previous.stop();
            }
            let engine = AutomationEngine::new(output.audio, output.bus, playlist, clock, options);
            engine.set_mode(mode);
            engine.entry_event().subscribe(move |e| {
                if let Some(core) = entries.upgrade() {
                    core.on_entry_event(e);
                }
            });
            engine.overlay_event().subscribe(move |e| {
                if let Some(core) = overlays.upgrade() {
                    core.on_overlay_event(e);
                }
            });
            engine.start()?;
            engine.resume_at_current_time(Some(TimeSpan::from_secs(1)), false);
            Ok(Arc::new(engine))
        });
        started.await
    }

    async fn release_air(&self) {
        let token = {
            let state = lock(&self.state);
            if !state.holds_air() {
                return;
            }
            state.token
        };
        let Some(token) = token else { return };
        if let Err(e) = self.link.release_control(&self.options.client_id, token).await {
            tracing::warn!("Rendu d'antenne : serveur injoignable ({e}) ; le bail expirera");
        }
        self.leave_air(TimeSpan::from_secs(2));
        self.notice.raise("Antenne rendue au serveur");
    }

    /// Retour en télécommande : fondu, puis arrêt de CE moteur (l'antenne a pu être reprise entre-temps, avec un autre).
    fn leave_air(&self, fade: TimeSpan) {
        let engine = {
            let mut state = lock(&self.state);
            state.token = None;
            state.engine.clone()
        };
        if let Some(engine) = engine {
            engine.fade_current(Some(fade));
            let engine = Arc::downgrade(&engine);
            spawn(async move {
                sleep((fade + AFTER_FADE).to_duration()).await;
                if let Some(engine) = engine.upgrade() {
                    blocking(move || engine.stop()).await;
                }
            });
        }
        self.set_air_mode(ClientAirMode::Remote);
    }

    // ------------------------------------------------------------------ heartbeat / reconnexion

    fn suspend_server_link(&self) {
        if !std::mem::replace(&mut lock(&self.state).link_suspended, true) {
            tracing::warn!("Session expiree : heartbeat et relecture de l'etat arretes jusqu'a la reconnexion");
        }
    }

    async fn heartbeat_loop(&self) {
        loop {
            sleep(self.options.heartbeat).await;
            let now = self.clock.utc_now();
            let (prune, call) = {
                let mut state = lock(&self.state);
                // Rétention des lignes jouées de la playlist locale (même règle que le serveur, ADR-0008), une fois par minute, même sans lien.
                let prune = state.holds_air() && now >= state.next_prune_utc;
                if prune {
                    state.next_prune_utc = now.plus(playlist_retention::PERIOD);
                }
                // Session expirée : plus rien vers le serveur ; 401 isolé : recul (jamais une requête refusée par seconde) ; antenne absente du serveur : rien vers l'antenne jusqu'à
                // `resume_air` (le suivi de l'hébergement interroge la liste des stations à son rythme).
                (
                    prune,
                    !state.link_suspended && !state.air_absent && now >= state.next_server_call_utc,
                )
            };
            if prune {
                self.prune_played(now);
            }
            if !call {
                continue;
            }
            match self.beat().await {
                Ok(()) => {}
                // Le serveur répond, l'antenne n'y tourne pas (station arrêtée, en démarrage…) : un état de la station, pas une panne.
                Err(Error::Api(e)) if e.is_station_not_hosted() => {
                    lock(&self.state).unauthorized_streak = 0;
                    self.mark_air_not_hosted(&e);
                }
                Err(Error::Api(e)) if e.is_unauthorized() => {
                    self.set_link(LinkState::Degraded);
                    if e.is_session_expired {
                        self.suspend_server_link();
                        continue;
                    }
                    // Jeton refusé sans expiration déclarée (renouvellement momentanément impossible) : 2 s, 4 s ... 60 s entre deux essais.
                    let mut state = lock(&self.state);
                    let backoff = 60.min(2 << state.unauthorized_streak.min(5));
                    state.unauthorized_streak += 1;
                    state.next_server_call_utc = self.clock.utc_now().plus(TimeSpan::from_secs(backoff));
                    tracing::warn!("Heartbeat refuse ({e}) : nouvel essai dans {backoff} s");
                }
                Err(e) => {
                    let first = {
                        let mut state = lock(&self.state);
                        state.consecutive_failures = state.consecutive_failures.saturating_add(1);
                        state.consecutive_failures == 1
                    };
                    if first {
                        tracing::warn!("Lien serveur perdu : {e}");
                    }
                    self.set_link(LinkState::Degraded);
                }
            }
        }
    }

    async fn beat(&self) -> Result<()> {
        let token = lock(&self.state).token;
        let request = HeartbeatRequest {
            station_id: self.options.station_id,
            client_id: self.options.client_id.clone(),
            client_name: self.options.client_name.clone(),
            // Dès l'accord du serveur, avant même le premier son : le bail (5 s) tient pendant la mise en cache des premiers éléments.
            holds_air: token.is_some(),
            lock_token: token,
            contract_major: contract_version::MAJOR,
        };
        let answer = self.link.heartbeat(&request).await?;
        {
            let mut state = lock(&self.state);
            state.last_contact_utc = self.clock.utc_now();
            state.consecutive_failures = 0;
        }
        if !answer.accepted {
            self.notice.raise(answer.message.as_deref().unwrap_or("Connexion refusee"));
            self.set_link(LinkState::Degraded);
            return Ok(());
        }
        self.set_link(LinkState::Connected);
        // Le bail du heartbeat envoyé : une prise d'antenne faite pendant l'aller-retour n'est pas concernée.
        let lost = {
            let state = lock(&self.state);
            state.holds_air() && state.token == token && !answer.lease_renewed
        };
        if lost {
            // Le serveur (ou un admin) a repris l'antenne : on arrête de diffuser localement.
            self.notice.raise(&format!(
                "L'antenne a ete reprise par {}",
                answer.lock.holder_name.as_deref().unwrap_or("le serveur")
            ));
            self.leave_air(TimeSpan::from_millis(1500));
        }
        self.flush_offline().await?;
        // Télécommande : l'état complet n'est relu que si le WebSocket ne le pousse pas (coupé, ou lien sans WebSocket).
        let stale = {
            let state = lock(&self.state);
            state.air_mode == ClientAirMode::Remote && (!self.link.pushes_state() || state.server_state.is_none())
        };
        if stale {
            self.refresh().await?;
        }
        lock(&self.state).unauthorized_streak = 0;
        Ok(())
    }

    fn prune_played(&self, now_utc: DateTime) -> usize {
        let engine = {
            let state = lock(&self.state);
            state.engine.clone().filter(|_| state.holds_air())
        };
        let Some(engine) = engine else { return 0 };
        let removed = playlist_retention::apply_now(engine.playlist(), now_utc, self.time_zone, playlist_retention::DEFAULT_MAX_PLAYED);
        if removed > 0 {
            tracing::info!("Playlist : {removed} élément(s) joué(s) retiré(s)");
        }
        removed
    }

    async fn refresh(&self) -> Result<()> {
        let state = self.link.get_state().await?;
        self.apply_server_state(Arc::new(state));
        self.set_link(LinkState::Connected);
        Ok(())
    }

    fn apply_server_state(&self, server: Arc<StationStateDto>) {
        let entries: Vec<_> = server.playlist.iter().map(|d| playlist_dto_mapping::from_dto(d).into()).collect();
        {
            let mut state = lock(&self.state);
            state.server_state = Some(server);
            state.last_contact_utc = self.clock.utc_now();
        }
        self.mirror.mutate(|list| *list = entries);
    }

    async fn flush_offline(&self) -> Result<()> {
        let pending = self.offline_queue.pending()?;
        if pending.is_empty() {
            return Ok(());
        }
        self.link.push_as_run(&pending).await?;
        let keys: Vec<&str> = pending.iter().map(|p| p.client_key.as_str()).collect();
        self.offline_queue.ack(&keys)?;
        tracing::info!("As-run differe pousse : {} entree(s)", pending.len());
        Ok(())
    }

    fn on_entry_event(&self, e: &EntryEvent) {
        if !matches!(e.kind, EntryEventKind::Ended | EntryEventKind::Cut) || !lock(&self.state).holds_air() {
            return;
        }
        let (entry, options) = (&e.entry, &self.options);
        self.enqueue(&AsRunDto {
            client_key: format!(
                "{}:{}:{}",
                options.client_id,
                entry.id,
                entry.started_at_utc.map_or(0, |d| d.ticks())
            ),
            media_item_id: entry.media_item_id,
            playlist_entry_id: Some(entry.id),
            kind: entry.kind,
            title: entry.title.clone(),
            artist: entry.artist.clone(),
            started_at_utc: entry.started_at_utc.unwrap_or(e.at_utc),
            ended_at_utc: Some(e.at_utc),
            played_ms: e.played.total_milliseconds() as i32,
            source: "client".to_owned(),
            holder_name: options.client_name.clone(),
            note: (e.kind == EntryEventKind::Cut).then(|| "coupe".to_owned()),
            ..AsRunDto::default()
        });
    }

    /// Voix posée pendant une ligne (complément ADR-0014 du 2026-10-01) : une ligne d'historique Voicetrack rattachée à l'hôte, en différé.
    fn on_overlay_event(&self, e: &OverlayEvent) {
        if matches!(e.kind, EntryEventKind::Ended | EntryEventKind::Cut) && lock(&self.state).holds_air() {
            self.enqueue(&e.to_as_run(&self.options.client_id, "client", &self.options.client_name));
        }
    }

    fn enqueue(&self, item: &AsRunDto) {
        if let Err(e) = self.offline_queue.enqueue(item) {
            tracing::error!("As-run non noté ({}) : {e}", item.client_key);
        }
    }

    fn set_link(&self, link: LinkState) {
        if std::mem::replace(&mut lock(&self.state).link, link) != link {
            self.link_changed.raise(&link);
        }
    }

    fn set_air_mode(&self, mode: ClientAirMode) {
        if std::mem::replace(&mut lock(&self.state).air_mode, mode) != mode {
            self.air_mode_changed.raise(&mode);
        }
    }
}

/// Fuseau du poste (`TimeZoneInfo.Local`) ; UTC s'il n'est pas dans la base IANA.
fn local_time_zone() -> TimeZone {
    let named = std::env::var("TZ").ok().filter(|tz| cfg!(unix) && !tz.is_empty());
    let name = named
        .map(|tz| tz.trim_start_matches(':').to_owned())
        .or_else(|| iana_time_zone::get_timezone().ok());
    let zone = name.as_deref().and_then(|n| n.parse().ok());
    zone.unwrap_or_else(|| {
        tracing::warn!("Fuseau du poste inconnu ({}) : UTC", name.as_deref().unwrap_or("aucun"));
        TimeZone::UTC
    })
}
