//! Fenetre d'antenne sans fenetre : horloge manuelle, dialogues bouchonnes, cartoucheur muet, controleur d'antenne qui note ses appels.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use async_trait::async_trait;
use radio_audio::{
    AudioApi, AudioEngine, AudioEngineOptions, AudioError, AudioFormat, AudioOutputSettings, NullAudioBackend,
    decoding::AudioDecoderFactory,
};
use radio_automation::{
    AutomationEngine, AutomationIncident, AutomationOptions, Event,
    cartwall::{CartPage, CartState, CartStatus, Cartwall, CartwallLayout, CartwallMode},
};
use radio_client_core::{
    Result,
    api::{
        api_client::{ApiClient, ApiClientOptions},
        http_station_link::HttpStationLink,
        transport::{HttpRequest, HttpResponse, HttpTransport},
    },
    cartwall_store::CartwallStore,
    client_session::{AirOutput, ClientSession, ClientSessionOptions},
    station_link::StationLink,
};
use radio_client_presentation::{
    abstractions::{Answer, background},
    services::{
        AirController, BinderOptions, CartwallRemote, LiveStationBinder, ManualUiClock, PflPlayer, Refusal, RemoteAirController,
        SingleSkinManager, StubDialogService, answered,
    },
    shell::{Screen, shortcut_map},
    shortcuts::shortcut_catalog,
    view_models::{CartwallViewModel, ItemStatus, MainViewModel, PlaylistItemViewModel, PlayoutMode, design_data},
};
use radio_contracts::{
    AirLockDto, AsRunDto, CuePointsDto, DateTime, HeartbeatRequest, HeartbeatResponse, LockHolderKind, LockResult, StationStateDto,
    StationSummaryDto, UserDto, UserRole,
};
use radio_ui::{
    model::{Command, Dispatcher, ToValue},
    value::Value,
};
use url::Url;
use uuid::Uuid;

use crate::harness::{DemoPost, Scratch, wait};

pub type Line = Rc<PlaylistItemViewModel>;

/// Fait l'action, comme le bouton : rien si elle est grisee. Les suites asynchrones deja pretes sont jouees.
pub fn run(command: &Command) -> bool {
    run_with(command, Value::Null)
}

pub fn run_with(command: &Command, parameter: impl ToValue) -> bool {
    let done = command.execute(&parameter.to_value());
    Dispatcher::advance(Duration::ZERO);
    done
}

pub fn can(command: &Command) -> bool {
    can_with(command, Value::Null)
}

pub fn can_with(command: &Command, parameter: impl ToValue) -> bool {
    command.can_execute(&parameter.to_value())
}

/// Une touche pressee sur l'ecran Antenne, comme au clavier : la recherche ouverte d'abord, puis le raccourci ; grise, il dit pourquoi.
pub fn press(post: &DemoPost, gesture: &str) {
    let chord = shortcut_catalog::parse_keys(gesture).unwrap();
    if !post.shell.antenne.handle_key(&chord, false) {
        let shortcuts = post.shell.shortcuts();
        let binding = shortcut_map::find(&shortcuts, &chord).unwrap_or_else(|| panic!("aucun raccourci pour {gesture}"));
        if !binding.execute() {
            post.main().explain_refused(&binding.command);
        }
    }
    Dispatcher::advance(Duration::ZERO);
}

/// La premiere ligne qui repond a la question.
#[track_caller]
pub fn line(vm: &MainViewModel, is: impl Fn(&Line) -> bool) -> Line {
    vm.playlist
        .to_vec()
        .into_iter()
        .find(|line| is(line))
        .expect("aucune ligne ne convient")
}

pub fn first_queued(vm: &MainViewModel) -> Line {
    line(vm, |p| p.is_queued())
}

pub fn index(vm: &MainViewModel, line: &Line) -> usize {
    vm.playlist.index_of(line).expect("la ligne a quitte la playlist")
}

