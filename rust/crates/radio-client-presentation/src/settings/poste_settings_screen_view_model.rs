use std::{
    cell::{Cell, RefCell},
    fmt,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::Arc,
};

use radio_audio::TimeSpan;
use radio_automation::{SystemClock, remote::ConsoleMapping};
use radio_client_core::{SharedConfig, settings::AudioDeviceCatalog};
use radio_contracts::{DateTime, contract_version};
use radio_ui::{
    bindable,
    model::{Command, Observable},
};

use super::{ApplyTheme, NoAudioDevices, PosteAudioOutputs, PosteSettingsApplier, SettingsApplier, ThemeDesignerViewModel};
use crate::{
    abstractions::{Answer, FolderLauncher, blocking, start},
    services::{AppUpdateService, ConfirmRequest, ConsoleService, answered, client_version},
    session::StationSession,
    shell::{
        AntennaSwitcherViewModel, PaletteCommand, Screen, ScreenSite, ScreenViewModel, ShellViewModel,
        screen_keys::{is, press},
        shortcut_map,
    },
    shortcuts::{KeyChord, KeyModifiers, KeyUse, ShortcutScope, shortcut_catalog as catalog, shortcut_catalog::ShortcutDefinition},
    view_models::{
        ConsoleSettingsOptions, ConsoleSettingsViewModel,
        settings_view_model::{AudioDevices, SettingsOptions, SettingsViewModel, ShortcutGroupViewModel, ShortcutRowViewModel},
    },
};

/// « Non enregistré » se recalcule a ce rythme tant que l'ecran est visible.
const DIRTY_CHECK_PERIOD: TimeSpan = TimeSpan::from_millis(400);

/// Sections des Paramètres du poste, dans l'ordre de la navigation (Alt+1 a Alt+8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PosteSettingsPage {
    #[default]
    Connection,
    Updates,
    Audio,
    Voice,
    Shortcuts,
    Console,
    Appearance,
    Files,
}

radio_ui::bindable_enum!(PosteSettingsPage {
    Connection,
    Updates,
    Audio,
    Voice,
    Shortcuts,
    Console,
    Appearance,
    Files,
});

/// Une section de la navigation des Paramètres.
#[derive(Debug)]
pub struct PosteSettingsPageItem {
    pub page: PosteSettingsPage,
    pub label: &'static str,
    pub icon_key: &'static str,
    /// Ce qu'elle regle, en quelques mots.
    pub summary: &'static str,
    pub gesture: String,
    pub is_selected: Observable<bool>,
}

bindable!(PosteSettingsPageItem { page, label, icon_key, summary, gesture, fn tool_tip, is_selected });

impl PosteSettingsPageItem {
    fn all() -> Vec<Rc<Self>> {
        use PosteSettingsPage as Page;

        let pages = [
            (
                Page::Connection,
                "Connexion au serveur",
                "Icon.server",
                "adresse du serveur, nom du poste, certificat",
            ),
            (
                Page::Updates,
                "Mises à jour",
                "Icon.refresh-cw",
                "version du poste et flux des mises à jour",
            ),
            (
                Page::Audio,
                "Sorties audio",
                "Icon.volume-2",
                "antenne, pré-écoute (PFL), cartoucheur",
            ),
            (
                Page::Voice,
                "Micro et voice tracking",
                "Icon.mic",
                "entrée micro et canal, micro à l'antenne, traitement de la voix",
            ),
            (
                Page::Shortcuts,
                "Raccourcis",
                "Icon.keyboard",
                "touches de l'antenne, changées à l'appui",
            ),
            (
                Page::Console,
                "Console de studio",
                "Icon.sliders-horizontal",
                "table de mixage DHD : liaison, faders, touches, test",
            ),
            (
                Page::Appearance,
                "Apparence et accessibilité",
                "Icon.eye",
                "thème sur mesure, animations, lisibilité",
            ),
            (
                Page::Files,
                "Fichiers et diagnostic",
                "Icon.hard-drive",
                "cache, chemins de la médiathèque, journal",
            ),
        ];
        let item = |(index, (page, label, icon_key, summary))| {
            Rc::new(Self {
                page,
                label,
                icon_key,
                summary,
                gesture: catalog::display(&format!("Alt+D{}", index + 1)),
                is_selected: Observable::new(index == 0),
            })
        };
        pages.into_iter().enumerate().map(item).collect()
    }

    pub fn tool_tip(&self) -> String {
        format!("{} · {} ({})", self.label, self.summary, self.gesture)
    }
}

