use std::collections::{HashMap, HashSet};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use futures_util::FutureExt;
use radio_audio::{AudioEngine, MixBus, TimeSpan};
use radio_automation::{
    AutomationEngine, AutomationIncident, AutomationOptions, Clock, DateTimeSpans, EntryEvent, EntryEventKind, EntryStatus, Event,
    OverlayEvent, PlayoutMode, playlist_dto_mapping, playlist_retention,
};
use radio_contracts::{
    AirLockDto, AsRunDto, DateTime, DateTimeKind, HeartbeatRequest, HeartbeatResponse, IncidentDto, LockHolderKind, LockResult,
    StationStateDto, TimeZone, contract_version, text,
};
use radio_server_data::{AsRunEntry, DbError, IncidentRow, MediaItem, RadioDb, RadioDbContext, list, params};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;
use uuid::Uuid;

use crate::air_lock_service::{AirLockService, LockRequest};
use crate::durable_writer::DurableWriter;
use crate::error::{CoreError, Result};
use crate::playlist_store::PlaylistStore;
use crate::support::{lock, spawn_blocking};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServerAirState {
    Stopped = 0,
    Standby = 1,
    OnAir = 2,
}

impl std::fmt::Display for ServerAirState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

#[derive(Clone)]
pub struct StationPlayoutOptions {
    pub server_id: String,
    pub server_name: String,
    /// Bail du serveur. Le verrou se relit a chaque tour de l'arbitre, le bail ne s'ecrit qu'au tiers de sa duree : deux renouvellements peuvent se perdre avant
    /// son expiration.
    pub server_lease: Duration,
    pub client_lease: Duration,
    pub check_interval: Duration,
    pub handover_fade: Duration,
    /// Son fuseau est remplace par celui de la station.
    pub automation: AutomationOptions,
    /// Fuseau de la station : heure locale en cours pour la retention des lignes jouees, heures des notes et incidents de l'automation (« saute : heure fixe 21:00 »).
    pub time_zone: TimeZone,
    pub played_retention: usize,
    /// Le flux de secours couvre la station, pouvait prendre le relais et tourne (ADR-0051, lu au demarrage de la station) : pendant un arret de ce serveur, sans
    /// studio au verrou, la suite a continue sur lui. Au redemarrage, si la ligne interrompue ne reprend pas, l'antenne reprend la ou en est la suite, sans rejouer ce
    /// que le secours a diffuse (complement du 2026-11-08).
    pub secours_covers: bool,
}

impl Default for StationPlayoutOptions {
    fn default() -> Self {
        StationPlayoutOptions {
            server_id: "server".to_owned(),
            server_name: "Serveur".to_owned(),
            server_lease: Duration::from_secs(10),
            client_lease: Duration::from_secs(5),
            check_interval: Duration::from_secs(1),
            handover_fade: Duration::from_millis(1500),
            automation: AutomationOptions::default(),
            time_zone: TimeZone::UTC,
            played_retention: playlist_retention::DEFAULT_MAX_PLAYED,
            secours_covers: false,
        }
    }
}

/// Auditeurs connectes a l'instant ; `None` = inconnu.
pub type ListenerCount = Arc<dyn Fn() -> Option<i32> + Send + Sync>;