pub fn titles(vm: &MainViewModel) -> Vec<String> {
    vm.playlist.with(|lines| lines.iter().map(|line| line.title.clone()).collect())
}

pub fn toasts(post: &DemoPost) -> Vec<String> {
    post.toasts.items.to_vec().iter().map(|toast| toast.message.clone()).collect()
}

/// Cartoucheur qui ne joue rien.
#[derive(Default)]
pub struct SilentCarts {
    layout: Mutex<CartwallLayout>,
    cell_changed: Event<(i32, CartState)>,
    incident: Event<AutomationIncident>,
}

impl Cartwall for SilentCarts {
    fn layout(&self) -> CartwallLayout {
        self.layout.lock().unwrap().clone()
    }

    fn mode(&self) -> CartwallMode {
        self.layout.lock().unwrap().mode
    }

    fn set_mode(&self, mode: CartwallMode) {
        self.layout.lock().unwrap().mode = mode;
    }

    fn load(&self, layout: CartwallLayout) -> std::result::Result<(), AudioError> {
        *self.layout.lock().unwrap() = layout;
        Ok(())
    }

    fn select_page(&self, _page_id: &str, _wall: i32) -> std::result::Result<(), AudioError> {
        Ok(())
    }

    fn page_on(&self, _wall: i32) -> Option<CartPage> {
        None
    }

    fn trigger(&self, _index: i32, _wall: i32) -> std::result::Result<(), AudioError> {
        Ok(())
    }

    fn stop(&self, _index: i32, _fade: bool, _wall: i32) -> std::result::Result<(), AudioError> {
        Ok(())
    }

    fn stop_all(&self, _fade: bool) -> std::result::Result<(), AudioError> {
        Ok(())
    }

    fn status(&self, _index: i32, _wall: i32) -> CartStatus {
        CartStatus::default()
    }

    fn last_trigger_latency_ms(&self) -> f64 {
        0.0
    }

    fn cell_changed(&self) -> &Event<(i32, CartState)> {
        &self.cell_changed
    }

    fn incident(&self) -> &Event<AutomationIncident> {
        &self.incident
    }
}

struct EmptyStore;

#[async_trait]
impl CartwallStore for EmptyStore {
    async fn load(&self, _station_id: i32) -> Result<CartwallLayout> {
        Ok(CartwallLayout::with_pages(2, 4, 3))
    }

    async fn save(&self, _station_id: i32, _layout: &CartwallLayout) -> Result<()> {
        Ok(())
    }
}

/// Controleur d'antenne qui note chaque appel et rend le refus prepare.
#[derive(Default)]
pub struct RecordingAir {
    pub calls: RefCell<Vec<String>>,
    pub refusal: RefCell<Option<String>>,
    pub can_set_gain: Cell<bool>,
}

impl RecordingAir {
    pub fn calls(&self) -> Vec<String> {
        self.calls.borrow().clone()
    }

    fn note(&self, call: impl Into<String>) -> Refusal {
        self.calls.borrow_mut().push(call.into());
        answered(self.refusal.borrow().clone())
    }
}

impl AirController for RecordingAir {
    fn play_next(&self) -> Refusal {
        self.note("PlayNext")
    }

    fn fade(&self) -> Refusal {
        self.note("Fade")
    }

    fn stop(&self) -> Refusal {
        self.note("Stop")
    }

    fn stop_entry(&self, entry_id: i64) -> Refusal {
        self.note(format!("StopEntry:{entry_id}"))
    }

    fn fade_entry(&self, entry_id: i64) -> Refusal {
        self.note(format!("FadeEntry:{entry_id}"))
    }

    fn set_mode(&self, mode: PlayoutMode) -> Refusal {
        self.note(format!("SetMode:{mode:?}"))
    }

    fn make_next(&self, entry_id: i64) -> Refusal {
        self.note(format!("MakeNext:{entry_id}"))
    }

    fn move_to(&self, entry_id: i64, new_index: i32) -> Refusal {
        self.note(format!("Move:{entry_id}:{new_index}"))
    }