/// Une ligne de la liste des raccourcis : le titre du groupe s'ecrit au-dessus de sa premiere ligne.
#[derive(Debug, Clone)]
pub struct ShortcutLine {
    pub row: Rc<ShortcutRowViewModel>,
    pub group_title: Option<&'static str>,
}

bindable!(record ShortcutLine { row, group_title, fn has_group_title });

impl PartialEq for ShortcutLine {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.row, &other.row)
    }
}

impl ShortcutLine {
    pub fn has_group_title(&self) -> bool {
        self.group_title.is_some()
    }
}

/// « Thème suivant » n'existe pas sur ce poste (un seul theme) : sa ligne n'est pas proposee.
const CYCLE_SKIN: &str = "CycleSkin";

/// Gestes que le poste se reserve : la palette de commandes, l'aide, les touches des carts.
pub fn reserved(definition: &ShortcutDefinition, gesture: &str) -> Option<String> {
    let is = |other: &str| catalog::same_gesture(gesture, other);
    if definition.key == CYCLE_SKIN {
        None
    } else if is("Ctrl+K") {
        Some(format!(
            "Réservée au poste : {} ouvre la palette de commandes",
            catalog::display("Ctrl+K")
        ))
    } else if is("Ctrl+F1") {
        Some(format!("Réservée au poste : {} ouvre l'aide", catalog::display("Ctrl+F1")))
    } else if shortcut_map::cart_gestures().any(|(cart, _)| is(&cart)) {
        Some(format!(
            "Réservée aux carts : {} déclenche un cart à l'antenne",
            catalog::display(gesture)
        ))
    } else {
        None
    }
}

/// Geste du fichier de reglages pour une touche appuyee (« Ctrl+Shift+D4 », « F7 ») ; `None` pour un modificateur seul.
pub fn gesture_of(chord: &KeyChord) -> Option<String> {
    const LONE: [&str; 10] = [
        "LeftCtrl",
        "RightCtrl",
        "LeftShift",
        "RightShift",
        "LeftAlt",
        "RightAlt",
        "LWin",
        "RWin",
        "None",
        "",
    ];
    if LONE.contains(&chord.key.as_str()) {
        return None;
    }
    let modifiers = [
        (KeyModifiers::CONTROL, "Ctrl"),
        (KeyModifiers::SHIFT, "Shift"),
        (KeyModifiers::ALT, "Alt"),
    ];
    let mut parts: Vec<&str> = modifiers
        .into_iter()
        .filter(|(modifier, _)| chord.has(*modifier))
        .map(|(_, name)| name)
        .collect();
    parts.push(&chord.key);
    Some(parts.join("+"))
}

/// Ce que les Paramètres reglent sur ce poste, hors de la session.
#[derive(Clone)]
pub struct PosteSettingsOptions {
    pub catalog: Arc<dyn AudioDeviceCatalog>,
    /// `None` : tout changement de sortie attend le prochain lancement.
    pub outputs: Option<Rc<dyn PosteAudioOutputs>>,
    pub updates: Option<Rc<AppUpdateService>>,
    pub console: Option<Rc<ConsoleService>>,
    pub system_reduces_motion: Rc<dyn Fn() -> bool>,
    /// Vrai : toujours reduire les animations.
    pub apply_motion: Rc<dyn Fn(bool)>,
    pub apply_theme: Option<ApplyTheme>,
    pub utc_now: Rc<dyn Fn() -> DateTime>,
    /// Applique les reglages au poste en marche ; `None` : [`PosteSettingsApplier`], branche sur la session et la coquille.
    pub applier: Option<Rc<dyn SettingsApplier>>,
}

impl Default for PosteSettingsOptions {
    fn default() -> Self {
        Self {
            catalog: Arc::new(NoAudioDevices),
            outputs: None,
            updates: None,
            console: None,
            system_reduces_motion: Rc::new(|| false),
            apply_motion: Rc::new(|_| {}),
            apply_theme: None,
            utc_now: Rc::new(DateTime::utc_now),
            applier: None,
        }
    }
}

impl fmt::Debug for PosteSettingsOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PosteSettingsOptions")
    }
}

