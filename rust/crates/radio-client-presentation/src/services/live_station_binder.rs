use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    fmt,
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::Duration,
};

use radio_audio::{TimeSpan, mixing::LevelSnapshot};
use radio_automation::{AutomationEngine, EntryStatus, EntryTiming, air_time, playlist_dto_mapping::to_dto};
use radio_client_core::{
    Error, Result, Task,
    api::{
        api_client::ApiClient,
        http_station_link::HttpStationLink,
        station_hosting_monitor::{StationHostingMonitor, StationHostingMonitorOptions, StationHostingStatus},
        station_sync_feed::{LinkMessage, SyncSource},
    },
    client_session::{ClientAirMode, ClientSession, LinkState},
    spawn,
    station_link::StationLink,
};
use radio_contracts::{
    AccessChangedDto, AccountAccess, AirLockDto, DateTime, EncoderState, EncoderStatusDto, HealthReportDto, HealthStatus, IncidentDto,
    ItemKind, LevelsDto, LockHolderKind, PlaylistEntryDto, ProcessingState, StationStateDto, StationSummaryDto, StereoToolStatusDto,
    UserDto, cue_rules, perm,
    text::{eq_ignore_case, upper},
};
use radio_ui::model::ObservableList;
use tokio::sync::Notify;

use crate::{
    abstractions::{Inbox, Keep, LocalEvent, Worker, listen, start},
    local_time::to_local,
    messaging::AlertKind,
    services::{Tick, UiClock, presentation_json, station_hosting_text},
    view_models::{
        DeckState, DeckViewModel, EncoderStatusViewModel, ItemStatus, ItemTiming, ItemType, MainViewModel, PlaylistItemFacts,
        PlaylistItemViewModel, PlayoutMode, time_text,
    },
};

type Line = Rc<PlaylistItemViewModel>;

/// Ce que le reseau, la session et le suivi de l'hebergement deposent pour le fil de l'interface.
enum Message {
    State(Arc<StationStateDto>),
    Event(Box<LinkMessage>),
    Link,
    AirMode,
    Notice(String),
    Expired,
    Restored,
    Hosting(Box<StationHostingStatus>),
    Polled(Box<(Vec<EncoderStatusDto>, HealthReportDto)>),
    Processing(Option<Box<StereoToolStatusDto>>),
}

/// Sondage des encodeurs et de la sante : arrete tant que la session est expiree, relance tout de suite a la reprise.
struct Poll {
    active: AtomicBool,
    wake: Notify,
}

impl Poll {
    fn restart(&self) {
        self.active.store(true, SeqCst);
        self.wake.notify_one();
    }

    fn stop(&self) {
        self.active.store(false, SeqCst);
    }
}

/// Etat du moteur local, releve hors du fil de l'interface.
struct LocalState {
    state: StationStateDto,
    slots: Option<Vec<Option<i64>>>,
    committed: HashSet<i64>,
}

/// Relie une session serveur a la fenetre d'antenne : chaque etat recu (WebSocket, reponse de commande, moteur du poste en studio local) est projete sur
/// [`MainViewModel`]. Les lignes sont reconciliees par identifiant, l'element en cours et le suivant occupent les decks, les evenements du serveur alimentent
/// alertes et barre d'etat.
///
/// - Session expiree : le sondage et le heartbeat s'arretent, la bande d'etat l'ecrit, tout repart a la reconnexion.
/// - Antenne absente du serveur : la fenetre le dit, vide la playlist et les decks, arrete le sondage, puis rebranche tout des que l'antenne tourne.
///
/// Le lacher coupe tous ses abonnements.
pub struct LiveStationBinder {
    this: Weak<Self>,
    vm: Rc<MainViewModel>,
    link: Arc<HttpStationLink>,
    api: Arc<ApiClient>,
    session: Arc<ClientSession>,
    station: StationSummaryDto,
    access: RefCell<AccountAccess>,
    /// Le serveur vient de dire que les droits du compte ont change.
    pub access_changed: LocalEvent<AccountAccess>,
    hosting: Arc<StationHostingMonitor>,
    last: RefCell<Option<Arc<StationStateDto>>>,
    last_local_apply: Cell<Option<DateTime>>,
    last_local_levels: Cell<Option<DateTime>>,
    local_levels: RefCell<Option<Rc<dyn Fn() -> LevelSnapshot>>>,
    air_not_hosted: Cell<bool>,
    hosting_shown: Cell<bool>,
    /// Ligne tenue par chaque player du moteur local ; `None` en telecommande : les decks se placent alors par role.
    local_slots: RefCell<Option<Vec<Option<i64>>>>,
    committed: RefCell<HashSet<i64>>,
    /// Un releve du moteur local est en route.
    reading: Cell<bool>,
    engine_reader: Worker,
    poll: Arc<Poll>,
    polling: Task<()>,
    /// L'antenne vient d'etre reprise (premier etat, serveur retrouve, antenne passee du poste au serveur ou l'inverse) : le titre en cours est a montrer.
    resumed: Cell<bool>,
    /// Qui tenait l'antenne au dernier etat projete : ce poste, ou non.
    was_holding: Cell<bool>,
    disposed: Cell<bool>,
    keep: Keep,
    _inbox: Inbox<Message>,
}

