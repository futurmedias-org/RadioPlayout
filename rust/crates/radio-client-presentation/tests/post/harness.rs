//! Un poste de demonstration complet pour les tests : horloge manuelle, audio logiciel, dossier temporaire, coquille. Meme graphe que la racine de composition,
//! sans materiel, sans serveur et sans fenetre.

// Chaque fichier de test ne se sert que d'une partie de ce module.
#![allow(dead_code)]

use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use chrono::NaiveDateTime;
use radio_audio::{
    AudioError, AudioFormat, TimeSpan,
    decoding::{AudioDecoder, AudioDecoderFactory},
    testing::SyntheticDecoderFactory,
};
use radio_automation::{
    Event,
    remote::{
        ConsoleDiscovery, ConsoleFrame, ConsoleFraming, ConsoleLink, ConsoleLinkState, ConsoleLinkStatus, ConsoleMapping, DhdRm2200dOptions,
    },
};
use radio_client_core::{ClientConfig, SharedConfig};
use radio_client_presentation::{
    abstractions::{Answer, BrowserLauncher, ClipboardService, FilePickerService, FolderLauncher, flush_disk, start},
    services::{AppUpdateService, ConfirmRequest, ConsoleService, DialogService, ManualUiClock, answered, local_now},
    session::{
        ServerLinks, SessionIdentity, SessionStores, StationAudio, StationSession, demo_media,
        demo_station_factory::{self, DemoFiles, DemoLogSetup, DemoOptions},
    },
    shell::{
        AntennaSwitchOptions, DialogHostViewModel, Page, ReadStations, RootViewModel, ScreenModules, ShellOptions, ShellViewModel,
        ToastService,
    },
    view_models::{ConnectOptions, ConnectViewModel, MainViewModel, StationItem, Stations},
};
use radio_contracts::{AccountAccess, DateTime, StationSummaryDto, UserRole, legacy_roles};
use radio_ui::model::Dispatcher;
use url::Url;
use uuid::Uuid;

/// Un tour de l'horloge de l'interface.
pub const FRAME: Duration = Duration::from_millis(40);

/// Au-dela, une reponse attendue ne viendra plus. Large : la machine des tests est partagee.
const PATIENCE: Duration = Duration::from_secs(60);

/// Fait tourner l'interface jusqu'a ce que `done` soit vrai. L'heure du fil n'avance pas : seuls les autres fils (reseau, disque) sont attendus.
#[track_caller]
pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let limit = Instant::now() + PATIENCE;
    loop {
        Dispatcher::advance(Duration::ZERO);
        if done() {
            return;
        }
        assert!(Instant::now() < limit, "rien ne vient : {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Attend une tache en faisant tourner l'interface.
#[track_caller]
pub fn wait<T: 'static>(future: impl Future<Output = T> + 'static) -> T {
    let result = Rc::new(RefCell::new(None));
    let store = result.clone();
    start(async move {
        let value = future.await;
        store.replace(Some(value));
    });
    wait_until("la fin d'une tache", || result.borrow().is_some());
    result.take().unwrap()
}

/// Laisse passer ce que les autres fils ont en cours, quand rien ne doit arriver : quelques aller-retours, sans condition a attendre.
pub fn settle() {
    for _ in 0..3 {
        Dispatcher::advance(Duration::ZERO);
        wait(radio_client_presentation::abstractions::blocking(|| {
            std::thread::sleep(Duration::from_millis(10))
        }));
    }
    Dispatcher::advance(Duration::ZERO);
}

pub fn ms(milliseconds: i64) -> TimeSpan {
    TimeSpan::from_millis(milliseconds)
}

pub fn seconds(seconds: i64) -> TimeSpan {
    TimeSpan::from_millis(seconds * 1000)
}

/// Dossier de travail jetable.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("radio-client-presentation-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub fn dir(&self) -> &Path {
        &self.0
    }

    /// Reglages neufs, ecrits dans ce dossier et jamais dans le profil.
    pub fn config(&self) -> SharedConfig {
        config_in(&self.0)
    }
}

fn config_in(folder: &Path) -> SharedConfig {
    let mut config = ClientConfig::default();
    config.storage_path = Some(folder.join("client.json"));
    config.client_name = "STUDIO-1".to_owned();
    SharedConfig::new(config)
}