fn applier_of(site: &ScreenSite, options: &PosteSettingsOptions) -> Rc<dyn SettingsApplier> {
    if let Some(applier) = &options.applier {
        return applier.clone();
    }
    let session = || Rc::downgrade(&site.session);
    let (holding, voice, live, shell) = (session(), session(), session(), site.shell.clone());
    Rc::new(PosteSettingsApplier {
        outputs: options.outputs.clone(),
        apply_motion: options.apply_motion.clone(),
        apply_shortcuts: Rc::new(move |gestures| {
            if let Some(shell) = shell.upgrade() {
                shell.apply_shortcuts(gestures.clone());
            }
        }),
        voice_changed: Rc::new(move || {
            if let Some(studio) = voice.upgrade().and_then(|session| session.studio()) {
                studio.voice_settings_changed();
            }
        }),
        live_mic_changed: Rc::new(move |next| {
            let Some(microphone) = live.upgrade().and_then(|session| session.main.microphone()) else {
                return answered(None);
            };
            let (input, voice) = (next.microphone.clone(), next.voice_tracking.clone());
            // Le micro peut faire attendre le pilote audio.
            Box::pin(blocking(move || microphone.apply(&input, &voice)))
        }),
        ..PosteSettingsApplier::new(move || holding.upgrade().is_some_and(|session| session.holds_air()))
    })
}

/// Ce que le brouillon montre, lu hors du fil de l'interface.
#[derive(Default, PartialEq)]
struct Known {
    devices: AudioDevices,
    /// `console.json`, quand aucun service de console ne la tient.
    console: Option<ConsoleMapping>,
}

/// De quoi refaire un brouillon.
struct Drafts {
    config: SharedConfig,
    catalog: Arc<dyn AudioDeviceCatalog>,
    applier: Rc<dyn SettingsApplier>,
    updates: Option<Rc<AppUpdateService>>,
    console: ConsoleSettingsOptions,
    console_path: PathBuf,
    known: RefCell<Known>,
}

impl Drafts {
    fn build(&self) -> Rc<SettingsViewModel> {
        let known = self.known.borrow();
        let service = &self.console.service;
        let mapping = service.as_ref().map(|service| service.mapping()).or_else(|| known.console.clone());
        let mut mapping = mapping.unwrap_or_default();
        mapping.storage_path.get_or_insert_with(|| self.console_path.clone());
        let options = SettingsOptions {
            config: self.config.clone(),
            devices: known.devices.clone(),
            catalog: self.catalog.clone(),
            applier: self.applier.clone(),
            dialogs: self.console.dialogs.clone(),
            updates: self.updates.clone(),
            console_service: service.clone(),
            reserved,
        };
        SettingsViewModel::new(options, ConsoleSettingsViewModel::new(mapping, self.console.clone()))
    }

    /// Relit les peripheriques et `console.json`. Vrai : quelque chose a change.
    async fn read(self: Rc<Self>) -> bool {
        let (catalog, path) = (self.catalog.clone(), self.console_path.clone());
        let is_file_ours = self.console.service.is_none();
        let known = blocking(move || Known {
            devices: AudioDevices::of(&*catalog),
            console: is_file_ours.then(|| ConsoleMapping::load(Some(&path))),
        });
        let Some(known) = known.await else { return false };
        let has_changed = *self.known.borrow() != known;
        if has_changed {
            self.known.replace(known);
        }
        has_changed
    }
}

/// Ecran Paramètres, en bas du rail et Ctrl+, : seulement ce qui concerne ce poste. Les reglages du serveur sont dans son administration web. Un seul
/// Enregistrer (Ctrl+S) pour tout, « ● » tant que quelque chose attend.
pub struct PosteSettingsScreenViewModel {
    base: ScreenViewModel,
    this: Weak<Self>,
    drafts: Rc<Drafts>,
    system_reduces_motion: Rc<dyn Fn() -> bool>,
    folders: Option<Rc<dyn FolderLauncher>>,
    session: Rc<StationSession>,
    shell: Weak<ShellViewModel>,
    data_dir: PathBuf,
    since_dirty_check: Cell<TimeSpan>,
    /// Les listes ont change pendant une edition : le brouillon se refait des qu'il n'a plus rien en attente.
    is_outdated: Cell<bool>,

