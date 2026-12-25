use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
};

use radio_client_core::listen_volume::ListenVolumes;
use radio_contracts::DateTime;
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, Trigger, watch},
};
use url::Url;

use super::{
    AntennaSwitcherViewModel, ComingSoonScreenViewModel, CommandPaletteViewModel, DialogHostViewModel, NavigationItem, Screen, ScreenRef,
    ScreenSite, Severity, ShellOptions, ShortcutBinding, StatusBandViewModel, ToastService, ToastShow, command_palette_view_model::fold,
    shortcut_map,
};
use crate::{
    abstractions::{Answer, BrowserLauncher, Keep, LocalEvent},
    antenne::{AntenneScreenViewModel, CartwallScreenViewModel},
    services::{AppUpdateService, ConsoleService, DialogService, MainViewModelConsoleActions, UiClock, station_hosting_text},
    session::StationSession,
    shortcuts::shortcut_catalog::{self as catalog, Gestures},
    view_models::{ConnectViewModel, ListenVolumesViewModel, MainViewModel, transport_lock},
};

mod detach;
mod palette;
mod reconnect;

/// Une entree du rail : cle, libelle, icone, premiere d'un groupe.
type Entry = (&'static str, &'static str, &'static str, bool);

const NAVIGATION: [Entry; 9] = [
    ("antenne", "Antenne", "Icon.radio-tower", false),
    ("cartoucheur", "Cartoucheur", "Icon.layout-grid", false),
    ("programmation", "Programmation", "Icon.calendar-clock", false),
    ("mediatheque", "Médiathèque", "Icon.library-big", false),
    ("piges", "Piges", "Icon.archive", false),
    // Editeurs : ouverts sur un element ; sans element, un etat vide dit comment les ouvrir.
    ("cue", "Cue", "Icon.audio-waveform", true),
    ("mix", "Mix", "Icon.blend", false),
    ("voicetrack", "Voice track", "Icon.mic", false),
    (ADMINISTRATION, "Administration", "Icon.shield-check", true),
];

/// Bas du rail : ce qui concerne le poste lui-meme.
const UTILITIES: [Entry; 2] = [
    ("parametres", "Paramètres", "Icon.settings", false),
    ("aide", "Aide", "Icon.info", false),
];

/// La seule entree qui ouvre le navigateur.
const ADMINISTRATION: &str = "administration";

/// Cle du catalogue de la touche du micro.
const MICROPHONE: &str = "Microphone";

/// Ordre dans lequel la fermeture du poste interroge les ecrans.
const CLOSING_ORDER: [&str; 6] = ["programmation", "cue", "mix", "voicetrack", "parametres", "piges"];

/// Coquille du poste : barre de titre, rail de navigation, ecran courant, bande d'etat, palette de commandes, bandeaux et dialogues. Construite sur une
/// [`StationSession`] ; aucune logique d'antenne ici, elle est dans [`MainViewModel`]. Les ecrans viennent de [`ScreenModules`](super::ScreenModules).
pub struct ShellViewModel {
    this: Weak<Self>,
    browser: Rc<dyn BrowserLauncher>,
    dialog_service: Rc<dyn DialogService>,
    keep: Keep,
    nav: HashMap<&'static str, Rc<NavigationItem>>,
    gestures: RefCell<Gestures>,
    shortcuts: RefCell<Rc<Vec<ShortcutBinding>>>,
    shortcuts_changed: Trigger,

    pub session: Rc<StationSession>,
    pub toasts: Rc<ToastService>,
    pub dialogs: Rc<DialogHostViewModel>,
    pub status: Rc<StatusBandViewModel>,
    pub palette: Rc<CommandPaletteViewModel>,
    antenna: OnceCell<Rc<AntennaSwitcherViewModel>>,
    pub antenne: Rc<AntenneScreenViewModel>,
    pub cartwall: Rc<CartwallScreenViewModel>,
    pub navigation: ObservableList<Rc<NavigationItem>>,
    /// Bas du rail : Parametres et Aide.
    pub utility_navigation: ObservableList<Rc<NavigationItem>>,
    pub current_screen: Observable<Option<ScreenRef>>,
    /// Ecrans affiches chacun dans sa fenetre ; la vue ouvre et ferme ces fenetres en suivant cette liste.
    pub detached_screens: ObservableList<ScreenRef>,
    /// Une navigation a abouti sur cet ecran : sa fenetre passe devant.
    pub screen_focus_requested: LocalEvent<ScreenRef>,

    updates: Option<Rc<AppUpdateService>>,
    utc_now: Rc<dyn Fn() -> DateTime>,
    since_code_check: Cell<radio_audio::TimeSpan>,
    warned_for: Cell<Option<DateTime>>,
    /// Ecran de reconnexion ouvert a cote de l'antenne.
    pub reconnection: Observable<Option<Rc<ConnectViewModel>>>,
    /// Le code du telephone est attendu ; relu chaque seconde.
    pub is_code_due: Observable<bool>,

    pub navigate_command: Command,
    pub open_admin_command: Command,
    pub open_help_command: Command,
    pub detach_current_command: Command,
    pub bring_back_command: Command,
    pub toggle_detach_command: Command,
    pub enter_code_command: Command,
}

bindable!(ShellViewModel {
    fn main, toasts, dialogs, status, palette, fn antenna, antenne, cartwall, navigation, utility_navigation, fn current_screen, detached_screens,
    fn show_on_air_strip, fn is_on_air, fn is_demo, fn demo_label, fn demo_detail, fn user_label, fn user_name, fn connection_label, fn connection_severity,
    fn connection_icon_key, fn connection_detail, fn is_connection_quiet, fn can_detach_current, reconnection, fn is_reconnecting,
    fn show_session_expired_banner, is_code_due, fn show_code_due_banner, fn code_due_text, fn code_due_detail, navigate_command, open_admin_command,
    open_help_command, detach_current_command, bring_back_command, toggle_detach_command, enter_code_command,
});

impl fmt::Debug for ShellViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ShellViewModel({}, {:?})", self.session.station_code, self.current_screen.get())
    }
}