impl fmt::Debug for LiveStationBinder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LiveStationBinder({})", self.station.code)
    }
}

/// Reglages des essais ; les champs vides prennent la valeur du poste.
#[derive(Debug, Default)]
pub struct BinderOptions {
    /// Periode du sondage des encodeurs et de la sante (5 s).
    pub poll_interval: Option<Duration>,
    pub hosting: Option<Arc<StationHostingMonitor>>,
}

impl LiveStationBinder {
    pub fn new(
        vm: Rc<MainViewModel>,
        link: Arc<HttpStationLink>,
        session: Arc<ClientSession>,
        station: StationSummaryDto,
        user: &UserDto,
        clock: &dyn UiClock,
        options: BinderOptions,
    ) -> Rc<Self> {
        let api = link.api().clone();
        vm.station_name.set(upper(&station.name));
        vm.has_control.set(false);
        vm.control_description.set("ANTENNE : connexion…".to_owned());
        let hosting = options.hosting.unwrap_or_else(|| {
            Arc::new(StationHostingMonitor::new(
                api.clone(),
                &station.code,
                StationHostingMonitorOptions {
                    link: Some(link.clone()),
                    session: Some(session.clone()),
                    initial: Some(station.clone()),
                    ..Default::default()
                },
            ))
        });
        let poll = Arc::new(Poll {
            active: AtomicBool::new(!api.is_session_expired()),
            wake: Notify::new(),
        });
        let binder = Rc::new_cyclic(|this: &Weak<Self>| {
            let receiver = this.clone();
            let inbox = Inbox::new(move |message| {
                if let Some(binder) = receiver.upgrade() {
                    binder.receive(message);
                }
            });
            let interval = options.poll_interval.unwrap_or(Duration::from_secs(5));
            let polling = spawn(run_poll(poll.clone(), link.clone(), hosting.clone(), interval, inbox.sender()));
            Self {
                this: this.clone(),
                vm,
                api,
                access: RefCell::new(user.access()),
                access_changed: LocalEvent::new(),
                hosting,
                last: RefCell::default(),
                last_local_apply: Cell::default(),
                last_local_levels: Cell::default(),
                local_levels: RefCell::default(),
                air_not_hosted: Cell::default(),
                hosting_shown: Cell::default(),
                local_slots: RefCell::default(),
                committed: RefCell::default(),
                reading: Cell::default(),
                engine_reader: Worker::new("etat local"),
                poll,
                polling,
                resumed: Cell::new(true),
                was_holding: Cell::default(),
                disposed: Cell::default(),
                keep: Keep::default(),
                _inbox: inbox,
                link,
                session,
                station,
            }
        });
        binder.follow(clock);
        // Etat de depart connu : publie tout de suite, avant le premier etat d'antenne.
        binder.hosting.start();
        binder
    }

    fn follow(&self, clock: &dyn UiClock) {
        let (keep, inbox) = (&self.keep, &self._inbox);
        if let Some(event) = self.link.state_received() {
            let send = inbox.sender();
            let id = event.subscribe(move |state: &Arc<StationStateDto>| send(Message::State(state.clone())));
            let link = Arc::downgrade(&self.link);
            keep.add(crate::abstractions::Subscription::new(move || {
                if let Some(link) = link.upgrade()
                    && let Some(event) = link.state_received()
                {
                    event.unsubscribe(id);
                }
            }));
        }
        let send = inbox.sender();
        keep.add(listen(
            &self.link,
            |link| link.event_received(),
            move |message: &LinkMessage| send(Message::Event(Box::new(message.clone()))),
        ));
        let send = inbox.sender();
        keep.add(listen(
            &self.link,
            |link| link.web_socket_changed(),
            move |_: &bool| send(Message::Link),
        ));
        let send = inbox.sender();
        keep.add(listen(&self.session, ClientSession::link_changed, move |_| send(Message::Link)));
        let send = inbox.sender();
        keep.add(listen(&self.session, ClientSession::air_mode_changed, move |_| {
            send(Message::AirMode)
        }));
        let send = inbox.sender();
        keep.add(listen(&self.session, ClientSession::notice, move |notice: &str| {
            send(Message::Notice(notice.to_owned()))
        }));
        // Session expiree : ce qui tourne en boucle s'arrete tout de suite, sur le fil de l'appel refuse ; la fenetre l'ecrit ensuite.
        let (send, poll, session) = (inbox.sender(), self.poll.clone(), Arc::downgrade(&self.session));
        keep.add(listen(&self.api, ApiClient::session_expired, move |_| {
            poll.stop();
            if let Some(session) = session.upgrade() {
                session.suspend_server_link();
            }
            send(Message::Expired);
        }));
        let (send, poll, session) = (inbox.sender(), self.poll.clone(), Arc::downgrade(&self.session));
        keep.add(listen(&self.api, ApiClient::session_restored, move |_| {
            if let Some(session) = session.upgrade() {
                session.resume_server_link();
            }
            poll.restart();
            send(Message::Restored);
        }));
        let send = inbox.sender();
        keep.add(listen(&self.hosting, StationHostingMonitor::changed, move |status| {
            send(Message::Hosting(Box::new(status.clone())))
        }));
        let send = inbox.sender();
        keep.add(listen(&self.hosting, StationHostingMonitor::reachability_changed, move |_| {
            send(Message::Link)
        }));
        clock.tick().on(&self.this, Self::on_tick);
    }