impl Drop for Scratch {
    fn drop(&mut self) {
        flush_disk();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Note les adresses, n'ouvre rien a l'ecran.
#[derive(Default)]
pub struct RecordingBrowser(pub RefCell<Vec<Url>>);

impl BrowserLauncher for RecordingBrowser {
    fn open(&self, url: &Url) -> bool {
        self.0.borrow_mut().push(url.clone());
        true
    }
}

#[derive(Default)]
pub struct RecordingFolders(pub RefCell<Vec<String>>);

impl FolderLauncher for RecordingFolders {
    fn open_folder(&self, path: &str) -> bool {
        self.0.borrow_mut().push(path.to_owned());
        Path::new(path).is_dir()
    }
}

#[derive(Default)]
pub struct RecordingClipboard(pub RefCell<Option<String>>);

impl ClipboardService for RecordingClipboard {
    fn set_text(&self, text: &str) -> Answer<()> {
        self.0.replace(Some(text.to_owned()));
        answered(())
    }
}

/// Selecteur de fichiers des tests : rend les fichiers prepares, note les demandes.
#[derive(Default)]
pub struct RecordingFilePicker {
    pub files: RefCell<Option<Vec<PathBuf>>>,
    pub folder: RefCell<Option<PathBuf>>,
    pub file_to_save: RefCell<Option<PathBuf>>,
    pub suggested_name: RefCell<Option<String>>,
    pub asked: Cell<u32>,
}

impl FilePickerService for RecordingFilePicker {
    fn pick_file(&self, _title: &str, _patterns: &[&str], _initial_directory: Option<&str>) -> Answer<Option<PathBuf>> {
        self.asked.set(self.asked.get() + 1);
        answered(self.files.borrow().as_ref().and_then(|files| files.first().cloned()))
    }

    fn pick_files(&self, _title: &str, _patterns: &[&str]) -> Answer<Option<Vec<PathBuf>>> {
        self.asked.set(self.asked.get() + 1);
        answered(self.files.borrow().clone())
    }

    fn save_file(&self, _title: &str, suggested_name: &str, _patterns: &[&str]) -> Answer<Option<PathBuf>> {
        self.asked.set(self.asked.get() + 1);
        self.suggested_name.replace(Some(suggested_name.to_owned()));
        answered(self.file_to_save.borrow().clone())
    }

    fn pick_folder(&self, _title: &str, _initial_directory: Option<&str>) -> Answer<Option<PathBuf>> {
        self.asked.set(self.asked.get() + 1);
        answered(self.folder.borrow().clone())
    }
}

/// Dialogues de la fenetre et selecteurs du systeme, comme les donne la racine de composition.
struct PostDialogs {
    host: Rc<DialogHostViewModel>,
    files: Rc<RecordingFilePicker>,
}

impl DialogService for PostDialogs {
    fn confirm(&self, request: ConfirmRequest) -> Answer<bool> {
        self.host.confirm(request)
    }

    fn info(&self, title: &str, message: &str) -> Answer<()> {
        self.host.info(title, message)
    }

    fn pick_file(&self, _filter: &str, initial_directory: Option<&str>) -> Answer<Option<String>> {
        written(self.files.pick_file("Choisir un fichier", &[], initial_directory))
    }

    fn save_file(&self, _filter: &str, suggested_name: &str) -> Answer<Option<String>> {
        written(self.files.save_file("Enregistrer", suggested_name, &[]))
    }

    fn pick_folder(&self, title: &str, initial_directory: Option<&str>) -> Answer<Option<String>> {
        written(self.files.pick_folder(title, initial_directory))
    }
}

fn written(answer: Answer<Option<PathBuf>>) -> Answer<Option<String>> {
    Box::pin(async move { Some(answer.await?.to_string_lossy().into_owned()) })
}

/// Liaison de console fictive : « connectée » des `start`, trames emises a la demande.
pub struct FakeConsoleLink {
    pub options: DhdRm2200dOptions,
    status: Mutex<ConsoleLinkStatus>,
    capture: std::sync::atomic::AtomicBool,
    capture_directory: PathBuf,
    status_changed: Event<ConsoleLinkStatus>,
    frame_received: Event<ConsoleFrame>,
}

impl FakeConsoleLink {
    pub fn new(options: DhdRm2200dOptions, capture_directory: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            status: Mutex::new(ConsoleLinkStatus::idle(&options.host, options.port)),
            options,
            capture: false.into(),
            capture_directory,
            status_changed: Event::default(),
            frame_received: Event::default(),
        })
    }

