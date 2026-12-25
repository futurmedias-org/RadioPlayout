//! Assemble les services du poste. Aucune logique ici. Les tests construisent le meme graphe, avec une horloge manuelle et l'audio logiciel.

use std::{
    cell::RefCell,
    fmt, fs,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
    time::{Duration, Instant},
};

use radio_automation::remote::{ConsoleMapping, DhdRm2200dDevice};
use radio_client_core::{
    SharedConfig,
    api::{api_client::ApiClient, server_certificate_policy::ServerCertificatePolicy},
    client_config::AudioBusConfig,
    settings::BusKind,
};
use radio_client_presentation::{
    abstractions::{Answer, BrowserLauncher, FilePickerService, LocalEvent, background, blocking, listen, start},
    airchecks::AircheckScreenViewModel,
    editors::{CueEditorScreenViewModel, MixEditorScreenViewModel, VoiceTrackScreenViewModel},
    help::HelpScreenViewModel,
    library::MediaLibraryScreenViewModel,
    programming::ProgrammingScreenViewModel,
    services::{AppUpdateService, ConsoleService, DialogService, MediaBrowserSettings, SessionUiClock, UiClock, UpdateChannel},
    session::StationSession,
    settings::{PosteAudioOutputs, PosteSettingsOptions, PosteSettingsScreenViewModel},
    shell::{
        AntennaSwitchOptions, DialogHostViewModel, RootViewModel, ScreenModules, Severity, ShellOptions, ShellViewModel, ToastService,
        ToastShow,
    },
    view_models::{ConnectOptions, ConnectViewModel, ConnectionResult},
};
use radio_ui::{
    model::{Dispatcher, Observable, Timer, watch},
    ui::Ui,
};

use super::{audio_host::AudioHost, station_launcher::StationLauncher};
use crate::{
    design,
    log::Log,
    platform::{
        services::{PostClipboard, PostDialogs, PostFilePicker, SystemLauncher, SystemUiClock},
        updates::VelopackChannel,
    },
};

/// Ce qui change entre le poste et ses tests.
pub struct HostOptions {
    pub data_dir: PathBuf,
    /// Pas de carte son : l'horloge logicielle.
    pub is_audio_simulated: bool,
    /// `None` : celle du poste, a lancer par [`AppHost::start_clock`].
    pub clock: Option<Rc<dyn UiClock>>,
    /// `None` : le flux du serveur, si le poste est installe.
    pub updates: Option<Arc<dyn UpdateChannel>>,
    pub browser: Rc<dyn BrowserLauncher>,
    /// L'apparence que reglent les Paramètres.
    pub ui: Rc<Ui>,
}

impl HostOptions {
    pub fn new(data_dir: PathBuf, ui: Rc<Ui>) -> Self {
        Self {
            data_dir,
            ui,
            is_audio_simulated: false,
            clock: None,
            updates: None,
            browser: Rc::new(SystemLauncher),
        }
    }
}

pub struct AppHost {
    pub data_dir: PathBuf,
    pub config: SharedConfig,
    pub log: Log,
    pub audio: Arc<AudioHost>,
    pub toasts: Rc<ToastService>,
    pub dialogs: Rc<DialogHostViewModel>,
    pub updates: Rc<AppUpdateService>,
    pub root: Rc<RootViewModel>,
    /// Les couleurs du poste ont change : les fenetres ouvertes sont a redessiner.
    pub theme_changed: LocalEvent<()>,
    ui: Rc<Ui>,
    this: Weak<Self>,
    system_clock: Rc<SystemUiClock>,
    clock: Rc<dyn UiClock>,
    dialog_service: Rc<dyn DialogService>,
    files: Rc<dyn FilePickerService>,
    browser: Rc<dyn BrowserLauncher>,
    launcher: Rc<StationLauncher>,
    /// Console de studio : sa liaison s'ouvre avec la premiere antenne, et reste.
    console: RefCell<Option<Rc<ConsoleService>>>,
    _certificate_notice: radio_client_presentation::abstractions::Subscription,
    /// Carte son qui ne repond plus.
    audio_alert: Rc<Observable<Option<String>>>,
    audio_timer: RefCell<Option<Timer>>,
}

impl fmt::Debug for AppHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AppHost({})", self.data_dir.display())
    }
}