    fn play_now(&self, entry_id: i64) -> Refusal {
        self.note(format!("PlayNow:{entry_id}"))
    }

    fn recycle(&self, entry_id: i64) -> Refusal {
        self.note(format!("Recycle:{entry_id}"))
    }

    fn remove(&self, entry_id: i64) -> Refusal {
        self.note(format!("Remove:{entry_id}"))
    }

    fn insert(&self, media_item_id: i64, _at_end: bool) -> Refusal {
        self.note(format!("Insert:{media_item_id}"))
    }

    fn insert_at(&self, _media_item_id: i64, index: i32) -> Refusal {
        self.note(format!("InsertAt:{index}"))
    }

    fn pause(&self) -> Refusal {
        self.note("Pause")
    }

    fn unpause(&self) -> Refusal {
        self.note("Unpause")
    }

    fn can_set_gain(&self) -> bool {
        self.can_set_gain.get()
    }

    fn set_gain(&self, entry_id: i64, gain_db: f64) -> Refusal {
        self.note(format!("Gain:{entry_id}:{gain_db:.1}"))
    }

    fn set_cues(&self, entry_id: i64, cues: CuePointsDto) -> Refusal {
        self.note(format!("SetCues:{entry_id}:{}", cues.segue_ms.unwrap_or_default()))
    }

    fn clear_played(&self) -> Refusal {
        self.note("ClearPlayed")
    }

    fn clear_pending(&self) -> Refusal {
        self.note("ClearPending")
    }

    fn load_next_hour(&self) -> Refusal {
        self.note("LoadNextHour")
    }

    fn load_hour(&self, hour_start_utc: DateTime, at_current_time: bool) -> Refusal {
        let how = if at_current_time { "calée" } else { "entière" };
        self.note(format!("LoadHour:{}:{how}", hour_start_utc.naive().format("%H:%M")))
    }

    fn remove_hour(&self, hour_start_utc: DateTime) -> Refusal {
        self.note(format!("RemoveHour:{}", hour_start_utc.naive().format("%H:%M")))
    }
}

/// Pre-ecoute qui note les titres ; `accept` faux : fichier illisible.
pub struct FakePfl {
    pub accept: Cell<bool>,
    playing: Cell<bool>,
    pub played: RefCell<Vec<String>>,
}

impl FakePfl {
    pub fn new() -> Rc<Self> {
        Rc::new(Self {
            accept: Cell::new(true),
            playing: Cell::default(),
            played: RefCell::default(),
        })
    }
}

impl PflPlayer for FakePfl {
    fn is_available(&self) -> bool {
        true
    }

    fn is_playing(&self) -> bool {
        self.playing.get()
    }

    fn play(&self, item: &Line) -> Answer<Result<bool>> {
        if self.accept.get() {
            self.played.borrow_mut().push(item.title.clone());
            self.playing.set(true);
        }
        answered(Ok(self.accept.get()))
    }

    fn stop(&self) {
        self.playing.set(false);
    }
}

/// Fenetre d'antenne nue.
pub struct Bench {
    pub vm: Rc<MainViewModel>,
    pub clock: Rc<ManualUiClock>,
    pub dialogs: Rc<StubDialogService>,
}

impl Bench {
    pub fn empty() -> Self {
        let (clock, dialogs) = (ManualUiClock::new(), Rc::new(StubDialogService::default()));
        let carts = CartwallRemote::inline(Arc::new(SilentCarts::default()));
        let cartwall = CartwallViewModel::new(carts, Arc::new(EmptyStore), &*clock, dialogs.clone(), 1, false);
        let vm = MainViewModel::new(&*clock, dialogs.clone(), Rc::new(SingleSkinManager::default()), cartwall);
        Self { vm, clock, dialogs }
    }

    /// Antenne de la maquette, dans ce mode.
    pub fn demo(mode: PlayoutMode) -> Self {
        let bench = Self::empty();
        design_data::populate(&bench.vm);
        bench.vm.mode.set(mode);
        bench
    }