    pub fn emit(&self, bytes: &[u8]) {
        self.frame_received.raise(&ConsoleFrame {
            utc: DateTime::utc_now(),
            bytes: bytes.to_vec(),
            framing: self.options.framing,
        });
    }

    pub fn set_status(&self, change: impl FnOnce(&mut ConsoleLinkStatus)) {
        let status = {
            let mut status = self.status.lock().unwrap();
            change(&mut status);
            status.clone()
        };
        self.status_changed.raise(&status);
    }
}

impl ConsoleLink for FakeConsoleLink {
    fn name(&self) -> &str {
        "dhd"
    }

    fn framing(&self) -> ConsoleFraming {
        self.options.framing
    }

    fn status(&self) -> ConsoleLinkStatus {
        self.status.lock().unwrap().clone()
    }

    fn status_changed(&self) -> &Event<ConsoleLinkStatus> {
        &self.status_changed
    }

    fn frame_received(&self) -> &Event<ConsoleFrame> {
        &self.frame_received
    }

    fn capture_enabled(&self) -> bool {
        self.capture.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn set_capture_enabled(&self, enabled: bool) {
        self.capture.store(enabled, std::sync::atomic::Ordering::SeqCst);
    }

    fn capture_directory(&self) -> &Path {
        &self.capture_directory
    }

    fn discovered(&self) -> Vec<ConsoleDiscovery> {
        Vec::new()
    }

    fn start(&self) {
        self.set_status(|status| {
            status.state = ConsoleLinkState::Connected;
            status.connected_since_utc = Some(DateTime::utc_now());
        });
    }

    fn stop(&self) {}
}

/// Signaux synthetiques, et les WAV de la demonstration (48 kHz, stereo, 16 bits) sans ffmpeg.
pub struct TestDecoders;

struct Wav {
    format: AudioFormat,
    samples: Vec<f32>,
    at: usize,
}

impl AudioDecoderFactory for TestDecoders {
    fn supports(&self, _path: &str) -> bool {
        true
    }

    fn open(&self, path: &str, target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        if !path.ends_with(".wav") {
            return SyntheticDecoderFactory::new().open(path, target);
        }
        let bytes = std::fs::read(path).map_err(|error| AudioError::FileNotFound {
            message: error.to_string(),
            path: path.to_owned(),
        })?;
        let samples = bytes[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|sample| f32::from(i16::from_le_bytes(*sample)) / 32768.0);
        Ok(Box::new(Wav {
            format: target,
            samples: samples.collect(),
            at: 0,
        }))
    }
}

impl AudioDecoder for Wav {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn total_duration(&self) -> Option<TimeSpan> {
        Some(self.format.duration_from_frames(self.samples.len() as i64 / 2))
    }

    fn seek(&mut self, position: TimeSpan) -> Result<(), AudioError> {
        self.at = (self.format.frames_from_duration(position) as usize * 2).min(self.samples.len());
        Ok(())
    }