/// Tient l'antenne d'une station cote serveur. Arbitre du verrou :
///  - personne ne tient l'antenne, ou bail expire : le serveur prend le verrou et reprend a l'heure courante (fondu) ;
///  - un client tient l'antenne (studio local) : veille chaude, playlist suivie, players prets, rien a l'antenne ;
///  - le serveur tient l'antenne : renouvellement du bail, automation AUTO.
///
/// La perte de la base ne coupe jamais l'antenne : le verrou n'est pas relache, l'automation continue sur la playlist en memoire, les ecritures sont rejouees au
/// retour ([`DurableWriter`]). C'est aussi le backend des appels client (heartbeat, prise / rendu d'antenne, as-run) que l'API expose.
///
/// Cree arrete, sur une playlist vide : s'abonner, puis [`start`](Self::start). [`prepare_shutdown`](Self::prepare_shutdown) puis [`dispose`](Self::dispose) a la
/// fin ; le [`DurableWriter`] se ferme apres. Un abonne est appele sur le thread de l'antenne : il ne doit jamais attendre.
pub struct StationPlayoutService {
    station_id: i32,
    station_code: String,
    db: RadioDb,
    clock: Arc<dyn Clock>,
    options: StationPlayoutOptions,
    locks: AirLockService,
    writer: Arc<DurableWriter>,
    store: Arc<PlaylistStore>,
    engine: Arc<AutomationEngine>,
    state: AtomicU8,
    lease: Mutex<Lease>,
    handover: Mutex<Handover>,
    listener_count: Mutex<Option<ListenerCount>>,
    listeners_at_start: Mutex<HashMap<i64, Option<i32>>>,
    state_changed: Event<ServerAirState>,
    incident_raised: Event<IncidentDto>,
    stop: CancellationToken,
    arbiter: Mutex<Option<JoinHandle<()>>>,
}

/// Ce que le service sait du verrou.
struct Lease {
    known: AirLockDto,
    token: Option<Uuid>,
    renewed_utc: DateTime,
    client_seen_utc: DateTime,
}

/// Passage d'antenne : pris le temps de changer d'etat et d'envoyer l'ordre au moteur, pour que l'arbitre et un studio ne se croisent pas.
struct Handover {
    /// Prises d'antenne par un studio. L'arbitre abandonne son tour s'il y en a eu une depuis sa lecture du verrou.
    taken: u64,
    /// Premiere prise d'antenne du processus : reprise apres redemarrage (complement ADR-0008 du 2026-10-03).
    restart_pending: bool,
    /// Dernier signe de vie du processus precedent, lu dans le bail du verrou (arret brutal : il n'a pas pu noter son arret).
    last_alive_utc: Option<DateTime>,
    /// Le processus precedent tenait-il l'antenne ? Faux si un studio (ou un autre serveur) tient le verrou au demarrage : ce que la veille chaude jouait n'etait pas a
    /// l'antenne, sa ligne interrompue n'a pas d'as-run serveur (le studio ecrit le sien).
    previous_held_air: bool,
    /// Le secours a-t-il pu tenir l'antenne pendant l'arret (complement ADR-0051 du 2026-11-08) ? Il se tait seulement quand un studio tient le verrou. Avec une
    /// identite par pod (instanceId: pod), apres un arret brutal le verrou est encore au nom de l'ancien pod : un serveur, pas un studio, le secours a joue.
    no_studio_at_stop: bool,
}