impl ShellViewModel {
    /// `gestures` : raccourcis changes dans les Parametres (`config.shortcuts`).
    pub fn new(
        session: Rc<StationSession>,
        clock: Rc<dyn UiClock>,
        toasts: Rc<ToastService>,
        dialogs: Rc<DialogHostViewModel>,
        browser: Rc<dyn BrowserLauncher>,
        gestures: Option<&indexmap::IndexMap<String, String>>,
        options: ShellOptions,
    ) -> Rc<Self> {
        let main = session.main.clone();
        let dialog_service = options.dialogs.clone().unwrap_or_else(|| dialogs.clone());
        // Avant les ecrans qui montrent ces volumes.
        let volumes = session
            .studio()
            .map_or_else(|| Arc::new(ListenVolumes::new()), |studio| studio.listen.clone());
        let listening = ListenVolumesViewModel::new(&volumes, Some(&options.config), Some(clock.clone()));
        session.set_listening(listening.clone());
        let station_code = if session.is_demo { "" } else { session.station_code.as_str() };
        let antenne = AntenneScreenViewModel::with(main.clone(), &*clock, Some(listening.pfl.clone()), station_code);
        let cartwall = CartwallScreenViewModel::new(main.cartwall.clone());
        let gestures = catalog::resolve(gestures);
        let shortcuts = Rc::new(shortcut_map::for_antenna(&main, Some(&gestures), false));

        let shell = Rc::new_cyclic(|this: &Weak<Self>| {
            let navigate_command = Command::with(this, |shell: &Self, key: String| shell.navigate(&key));
            let open_admin_command = Command::new(this, Self::open_admin);
            let toggle_detach_command = Command::with(this, |shell: &Self, key: String| shell.toggle_detach(&key));
            let site = ScreenSite {
                session: session.clone(),
                clock: clock.clone(),
                dialogs: dialog_service.clone(),
                files: options.files.clone(),
                clipboard: options.clipboard.clone(),
                folders: options.folders.clone(),
                data_dir: options.data_dir.clone(),
                config: options.config.clone(),
                shell: this.clone(),
            };
            let entry = |&(key, label, icon_key, is_group_start): &Entry| {
                let is_external = key == ADMINISTRATION;
                let screen = match key {
                    "antenne" => Some(ScreenRef::new(antenne.clone())),
                    "cartoucheur" => Some(ScreenRef::new(cartwall.clone())),
                    ADMINISTRATION => None,
                    key => Some(
                        options
                            .screens
                            .create(key, &site)
                            .unwrap_or_else(|| coming_soon(key, label, icon_key)),
                    ),
                };
                Rc::new(NavigationItem {
                    key,
                    label,
                    icon_key,
                    gesture: Observable::new(if key == "aide" {
                        catalog::display("Ctrl+F1")
                    } else {
                        String::new()
                    }),
                    screen,
                    is_selected: Observable::default(),
                    is_enabled: Observable::new(true),
                    is_group_start,
                    tool_tip: Observable::default(),
                    is_detached: Observable::default(),
                    command: if is_external {
                        open_admin_command.clone()
                    } else {
                        navigate_command.clone()
                    },
                    detach_command: toggle_detach_command.clone(),
                })
            };
            let navigation: Vec<_> = NAVIGATION.iter().map(entry).collect();
            let utilities: Vec<_> = UTILITIES.iter().map(entry).collect();
            Self {
                this: this.clone(),
                browser,
                dialog_service,
                keep: Keep::default(),
                nav: navigation.iter().chain(&utilities).map(|item| (item.key, item.clone())).collect(),
                gestures: RefCell::new(gestures),
                shortcuts: RefCell::new(shortcuts),
                shortcuts_changed: Trigger::default(),
                status: StatusBandViewModel::new(main.clone(), session.is_demo),
                palette: CommandPaletteViewModel::new(),
                antenna: OnceCell::new(),
                antenne,
                cartwall,
                navigation: list_of(navigation),
                utility_navigation: list_of(utilities),
                current_screen: Observable::default(),
                detached_screens: ObservableList::new(),
                screen_focus_requested: LocalEvent::new(),
                updates: options.updates.clone(),
                utc_now: options.utc_now.clone(),
                since_code_check: Cell::new(radio_audio::TimeSpan::ZERO),
                warned_for: Cell::default(),
                reconnection: Observable::default(),
                is_code_due: Observable::default(),
                navigate_command,
                open_admin_command,
                open_help_command: Command::new(this, Self::open_help),
                detach_current_command: Command::new(this, Self::detach_current),
                bring_back_command: Command::from_fn({
                    let this = this.clone();
                    move |screen| {
                        if let Some(shell) = this.upgrade() {
                            shell.bring_back(screen);
                        }
                    }
                }),
                toggle_detach_command,
                enter_code_command: Command::new(this, Self::enter_code),
                session,
                toasts,
                dialogs,
            }
        });
        shell.open(&clock, options);
        shell
    }