    fn read(&mut self, interleaved: &mut [f32], frames: usize) -> Result<usize, AudioError> {
        let count = (frames * 2).min(self.samples.len() - self.at);
        interleaved[..count].copy_from_slice(&self.samples[self.at..self.at + count]);
        self.at += count;
        Ok(count / 2)
    }
}

type ConsoleScreens = Box<dyn FnOnce(ScreenModules, &Rc<ConsoleService>) -> ScreenModules>;
type PrepareSession = Box<dyn FnOnce(&Rc<StationSession>)>;

/// Ce qui change d'un poste de test a l'autre.
#[derive(Default)]
pub struct PostOptions {
    pub role: Option<UserRole>,
    pub access: Option<AccountAccess>,
    /// Dossier garde a la fermeture : le meme deux fois, c'est le poste qui redemarre.
    pub data_dir: Option<PathBuf>,
    /// Heure de la fenetre a son ouverture.
    pub now: Option<NaiveDateTime>,
    /// Instant ou la station de demonstration s'est construite, un peu avant.
    pub created: Option<NaiveDateTime>,
    pub screens: ScreenModules,
    /// Ajoute les ecrans qui commandent la console du poste.
    pub console_screens: Option<ConsoleScreens>,
    pub console: ConsoleMapping,
    pub updates: Option<Rc<AppUpdateService>>,
    /// Barre de titre d'une antenne reliee : la demonstration n'en a pas.
    pub antenna: Option<AntennaSwitchOptions>,
    /// Retouche la session avant que la coquille ne l'ouvre.
    pub prepare: Option<PrepareSession>,
    pub gestures: Option<indexmap::IndexMap<String, String>>,
    /// Recoit le LOG de la demonstration.
    pub log: Option<DemoLogSetup>,
}

pub struct DemoPost {
    scratch: Option<Scratch>,
    pub data_dir: PathBuf,
    pub clock: Rc<ManualUiClock>,
    pub dialogs: Rc<DialogHostViewModel>,
    pub session: Rc<StationSession>,
    pub toasts: Rc<ToastService>,
    pub shell: Rc<ShellViewModel>,
    pub root: Rc<RootViewModel>,
    pub files: Rc<RecordingFilePicker>,
    pub clipboard: Rc<RecordingClipboard>,
    pub folders: Rc<RecordingFolders>,
    pub browser: Rc<RecordingBrowser>,
    pub config: SharedConfig,
    pub console: Rc<ConsoleService>,
    pub links: Rc<RefCell<Vec<Arc<FakeConsoleLink>>>>,
    audio: Arc<StationAudio>,
    now: Cell<NaiveDateTime>,
    closed: Cell<bool>,
}

impl DemoPost {
    pub fn new() -> Self {
        Self::open(PostOptions::default())
    }

    pub fn of_role(role: UserRole) -> Self {
        Self::open(PostOptions {
            role: Some(role),
            ..PostOptions::default()
        })
    }

    pub fn open(options: PostOptions) -> Self {
        let scratch = options.data_dir.is_none().then(Scratch::new);
        let data_dir = scratch
            .as_ref()
            .map_or_else(|| options.data_dir.clone().unwrap(), |scratch| scratch.dir().to_owned());
        let config = config_in(&data_dir);
        let opening = options.now.unwrap_or_else(local_now);

        let clock = ManualUiClock::new();
        let dialogs = DialogHostViewModel::new();
        let dialog_service: Rc<dyn DialogService> = dialogs.clone();
        let audio = StationAudio::create_software(Arc::new(TestDecoders)).unwrap();
        let sounds = demo_media::synthesize(&data_dir.join("demo-media")).unwrap();
        let demo = DemoFiles::open(&data_dir, sounds).unwrap();
        let session = demo_station_factory::create(
            &*clock,
            &dialog_service,
            &audio,
            &demo,
            DemoOptions {
                role: options.role,
                access: options.access,
                now: options.created.or(Some(opening)),
                log: options.log,
                ..DemoOptions::default()
            },
        );
        wait(session.cartwall.clone().load()).unwrap();
        if let Some(prepare) = options.prepare {
            prepare(&session);
        }

        let toasts = ToastService::new(&*clock);
        let links = Rc::new(RefCell::new(Vec::new()));
        let console = {
            let (links, captures) = (links.clone(), data_dir.join("console"));
            let mapping = ConsoleMapping {
                storage_path: Some(data_dir.join("console.json")),
                ..options.console
            };
            let factory = move |options: DhdRm2200dOptions| -> Arc<dyn ConsoleLink> {
                let link = FakeConsoleLink::new(options, captures.clone());
                links.borrow_mut().push(link.clone());
                link
            };
            ConsoleService::new(mapping, Rc::new(factory), Rc::new(|_| {}))
        };
        let (files, clipboard, folders, browser) = <(
            Rc<RecordingFilePicker>,
            Rc<RecordingClipboard>,
            Rc<RecordingFolders>,
            Rc<RecordingBrowser>,
        )>::default();
        let screens = match options.console_screens {
            Some(add) => add(options.screens, &console),
            None => options.screens,
        };
        let shell = ShellViewModel::new(
            session.clone(),
            clock.clone(),
            toasts.clone(),
            dialogs.clone(),
            browser.clone(),
            options.gestures.as_ref(),
            ShellOptions {
                dialogs: Some(Rc::new(PostDialogs {
                    host: dialogs.clone(),
                    files: files.clone(),
                })),
                files: Some(files.clone()),
                clipboard: Some(clipboard.clone()),
                folders: Some(folders.clone()),
                console: Some(console.clone()),
                screens,
                updates: options.updates,
                antenna: options.antenna,
                ..ShellOptions::new(config.clone(), data_dir.clone())
            },
        );
        let root = root_of(&config, &shell);
        let post = Self {
            scratch,
            data_dir,
            clock,
            dialogs,
            session,
            toasts,
            shell,
            root,
            files,
            clipboard,
            folders,
            browser,
            config,
            console,
            links,
            audio,
            now: Cell::new(opening),
            closed: Cell::default(),
        };
        post.tick(3);
        post
    }