    /// Suivi de l'hebergement : la session lui relaie la synchronisation « settings » (`check_now`).
    pub fn hosting(&self) -> &Arc<StationHostingMonitor> {
        &self.hosting
    }

    /// Niveaux du bus antenne local ; `None` en telecommande.
    pub fn set_local_levels(&self, levels: Option<Rc<dyn Fn() -> LevelSnapshot>>) {
        self.local_levels.replace(levels);
    }

    /// Ligne engagee par le moteur local, au dernier releve.
    pub fn is_committed(&self, entry_id: i64) -> bool {
        self.committed.borrow().contains(&entry_id)
    }

    fn receive(&self, message: Message) {
        if self.disposed.get() {
            return;
        }
        match message {
            Message::State(state) => self.on_state(state),
            Message::Event(event) => self.on_event(&event),
            Message::Link => self.refresh_link(),
            Message::AirMode => {
                self.refresh_control();
                let last = self.last.borrow().clone();
                if let Some(last) = last {
                    self.apply(last);
                }
            }
            Message::Notice(notice) => {
                self.vm.last_info.set(notice);
            }
            Message::Expired => self.show_expired(),
            Message::Restored => {
                self.vm.is_session_expired.set(false);
                self.vm.session_expired_while_on_air.set(false);
                self.refresh_control();
                self.refresh_link();
                self.vm.last_info.set("Session rouverte : télécommande reprise.");
            }
            Message::Hosting(status) => self.apply_hosting(&status),
            Message::Polled(polled) => {
                let (encoders, health) = *polled;
                self.apply_encoders(&encoders, false);
                self.apply_health(&health);
            }
            Message::Processing(status) => self.apply_processing(status.as_deref()),
        }
    }

    /// Etat d'hebergement publie par le suivi : hors antenne, plus rien ne joue a l'ecran et le sondage s'arrete ; de retour, il repart tout de suite.
    pub fn apply_hosting(&self, status: &StationHostingStatus) {
        let is_not_hosted = !status.is_on_air();
        let was = self.air_not_hosted.replace(is_not_hosted);
        let is_first = !self.hosting_shown.replace(true);
        let vm = &self.vm;
        vm.air_hosting_reason.set(status.reason.clone().filter(|_| is_not_hosted));
        vm.air_hosting_state.set(is_not_hosted.then(|| status.state.clone()));
        let station = &self.station.code;
        if is_not_hosted {
            // Rien ne tourne : playlist, decks et technique de l'antenne n'existent pas sur le serveur, ce n'est pas une panne.
            let last = self.last.borrow().clone();
            self.apply(Arc::new(StationStateDto {
                station_id: self.station.id,
                station_code: station.clone(),
                server_utc: DateTime::utc_now(),
                lock: last
                    .as_ref()
                    .map_or_else(|| AirLockDto::free(self.station.id), |last| last.lock.clone()),
                mode: last.map_or(0, |last| last.mode),
                ..Default::default()
            }));
            vm.encoders.clear();
            vm.set_alert(AlertKind::EncoderDown, "ENCODEUR COUPÉ", false);
            vm.set_alert(AlertKind::Silence, "SILENCE", false);
            vm.set_alert(AlertKind::DatabaseLost, "BASE PERDUE", false);
            vm.database_connected.set(true);
            vm.logger_alert.set(None);
            self.apply_processing(None);
            vm.set_levels(LevelsDto::FLOOR, LevelsDto::FLOOR, LevelsDto::FLOOR, LevelsDto::FLOOR);
            if !was && !is_first {
                let reason = status
                    .reason
                    .as_deref()
                    .filter(|r| !r.trim().is_empty())
                    .map(|r| format!(" : {r}"))
                    .unwrap_or_default();
                vm.last_info.set(format!(
                    "Antenne de {station} {} sur le serveur{reason}",
                    station_hosting_text::words(Some(&status.state))
                ));
            }
        } else if was {
            self.poll.restart();
            vm.last_info
                .set(format!("L'antenne de {station} tourne sur le serveur : ce poste s'y est branché."));
        }
        self.refresh_control();
        self.refresh_link();
    }