    /// Branche la coquille construite : l'antenne, la console, les ecrans, puis l'ecran Antenne s'affiche.
    fn open(self: &Rc<Self>, clock: &Rc<dyn UiClock>, options: ShellOptions) {
        let main = self.main();
        let library = self.this.clone();
        self.cartwall.set_open_library(move || {
            if let Some(shell) = library.upgrade() {
                shell.navigate("mediatheque");
            }
        });
        // Refus et resultats des gestes du cartoucheur, quel que soit l'ecran : un bandeau, jamais un silence.
        let toasts = self.toasts.clone();
        main.cartwall
            .set_notify(Some(Rc::new(move |message: &str, severity, detail: Option<&str>| {
                toasts.show(message, severity, detail)
            })));
        self.follow_rights();
        if let Some(console) = &options.console {
            self.bind_console(console, options.log.clone());
        }
        if let Some(antenna) = options.antenna {
            let antenna = AntennaSwitcherViewModel::new(&self.this, &self.session, antenna, &**clock, &options.config);
            let closing = Rc::downgrade(&antenna);
            self.session.own(move || {
                if let Some(antenna) = closing.upgrade() {
                    antenna.dispose();
                }
                Box::pin(std::future::ready(()))
            });
            let _ = self.antenna.set(antenna);
        }
        self.bind_reconnection(&**clock);
        // La touche du micro s'ecrit sur son bouton des l'ouverture.
        self.write_mic_gesture();
        self.refresh_navigation_text();
        for item in self.items() {
            if let Some(screen) = &item.screen {
                screen.attached(self);
            }
        }
        self.build_palette();
        self.follow_main();
        self.navigate("antenne");
    }