impl AppHost {
    pub fn new(options: HostOptions) -> Result<Rc<Self>, String> {
        let data_dir = options.data_dir;
        fs::create_dir_all(&data_dir).map_err(|error| format!("Dossier du poste « {} » : {error}", data_dir.display()))?;
        // client.json du dossier du poste, jamais celui du profil quand le dossier est redirige.
        let config = SharedConfig::load(Some(&data_dir.join("client.json")));
        let log = Log::new(&data_dir);
        let system_clock = Rc::new(SystemUiClock::default());
        let clock = options.clock.unwrap_or_else(|| system_clock.clone());
        let files: Rc<dyn FilePickerService> = Rc::new(PostFilePicker::default());
        let dialogs = DialogHostViewModel::new();
        let dialog_service: Rc<dyn DialogService> = Rc::new(PostDialogs::new(dialogs.clone(), files.clone()));
        let audio = AudioHost::new(&config, &log, options.is_audio_simulated, &data_dir).map_err(|error| error.to_string())?;
        let launcher = StationLauncher::new(
            config.clone(),
            audio.clone(),
            clock.clone(),
            dialog_service.clone(),
            &data_dir,
            log.clone(),
        );

        let certificates = Arc::new(ServerCertificatePolicy::new(&config));
        let writer = log.clone();
        let certificate_notice = listen(&certificates, ServerCertificatePolicy::notice, move |notice: &str| {
            writer.write(notice)
        });
        let (feed, writer) = (config.clone(), log.clone());
        let channel = options
            .updates
            .unwrap_or_else(|| Arc::new(VelopackChannel::new(Some(certificates.clone()))));
        let updates = AppUpdateService::new(
            channel,
            Rc::new(move || feed.read(|config| config.effective_update_url())),
            Some(Rc::new(move |message| writer.write(message))),
        );
        let trust = certificates.clone();
        let connect = ConnectViewModel::new(
            &config,
            ConnectOptions {
                api_factory: Some(Rc::new(move |url| ApiClient::new(url, Some(trust.clone())))),
                certificates: Some(certificates),
                keeper: None,
            },
        );
        connect.updates.set(Some(updates.clone()));

        Ok(Rc::new_cyclic(|this: &Weak<Self>| {
            let (demo, live) = (this.clone(), this.clone());
            let root = RootViewModel::new(
                connect,
                Rc::new(move || {
                    let host = demo.upgrade();
                    Box::pin(async move { host.ok_or("Poste fermé")?.open_demo().await })
                }),
                Rc::new(move |opened| {
                    let host = live.upgrade();
                    Box::pin(async move { host.ok_or("Poste fermé")?.open_live(opened).await })
                }),
            );
            Self {
                toasts: ToastService::new(&*clock),
                data_dir,
                config,
                log,
                audio,
                dialogs,
                updates,
                root,
                theme_changed: LocalEvent::new(),
                ui: options.ui,
                this: this.clone(),
                system_clock,
                clock,
                dialog_service,
                files,
                browser: options.browser,
                launcher,
                console: RefCell::default(),
                _certificate_notice: certificate_notice,
                audio_alert: Rc::default(),
                audio_timer: RefCell::default(),
            }
        }))
    }

    pub fn start_clock(&self) {
        self.system_clock.start();
        if !self.audio.is_software() {
            let host = self.this.clone();
            let timer = Dispatcher::every(Duration::from_millis(500), move || {
                if let Some(host) = host.upgrade() {
                    host.show_audio_alert(host.audio.supervise(Dispatcher::now()));
                }
            });
            self.audio_timer.replace(Some(timer));
        }
    }

    /// Dit une fois qu'une carte son ne repond plus, puis qu'elle est revenue ; la bande d'etat garde l'alerte entre les deux.
    pub fn show_audio_alert(&self, alert: Option<String>) {
        if self.audio_alert.get() == alert {
            return;
        }
        match &alert {
            Some(text) => {
                self.log.write(&format!("Audio : {}", text.replace('\n', " | ")));
                self.toasts.show("Sortie son coupée", Severity::Error, Some(text));
            }
            None => {
                self.log.write("Audio : toutes les sorties répondent de nouveau");
                self.toasts.show("Sortie son rétablie", Severity::Info, None);
            }
        }
        self.audio_alert.set(alert);
    }