    fn show_expired(&self) {
        let holds_air = self.session.holds_air();
        self.vm.session_expired_while_on_air.set(holds_air);
        self.vm.is_session_expired.set(true);
        self.refresh_control();
        self.vm.last_info.set(if holds_air {
            "Session expirée : ce poste continue de jouer l'antenne ; reconnectez-vous pour la rendre ou la reprendre au serveur."
        } else {
            "Session expirée : télécommande arrêtée, reconnectez-vous."
        });
    }

    /// Etat du serveur : WebSocket ou reponse de commande. En studio local, le moteur du poste fait foi.
    pub fn on_state(&self, state: Arc<StationStateDto>) {
        if self.session.holds_air() {
            self.last.replace(Some(state));
        } else {
            self.local_slots.replace(None);
            self.apply(state);
        }
    }

    // ---- studio local

    fn on_tick(&self, _: &Tick) {
        if self.disposed.get() || !self.session.holds_air() {
            return;
        }
        let Some(engine) = self.session.local_engine() else { return };
        let now = DateTime::utc_now();
        // Quatre fois par seconde : les compteurs restent lisses entre deux.
        if is_due(&self.last_local_apply, now, Duration::from_millis(250)) && !self.reading.replace(true) {
            self.read_engine(engine);
        }
        let levels = self.local_levels.borrow().clone();
        if let Some(levels) = levels
            && is_due(&self.last_local_levels, now, Duration::from_millis(80))
        {
            let levels = levels();
            self.vm.set_levels(
                levels.peak_left_dbfs,
                levels.peak_right_dbfs,
                levels.rms_left_dbfs,
                levels.rms_right_dbfs,
            );
            self.vm.refresh_faders();
        }
    }

    /// Le moteur protege sa playlist par un verrou : le releve se fait hors du fil de l'interface.
    fn read_engine(&self, engine: Arc<AutomationEngine>) {
        let last = self.last.borrow().clone();
        let station_code = self.link.station_code().to_owned();
        let read = self.engine_reader.run(move || read_local(&engine, last.as_deref(), station_code));
        let this = self.this.clone();
        start(async move {
            let local = read.await;
            let Some(binder) = this.upgrade() else { return };
            binder.reading.set(false);
            let Some(local) = local.filter(|_| !binder.disposed.get() && binder.session.holds_air()) else {
                return;
            };
            binder.local_slots.replace(local.slots);
            binder.committed.replace(local.committed);
            binder.apply(Arc::new(local.state));
        });
    }

    // ---- projection

    pub fn apply(&self, state: Arc<StationStateDto>) {
        self.last.replace(Some(state.clone()));
        let vm = &self.vm;
        vm.mode.set(match state.mode {
            1 => PlayoutMode::Assist,
            2 => PlayoutMode::Live,
            _ => PlayoutMode::Auto,
        });
        vm.offset.set(TimeSpan::from_millis(state.offset_ms.into()));
        vm.server_connected.set(true);
        vm.is_paused.set(state.is_paused);

        let existing: HashMap<i64, Line> = vm.playlist.to_vec().into_iter().map(|line| (line.id, line)).collect();
        let desired: Vec<Line> = state
            .playlist
            .iter()
            .map(|entry| {
                let known = existing.get(&entry.id).filter(|line| is_same(line, entry));
                let line = known.cloned().unwrap_or_else(|| create(entry));
                if update(&line, entry) {
                    vm.on_line_cues_changed(&line);
                }
                line
            })
            .collect();
        sync(&vm.playlist, &desired);

        let current = state
            .current_entry_id
            .and_then(|id| desired.iter().find(|line| line.id == id))
            .cloned();
        if let Some(current) = &current {
            current.status.set(ItemStatus::Playing);
        }
        let next = next_after(&desired, current.as_ref());
        let remaining = TimeSpan::from_millis(state.current_remaining_ms.max(0).into());
        let position = TimeSpan::from_millis(state.current_position_ms.max(0).into());

        vm.current.set(current.clone());
        vm.remaining.set(if current.is_some() { remaining } else { TimeSpan::ZERO });
        if let Some(current) = &current {
            current.remaining.set(remaining);
        }
        vm.next.set(next.clone());
        let holds_air = self.session.holds_air();
        if self.was_holding.replace(holds_air) != holds_air {
            self.resumed.set(true);
        }
        if current.is_some() && self.resumed.take() {
            vm.line_to_show.set(current.clone());
        }
        self.place_decks(current, next, position);

        if vm.selected_item.get().is_some_and(|selected| !desired.contains(&selected)) {
            vm.selected_item.set(None);
        }
        self.refresh_control();
        // Le bouche-trou avant un top n'existe que sur le serveur : en studio local, un trou reste un silence.
        vm.server_gap_fill.set(!holds_air);
        vm.recompute_backtiming();
    }