    pub fn main(&self) -> Rc<MainViewModel> {
        self.session.main.clone()
    }

    /// Changer de station et de mode depuis la barre de titre ; `None` en demonstration.
    pub fn antenna(&self) -> Option<Rc<AntennaSwitcherViewModel>> {
        self.antenna.get().cloned()
    }

    pub fn dialog_service(&self) -> Rc<dyn DialogService> {
        self.dialog_service.clone()
    }

    /// Raccourcis clavier de l'antenne, que le client branche sur la fenetre.
    pub fn shortcuts(&self) -> Rc<Vec<ShortcutBinding>> {
        self.shortcuts_changed.track();
        self.shortcuts.borrow().clone()
    }

    /// Gestes effectifs du poste (cle du catalogue, geste).
    pub fn gestures(&self) -> Gestures {
        self.gestures.borrow().clone()
    }

    /// Nouveaux raccourcis (Parametres › Raccourcis) : le clavier, la palette, le rail et l'aide les suivent tout de suite.
    pub fn apply_shortcuts(&self, gestures: Gestures) {
        self.shortcuts
            .replace(Rc::new(shortcut_map::for_antenna(&self.session.main, Some(&gestures), false)));
        self.gestures.replace(gestures);
        self.shortcuts_changed.raise();
        self.write_mic_gesture();
        self.refresh_navigation_text();
        self.palette.clear();
        self.build_palette();
    }

    fn write_mic_gesture(&self) {
        let gesture = self
            .shortcuts
            .borrow()
            .iter()
            .find(|s| s.key == MICROPHONE)
            .map(|s| s.gesture.clone());
        let default = || {
            catalog::ALL
                .iter()
                .find(|d| d.key == MICROPHONE)
                .map(|d| d.default_gesture.to_owned())
        };
        if let Some(gesture) = gesture.or_else(default) {
            self.session.main.mic_key_gesture.set(gesture);
        }
    }

    // ---- ecrans

    /// Tout le rail, dans l'ordre.
    pub fn items(&self) -> Vec<Rc<NavigationItem>> {
        let mut items = self.navigation.to_vec();
        items.extend(self.utility_navigation.to_vec());
        items
    }

    pub fn item(&self, key: &str) -> Option<Rc<NavigationItem>> {
        self.nav.get(key).cloned()
    }

    fn screen_of(&self, key: &str) -> Option<ScreenRef> {
        self.nav.get(key)?.screen.clone()
    }

    pub fn current_screen(&self) -> Option<ScreenRef> {
        self.current_screen.get()
    }

    /// L'ecran d'une cle, s'il est bien de ce type : `None` tant qu'il n'est pas enregistre.
    pub fn screen<S: Screen>(&self, key: &str) -> Option<Rc<S>> {
        self.screen_of(key)?.downcast()
    }

    /// Ouvre une partie d'un ecran ([`Screen::show_part`]).
    pub fn show_part(&self, key: &str, part: &str) {
        if let Some(screen) = self.screen_of(key) {
            screen.show_part(part);
        }
    }