    /// La maquette reliee a un controleur qui note.
    pub fn recorded(mode: PlayoutMode) -> (Self, Rc<RecordingAir>) {
        let bench = Self::demo(mode);
        let air = bench.record();
        (bench, air)
    }

    pub fn record(&self) -> Rc<RecordingAir> {
        let air = Rc::new(RecordingAir::default());
        self.vm.set_air(Some(air.clone()));
        air
    }

    pub fn first(&self, status: ItemStatus) -> Line {
        let lines = self.vm.playlist.to_vec();
        lines.into_iter().find(|line| line.status.get() == status).unwrap()
    }

    pub fn count(&self, status: ItemStatus) -> usize {
        self.vm
            .playlist
            .with(|lines| lines.iter().filter(|line| line.status.get() == status).count())
    }

    pub fn last_info(&self) -> String {
        self.vm.last_info.get()
    }
}

/// Serveur en panne : ces tests posent les etats a la main.
struct DeadServer;

#[async_trait]
impl HttpTransport for DeadServer {
    async fn send(&self, _request: HttpRequest) -> Result<HttpResponse> {
        Ok(HttpResponse::new(503, Default::default(), ""))
    }
}

/// Fenetre d'antenne reliee a un serveur muet.
pub struct Linked {
    pub bench: Bench,
    pub binder: Rc<LiveStationBinder>,
    _scratch: Scratch,
}

impl Linked {
    pub fn new(role: UserRole) -> Self {
        let bench = Bench::empty();
        let options = ApiClientOptions {
            transport: Some(Arc::new(DeadServer)),
            ..ApiClientOptions::default()
        };
        let api = ApiClient::with(Url::parse("http://localhost:1").unwrap(), options);
        let link = Arc::new(HttpStationLink::new(api, "RADIO1"));
        let scratch = Scratch::new();
        let session = ClientSession::new(link.clone(), session_options(&scratch), None).unwrap();
        let user = UserDto {
            id: 1,
            username: "julie".to_owned(),
            display_name: "Julie".to_owned(),
            role,
            is_enabled: true,
            allowed_stations: vec!["RADIO1".to_owned()],
            ..UserDto::default()
        };
        let station = StationSummaryDto {
            id: 1,
            code: "RADIO1".to_owned(),
            name: "Ma Radio".to_owned(),
            time_zone: "Europe/Paris".to_owned(),
            is_enabled: true,
            media_count: 1200,
            ..StationSummaryDto::default()
        };
        let binder = LiveStationBinder::new(
            bench.vm.clone(),
            link.clone(),
            Arc::new(session),
            station,
            &user,
            &*bench.clock,
            BinderOptions::default(),
        );
        bench.vm.set_air(Some(RemoteAirController::new(link)));
        Self {
            bench,
            binder,
            _scratch: scratch,
        }
    }

    pub fn apply(&self, state: StationStateDto) {
        self.binder.apply(Arc::new(state));
    }
}

impl Drop for Linked {
    fn drop(&mut self) {
        self.binder.dispose();
    }
}

pub fn session_options(scratch: &Scratch) -> ClientSessionOptions {
    ClientSessionOptions::new(
        "poste-test",
        "Poste test",
        1,
        scratch.dir().join("cache"),
        scratch.dir().join("asrun.jsonl"),
    )
}

/// Etat d'une antenne tenue par le serveur, en AUTO.
pub fn server_state() -> StationStateDto {
    StationStateDto {
        station_id: 1,
        station_code: "RADIO1".to_owned(),
        server_utc: DateTime::utc_now(),
        lock: AirLockDto {
            station_id: 1,
            holder_kind: LockHolderKind::Server,
            holder_id: Some("server".to_owned()),
            holder_name: Some("Serveur".to_owned()),
            lease_until_utc: Some(DateTime::utc_now().add_ms(5_000)),
            forced: false,
        },
        server_on_air: true,
        ..StationStateDto::default()
    }
}