    pub fn main(&self) -> Rc<MainViewModel> {
        self.session.main.clone()
    }

    pub fn now(&self) -> NaiveDateTime {
        self.now.get()
    }

    /// Fait avancer l'horloge de l'interface (25 Hz) et vide la file du fil.
    pub fn tick(&self, frames: u32) {
        for _ in 0..frames {
            self.now.set(self.now.get() + FRAME);
            self.clock.advance_to(ms(40), self.now.get());
            Dispatcher::advance(FRAME);
        }
        Dispatcher::advance(Duration::ZERO);
    }

    /// Fait tourner l'horloge jusqu'a ce que `done` soit vrai.
    #[track_caller]
    pub fn tick_until(&self, what: &str, mut done: impl FnMut() -> bool) {
        let limit = Instant::now() + PATIENCE;
        while !done() {
            assert!(Instant::now() < limit, "rien ne vient : {what}");
            self.tick(1);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Attend que le moteur ait ouvert les sons des cases, sans avancer l'heure.
    pub fn wait_for_carts(&self) {
        let cartwall = self.session.cartwall.clone();
        wait_until("les durees des carts", || {
            self.clock.advance_to(TimeSpan::ZERO, self.now.get());
            let pages = cartwall.pages.to_vec();
            let mut cells = pages.iter().take(2).flat_map(|page| page.cells.to_vec());
            cells.all(|cell| !cell.has_content.get() || !cell.remaining_text.get().is_empty())
        });
    }

    /// Repond au dialogue affiche, ou a celui qui va venir : vrai = le verbe. Rend sa question.
    #[track_caller]
    pub fn answer(&self, confirm: bool) -> String {
        wait_until("un dialogue", || self.dialogs.current.get().is_some());
        let dialog = self.dialogs.current.get().unwrap();
        let command = if confirm { &dialog.confirm_command } else { &dialog.cancel_command };
        command.execute(&radio_ui::value::Value::Null);
        Dispatcher::advance(Duration::ZERO);
        dialog.request.question.clone()
    }

    pub fn close(&self) {
        if self.closed.replace(true) {
            return;
        }
        self.console.dispose();
        let session = self.session.clone();
        wait(async move { session.dispose().await });
        self.audio.dispose();
    }
}

/// La coquille d'une antenne reliee, sur les ViewModels de la demonstration.
pub struct LiveShell {
    pub shell: Rc<ShellViewModel>,
    pub session: Rc<StationSession>,
    /// Changements d'antenne demandes : (indicatif, studio local).
    pub switches: Rc<RefCell<Vec<(String, bool)>>>,
    /// Refus que rendra le prochain changement.
    pub refusal: Rc<RefCell<Option<String>>>,
    pub signed_out: Rc<Cell<u32>>,
}

/// Retouches d'une antenne reliee.
#[derive(Default)]
pub struct LiveOptions {
    pub stations: Vec<StationSummaryDto>,
    pub role: Option<UserRole>,
    pub access: Option<AccountAccess>,
    pub code: Option<&'static str>,
    pub links: ServerLinks,
    pub read_stations: Option<ReadStations>,
    pub updates: Option<Rc<AppUpdateService>>,
}

pub fn station(code: &str, name: &str, state: &str) -> StationSummaryDto {
    StationSummaryDto {
        id: code.bytes().fold(7, |id, byte| (id * 31 + i32::from(byte)) & 0xFFFF),
        code: code.to_owned(),
        name: name.to_owned(),
        time_zone: "Europe/Paris".to_owned(),
        is_enabled: true,
        media_count: 10,
        hosted: Some(true),
        state: Some(state.to_owned()),
        ..StationSummaryDto::default()
    }
}

impl DemoPost {
    pub fn live(&self, options: LiveOptions) -> LiveShell {
        let demo = &self.session;
        let stores = SessionStores {
            cues: demo.cues.clone(),
            media: demo.media.clone(),
            log: demo.log.clone(),
            voice_tracks: demo.voice_tracks.clone(),
            airchecks: demo.airchecks.clone(),
        };
        let identity = SessionIdentity {
            is_demo: false,
            station_id: demo.station_id,
            station_code: options.code.unwrap_or("RADIO").to_owned(),
            user_name: "julie".to_owned(),
            access: options
                .access
                .unwrap_or_else(|| legacy_roles::access(options.role.unwrap_or(UserRole::Host), None, true)),
            api_base: Some(Url::parse("https://serveur.exemple:8443").unwrap()),
        };
        let session = StationSession::new(demo.main.clone(), demo.cartwall.clone(), stores, identity, options.links);
        session.set_media_cues(demo.media_cues());
        if let Some(pfl) = demo.media_pfl() {
            session.set_media_pfl(pfl);
        }
        demo.main.station_name.set("RADIO");
        let (switches, refusal, signed_out) = <(Rc<RefCell<Vec<(String, bool)>>>, Rc<RefCell<Option<String>>>, Rc<Cell<u32>>)>::default();
        let stations: Stations = Rc::default();
        stations.extend(options.stations.into_iter().map(StationItem::new));
        let antenna = AntennaSwitchOptions {
            stations,
            switch_to: {
                let (switches, refusal) = (switches.clone(), refusal.clone());
                Rc::new(move |station: StationSummaryDto, studio_local| {
                    switches.borrow_mut().push((station.code, studio_local));
                    answered(refusal.borrow().clone())
                })
            },
            sign_out: Some({
                let signed_out = signed_out.clone();
                Rc::new(move || {
                    signed_out.set(signed_out.get() + 1);
                    answered(())
                })
            }),
            read_stations: options.read_stations,
        };
        let shell = ShellViewModel::new(
            session.clone(),
            self.clock.clone(),
            self.toasts.clone(),
            self.dialogs.clone(),
            self.browser.clone(),
            None,
            ShellOptions {
                dialogs: Some(Rc::new(PostDialogs {
                    host: self.dialogs.clone(),
                    files: self.files.clone(),
                })),
                files: Some(self.files.clone()),
                clipboard: Some(self.clipboard.clone()),
                folders: Some(self.folders.clone()),
                antenna: Some(antenna),
                updates: options.updates,
                ..ShellOptions::new(self.config.clone(), self.data_dir.clone())
            },
        );
        self.root.page.set(Page::Shell(shell.clone()));
        self.tick(3);
        LiveShell {
            shell,
            session,
            switches,
            refusal,
            signed_out,
        }
    }
}

impl Drop for DemoPost {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.close();
        }
    }
}

fn root_of(config: &SharedConfig, shell: &Rc<ShellViewModel>) -> Rc<RootViewModel> {
    let connect = ConnectViewModel::new(config, ConnectOptions::default());
    let (demo, live) = (Rc::downgrade(shell), Rc::downgrade(shell));
    let of = |shell: &std::rc::Weak<ShellViewModel>| answered(shell.upgrade().ok_or_else(|| "poste ferme".to_owned()));
    let root = RootViewModel::new(connect, Rc::new(move || of(&demo)), Rc::new(move |_| of(&live)));
    root.page.set(Page::Shell(shell.clone()));
    root
}