impl StationPlayoutService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        station_id: i32,
        station_code: &str,
        db: &RadioDb,
        audio: Arc<AudioEngine>,
        bus: Arc<MixBus>,
        locks: AirLockService,
        writer: Arc<DurableWriter>,
        clock: Arc<dyn Clock>,
        options: StationPlayoutOptions,
    ) -> Arc<Self> {
        let store = Arc::new(PlaylistStore::new(station_id, db, Arc::clone(&writer)));
        let automation = AutomationOptions {
            time_zone: options.time_zone,
            ..options.automation.clone()
        };
        let engine = AutomationEngine::new(audio, bus, Arc::clone(store.playlist()), Arc::clone(&clock), automation);
        let service = Arc::new(StationPlayoutService {
            station_id,
            station_code: station_code.to_owned(),
            db: db.clone(),
            clock,
            options,
            locks,
            writer,
            store,
            engine: Arc::new(engine),
            state: AtomicU8::new(ServerAirState::Stopped as u8),
            lease: Mutex::new(Lease {
                known: AirLockDto::free(station_id),
                token: None,
                renewed_utc: DateTime::default(),
                client_seen_utc: DateTime::default(),
            }),
            handover: Mutex::new(Handover {
                taken: 0,
                restart_pending: false,
                last_alive_utc: None,
                previous_held_air: true,
                no_studio_at_stop: true,
            }),
            listener_count: Mutex::new(None),
            listeners_at_start: Mutex::default(),
            state_changed: Event::new(),
            incident_raised: Event::new(),
            stop: CancellationToken::new(),
            arbiter: Mutex::new(None),
        });
        // Liens faibles : le moteur appartient au service.
        let engine = &service.engine;
        let on = |weak: &Weak<Self>, act: &dyn Fn(&Self)| {
            if let Some(service) = weak.upgrade() {
                act(&service);
            }
        };
        let weak = Arc::downgrade(&service);
        engine.entry_event().subscribe(move |e| on(&weak, &|s| s.on_entry_event(e)));
        let weak = Arc::downgrade(&service);
        engine.overlay_event().subscribe(move |e| on(&weak, &|s| s.on_overlay_event(e)));
        let weak = Arc::downgrade(&service);
        engine.incident().subscribe(move |i| on(&weak, &|s| s.on_automation_incident(i)));
        service
    }

    pub fn station_id(&self) -> i32 {
        self.station_id
    }

    pub fn station_code(&self) -> &str {
        &self.station_code
    }

    pub fn locks(&self) -> &AirLockService {
        &self.locks
    }

    pub fn writer(&self) -> &Arc<DurableWriter> {
        &self.writer
    }

    pub fn store(&self) -> &Arc<PlaylistStore> {
        &self.store
    }

    pub fn engine(&self) -> &Arc<AutomationEngine> {
        &self.engine
    }

    pub fn time_zone(&self) -> TimeZone {
        self.options.time_zone
    }

    pub fn state(&self) -> ServerAirState {
        match self.state.load(Ordering::Acquire) {
            0 => ServerAirState::Stopped,
            1 => ServerAirState::Standby,
            _ => ServerAirState::OnAir,
        }
    }

    pub fn last_known_lock(&self) -> AirLockDto {
        lock(&self.lease).known.clone()
    }

    pub fn state_changed(&self) -> &Event<ServerAirState> {
        &self.state_changed
    }

    pub fn incident_raised(&self) -> &Event<IncidentDto> {
        &self.incident_raised
    }

    /// Auditeurs connectes a l'instant (ADR-0031), fournis par le sondeur des serveurs de flux.
    pub fn set_listener_count(&self, count: Option<ListenerCount>) {
        *lock(&self.listener_count) = count;
    }

    pub fn listeners_now(&self) -> Option<i32> {
        let count = lock(&self.listener_count).clone();
        count.and_then(|count| count())
    }

    /// Incident emis par un composant tiers (moteur d'actions, detection de silence) : journalise et ecrit en differe.
    pub fn raise_incident(&self, incident: IncidentDto) {
        self.incident_raised.raise(&incident);
        let station_id = self.station_id;
        self.writer.enqueue("incident", move |db| {
            let i = incident.clone();
            Box::pin(async move {
                let mut row = IncidentRow {
                    station_id,
                    at_utc: i.at_utc,
                    kind: i.kind,
                    message: text::truncate(&i.message, 1024).to_owned(),
                    entry_id: i.entry_id,
                    source: i.source,
                    ..Default::default()
                };
                db.add(&mut row).await
            })
        });
    }

    fn incident(&self, at_utc: DateTime, kind: &str, message: String) {
        self.raise_incident(IncidentDto {
            at_utc,
            kind: kind.to_owned(),
            message,
            entry_id: None,
            source: "server".to_owned(),
        });
    }

    /// Charge la playlist, lance le moteur (en AUTO) et l'arbitre. A n'appeler qu'une fois.
    pub async fn start(self: &Arc<Self>) -> Result<()> {
        let playlist = self.store.load().await?;
        let mut secours_note = "";
        {
            // Bail encore a notre nom : le processus precedent ne l'a pas rendu (arret brutal). Il le renouvelait au tiers de sa duree a l'antenne : fin du bail -
            // duree du bail = dernier signe de vie, a ce tiers pres (3 s). Arret propre : verrou rendu, l'arret est note sur la ligne.
            let previous = self.locks.get(self.station_id).await;
            let mut handover = lock(&self.handover);
            handover.restart_pending = true;
            match previous {
                Ok(previous) => {
                    let ours =
                        previous.holder_kind == LockHolderKind::Server && previous.holder_id.as_deref() == Some(&self.options.server_id);
                    handover.previous_held_air = ours || previous.holder_kind == LockHolderKind::None;
                    handover.no_studio_at_stop = previous.holder_kind != LockHolderKind::Client;
                    let until = previous.lease_until_utc.filter(|_| ours);
                    handover.last_alive_utc = until.map(|until| until.with_kind(DateTimeKind::Utc).minus(self.options.server_lease.into()));
                }
                Err(error) => tracing::warn!("Verrou illisible au demarrage : {error}"),
            }
            if self.options.secours_covers && handover.no_studio_at_stop {
                secours_note = ", sinon la suite la ou elle en est (flux de secours)";
            }
        }
        for entry in playlist.snapshot().iter().filter(|e| e.status == EntryStatus::Playing) {
            let started = entry.started_at_utc.map(|t| t.naive().format("%H:%M:%S").to_string());
            tracing::info!(
                "Redemarrage : {entry} etait a l'antenne a l'arret (depart {} UTC) ; repris a sa position a la prise d'antenne si possible{secours_note}",
                started.unwrap_or_default()
            );
        }
        self.engine.start().map_err(|error| CoreError::invalid(error.to_string()))?;
        self.set_state(ServerAirState::Standby);
        let (service, stop, interval) = (Arc::downgrade(self), self.stop.clone(), self.options.check_interval);
        *lock(&self.arbiter) = Some(tokio::spawn(
            async move {
                let turns = async {
                    let mut next_prune = DateTime::default();
                    while let Some(service) = service.upgrade() {
                        // Un abonne en panne ne doit pas arreter l'arbitre.
                        if AssertUnwindSafe(service.turn(&mut next_prune)).catch_unwind().await.is_err() {
                            tracing::error!("Arbitre : panne, il continue");
                        }
                        drop(service);
                        tokio::time::sleep(interval).await;
                    }
                };
                stop.run_until_cancelled(turns).await;
            }
            .in_current_span(),
        ));
        Ok(())
    }

    // ------------------------------------------------------------------
    // Arbitre
    // ------------------------------------------------------------------

    async fn turn(&self, next_prune: &mut DateTime) {
        if let Err(error) = self.arbitrate().await {
            // Base injoignable : on garde l'etat courant. Si nous sommes a l'antenne, nous y restons.
            tracing::warn!("Arbitre : {error}");
            let silence = TimeSpan::from(self.options.client_lease + self.options.check_interval);
            let taken = lock(&self.handover).taken;
            if self.state() == ServerAirState::Standby && self.clock.utc_now().since(lock(&self.lease).client_seen_utc) > silence {
                // Le client ne nous parle plus (heartbeats passent par nous) et la base est muette : on reprend l'antenne.
                self.take_air(taken, "base injoignable et client silencieux");
            }
        }
        // Retention des lignes jouees (une fois par minute, memoire seule : la base suit par le journal differe).
        let now = self.clock.utc_now();
        if now >= *next_prune {
            *next_prune = now.plus(playlist_retention::PERIOD);
            self.prune_played(now);
        }
    }

    /// Retire de la playlist en memoire les lignes jouees des heures precedentes (fin avant le debut de l'heure locale en cours, fuseau de la station) et borne les
    /// lignes jouees gardees dans l'heure a `played_retention`. Jamais la ligne a l'antenne ni une ligne en attente. Les lignes retirees sont effacees de
    /// PlaylistEntries par le magasin (l'as-run garde l'historique), donc pas ressuscitees au prochain demarrage. Rend le nombre retire.
    pub fn prune_played(&self, now_utc: DateTime) -> usize {
        let options = &self.options;
        let n = playlist_retention::apply_now(self.store.playlist(), now_utc, options.time_zone, options.played_retention);
        if n > 0 {
            tracing::info!("Playlist : {n} élément(s) joué(s) retiré(s)");
        }
        n
    }

    async fn arbitrate(&self) -> std::result::Result<(), DbError> {
        let options = &self.options;
        let now = self.clock.utc_now();
        let taken = lock(&self.handover).taken;
        let current = self.locks.get(self.station_id).await?;
        if lock(&self.handover).taken != taken {
            return Ok(()); // un studio vient de prendre l'antenne : cette lecture ne vaut plus rien
        }
        let token = {
            let mut lease = lock(&self.lease);
            lease.known = current.clone();
            lease.token
        };

        if current.is_held_at(now) && current.holder_kind == LockHolderKind::Client {
            lock(&self.lease).client_seen_utc = now;
            if self.state() != ServerAirState::Standby {
                self.go_standby(current.holder_name.as_deref().unwrap_or("client"));
            }
            return Ok(());
        }

        if current.is_held_at(now) && current.holder_id.as_deref() == Some(&options.server_id) {
            match token {
                // Bail laisse par le processus precedent (arret brutal) : meme detenteur, on reprend son jeton au lieu d'echouer au renouvellement chaque seconde
                // jusqu'a l'expiration du bail.
                None => {
                    self.acquire(now).await?;
                }
                Some(token) if now.since(lock(&self.lease).renewed_utc) >= TimeSpan::from(options.server_lease / 3) => {
                    if self
                        .locks
                        .renew(self.station_id, &options.server_id, token, options.server_lease)
                        .await?
                    {
                        lock(&self.lease).renewed_utc = now;
                    } else {
                        tracing::warn!("Renouvellement du bail serveur refuse");
                    }
                }
                Some(_) => {}
            }
            if self.state() != ServerAirState::OnAir {
                self.take_air(taken, "bail serveur retrouve");
            }
            return Ok(());
        }

        // Libre ou expire : on prend.
        let client_lost = current.holder_kind == LockHolderKind::Client;
        let result = self.acquire(now).await?;
        if !result.granted {
            tracing::info!("Verrou non obtenu : {}", result.message.unwrap_or_default());
            return Ok(());
        }
        if self.state() != ServerAirState::OnAir {
            if client_lost {
                let lost_for = now.since(current.lease_until_utc.unwrap_or(now)).total_seconds();
                let message = format!(
                    "Client « {} » perdu (bail expiré depuis {lost_for:.1} s) : le serveur reprend l'antenne",
                    current.holder_name.unwrap_or_default()
                );
                self.incident(now, "reprise", message);
            }
            self.take_air(taken, if client_lost { "client perdu" } else { "antenne libre" });
        }
        Ok(())
    }

    async fn acquire(&self, now: DateTime) -> std::result::Result<LockResult, DbError> {
        let request = LockRequest {
            station_id: self.station_id,
            holder_id: &self.options.server_id,
            holder_name: &self.options.server_name,
            kind: LockHolderKind::Server,
            lease: self.options.server_lease,
            force: false,
        };
        let result = self.locks.try_acquire(&request).await?;
        if result.granted {
            let mut lease = lock(&self.lease);
            lease.token = result.token;
            lease.known = result.lock.clone();
            lease.renewed_utc = now;
        }
        Ok(result)
    }

    /// `taken` : prises d'antenne connues quand la decision a ete prise ; une de plus, et l'antenne est au studio.
    fn take_air(&self, taken: u64, reason: &str) {
        let mut handover = lock(&self.handover);
        if handover.taken != taken {
            return;
        }
        tracing::info!("Serveur a l'antenne ({reason})");
        self.set_state(ServerAirState::OnAir);
        self.engine.set_mode(PlayoutMode::Auto);
        let fade = Some(TimeSpan::from_secs(1));
        if std::mem::take(&mut handover.restart_pending) {
            // Premiere prise d'antenne du processus : la ligne qui etait a l'antenne avant l'arret reprend a sa position (sinon reprise habituelle). Le secours a tenu
            // l'antenne pendant l'arret si la station est couverte (et lui en marche) et si aucun studio ne la tenait (sinon il se tait) : la suite a continue, l'antenne
            // la reprend la ou elle en est (complement ADR-0051 du 2026-11-08).
            let continued = self.options.secours_covers && handover.no_studio_at_stop;
            self.engine.resume_after_restart(handover.last_alive_utc, fade, continued);
        } else {
            // Retour d'un studio (rendu ou perdu) : la veille chaude a suivi la playlist ; ce qu'elle joue continue, rien ne part par-dessus.
            self.engine.resume_at_current_time(fade, true);
        }
    }

    fn go_standby(&self, holder: &str) {
        let _handover = lock(&self.handover);
        tracing::info!("Veille chaude : antenne tenue par {holder}");
        self.set_state(ServerAirState::Standby);
        self.engine.fade_current(Some(self.options.handover_fade.into()));
    }

    fn set_state(&self, state: ServerAirState) {
        if self.state.swap(state as u8, Ordering::AcqRel) != state as u8 {
            self.state_changed.raise(&state);
        }
    }

    // ------------------------------------------------------------------
    // Backend des appels client
    // ------------------------------------------------------------------

    pub async fn heartbeat(&self, request: &HeartbeatRequest) -> Result<HeartbeatResponse> {
        let now = self.clock.utc_now();
        if request.contract_major != contract_version::MAJOR {
            return Ok(HeartbeatResponse {
                accepted: false,
                server_utc: now,
                lock: self.last_known_lock(),
                lease_renewed: false,
                message: Some(format!(
                    "Version de contrat {} incompatible avec {}",
                    request.contract_major,
                    contract_version::MAJOR
                )),
            });
        }
        let mut renewed = false;
        if let Some(token) = request.lock_token.filter(|_| request.holds_air) {
            let lease = self.options.client_lease;
            renewed = self.locks.renew(self.station_id, &request.client_id, token, lease).await?;
            if renewed {
                lock(&self.lease).client_seen_utc = now;
            }
        }
        let known = self.locks.get(self.station_id).await?;
        lock(&self.lease).known = known.clone();
        Ok(HeartbeatResponse {
            accepted: true,
            server_utc: now,
            lock: known,
            lease_renewed: renewed,
            message: (request.holds_air && !renewed).then(|| "Bail non renouvelé : l'antenne a changé de main".to_owned()),
        })
    }

    /// Un client demande l'antenne (studio local). Le serveur passe en veille chaude avec fondu.
    pub async fn request_client_control(&self, client_id: &str, client_name: &str, force: bool) -> Result<LockResult> {
        let request = LockRequest {
            station_id: self.station_id,
            holder_id: client_id,
            holder_name: client_name,
            kind: LockHolderKind::Client,
            lease: self.options.client_lease,
            force,
        };
        let result = self.locks.try_acquire(&request).await?;
        if result.granted {
            let now = self.clock.utc_now();
            {
                let mut handover = lock(&self.handover);
                handover.taken += 1;
                let mut lease = lock(&self.lease);
                lease.client_seen_utc = now;
                lease.known = result.lock.clone();
            }
            let forced = if force { " (prise forcée)" } else { "" };
            self.incident(now, "antenne", format!("Antenne prise par le poste « {client_name} »{forced}"));
            self.go_standby(client_name);
        }
        Ok(result)
    }

    /// Le client rend l'antenne proprement : le serveur reprend a l'heure courante avec fondu.
    pub async fn release_client_control(&self, client_id: &str, token: Uuid) -> Result<bool> {
        let released = self.locks.release(self.station_id, client_id, token).await?;
        if released {
            let message = format!("Antenne rendue par le poste « {client_id} »");
            self.incident(self.clock.utc_now(), "antenne", message);
        }
        Ok(released)
    }

    /// As-run pousse par un client (eventuellement en differe). Deduplique par ClientKey ; rend le nombre de lignes nouvelles.
    pub async fn accept_as_run(&self, items: &[AsRunDto]) -> Result<usize> {
        if items.is_empty() {
            return Ok(0);
        }
        let mut db = self.db.context();
        let keys = list(items.iter().map(|i| i.client_key.as_str()));
        let known = db
            .query::<AsRunEntry>()
            .filter("`StationId` = ? AND `ClientKey` IN ?", params![self.station_id, keys])
            .columns::<String>("`ClientKey`")
            .await?;
        let mut known: HashSet<String> = known.into_iter().collect();
        let new = items.iter().filter(|i| known.insert(i.client_key.clone()));
        let mut rows: Vec<AsRunEntry> = new.map(|i| as_run_row(self.station_id, i)).collect();
        db.add_range(&mut rows).await?;
        Ok(rows.len())
    }

    pub fn get_state(&self) -> StationStateDto {
        let snap = self.engine.snapshot();
        let ms = |span: TimeSpan| span.total_milliseconds() as i32;
        StationStateDto {
            station_id: self.station_id,
            station_code: self.station_code.clone(),
            server_utc: self.clock.utc_now(),
            lock: self.last_known_lock(),
            mode: snap.mode.value(),
            server_on_air: self.state() == ServerAirState::OnAir,
            playlist: snap.entries.iter().map(playlist_dto_mapping::to_dto).collect(),
            current_entry_id: snap.current.as_ref().map(|c| c.id),
            current_remaining_ms: ms(snap.current_remaining),
            current_position_ms: ms(snap.current_position),
            offset_ms: ms(snap.offset_from_schedule),
            conflicts: snap.conflicts.into_iter().map(|c| c.message).collect(),
            is_paused: self.engine.is_paused(),
        }
    }

    // ------------------------------------------------------------------
    // Journal (sur le thread du moteur : une mise en file, jamais une attente)
    // ------------------------------------------------------------------

    fn on_entry_event(&self, e: &EntryEvent) {
        let entry = &e.entry;
        if e.kind == EntryEventKind::Started {
            let listeners = self.listeners_now();
            lock(&self.listeners_at_start).insert(entry.id, listeners);
            return;
        }
        let listeners_start = lock(&self.listeners_at_start).remove(&entry.id).flatten();
        if e.kind == EntryEventKind::Skipped || self.state() != ServerAirState::OnAir {
            return; // en veille chaude, ce que joue le serveur n'est pas a l'antenne
        }
        let interrupted = e.kind == EntryEventKind::Interrupted;
        if interrupted && !lock(&self.handover).previous_held_air {
            return; // interrompue en veille chaude : jamais diffusee par le serveur
        }
        // Une ligne = une diffusion (complement ADR-0008 du 2026-10-03) : une ligne reprise apres redemarrage garde son depart d'origine, donc sa cle, et n'est ecrite
        // qu'a sa fin, duree jouee sans le trou, note « repris après redémarrage (arrêt de 6 s) » ; une ligne interrompue par l'arret et non reprise est ecrite a la
        // reprise (Interrupted), note « interrompu (redémarrage) ».
        let note = match (&e.note, e.kind) {
            (None, EntryEventKind::Cut) => Some("coupé".to_owned()),
            (Some(note), EntryEventKind::Cut) => Some(format!("coupé ; {note}")),
            (note, _) => note.clone(),
        };
        let started_ticks = entry.started_at_utc.map_or(0, DateTime::ticks);
        self.enqueue_as_run(
            AsRunDto {
                client_key: format!("{}:{}:{started_ticks}", self.options.server_id, entry.id),
                media_item_id: entry.media_item_id,
                playlist_entry_id: Some(entry.id),
                kind: entry.kind,
                title: entry.title.clone(),
                artist: entry.artist.clone(),
                started_at_utc: entry.started_at_utc.unwrap_or(e.at_utc),
                ended_at_utc: Some(e.at_utc),
                played_ms: e.played.total_milliseconds() as i32,
                source: "server".to_owned(),
                holder_name: self.options.server_name.clone(),
                note: note.map(|n| text::truncate(&n, 256).to_owned()),
                listeners_start,
                listeners_end: if interrupted { None } else { self.listeners_now() },
            },
            true,
        );
    }

    /// Voix posee pendant une ligne (complement ADR-0014 du 2026-10-01) : une ligne d'as-run Voicetrack a sa fin (ou a sa coupure), rattachee a la ligne hote
    /// (PlaylistEntryId), le voice track en MediaItemId ; cle distincte de celle de l'hote. Rien en veille chaude.
    fn on_overlay_event(&self, e: &OverlayEvent) {
        if matches!(e.kind, EntryEventKind::Ended | EntryEventKind::Cut) && self.state() == ServerAirState::OnAir {
            self.enqueue_as_run(e.to_as_run(&self.options.server_id, "server", &self.options.server_name), false);
        }
    }

    fn on_automation_incident(&self, i: &AutomationIncident) {
        self.raise_incident(IncidentDto {
            at_utc: i.at_utc,
            kind: i.kind.clone(),
            message: i.message.clone(),
            entry_id: i.entry_id,
            source: "server".to_owned(),
        });
    }

    fn enqueue_as_run(&self, dto: AsRunDto, count_play: bool) {
        let (station_id, dto) = (self.station_id, Arc::new(dto));
        self.writer.enqueue(format!("asrun:{}", dto.client_key), move |db| {
            let dto = Arc::clone(&dto);
            Box::pin(async move { write_as_run(db, station_id, &dto, count_play).await })
        });
    }

    // ------------------------------------------------------------------
    // Arret
    // ------------------------------------------------------------------

    /// Arret propre du service (SIGINT / SIGTERM : arret ou mise a jour du conteneur, du pod ou du service) : le moteur s'arrete tout de suite, la ligne a l'antenne
    /// garde sa position exacte et l'instant de l'arret sans etre marquee jouee (complement ADR-0008 du 2026-10-03) ; l'ecriture part par le journal differe dans la
    /// seconde. A appeler avant de fermer les encodeurs : la position notee est celle du dernier son diffuse. Sans cet appel, [`dispose`](Self::dispose) fait la meme
    /// chose plus tard.
    pub async fn prepare_shutdown(&self) {
        let engine = Arc::clone(&self.engine);
        // L'arret attend la boucle du moteur, deux secondes au plus : hors des threads du runtime.
        if spawn_blocking(move || engine.stop()).await.is_err() {
            tracing::warn!("Arret du moteur : panne");
        }
    }

    /// Arrete l'arbitre et le moteur, puis rend le verrou s'il est au serveur. Les players reviennent au moteur audio quand le service est libere.
    pub async fn dispose(&self) {
        self.stop.cancel();
        let arbiter = lock(&self.arbiter).take();
        if let Some(arbiter) = arbiter {
            _ = arbiter.await;
        }
        self.prepare_shutdown().await;
        let token = lock(&self.lease).token.take();
        if let Some(token) = token.filter(|_| self.state() == ServerAirState::OnAir) {
            _ = self.locks.release(self.station_id, &self.options.server_id, token).await;
        }
    }
}