    /// Ecran courant (cle et titre) : un editeur ouvert maintenant y reviendra a sa fermeture. `None` depuis un editeur.
    pub fn origin(&self) -> Option<(&'static str, String)> {
        let screen = self.current_screen.get().filter(|screen| !screen.is_editor())?;
        Some((screen.base().key, screen.base().title.clone()))
    }

    /// Ecran par cle ; Administration ouvre le navigateur. Un ecran detache reste dans sa fenetre : elle passe devant.
    pub fn navigate(&self, key: &str) {
        let Some(item) = self.item(key) else { return };
        let Some(screen) = &item.screen else {
            self.open_admin();
            return;
        };
        if !item.is_detached.get() && self.current_screen.get().as_ref() != Some(screen) {
            self.show_in_main_window(&item, true, true);
        }
        self.screen_focus_requested.raise(screen);
    }

    /// L'Aide, ouverte sur les touches de l'ecran courant.
    pub fn open_help(&self) {
        self.open_help_for(self.current_screen.get().as_ref());
    }

    /// L'Aide, ouverte sur les touches de cet ecran : celui de la fenetre detachee d'ou vient la touche.
    pub fn open_help_for(&self, screen: Option<&ScreenRef>) {
        if let Some(screen) = screen {
            self.show_part("aide", screen.base().key);
        }
        self.navigate("aide");
    }

    // ---- administration

    fn is_admin_open(&self) -> bool {
        self.session.can_open_admin() && self.session.api_base.is_some()
    }

    pub fn admin_uri(&self) -> Option<Url> {
        self.session.api_base.as_ref()?.join("/admin/").ok()
    }

    /// `{API}/admin/` dans le navigateur, si le compte a de quoi y faire.
    pub fn open_admin(&self) {
        if !self.session.can_open_admin() {
            self.toasts
                .show("Votre compte n'a rien à régler dans l'administration", Severity::Warning, None);
            return;
        }
        match self.admin_uri() {
            Some(uri) => self.browse(&uri),
            None => {
                let detail = "Elle s'ouvre dans le navigateur quand le poste est relié à un serveur.";
                self.toasts
                    .show("Administration indisponible en démonstration", Severity::Info, Some(detail));
            }
        }
    }

    /// Page Stations de l'administration : demarrer, reessayer une station.
    pub fn open_admin_stations(&self) {
        match self
            .admin_uri()
            .and_then(|admin| admin.join("stations").ok())
            .filter(|_| self.session.can_open_admin())
        {
            Some(uri) => self.browse(&uri),
            None => self.open_admin(),
        }
    }

    fn browse(&self, uri: &Url) {
        if !self.browser.open(uri) {
            self.toasts.show("Navigateur introuvable", Severity::Warning, Some(uri.as_str()));
        }
    }

    /// Ce que le compte ouvre dans l'administration. Un serveur peut changer ses droits pendant la session : le son et la session ne bougent pas.
    fn follow_rights(&self) {
        self.apply_rights();
        self.session.access_changed.on(&self.this, |shell, ()| {
            shell.apply_rights();
            shell
                .session
                .main
                .cartwall
                .can_prepare
                .set(shell.session.can(radio_contracts::perm::CARTWALL_MODIFIER));
            shell.toasts.show(
                "Les droits de votre compte ont changé",
                Severity::Info,
                Some("Ce que vous ne pouvez plus faire se grise ou est refusé, avec sa raison. Le son et la session continuent."),
            );
        });
    }

    fn apply_rights(&self) {
        let is_open = self.is_admin_open();
        if let Some(admin) = self.nav.get(ADMINISTRATION) {
            admin.is_enabled.set(is_open);
        }
        // L'etat vide de l'ecran Antenne ouvre la page Stations.
        let shell = self.this.clone();
        let open: Option<Rc<dyn Fn()>> = is_open.then(|| {
            Rc::new(move || {
                if let Some(shell) = shell.upgrade() {
                    shell.open_admin_stations();
                }
            }) as Rc<dyn Fn()>
        });
        self.antenne.set_open_server_admin(open);
    }