    pub pages: Vec<Rc<PosteSettingsPageItem>>,
    pub selected_page: Observable<PosteSettingsPage>,
    /// Theme sur mesure : hors du brouillon, un theme garde s'enregistre tout de suite.
    pub theme_designer: Rc<ThemeDesignerViewModel>,
    /// Les stations du compte, dans l'ordre de ce poste ; `None` en demonstration. Hors du brouillon aussi.
    pub stations: Observable<Option<Rc<AntennaSwitcherViewModel>>>,
    pub settings: Observable<Rc<SettingsViewModel>>,
    shortcut_lines: Observable<Vec<Rc<ShortcutLine>>>,
    pub selected_shortcut: Observable<Option<Rc<ShortcutLine>>>,
    /// La ligne dont on attend la nouvelle touche.
    pub capture_row: Observable<Option<Rc<ShortcutRowViewModel>>>,
    pub is_dirty: Observable<bool>,
    pub show_keys: Observable<bool>,
    pub keys: Vec<Rc<KeyUse>>,

    pub open_admin_command: Command,
    pub select_page_command: Command,
    pub open_settings_folder_command: Command,
    pub open_capture_folder_command: Command,
    pub show_all_keys_command: Command,
    pub save_command: Command,
    pub revert_command: Command,
    pub start_capture_command: Command,
    pub cancel_capture_command: Command,
    pub toggle_keys_command: Command,
}

bindable!(PosteSettingsScreenViewModel: ScreenViewModel, IScreenKeyHandler {
    pages, selected_page, select_page_command, theme_designer, fn can_open_server_admin, fn server_admin_hint, open_admin_command, stations,
    fn station_order_hint, settings, fn console, fn shortcut_lines, selected_shortcut, fn is_connection, fn is_updates, fn is_audio, fn is_voice,
    fn is_shortcuts, fn is_console, fn is_appearance, fn is_files, fn page_title, fn page_subtitle, fn poste_text, fn session_text, fn version_text,
    fn updates_text, fn system_motion_text, fn settings_dir, fn is_air_held, open_settings_folder_command, open_capture_folder_command,
    show_all_keys_command, is_dirty, fn unsaved_text, fn status_text, save_command, revert_command, capture_row, fn is_capturing, fn capture_text,
    start_capture_command, cancel_capture_command, show_keys, toggle_keys_command, keys, fn keys_title, ..base
});

impl fmt::Debug for PosteSettingsScreenViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PosteSettingsScreenViewModel({:?})", self.selected_page.get())
    }
}

impl PosteSettingsScreenViewModel {
    pub fn new(site: &ScreenSite, options: PosteSettingsOptions) -> Rc<Self> {
        let applier = applier_of(site, &options);
        let PosteSettingsOptions {
            catalog,
            updates,
            console,
            system_reduces_motion,
            apply_theme,
            utc_now,
            ..
        } = options;
        let drafts = Rc::new(Drafts {
            config: site.config.clone(),
            catalog,
            applier,
            updates,
            console: ConsoleSettingsOptions {
                service: console,
                dialogs: site.dialogs.clone(),
                clipboard: site.clipboard.clone(),
                can_edit: true,
                clock: Arc::new(SystemClock),
            },
            console_path: site.data_dir.join("console.json"),
            known: RefCell::default(),
        });
        let settings = drafts.build();
        let screen = Rc::new_cyclic(|this: &Weak<Self>| Self {
            base: ScreenViewModel::new("parametres", "Paramètres", "Icon.settings"),
            this: this.clone(),
            system_reduces_motion,
            folders: site.folders.clone(),
            session: site.session.clone(),
            shell: site.shell.clone(),
            data_dir: site.data_dir.clone(),
            since_dirty_check: Cell::default(),
            is_outdated: Cell::default(),
            pages: PosteSettingsPageItem::all(),
            selected_page: Observable::default(),
            theme_designer: ThemeDesignerViewModel::new(site.config.clone(), site.dialogs.clone(), apply_theme, utc_now),
            stations: Observable::default(),
            shortcut_lines: Observable::new(lines_of(&settings)),
            settings: Observable::new(settings),
            selected_shortcut: Observable::default(),
            capture_row: Observable::default(),
            is_dirty: Observable::default(),
            show_keys: Observable::default(),
            keys: catalog::keys_in(ShortcutScope::PosteSettings),
            open_admin_command: Command::new(this, |screen: &Self| {
                if let Some(shell) = screen.shell.upgrade() {
                    shell.open_admin();
                }
            }),
            select_page_command: Command::with(this, |screen: &Self, page: Option<Rc<PosteSettingsPageItem>>| {
                if let Some(page) = page {
                    screen.selected_page.set(page.page);
                }
            }),
            open_settings_folder_command: Command::new(this, |screen: &Self| screen.open_folder(&screen.settings_dir())),
            open_capture_folder_command: Command::future(this, |screen: Rc<Self>| async move { screen.open_capture_folder().await }),
            show_all_keys_command: Command::new(this, |screen: &Self| screen.navigate("aide")),
            save_command: Command::future(this, |screen: Rc<Self>| async move { screen.save().await }),
            revert_command: Command::future(this, |screen: Rc<Self>| async move { screen.revert().await }),
            start_capture_command: Command::with(this, |screen: &Self, row: Option<Rc<ShortcutRowViewModel>>| {
                if let Some(row) = row {
                    screen.start_capture(row);
                }
            }),
            cancel_capture_command: Command::new(this, |screen: &Self| {
                screen.capture_row.set(None);
            }),
            toggle_keys_command: Command::new(this, |screen: &Self| {
                screen.show_keys.set(!screen.show_keys.get());
            }),
            drafts,
        });
        screen.selected_page.changed(&screen.this, |screen, selected| {
            for page in &screen.pages {
                page.is_selected.set(page.page == *selected);
            }
            if *selected != PosteSettingsPage::Shortcuts {
                screen.capture_row.set(None);
            }
        });
        site.clock.tick().on(&screen.this, |screen, tick| screen.on_tick(tick.delta));
        start(screen.clone().refresh_known());
        screen
    }

