use std::{
    collections::HashMap,
    fmt,
    path::PathBuf,
    rc::{Rc, Weak},
};

use radio_client_core::{ClientConfig, SharedConfig, client_folders};
use radio_contracts::DateTime;

use super::{AntennaSwitchOptions, Screen, ScreenRef, ShellViewModel};
use crate::{
    abstractions::{ClipboardService, FilePickerService, FolderLauncher},
    services::{AppUpdateService, ConsoleService, DialogService, UiClock},
    session::StationSession,
};

/// Ce que la coquille donne a un ecran pour se construire.
pub struct ScreenSite {
    pub session: Rc<StationSession>,
    pub clock: Rc<dyn UiClock>,
    pub dialogs: Rc<dyn DialogService>,
    pub files: Option<Rc<dyn FilePickerService>>,
    pub clipboard: Option<Rc<dyn ClipboardService>>,
    pub folders: Option<Rc<dyn FolderLauncher>>,
    /// Dossier des reglages et des caches du poste.
    pub data_dir: PathBuf,
    pub config: SharedConfig,
    /// La coquille, encore en construction : a garder, a ne lire que dans un geste (`shell.upgrade()`). Ce qui se branche des l'ouverture se fait dans
    /// [`Screen::attached`].
    pub shell: Weak<ShellViewModel>,
}

type ScreenFactory = Rc<dyn Fn(&ScreenSite) -> ScreenRef>;

/// Ecrans que la coquille montre, par cle du rail. C'est le point d'enregistrement : un ecran arrive en ajoutant ici sa cle et sa construction, sans toucher
/// a la coquille. Une cle absente montre l'ecran « à venir ».
///
/// Ce dont un seul ecran a besoin (peripheriques audio, theme, animations…) est capture par sa construction.
#[derive(Clone, Default)]
pub struct ScreenModules(HashMap<&'static str, ScreenFactory>);

impl ScreenModules {
    #[must_use]
    pub fn with<S: Screen>(mut self, key: &'static str, create: impl Fn(&ScreenSite) -> Rc<S> + 'static) -> Self {
        self.0.insert(key, Rc::new(move |site| ScreenRef::new(create(site))));
        self
    }

    pub(super) fn create(&self, key: &str, site: &ScreenSite) -> Option<ScreenRef> {
        self.0.get(key).map(|create| create(site))
    }
}

impl fmt::Debug for ScreenModules {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

/// Services du poste donnes a la coquille par la racine de composition.
pub struct ShellOptions {
    /// `None` : les dialogues s'affichent dans la fenetre.
    pub dialogs: Option<Rc<dyn DialogService>>,
    pub files: Option<Rc<dyn FilePickerService>>,
    pub clipboard: Option<Rc<dyn ClipboardService>>,
    /// Ouverture d'un dossier (piges, captures, reglages, licences).
    pub folders: Option<Rc<dyn FolderLauncher>>,
    pub data_dir: PathBuf,
    pub config: SharedConfig,
    pub screens: ScreenModules,
    /// Console de studio du poste.
    pub console: Option<Rc<ConsoleService>>,
    /// Journal du poste (actions de la console).
    pub log: Rc<dyn Fn(&str)>,
    pub utc_now: Rc<dyn Fn() -> DateTime>,
    pub updates: Option<Rc<AppUpdateService>>,
    /// Changer d'antenne depuis la barre de titre ; `None` en demonstration.
    pub antenna: Option<AntennaSwitchOptions>,
}

impl ShellOptions {
    /// `config` : les reglages deja lus. La coquille ne lit aucun fichier.
    pub fn new(config: SharedConfig, data_dir: PathBuf) -> Self {
        Self {
            dialogs: None,
            files: None,
            clipboard: None,
            folders: None,
            data_dir,
            config,
            screens: ScreenModules::default(),
            console: None,
            log: Rc::new(|_| {}),
            utc_now: Rc::new(DateTime::utc_now),
            updates: None,
            antenna: None,
        }
    }
}

impl Default for ShellOptions {
    fn default() -> Self {
        Self::new(SharedConfig::new(ClientConfig::default()), client_folders::settings_dir())
    }
}