    async fn open_demo(&self) -> Result<Rc<ShellViewModel>, String> {
        let session = self.launcher.open_demo().await?;
        self.shell(session, self.clock.clone(), None).await
    }

    async fn open_live(&self, opened: ConnectionResult) -> Result<Rc<ShellViewModel>, String> {
        // Une horloge par antenne : fermer la session coupe d'un coup tous les ecrans qui s'y sont abonnes.
        let clock = Rc::new(SessionUiClock::new(&*self.clock));
        let session = match self.launcher.open_live(&opened, &clock).await {
            Ok(session) => session,
            Err(error) => {
                clock.dispose();
                return Err(error);
            }
        };
        let ticking = clock.clone();
        session.own(move || {
            ticking.dispose();
            Box::pin(std::future::ready(()))
        });
        let (switching, leaving) = (Rc::downgrade(&self.root), Rc::downgrade(&self.root));
        let api = opened.api.clone();
        let antenna = AntennaSwitchOptions {
            stations: self.root.connect.shared_stations(),
            switch_to: Rc::new(move |station, studio_local| {
                let root = switching.upgrade();
                Box::pin(async move { root?.switch(&station, studio_local).await })
            }),
            sign_out: Some(Rc::new(move || {
                let root = leaving.upgrade();
                Box::pin(async move {
                    if let Some(root) = root {
                        root.logout().await;
                    }
                })
            })),
            // La barre de titre relit l'etat des stations du compte avec le client de cette session.
            read_stations: Some(Rc::new(move || {
                let api = api.clone();
                Box::pin(background(async move { api.fetch_stations().await }))
            })),
        };
        self.shell(session, clock, Some(antenna)).await
    }

    async fn shell(
        &self,
        session: Rc<StationSession>,
        clock: Rc<dyn UiClock>,
        antenna: Option<AntennaSwitchOptions>,
    ) -> Result<Rc<ShellViewModel>, String> {
        let console = self.console().await;
        let preferences = self.data_dir.join("media-browser.json");
        let columns = blocking(move || MediaBrowserSettings::load(preferences)).await;
        let columns = Rc::new(columns.ok_or("Réglages de la médiathèque non lus")?);
        // Antenne ouverte : plus jamais de redemarrage propose ; une version telechargee se signale par la puce « MISE À JOUR PRÊTE » et s'applique a la
        // sortie.
        self.updates.set_antenna_open(true);
        let updates = self.updates.clone();
        let ready = move || updates.is_downloaded().then(|| updates.available_version.get()).flatten();
        session.main.ready_update_version.set(ready());
        let main = Rc::downgrade(&session.main);
        session.keep(watch(ready, move |version| {
            if let Some(main) = main.upgrade() {
                main.ready_update_version.set(version.clone());
            }
        }));
        let (alert, main) = (self.audio_alert.clone(), Rc::downgrade(&session.main));
        session.main.audio_alert.set(alert.get());
        session.keep(watch(
            move || alert.get(),
            move |alert| {
                if let Some(main) = main.upgrade() {
                    main.audio_alert.set(alert.clone());
                }
            },
        ));
        let log = self.log.clone();
        let options = ShellOptions {
            dialogs: Some(self.dialog_service.clone()),
            files: Some(self.files.clone()),
            clipboard: Some(Rc::new(PostClipboard::default())),
            folders: Some(Rc::new(SystemLauncher)),
            screens: self.screens(columns, &console),
            console: Some(console),
            log: Rc::new(move |message| log.write(message)),
            updates: Some(self.updates.clone()),
            antenna,
            ..ShellOptions::new(self.config.clone(), self.data_dir.clone())
        };
        let gestures = self.config.read(|config| config.shortcuts.clone());
        Ok(ShellViewModel::new(
            session,
            clock,
            self.toasts.clone(),
            self.dialogs.clone(),
            self.browser.clone(),
            Some(&gestures),
            options,
        ))
    }