    fn navigate(&self, key: &str) {
        if let Some(shell) = self.shell.upgrade() {
            shell.navigate(key);
        }
    }

    // ---- la station, reglee ailleurs

    pub fn can_open_server_admin(&self) -> bool {
        self.session.can_open_admin() && self.session.api_base.is_some()
    }

    pub fn server_admin_hint(&self) -> &'static str {
        if self.can_open_server_admin() {
            "Comptes, stations, sorties de diffusion, Stereo Tool : réglés sur le serveur, dans le navigateur."
        } else if self.session.is_demo {
            "Comptes, stations, sorties de diffusion, Stereo Tool : réglés dans l'administration du serveur (indisponible en démonstration)."
        } else {
            "Comptes, stations, sorties de diffusion, Stereo Tool : réglés dans l'administration du serveur, avec le droit de le faire."
        }
    }

    /// Ce que dit la section quand il n'y a rien a ranger, ou comment ranger.
    pub fn station_order_hint(&self) -> &'static str {
        match self.stations.get() {
            None => "Relié à un serveur, ce poste range ici les stations de votre compte. En démonstration, il n'y en a qu'une.",
            Some(stations) if !stations.has_choice() => "Une seule station sur ce compte : rien à ranger.",
            Some(_) => {
                "Glissez une station, ou utilisez les flèches. La première est proposée à la connexion quand ce poste n'a pas de dernière station. \
                 Enregistré tout de suite, sur ce poste seulement."
            }
        }
    }

    // ---- brouillon

    pub fn console(&self) -> Rc<ConsoleSettingsViewModel> {
        self.settings.with(|settings| settings.console.clone())
    }

    /// Raccourcis proposes, groupes comme l'aide.
    pub fn shortcut_lines(&self) -> Vec<Rc<ShortcutLine>> {
        self.shortcut_lines.get()
    }

    /// Repart des reglages enregistres. La ligne d'etat reste.
    fn rebuild(&self) {
        let (before, settings) = (self.settings.get(), self.drafts.build());
        before.console.cancel_learning();
        settings.status.set(before.status.get());
        settings.has_error.set(before.has_error.get());
        self.capture_row.set(None);
        self.selected_shortcut.set(None);
        self.shortcut_lines.set(lines_of(&settings));
        self.settings.set(settings);
        self.is_outdated.set(false);
    }

    /// Relit ce que les listes proposent, puis refait le brouillon s'il n'a rien en attente.
    async fn refresh_known(self: Rc<Self>) {
        if self.drafts.clone().read().await {
            self.is_outdated.set(true);
            self.refresh_dirty();
        }
    }

    fn is_busy(&self) -> bool {
        let settings = self.settings.get();
        self.capture_row.get().is_some() || self.save_command.is_running() || settings.is_busy.get() || settings.console.is_learning.get()
    }

    // ---- sections

    fn is_on(&self, page: PosteSettingsPage) -> bool {
        self.selected_page.get() == page
    }

    pub fn is_connection(&self) -> bool {
        self.is_on(PosteSettingsPage::Connection)
    }

    pub fn is_updates(&self) -> bool {
        self.is_on(PosteSettingsPage::Updates)
    }

    pub fn is_audio(&self) -> bool {
        self.is_on(PosteSettingsPage::Audio)
    }

    pub fn is_voice(&self) -> bool {
        self.is_on(PosteSettingsPage::Voice)
    }

    pub fn is_shortcuts(&self) -> bool {
        self.is_on(PosteSettingsPage::Shortcuts)
    }

    pub fn is_console(&self) -> bool {
        self.is_on(PosteSettingsPage::Console)
    }

    pub fn is_appearance(&self) -> bool {
        self.is_on(PosteSettingsPage::Appearance)
    }

    pub fn is_files(&self) -> bool {
        self.is_on(PosteSettingsPage::Files)
    }

    pub fn page_title(&self) -> &'static str {
        self.pages[self.selected_page.get() as usize].label
    }

    pub fn page_subtitle(&self) -> String {
        match self.selected_page.get() {
            PosteSettingsPage::Connection => {
                "Le serveur d'antenne que ce poste rejoint à la connexion, et le nom sous lequel il s'annonce."
            }
            PosteSettingsPage::Updates => "Le poste se met à jour depuis le flux de son serveur ; aucune mise à jour pendant l'antenne.",
            PosteSettingsPage::Audio => {
                "Une carte son par bus de ce poste, testée d'un bip. La pré-écoute (PFL) ne part jamais à l'antenne."
            }
            PosteSettingsPage::Voice => {
                "L'entrée micro et son canal, le micro à l'antenne du studio local, le traitement de la voix (prises et antenne)."
            }
            PosteSettingsPage::Shortcuts => {
                return format!(
                    "Touches de l'antenne de ce poste. Les autres écrans gardent leurs touches (Aide, {}).",
                    catalog::display("Ctrl+F1")
                );
            }
            PosteSettingsPage::Console => {
                "La table de mixage du studio reliée en réseau : ses faders et ses touches déclenchent les actions de l'antenne."
            }
            PosteSettingsPage::Appearance => "Le thème, le confort de lecture et le mouvement à l'écran, pour ce poste.",
            PosteSettingsPage::Files => "Accès direct aux fichiers de la médiathèque, cache local, journal du poste.",
        }
        .to_owned()
    }

    fn step_page(&self, delta: isize) {
        let count = self.pages.len() as isize;
        let index = (self.selected_page.get() as isize + delta).rem_euclid(count);
        self.selected_page.set(self.pages[index as usize].page);
    }

    // ---- textes et dossiers

    /// En-tete : ce poste, et le rappel que rien ici ne change le serveur.
    pub fn poste_text(&self) -> String {
        // Relu apres un enregistrement, qui peut changer le nom.
        self.is_dirty.get();
        let name = self.drafts.config.read(|config| config.client_name.clone());
        format!("Ce poste « {name} » · rien ici ne change le serveur ni les autres postes")
    }

    pub fn session_text(&self) -> String {
        if self.session.is_demo {
            return "En ce moment : démonstration, aucun serveur relié. L'adresse ci-dessous sert à la prochaine connexion.".to_owned();
        }
        let address = self.session.api_base.as_ref().map(ToString::to_string).unwrap_or_default();
        format!(
            "En ce moment : relié à {address} · {}. Une nouvelle adresse sert à la prochaine connexion.",
            self.session.user_label()
        )
    }

    pub fn version_text(&self) -> String {
        format!(
            "Version installée : {} · contrat d'API {}",
            client_version::current(),
            contract_version::full()
        )
    }

    pub fn updates_text(&self) -> &'static str {
        "Le serveur propose la version du poste qui va avec lui : elle se télécharge toute seule et s'applique à la sortie du poste, ou au redémarrage \
         proposé sur l'écran de connexion, jamais pendant l'antenne."
    }

    pub fn system_motion_text(&self) -> &'static str {
        if (self.system_reduces_motion)() {
            "Le système demande déjà de réduire les animations : le poste n'en fait aucune."
        } else {
            "Le système autorise les animations : le poste en fait de courtes (survols, apparition des volets), jamais sur le chemin d'antenne."
        }
    }

    pub fn settings_dir(&self) -> String {
        self.data_dir.display().to_string()
    }

    pub fn is_air_held(&self) -> bool {
        self.drafts.applier.is_air_held()
    }

    fn say(&self, text: impl Into<String>) {
        self.settings.get().status.set(text.into());
    }

    fn open_folder(&self, folder: &str) {
        let is_open = self.folders.as_ref().is_some_and(|folders| folders.open_folder(folder));
        if !is_open {
            self.say(format!("Dossier impossible à ouvrir : {folder}"));
        }
    }

    async fn open_capture_folder(&self) {
        let folder = self.console().capture_directory();
        let creating = folder.clone();
        // Un echec se voit a l'ouverture.
        let _ = blocking(move || std::fs::create_dir_all(creating)).await;
        self.open_folder(&folder);
    }

    // ---- enregistrer, annuler, garde

    pub fn unsaved_text(&self) -> &'static str {
        if self.is_dirty.get() {
            "Réglages du poste non enregistrés"
        } else {
            ""
        }
    }

    /// Pied : l'etat du dernier enregistrement, ou l'erreur de validation.
    pub fn status_text(&self) -> String {
        self.settings.with(|settings| settings.status.get())
    }

    /// Recalcule « non enregistré » (« ● » du rail) : sur l'horloge quand l'ecran est visible, et en le quittant.
    pub fn refresh_dirty(&self) {
        let is_dirty = self.settings.get().is_dirty();
        if !is_dirty && self.is_outdated.get() && !self.is_busy() {
            self.rebuild();
        }
        self.is_dirty.set(is_dirty);
        self.base.badge.set(if is_dirty { "●" } else { "" });
        self.base.badge_tone.set("warning");
    }

    fn on_tick(&self, delta: TimeSpan) {
        if !self.base.is_active.get() {
            return;
        }
        let since = self.since_dirty_check.get() + delta;
        let is_due = since >= DIRTY_CHECK_PERIOD;
        self.since_dirty_check.set(if is_due { TimeSpan::ZERO } else { since });
        if is_due {
            self.refresh_dirty();
        }
    }

    /// Enregistrer (Ctrl+S) : valide, applique ce qui peut l'etre tout de suite, ecrit `client.json` et `console.json`.
    async fn save(&self) {
        self.capture_row.set(None);
        let settings = self.settings.get();
        settings.apply().await;
        if self.drafts.console.service.is_none() {
            self.drafts.known.borrow_mut().console = Some(settings.console.saved_mapping());
        }
        self.refresh_dirty();
    }

    /// Annuler les modifications : confirmation dans la fenetre, puis le brouillon repart du poste.
    async fn revert(self: Rc<Self>) {
        self.refresh_dirty();
        let question = ConfirmRequest::destructive(
            "Abandonner les modifications de ce poste ?",
            "Les réglages changés depuis le dernier enregistrement reprennent leur valeur enregistrée.",
            "Abandonner les modifications",
        );
        if !self.is_dirty.get() || !self.drafts.console.dialogs.confirm(question.or_else(KEEP_EDITING)).await {
            return;
        }
        self.rebuild();
        self.refresh_dirty();
        self.settings.get().has_error.set(false);
        self.say("Modifications abandonnées : les réglages enregistrés sont rétablis.");
        self.refresh_known().await;
    }

    // ---- capture d'une touche

    pub fn is_capturing(&self) -> bool {
        self.capture_row.with(Option::is_some)
    }

    pub fn capture_text(&self) -> String {
        let row = self.capture_row.get();
        row.map_or_else(String::new, |row| {
            format!(
                "Appuyez sur la nouvelle touche pour « {} » ({} : abandonner)",
                row.label(),
                catalog::display("Escape")
            )
        })
    }

    /// « Changer » : la prochaine touche appuyee, avec ses modificateurs, devient le geste de la ligne.
    fn start_capture(&self, row: Rc<ShortcutRowViewModel>) {
        self.capture_row.set(Some(row));
        self.say("");
    }

    fn capture(&self, chord: &KeyChord) -> bool {
        let Some(row) = self.capture_row.get() else { return false };
        if is(chord, "Escape", KeyModifiers::NONE) {
            self.capture_row.set(None);
            return true;
        }
        let Some(gesture) = gesture_of(chord) else {
            return true; // modificateur seul : on attend la touche
        };
        if catalog::parse_applicable(&gesture).is_none() {
            self.say(format!(
                "« {} » seule n'est pas un raccourci (ce serait de la saisie) : ajoutez {} ou {}, ou une touche de fonction.",
                catalog::display(&gesture),
                catalog::command_key_name(),
                catalog::modifier_name(KeyModifiers::ALT)
            ));
            return true;
        }
        row.gesture.set(gesture.as_str());
        self.capture_row.set(None);
        let conflict = row.conflict.get();
        self.say(if conflict.is_empty() {
            format!("« {} » : {} (à enregistrer).", row.label(), catalog::display(&gesture))
        } else {
            format!("« {} » : {conflict}", row.label())
        });
        self.refresh_dirty();
        true
    }

    pub fn keys_title(&self) -> &'static str {
        "Touches · Paramètres"
    }
}