/// Serveur bouchonne : accorde l'antenne au studio et rend l'etat prepare.
struct GrantingLink {
    state: StationStateDto,
}

#[async_trait]
impl StationLink for GrantingLink {
    async fn get_state(&self) -> Result<StationStateDto> {
        Ok(self.state.clone())
    }

    async fn heartbeat(&self, _request: &HeartbeatRequest) -> Result<HeartbeatResponse> {
        Ok(HeartbeatResponse {
            accepted: true,
            server_utc: DateTime::utc_now(),
            lock: held(),
            lease_renewed: true,
            message: None,
        })
    }

    async fn request_control(&self, _client_id: &str, _client_name: &str, _force: bool) -> Result<LockResult> {
        Ok(LockResult {
            granted: true,
            lock: held(),
            token: Some(Uuid::new_v4()),
            message: None,
        })
    }

    async fn release_control(&self, _client_id: &str, _token: Uuid) -> Result<bool> {
        Ok(true)
    }

    async fn push_as_run(&self, items: &[AsRunDto]) -> Result<i32> {
        Ok(items.len() as i32)
    }
}

fn held() -> AirLockDto {
    AirLockDto {
        station_id: 1,
        holder_kind: LockHolderKind::Client,
        holder_id: Some("poste-test".to_owned()),
        holder_name: Some("Studio test".to_owned()),
        lease_until_utc: Some(DateTime::utc_now().add_ms(300_000)),
        forced: false,
    }
}

/// Moteur audio sans carte son, et son bus d'antenne. Le son n'avance que quand `sound` est libre.
fn silent_output(decoders: Arc<dyn AudioDecoderFactory>, format: AudioFormat, sound: Arc<Mutex<()>>) -> AirOutput {
    let backend = NullAudioBackend::new();
    backend.set_tap(Some(Arc::new(move |_, _| drop(sound.lock()))));
    let options = AudioEngineOptions {
        player_ring_seconds: 1,
        ..AudioEngineOptions::default()
    };
    let audio = Arc::new(AudioEngine::new(format, Arc::new(backend), decoders, options).unwrap());
    let bus = audio.create_bus("ON AIR").unwrap();
    audio
        .open_output(&bus, &AudioOutputSettings::new(AudioApi::Null, None, format, 10))
        .unwrap();
    AirOutput {
        audio,
        bus,
        player_buses: Vec::new(),
    }
}

/// Studio local qui tient l'antenne : session du poste, moteur d'automation reel, aucune carte son.
pub struct StudioLocal {
    pub session: Arc<ClientSession>,
    pub engine: Arc<AutomationEngine>,
    sound: Arc<Mutex<()>>,
}

impl StudioLocal {
    pub fn new(scratch: &Scratch, decoders: Arc<dyn AudioDecoderFactory>, format: AudioFormat) -> Self {
        let link = GrantingLink {
            state: StationStateDto {
                server_on_air: false,
                ..server_state()
            },
        };
        let options = ClientSessionOptions {
            automation: Some(AutomationOptions {
                check_files_exist: false,
                ..AutomationOptions::default()
            }),
            ..session_options(scratch)
        };
        let sound = Arc::new(Mutex::new(()));
        let session = Arc::new(ClientSession::new(Arc::new(link), options, Some(silent_output(decoders, format, sound.clone()))).unwrap());
        let taking = session.clone();
        assert!(wait(background(async move { taking.take_air(false).await })).unwrap().granted);
        let engine = session.local_engine().unwrap();
        Self { session, engine, sound }
    }

    /// Arrete le son tant que la garde vit : le reste avant l'enchainement ne bouge plus, meme sur une machine chargee.
    pub fn freeze(&self) -> MutexGuard<'_, ()> {
        self.sound.lock().unwrap()
    }
}

impl Drop for StudioLocal {
    fn drop(&mut self) {
        let session = self.session.clone();
        if !std::thread::panicking() {
            wait(background(async move {
                session.close().await;
                Ok(())
            }))
            .unwrap();
        }
    }
}