    fn place_decks(&self, current: Option<Line>, next: Option<Line>, position: TimeSpan) {
        let decks = &self.vm.decks;
        let slots = self.local_slots.borrow().clone();
        // Studio local : le deck suit le player du moteur, chacun sur sa carte son.
        let by_slot = |line: &Line| -> Option<&Rc<DeckViewModel>> {
            let slot = slots.as_ref()?.iter().position(|id| *id == Some(line.id))?;
            decks.get(slot)
        };
        let holds = |deck: &DeckViewModel, line: Option<&Line>| deck.item.with(|item| item.as_ref() == line);
        let current_deck = current.as_ref().map(|current| {
            by_slot(current)
                .or_else(|| decks.iter().find(|d| holds(d, Some(current))))
                .or_else(|| decks.iter().find(|d| !holds(d, next.as_ref())))
                .unwrap_or(&decks[0])
        });
        let next_deck = next.as_ref().map(|next| {
            by_slot(next)
                .filter(|deck| Some(*deck) != current_deck)
                .or_else(|| decks.iter().find(|d| holds(d, Some(next)) && Some(*d) != current_deck))
                .or_else(|| decks.iter().find(|d| Some(*d) != current_deck))
                .unwrap_or(&decks[1])
        });
        let (current_deck, next_deck) = (current_deck.cloned(), next_deck.cloned());
        for deck in decks {
            let (item, position, state) = if current_deck.as_ref() == Some(deck) {
                (current.clone(), position, DeckState::Playing)
            } else if next_deck.as_ref() == Some(deck) {
                let is_missing = next.as_ref().is_some_and(|next| next.is_missing());
                (
                    next.clone(),
                    TimeSpan::ZERO,
                    if is_missing { DeckState::Error } else { DeckState::Ready },
                )
            } else {
                (None, TimeSpan::ZERO, DeckState::Empty)
            };
            deck.item.set(item);
            deck.position.set(position);
            deck.state.set(state);
        }
    }

    // ---- droits et lien

    /// Qui pilote : le studio local s'il tient l'antenne ; sans aucun droit de conduite, lecture seule ; sinon la telecommande du serveur, sauf si un autre
    /// studio tient l'antenne.
    pub fn refresh_control(&self) {
        let vm = &self.vm;
        let can = |permission| self.access.borrow().can(permission, Some(&self.station.code));
        let (pilots, edits, manages) = (can(perm::ANTENNE_PILOTER), can(perm::ANTENNE_PLAYLIST), can(perm::ANTENNE_HEURES));
        vm.may_pilot.set(pilots);
        vm.may_edit_playlist.set(edits);
        vm.may_manage_hours.set(manages);
        let last = self.last.borrow().clone();
        let other_studio = last.map(|last| last.lock.clone()).filter(|lock| {
            lock.holder_kind == LockHolderKind::Client
                && lock.is_held_at(DateTime::utc_now())
                && lock.holder_id.as_deref() != Some(self.session.client_id())
        });
        let is_studio = self.session.air_mode() == ClientAirMode::StudioLocal;
        let holds_air = self.session.holds_air();
        let (has_control, description) = if holds_air {
            (true, "ANTENNE : CE POSTE (studio local)".to_owned())
        } else if self.api.is_session_expired() {
            // Plus aucune commande ne peut partir.
            (false, "ANTENNE : SERVEUR (session expirée, lecture seule)".to_owned())
        } else if self.air_not_hosted.get() {
            let words = station_hosting_text::words(vm.air_hosting_state.get().as_deref());
            (false, format!("ANTENNE : {} SUR LE SERVEUR", upper(words)))
        } else if !(pilots || edits || manages) {
            (false, "ANTENNE : SERVEUR (lecture seule)".to_owned())
        } else if let Some(lock) = other_studio {
            (
                false,
                format!("ANTENNE : STUDIO « {} » (lecture seule)", lock.holder_name.unwrap_or_default()),
            )
        } else {
            (true, "ANTENNE : SERVEUR (télécommande)".to_owned())
        };
        vm.has_control.set(has_control);
        vm.control_description.set(description);
        vm.set_alert(AlertKind::ControlLost, "ANTENNE PERDUE", is_studio && !holds_air);
    }

    /// Droits de la session : message « access » du WebSocket, ou code du telephone accepte. Les boutons suivent ; le son et la session ne bougent pas.
    pub fn apply_access(&self, access: AccountAccess) {
        if self.disposed.get() {
            return;
        }
        self.access.replace(access.clone());
        self.refresh_control();
        self.access_changed.raise(&access);
    }