    // ---- ce que dit l'antenne

    fn follow_main(&self) {
        let main = &self.session.main;
        let on = |event: &LocalEvent<()>, key: &'static str| event.on(&self.this, move |shell: &Self, ()| shell.navigate(key));
        on(&main.media_browser_requested, "mediatheque");
        on(&main.log_editor_requested, "programmation");
        on(&main.airchecks_requested, "piges");
        on(&main.settings_requested, "parametres");
        on(&main.cartwall_requested, "cartoucheur");
        // Refus, verrou AUTO, action faite : un bandeau, jamais une boite de dialogue.
        main.last_info.changed(&self.this, |shell, info| {
            if !info.trim().is_empty() {
                shell.toasts.show(info, severity_of(info), None);
            }
        });
        // Le cartwall passe a deux volets, ou revient a un seul, quand ses pages arrivent : le nom des touches de cart suit.
        let (cartwall, shell) = (main.cartwall.clone(), self.this.clone());
        self.keep.add(watch(
            move || cartwall.has_two_panes(),
            move |_| {
                if let Some(shell) = shell.upgrade() {
                    shell.apply_shortcuts(shell.gestures());
                }
            },
        ));
    }

    /// Les regles de la console agissent sur l'antenne de ce poste par ses commandes ; la puce CONSOLE suit la liaison.
    fn bind_console(&self, console: &Rc<ConsoleService>, log: Rc<dyn Fn(&str)>) {
        console.set_actions(Some(MainViewModelConsoleActions::new(
            &self.session.main,
            self.session.server.server_trigger.clone(),
            log,
        )));
        console.set_is_station_open(Rc::new(|| true));
        let (read, main) = (console.clone(), Rc::downgrade(&self.session.main));
        let state = move || {
            let label = read.is_configured().then(|| read.status_label.get());
            (label, read.is_connected(), read.tooltip.get())
        };
        let show = move |(label, is_connected, tooltip): &(Option<String>, bool, String)| {
            if let Some(main) = main.upgrade() {
                main.console_label.set(label.clone());
                main.console_connected.set(*is_connected);
                main.console_tooltip.set(tooltip.clone());
            }
        };
        show(&state());
        self.keep.add(watch(state, show));
    }

    // ---- fermeture du poste

    /// Avant de demander s'il y a des modifications : une saisie en cours s'applique, pour que la confirmation la compte. Rend la raison d'un refus.
    pub fn apply_pending_input(&self) -> Option<String> {
        self.items()
            .iter()
            .filter_map(|item| item.screen.as_ref())
            .find_map(|screen| screen.apply_pending_input())
    }

    /// Quelque chose serait perdu ou interrompu a la fermeture.
    pub fn needs_close_confirmation(&self) -> bool {
        self.items()
            .iter()
            .filter_map(|item| item.screen.as_ref())
            .any(|screen| screen.needs_close_confirmation())
    }

    /// Une confirmation par chose qui serait perdue ; un refus ramene a l'ecran concerne. Vrai si le poste peut se fermer.
    pub fn confirm_close(&self) -> Answer<bool> {
        let shell = self.this.clone();
        let screens: Vec<_> = CLOSING_ORDER.iter().filter_map(|key| Some((*key, self.screen_of(key)?))).collect();
        Box::pin(async move {
            for (key, screen) in screens {
                if !screen.confirm_close().await {
                    if let Some(shell) = shell.upgrade() {
                        shell.navigate(key);
                    }
                    return false;
                }
            }
            true
        })
    }

    // ---- barre de titre

    /// Hors de l'ecran Antenne, la barre de titre garde ce qui est a l'antenne et son reste.
    pub fn show_on_air_strip(&self) -> bool {
        self.current_screen
            .with(|screen| screen.as_ref().is_some_and(|screen| screen.base().key != "antenne"))
            && self.is_on_air()
    }