const KEEP_EDITING: &str = "Continuer l'édition";

fn lines_of(settings: &SettingsViewModel) -> Vec<Rc<ShortcutLine>> {
    let lines = |group: &Rc<ShortcutGroupViewModel>| {
        let rows = group.rows.iter().filter(|row| row.definition.key != CYCLE_SKIN);
        let title = group.title;
        let line = move |(index, row): (usize, &Rc<ShortcutRowViewModel>)| {
            Rc::new(ShortcutLine {
                row: row.clone(),
                group_title: (index == 0).then_some(title),
            })
        };
        rows.enumerate().map(line).collect::<Vec<_>>()
    };
    settings.shortcut_groups.iter().flat_map(lines).collect()
}

impl Screen for PosteSettingsScreenViewModel {
    fn base(&self) -> &ScreenViewModel {
        &self.base
    }

    fn antenna_keys_active(&self) -> bool {
        false
    }

    fn on_activated(&self) {
        self.refresh_dirty();
    }

    fn on_deactivated(&self) {
        self.capture_row.set(None);
        self.console().cancel_learning();
        self.refresh_dirty();
    }

    fn attached(&self, shell: &Rc<ShellViewModel>) {
        self.stations.set(shell.antenna());
    }

    fn show_part(&self, part: &str) {
        if part == "connexion" {
            self.selected_page.set(PosteSettingsPage::Connection);
        }
    }