    fn refresh_link(&self) {
        // Antenne absente du serveur : la session ne l'interroge plus, c'est le suivi de l'hebergement qui sait si le serveur repond.
        let is_up = if self.air_not_hosted.get() {
            self.hosting.is_reachable()
        } else {
            self.session.link() == LinkState::Connected || self.link.is_web_socket_connected()
        };
        self.vm.server_connected.set(is_up);
        if !is_up {
            self.resumed.set(true);
        }
        // Session expiree : le serveur n'est pas perdu, la base garde son dernier etat connu. Serveur qui repond sans antenne : il a lu sa base pour le dire.
        if !is_up && !self.api.is_session_expired() {
            self.vm.database_connected.set(false);
        } else if is_up && self.air_not_hosted.get() {
            self.vm.database_connected.set(true);
        }
    }

    // ---- evenements du serveur

    fn on_event(&self, event: &LinkMessage) {
        if let Err(error) = self.read_event(event) {
            self.vm.last_info.set(format!("Événement serveur illisible : {error}"));
        }
    }

    fn read_event(&self, event: &LinkMessage) -> serde_json::Result<()> {
        let vm = &self.vm;
        let data = &event.data;
        match event.kind.as_str() {
            // Un poste a l'antenne continue : seuls les boutons changent, et le serveur refuse deja les commandes.
            "access" => {
                if let Some(changed) = presentation_json::event::<AccessChangedDto>(data)? {
                    self.apply_access(AccountAccess::new(changed.is_enabled, changed.is_super_admin, changed.rules));
                }
            }
            "silence" => {
                let started = data.get("started").map(|started| {
                    let expected = || <serde_json::Error as serde::de::Error>::custom("« started » n'est pas un booléen");
                    started.as_bool().ok_or_else(expected)
                });
                vm.set_alert(AlertKind::Silence, "SILENCE", started.transpose()?.unwrap_or(false));
            }
            // En studio local, les niveaux viennent du moteur du poste. Le deck a l'antenne montre la crete du player courant et le RMS du bus.
            "levels" if !self.session.holds_air() => {
                if let Some(levels) = presentation_json::event::<LevelsDto>(data)? {
                    vm.set_levels(levels.current_left, levels.current_right, levels.rms_left, levels.rms_right);
                    vm.is_paused.set(levels.is_paused);
                }
            }
            "incident" => {
                if let Some(incident) = presentation_json::event::<IncidentDto>(data)? {
                    let at = time_text::time_of_day(to_local(incident.at_utc));
                    vm.last_info.set(format!("{at} {} : {}", incident.kind, incident.message));
                    let kind = incident.kind.to_lowercase();
                    if kind.contains("fichier") || kind.contains("missing") {
                        vm.set_alert(AlertKind::MissingFile, "FICHIER MANQUANT", true);
                    }
                }
            }
            "encoder" => {
                if let Some(encoder) = presentation_json::event::<EncoderStatusDto>(data)? {
                    self.apply_encoders(&[encoder], true);
                }
            }
            "health" => {
                if let Some(health) = presentation_json::event::<HealthReportDto>(data)? {
                    self.apply_health(&health);
                }
            }
            "stereotool" => {
                if let Some(processing) = presentation_json::event::<StereoToolStatusDto>(data)? {
                    self.apply_processing(Some(&processing));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// `None` ou desactive : rien n'est montre.
    fn apply_processing(&self, status: Option<&StereoToolStatusDto>) {
        self.vm
            .processing_state
            .set(status.map_or(ProcessingState::Off, |status| status.state));
        self.vm.processing_detail.set(status.map(|status| status.detail.clone()));
    }

    fn apply_encoders(&self, list: &[EncoderStatusDto], merge: bool) {
        let rows = &self.vm.encoders;
        if !merge {
            rows.retain(|row| list.iter().any(|encoder| encoder.name == row.name));
        }
        for encoder in list {
            let known = rows.with(|rows| rows.iter().find(|row| row.name == encoder.name).cloned());
            let row = known.unwrap_or_else(|| {
                let row = EncoderStatusViewModel::new(&encoder.name, &encoder.format);
                rows.push(row.clone());
                row
            });
            // Un flux connecte mais bloque n'est pas un flux qui va bien.
            let is_stalled = encoder.stalled_seconds.is_some();
            row.is_stalled.set(is_stalled);
            row.is_connected.set(encoder.state == EncoderState::Streaming && !is_stalled);
        }
        let is_down = rows.with(|rows| rows.iter().any(|row| !row.is_connected.get()));
        self.vm.set_alert(AlertKind::EncoderDown, "ENCODEUR COUPÉ", is_down);
    }

    fn apply_health(&self, report: &HealthReportDto) {
        let database = report.checks.iter().find(|check| {
            let name = check.name.to_lowercase();
            ["base", "database", "db"].iter().any(|word| name.contains(word))
        });
        let is_connected = database.map_or(report.status, |check| check.status) != HealthStatus::Failed;
        self.vm.database_connected.set(is_connected);
        self.vm.set_alert(AlertKind::DatabaseLost, "BASE PERDUE", !is_connected);
        let logger = report.checks.iter().find(|check| eq_ignore_case(&check.name, "logger"));
        self.vm.logger_alert.set(
            logger
                .filter(|check| check.status != HealthStatus::Ok)
                .map(|check| check.message.clone()),
        );
    }

    /// Coupe les abonnements et le sondage ; plus rien ne touche a la fenetre.
    pub fn dispose(&self) {
        self.disposed.set(true);
        self.poll.stop();
        self.polling.cancel();
        self.keep.clear();
    }
}

impl Drop for LiveStationBinder {
    fn drop(&mut self) {
        self.polling.cancel();
    }
}

fn is_due(last: &Cell<Option<DateTime>>, now: DateTime, period: Duration) -> bool {
    // Une heure du poste remise en arriere ne doit pas figer l'ecran.
    let is_due = last.get().is_none_or(|last| {
        let elapsed = now.to_utc() - last.to_utc();
        elapsed.to_std().map_or(true, |elapsed| elapsed >= period)
    });
    if is_due {
        last.set(Some(now));
    }
    is_due
}

fn read_local(engine: &AutomationEngine, last: Option<&StationStateDto>, station_code: String) -> LocalState {
    let snapshot = engine.snapshot();
    let committed = snapshot
        .entries
        .iter()
        .map(|entry| entry.id)
        .filter(|id| engine.is_committed(*id))
        .collect();
    let millis = |span: TimeSpan| span.total_milliseconds() as i32;
    let station_id = last.map_or(0, |last| last.station_id);
    LocalState {
        state: StationStateDto {
            station_id,
            station_code,
            server_utc: DateTime::utc_now(),
            lock: last.map_or_else(|| AirLockDto::free(0), |last| last.lock.clone()),
            mode: snapshot.mode.value(),
            server_on_air: false,
            playlist: snapshot.entries.iter().map(to_dto).collect(),
            current_entry_id: snapshot.current.map(|current| current.id),
            current_remaining_ms: millis(snapshot.current_remaining),
            current_position_ms: millis(snapshot.current_position),
            offset_ms: millis(snapshot.offset_from_schedule),
            conflicts: snapshot.conflicts.into_iter().map(|conflict| conflict.message).collect(),
            is_paused: engine.is_paused(),
        },
        slots: snapshot.slot_entries,
        committed,
    }
}

async fn run_poll(
    poll: Arc<Poll>,
    link: Arc<HttpStationLink>,
    hosting: Arc<StationHostingMonitor>,
    interval: Duration,
    send: impl Fn(Message),
) {
    loop {
        // Antenne absente du serveur : ni encodeurs ni sante a lire ; le sondage repart quand elle tourne.
        if poll.active.load(SeqCst) && !link.api().is_session_expired() && hosting.is_hosted() {
            poll_once(&link, &hosting, &send).await;
        }
        if poll.active.load(SeqCst) {
            // Le delai passe, ou le sondage est relance.
            let _ = tokio::time::timeout(interval, poll.wake.notified()).await;
        } else {
            poll.wake.notified().await;
        }
    }
}

async fn poll_once(link: &HttpStationLink, hosting: &StationHostingMonitor, send: &impl Fn(Message)) {
    let read = async { Result::Ok((link.encoder_status().await?, link.health().await?)) };
    match read.await {
        Ok((encoders, health)) => send(Message::Polled(Box::new((encoders, health)))),
        Err(Error::Api(refusal)) if refusal.is_station_not_hosted() => {
            hosting.report_not_hosted(refusal.not_hosted_reason());
            return;
        }
        Err(_) => {
            send(Message::Link);
            return;
        }
    }
    // Un serveur plus ancien n'a pas la route du traitement : rien n'est alors montre.
    match link.stereo_tool_status().await {
        Ok(status) => send(Message::Processing(Some(Box::new(status)))),
        Err(error) if error.api().is_some_and(|refusal| refusal.status == 404) => send(Message::Processing(None)),
        Err(_) => {}
    }
}

fn next_after(lines: &[Line], current: Option<&Line>) -> Option<Line> {
    let start = current
        .and_then(|current| lines.iter().position(|line| line == current))
        .map_or(0, |at| at + 1);
    lines[start..].iter().find(|line| line.is_queued()).cloned()
}

fn is_same(line: &PlaylistItemViewModel, entry: &PlaylistEntryDto) -> bool {
    line.title == entry.title && line.artist == entry.artist && line.type_ == item_type(entry.kind) && line.duration == duration(entry)
}

fn duration(entry: &PlaylistEntryDto) -> TimeSpan {
    let cue_in = entry.cues.cue_in_ms;
    let ms = entry
        .cues
        .cue_out_ms
        .filter(|out| *out > cue_in)
        .map_or(entry.duration_ms, |out| out - cue_in);
    TimeSpan::from_millis(ms.max(0).into())
}

fn create(entry: &PlaylistEntryDto) -> Line {
    let cue_in = entry.cues.cue_in_ms;
    let duration = duration(entry);
    let intro = entry.cues.intro_end_ms.filter(|end| *end > cue_in).map_or(0, |end| end - cue_in);
    let outro = entry.cues.outro_start_ms.map_or(TimeSpan::ZERO, |start| {
        duration - TimeSpan::from_millis((start - cue_in).max(0).into())
    });
    let line = PlaylistItemViewModel::of(PlaylistItemFacts {
        id: entry.id,
        media_item_id: entry.media_item_id,
        file_path: entry.file_path.clone(),
        type_: item_type(entry.kind),
        artist: entry.artist.clone(),
        title: entry.title.clone(),
        duration,
        intro: TimeSpan::from_millis(intro.into()),
        outro: outro.max(TimeSpan::ZERO),
        category: entry.note.clone().unwrap_or_default(),
    });
    line.cues.replace(Some(entry.cues.clone()));
    line
}

/// Temps d'antenne de la ligne : la mesure du moteur et du generateur, jamais un point de mix par defaut.
pub fn air_length(entry: &PlaylistEntryDto) -> TimeSpan {
    TimeSpan::from_millis(air_time::line_ms(entry.kind, Some(&entry.file_path), &entry.cues, entry.duration_ms).into())
}

/// Heure de depart imposee : heure fixe moins l'avance de son ancre, heure souple telle quelle ; `None` : enchainee.
pub fn fixed_at(entry: &PlaylistEntryDto) -> Option<chrono::NaiveDateTime> {
    let at = entry.fixed_time_utc?;
    match EntryTiming::from_value(entry.timing) {
        EntryTiming::Hard => Some(to_local(
            at + chrono::TimeDelta::milliseconds(-i64::from(cue_rules::anchor_offset_ms(&entry.cues))),
        )),
        EntryTiming::Soft => Some(to_local(at)),
        _ => None,
    }
}

/// Met la ligne a jour. Vrai quand ses reperes ont change : le deck qui la tient les relit.
fn update(line: &PlaylistItemViewModel, entry: &PlaylistEntryDto) -> bool {
    line.status.set(match EntryStatus::from_value(entry.status) {
        EntryStatus::Playing => ItemStatus::Playing,
        EntryStatus::Played | EntryStatus::Skipped => ItemStatus::Played,
        EntryStatus::Error => ItemStatus::Missing,
        _ => ItemStatus::Queued,
    });
    let timing = match EntryTiming::from_value(entry.timing) {
        EntryTiming::Hard => ItemTiming::Hard,
        EntryTiming::Soft => ItemTiming::Soft,
        _ => ItemTiming::Normal,
    };
    line.timing.set(timing);
    // Le segue peut bouger sur une ligne deja affichee.
    let before = line.cues.replace(Some(entry.cues.clone()));
    line.air_length.set(air_length(entry));
    line.fixed_at.set(fixed_at(entry));
    line.log_hour_utc.set(entry.log_hour_utc);
    line.screen.set(entry.screen.clone());
    line.overlay.set(entry.overlay.clone());
    line.played_at.set(entry.started_at_utc.map(to_local));
    let scheduled = entry.fixed_time_utc.or(entry.scheduled_at_utc).map(to_local);
    if scheduled.is_some() && (timing == ItemTiming::Hard || !line.is_queued()) {
        line.scheduled_at.set(scheduled);
    }
    before.is_some_and(|before| before != entry.cues)
}

/// Aligne la liste sur celle voulue avec le minimum de mouvements : la selection et le defilement survivent.
pub fn sync(target: &ObservableList<Line>, desired: &[Line]) {
    let wanted: HashSet<_> = desired.iter().map(Rc::as_ptr).collect();
    for i in (0..target.len()).rev() {
        if target.get(i).is_some_and(|line| !wanted.contains(&Rc::as_ptr(&line))) {
            target.remove(i);
        }
    }
    for (i, line) in desired.iter().enumerate() {
        let from = target.with(|lines| lines.iter().skip(i).position(|own| own == line));
        match from {
            Some(0) => {}
            Some(offset) => target.move_item(i + offset, i),
            None => target.insert(i, line.clone()),
        }
    }
    while target.len() > desired.len() {
        target.remove(target.len() - 1);
    }
}

fn item_type(kind: ItemKind) -> ItemType {
    match kind {
        ItemKind::Jingle => ItemType::Jingle,
        ItemKind::Ad => ItemType::Ad,
        ItemKind::News => ItemType::News,
        ItemKind::Voicetrack => ItemType::Voicetrack,
        ItemKind::Bed => ItemType::Bed,
        ItemKind::Hook => ItemType::Hook,
        ItemKind::Stream => ItemType::Stream,
        ItemKind::Command => ItemType::Command,
        _ => ItemType::Music,
    }
}