    /// Quelque chose est a l'antenne, sur une antenne que le serveur tient.
    pub fn is_on_air(&self) -> bool {
        self.session.main.has_current() && !self.session.main.is_air_not_hosted()
    }

    pub fn is_demo(&self) -> bool {
        self.session.is_demo
    }

    pub fn demo_label(&self) -> &'static str {
        "MODE DÉMONSTRATION"
    }

    pub fn demo_detail(&self) -> &'static str {
        "Aucun serveur relié : l'antenne est simulée sur ce poste, rien n'est diffusé. Pré-écoute et cartoucheur jouent les sons de démonstration."
    }

    pub fn user_label(&self) -> String {
        self.session.user_label()
    }

    /// Le compte sans son role : barre de titre etroite.
    pub fn user_name(&self) -> String {
        self.session.user_name.clone()
    }

    /// Le serveur repond, mais l'antenne n'y tourne pas.
    fn is_only_not_hosted(&self) -> bool {
        let main = &self.session.main;
        !self.session.is_demo && main.is_air_not_hosted() && main.server_connected.get() && !main.is_session_expired.get()
    }

    /// Etat de la liaison (« SERVEUR OK · CHIFFRÉ », « SERVEUR PERDU »).
    pub fn connection_label(&self) -> &'static str {
        if self.is_demo() {
            "SANS SERVEUR"
        } else {
            self.session.main.server_label()
        }
    }

    pub fn connection_severity(&self) -> Severity {
        let main = &self.session.main;
        if self.is_demo() {
            Severity::Info
        } else if self.is_only_not_hosted() && station_hosting_text::severity_of(main.air_hosting_state.get().as_deref()) == Severity::Error
        {
            Severity::Error
        } else if main.is_server_chip_alert() {
            Severity::Warning
        } else {
            Severity::Ok
        }
    }

    pub fn connection_icon_key(&self) -> &'static str {
        let main = &self.session.main;
        if self.is_demo() {
            "Icon.cloud-off"
        } else if self.is_only_not_hosted() {
            station_hosting_text::icon_of(main.air_hosting_state.get().as_deref())
        } else if main.is_server_chip_alert() {
            "Icon.wifi-off"
        } else {
            "Icon.wifi"
        }
    }

    pub fn connection_detail(&self) -> String {
        if self.is_only_not_hosted() {
            self.session.main.air_hosting_detail()
        } else {
            self.session.main.technical_detail()
        }
    }

    /// Barre etroite : quand tout va bien, la liaison se dit par son icone seule. Toute alerte, et une liaison non chiffree, gardent leur libelle.
    pub fn is_connection_quiet(&self) -> bool {
        let main = &self.session.main;
        !self.is_demo() && !main.is_server_chip_alert() && main.server_encrypted.get() != Some(false)
    }
}

fn list_of<T: Clone + 'static>(items: Vec<T>) -> ObservableList<T> {
    let list = ObservableList::new();
    list.extend(items);
    list
}

/// Gravite d'une derniere information : le verrou AUTO et les refus en ambre, le reste en information.
pub fn severity_of(info: &str) -> Severity {
    const REFUSALS: [&str; 9] = [
        "impossible",
        "refus",
        "injoignable",
        "introuvable",
        "indisponible",
        // Gardes de l'edition en direct : une ligne qui part, une heure fixe.
        "ne peut plus",
        "ne se deplace pas",
        "plus rien ne peut",
        "ne remonte pas",
    ];
    let folded = fold(info);
    if info == transport_lock::hint() || REFUSALS.iter().any(|refusal| folded.contains(refusal)) {
        Severity::Warning
    } else {
        Severity::Info
    }
}

/// Ecran d'une cle que personne n'a encore enregistree.
fn coming_soon(key: &'static str, label: &str, icon_key: &str) -> ScreenRef {
    let summary = format!("{label} arrive dans ce poste");
    ScreenRef::new(ComingSoonScreenViewModel::new(
        key,
        label,
        icon_key,
        &summary,
        "En attendant, cet écran reste disponible dans le poste actuel.",
    ))
}