    fn needs_close_confirmation(&self) -> bool {
        self.refresh_dirty();
        self.is_dirty.get()
    }

    /// Fermeture du poste avec des reglages non enregistres.
    fn confirm_close(&self) -> Answer<bool> {
        if !self.needs_close_confirmation() {
            return answered(true);
        }
        let question = ConfirmRequest::destructive(
            "Quitter sans enregistrer les paramètres ?",
            "Les réglages de ce poste changés depuis le dernier enregistrement seront perdus.",
            "Quitter sans enregistrer",
        );
        self.drafts.console.dialogs.confirm(question.or_else(KEEP_EDITING))
    }

    fn handle_key(&self, chord: &KeyChord, in_text_input: bool) -> bool {
        if self.capture(chord) {
            return true;
        }
        let is = |key: &str, modifiers: KeyModifiers| is(chord, key, modifiers);
        let plain = |key: &str| is(key, KeyModifiers::NONE);
        if plain("F1") || (self.show_keys.get() && plain("Escape")) {
            self.show_keys.set(!self.show_keys.get());
        } else if is("S", KeyModifiers::CONTROL) {
            press(&self.save_command);
        } else if let Some(page) = (1..)
            .zip(&self.pages)
            .find(|(number, _)| is(&format!("D{number}"), KeyModifiers::ALT))
        {
            self.selected_page.set(page.1.page);
        } else if is("PageDown", KeyModifiers::CONTROL) {
            self.step_page(1);
        } else if is("PageUp", KeyModifiers::CONTROL) {
            self.step_page(-1);
        } else if in_text_input {
            return false;
        } else if let Some(line) = self.selected_shortcut.get().filter(|_| plain("Return") && self.is_shortcuts()) {
            self.start_capture(line.row.clone());
        } else if plain("Escape") {
            let console = self.console();
            if console.is_learning.get() {
                console.cancel_learning();
            } else {
                self.navigate("antenne");
            }
        } else {
            return false;
        }
        true
    }

    fn navigation_palette(&self) -> Vec<PaletteCommand> {
        let origin = PaletteCommand::new(
            "Revenir au thème d'origine",
            "Navigation",
            "Icon.eye",
            self.theme_designer.use_origin_command.clone(),
        );
        vec![origin.keywords("theme couleurs apparence defaut retablir sombre")]
    }

    fn palette(&self) -> Vec<PaletteCommand> {
        let entry = |page: &Rc<PosteSettingsPageItem>| {
            let shown = page.page;
            let show = Command::new(&self.this, move |screen: &Self| {
                screen.navigate(screen.base.key);
                screen.selected_page.set(shown);
            });
            PaletteCommand::new(format!("Paramètres : {}", page.label), "Paramètres", page.icon_key, show)
                .gesture(page.gesture.clone())
                .keywords(page.summary)
        };
        self.pages.iter().map(entry).collect()
    }
}