impl Drop for StationPlayoutService {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

async fn write_as_run(db: &mut RadioDbContext, station_id: i32, dto: &AsRunDto, count_play: bool) -> std::result::Result<(), DbError> {
    let known = db
        .query::<AsRunEntry>()
        .filter("`StationId` = ? AND `ClientKey` = ?", params![station_id, &dto.client_key]);
    if known.any().await? {
        return Ok(());
    }
    let mut item = match dto.media_item_id.filter(|_| count_play) {
        Some(id) => db.query::<MediaItem>().filter("`Id` = ?", params![id]).tracked_first().await?,
        None => None,
    };
    let mut row = as_run_row(station_id, dto);
    let mut save = db.save();
    if let Some(item) = &mut item {
        item.last_played_at = Some(dto.started_at_utc);
        item.play_count += 1;
        save.update(item);
    }
    save.add(&mut row);
    save.commit().await?;
    Ok(())
}

fn as_run_row(station_id: i32, i: &AsRunDto) -> AsRunEntry {
    AsRunEntry {
        station_id,
        media_item_id: i.media_item_id,
        playlist_entry_id: i.playlist_entry_id,
        kind: i.kind,
        title: i.title.clone(),
        artist: i.artist.clone(),
        started_at_utc: i.started_at_utc,
        ended_at_utc: i.ended_at_utc,
        played_ms: i.played_ms,
        source: i.source.clone(),
        holder_name: i.holder_name.clone(),
        client_key: i.client_key.clone(),
        note: i.note.clone(),
        listeners_start: i.listeners_start,
        listeners_end: i.listeners_end,
        ..Default::default()
    }
}