    /// Les ecrans du rail.
    fn screens(&self, columns: Rc<MediaBrowserSettings>, console: &Rc<ConsoleService>) -> ScreenModules {
        let (moving, painting, ui) = (self.ui.clone(), self.this.clone(), self.ui.clone());
        let settings = PosteSettingsOptions {
            catalog: self.audio.clone(),
            outputs: Some(Rc::new(ListeningOutputs(self.audio.clone()))),
            updates: Some(self.updates.clone()),
            console: Some(console.clone()),
            system_reduces_motion: Rc::new(design::system_reduces_motion),
            apply_motion: Rc::new(move |always| moving.set_reduced_motion(always || design::system_reduces_motion())),
            apply_theme: Some(Rc::new(move |palette| {
                design::apply(&ui, palette);
                if let Some(host) = painting.upgrade() {
                    host.theme_changed.raise(&());
                }
                Ok(())
            })),
            ..PosteSettingsOptions::default()
        };
        ScreenModules::default()
            .with("programmation", ProgrammingScreenViewModel::new)
            .with("mediatheque", move |site| MediaLibraryScreenViewModel::new(site, columns.clone()))
            .with("cue", CueEditorScreenViewModel::new)
            .with("mix", MixEditorScreenViewModel::new)
            .with("voicetrack", VoiceTrackScreenViewModel::new)
            .with("piges", AircheckScreenViewModel::new)
            .with("aide", HelpScreenViewModel::new)
            .with("parametres", move |site| PosteSettingsScreenViewModel::new(site, settings.clone()))
    }

    async fn console(&self) -> Rc<ConsoleService> {
        if let Some(console) = &*self.console.borrow() {
            return console.clone();
        }
        let file = self.data_dir.join("console.json");
        let mapping = blocking(move || ConsoleMapping::load(Some(&file))).await.unwrap_or_default();
        if let Some(console) = &*self.console.borrow() {
            return console.clone();
        }
        let (captures, log) = (self.data_dir.join("console"), self.log.clone());
        let console = ConsoleService::new(
            mapping,
            Rc::new(move |mut options| {
                options.capture_directory.get_or_insert_with(|| captures.clone());
                Arc::new(DhdRm2200dDevice::new(options))
            }),
            Rc::new(move |message| log.write(message)),
        );
        console.start();
        self.console.replace(Some(console.clone()));
        console
    }

    /// Fermeture du poste : l'antenne d'abord, avec un delai, puis les services.
    pub fn shut_down(&self) {
        if let Some(shell) = self.root.shell() {
            let session = shell.session.clone();
            wait_at_most(Duration::from_secs(3), async move { session.dispose().await });
        }
        self.updates.on_exit();
        self.updates.dispose();
        self.system_clock.stop();
        self.audio_timer.take();
        if let Some(console) = self.console.take() {
            console.dispose();
        }
        self.audio.dispose();
        radio_client_presentation::abstractions::flush_disk();
    }

    /// Ouvre la demonstration (« --demo »).
    pub fn start_demo(&self) {
        let root = self.root.clone();
        start(async move { root.open_demo().await });
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }
}

/// Sorties d'ecoute reglees dans les Paramètres. Un pilote s'ouvre sur le fil de l'interface, comme au demarrage : ASIO le demande.
struct ListeningOutputs(Arc<AudioHost>);

impl PosteAudioOutputs for ListeningOutputs {
    fn is_software(&self) -> bool {
        self.0.is_software()
    }

    fn reopen(&self, bus: BusKind, settings: AudioBusConfig) -> Answer<Result<String, String>> {
        let opened = self.0.reopen(bus, &settings).map_err(|error| error.to_string());
        Box::pin(std::future::ready(opened))
    }

    fn test(&self, bus: BusKind, settings: AudioBusConfig) -> Answer<Option<String>> {
        self.0.test(bus, settings)
    }
}

/// Fait vivre le fil de l'interface, sans fenetre, jusqu'a la fin d'une tache ou du delai.
fn wait_at_most(limit: Duration, task: impl Future<Output = ()> + 'static) {
    const STEP: Duration = Duration::from_millis(5);
    let done = Rc::new(std::cell::Cell::new(false));
    let end = done.clone();
    start(async move {
        task.await;
        end.set(true);
    });
    let begin = Instant::now();
    while !done.get() && begin.elapsed() < limit {
        Dispatcher::advance(STEP);
        if !done.get() {
            std::thread::sleep(STEP);
        }
    }
}
