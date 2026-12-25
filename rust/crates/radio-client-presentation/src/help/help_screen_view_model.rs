use std::{
    cell::{Cell, RefCell},
    fmt,
    path::{MAIN_SEPARATOR_STR, Path},
    rc::{Rc, Weak},
    sync::LazyLock,
};

use radio_client_core::client_folders;
use radio_contracts::contract_version;
use radio_ui::{
    bindable,
    model::{Command, Observable},
};

use super::{HelpKeyRow, HelpResultGroup, HelpSection, sections};
use crate::{
    abstractions::{FolderLauncher, LocalEvent, start},
    services::client_version,
    session::StationSession,
    shell::{PaletteCommand, Screen, ScreenSite, ScreenViewModel, ShellViewModel, command_palette_view_model::fold, screen_keys::is},
    shortcuts::{KeyChord, KeyModifiers, shortcut_catalog},
};

/// Dossier des textes de licence de ce poste. Un seul acces au disque, dans le dossier du programme.
static LICENSES_FOLDER: LazyLock<String> = LazyLock::new(|| {
    let program = std::env::current_exe().ok();
    let folder = program.as_deref().and_then(Path::parent).unwrap_or(Path::new("."));
    licenses_folder_for(&format!("{}{MAIN_SEPARATOR_STR}", folder.display()))
});

/// A cote de l'executable, sauf dans l'application macOS signee : Contents/MacOS ne doit contenir que du code, les textes sont dans Contents/Resources/Licences.
pub fn licenses_folder_for(program_folder: &str) -> String {
    let contents = Path::new(program_folder).parent();
    let bundled = contents.map(|contents| contents.join("Resources").join("Licences"));
    bundled
        .filter(|folder| folder.is_dir())
        .map_or_else(|| program_folder.to_owned(), |folder| folder.to_string_lossy().into_owned())
}

/// Ecran Aide, en bas du rail et Ctrl+F1 sur l'ecran courant : les touches de chaque ecran avec les gestes de l'antenne tels que ce poste les a regles, le sens
/// commun de chaque touche (regle T6), une recherche dans tous les ecrans et « À propos ».
pub struct HelpScreenViewModel {
    base: ScreenViewModel,
    this: Weak<Self>,
    session: Rc<StationSession>,
    folders: Option<Rc<dyn FolderLauncher>>,
    shell: Weak<ShellViewModel>,
    has_asked_server: Cell<bool>,
    /// Ecran d'ou l'aide a ete ouverte : Échap y revient.
    return_to: RefCell<String>,

    sections: Observable<Vec<Rc<HelpSection>>>,
    pub selected: Observable<Rc<HelpSection>>,
    pub query: Observable<String>,
    pub server_text: Observable<String>,
    pub about_status: Observable<String>,
    /// La vue donne le focus au champ de recherche (Ctrl+F).
    pub focus_search_requested: LocalEvent<()>,

    pub select_command: Command,
    pub open_licenses_folder_command: Command,
}

bindable!(HelpScreenViewModel: ScreenViewModel, IScreenKeyHandler {
    fn sections, selected, select_command, fn is_searching, fn is_about_shown, fn is_keys_shown, query, fn results, fn result_count, fn result_text,
    fn has_no_result, fn product_name, fn app_version, fn version_text, fn contract_text, server_text, fn platform_text, fn settings_dir_text,
    fn licenses_folder, about_status, open_licenses_folder_command, ..base
});

impl fmt::Debug for HelpScreenViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HelpScreenViewModel({})", self.selected.get().key)
    }
}

const NO_SERVER: &str = "Démonstration : aucun serveur relié.";

impl HelpScreenViewModel {
    pub fn new(site: &ScreenSite) -> Rc<Self> {
        let sections = sections::build(&shortcut_catalog::resolve(None));
        let selected = sections[0].clone();
        selected.is_selected.set(true);
        let session = site.session.clone();
        let server_text = if session.is_demo {
            NO_SERVER
        } else {
            "Serveur : lecture de sa version…"
        };
        let screen = Rc::new_cyclic(|this: &Weak<Self>| Self {
            base: ScreenViewModel::new("aide", "Aide", "Icon.info"),
            this: this.clone(),
            folders: site.folders.clone(),
            shell: site.shell.clone(),
            has_asked_server: Cell::default(),
            return_to: RefCell::new("antenne".to_owned()),
            sections: Observable::new(sections),
            selected: Observable::new(selected),
            query: Observable::default(),
            server_text: Observable::new(server_text.to_owned()),
            about_status: Observable::default(),
            focus_search_requested: LocalEvent::default(),
            select_command: Command::with(this, |screen: &Self, section: Option<Rc<HelpSection>>| {
                if let Some(section) = section {
                    screen.query.set("");
                    screen.selected.set(section);
                }
            }),
            open_licenses_folder_command: Command::new(this, Self::open_licenses_folder),
            session,
        });
        screen.selected.changed(&screen.this, |screen, selected| {
            for section in screen.sections.get() {
                section.is_selected.set(section == *selected);
            }
            screen.read_server_version();
        });
        screen
    }

    pub fn sections(&self) -> Vec<Rc<HelpSection>> {
        self.sections.get()
    }

    /// Relit les touches : celles de l'antenne se reglent.
    fn rebuild(&self, shell: &ShellViewModel, wanted: &str) {
        self.sections.set(sections::build(&shell.gestures()));
        self.select(|section| section.key == wanted);
    }

    pub fn return_to(&self) -> String {
        self.return_to.borrow().clone()
    }

    pub fn is_searching(&self) -> bool {
        self.query.with(|query| !query.trim().is_empty())
    }

    pub fn is_about_shown(&self) -> bool {
        !self.is_searching() && self.selected.with(|section| section.is_about())
    }

    pub fn is_keys_shown(&self) -> bool {
        !self.is_searching() && self.selected.with(|section| !section.is_about())
    }

    /// Ouvre l'aide sur la section d'un ecran.
    pub fn show_for(&self, screen: &str) {
        if !screen.is_empty() && screen != self.base.key {
            self.return_to.replace(screen.to_owned());
        }
        let wanted = match screen {
            "programmation" | "mediatheque" | "cartoucheur" | "piges" | "parametres" => screen,
            "cue" | "mix" | "voicetrack" => "editeurs",
            "aide" => self.selected.get().key,
            _ => "antenne",
        };
        self.query.set("");
        if let Some(shell) = self.shell.upgrade() {
            self.rebuild(&shell, wanted);
        }
    }

    fn select(&self, wanted: impl Fn(&HelpSection) -> bool) {
        let sections = self.sections.get();
        if let Some(section) = sections.iter().find(|section| wanted(section)).or(sections.first()) {
            self.selected.set(section.clone());
        }
    }

    // ---- recherche

    /// Touches de toutes les sections qui contiennent chaque mot cherche (geste, action, precision ; accents et casse ignores).
    pub fn results(&self) -> Vec<Rc<HelpResultGroup>> {
        let query = self.query.with(|query| fold(query));
        let words: Vec<&str> = query.split(' ').filter(|word| !word.is_empty()).collect();
        if words.is_empty() {
            return Vec::new();
        }
        let search = |section: &Rc<HelpSection>| {
            let mut header: Option<&str> = None;
            let mut found = Vec::new();
            for row in &section.rows {
                if row.is_header() {
                    header = row.header.as_deref();
                    continue;
                }
                let text = format!(
                    "{} {} {} {} {}",
                    row.gesture,
                    row.action,
                    row.note,
                    header.unwrap_or_default(),
                    section.title
                );
                let text = fold(&text);
                if !words.iter().all(|word| text.contains(word)) {
                    continue;
                }
                found.push(match header {
                    None => row.clone(),
                    Some(header) if row.note.is_empty() => HelpKeyRow::noted(&*row.gesture, &*row.action, header),
                    Some(header) => HelpKeyRow::noted(&*row.gesture, &*row.action, format!("{header} · {}", row.note)),
                });
            }
            (!found.is_empty()).then(|| {
                Rc::new(HelpResultGroup {
                    title: section.title,
                    rows: found,
                })
            })
        };
        self.sections
            .with(|sections| sections.iter().filter(|section| !section.is_about()).filter_map(search).collect())
    }

    pub fn result_count(&self) -> usize {
        self.results().iter().map(|group| group.rows.len()).sum()
    }

    pub fn result_text(&self) -> String {
        if !self.is_searching() {
            return String::new();
        }
        match self.result_count() {
            0 => format!("Aucune touche ne correspond à « {} »", self.query.get().trim()),
            1 => "1 touche".to_owned(),
            count => format!("{count} touches"),
        }
    }

    pub fn has_no_result(&self) -> bool {
        self.is_searching() && self.result_count() == 0
    }

    // ---- a propos

    pub fn product_name(&self) -> &'static str {
        "Radio Playout"
    }

    pub fn app_version(&self) -> String {
        client_version::current()
    }

    pub fn version_text(&self) -> String {
        format!("Poste d'antenne {}", client_version::current())
    }

    pub fn contract_text(&self) -> String {
        format!("Contrat d'API du poste : {}", contract_version::full())
    }

    pub fn platform_text(&self) -> String {
        let processor = match std::env::consts::ARCH {
            "x86_64" => "X64",
            "aarch64" => "Arm64",
            other => other,
        };
        format!("{} · {processor} · exécutable natif", client_version::system())
    }

    pub fn settings_dir_text(&self) -> String {
        format!("Réglages de ce poste : {}", client_folders::settings_dir().display())
    }

    pub fn licenses_folder(&self) -> String {
        LICENSES_FOLDER.clone()
    }

    fn open_licenses_folder(&self) {
        let folder = self.licenses_folder();
        let is_open = self.folders.as_ref().is_some_and(|folders| folders.open_folder(&folder));
        self.about_status.set(if is_open {
            String::new()
        } else {
            format!("Dossier impossible à ouvrir : {folder}")
        });
    }

    /// Version du serveur relie, lue une fois quand « À propos » se montre ; relue apres un echec.
    fn read_server_version(&self) {
        if !self.selected.get().is_about() || self.has_asked_server.replace(true) || self.session.is_demo {
            return;
        }
        let (Some(screen), Some(read)) = (self.this.upgrade(), self.session.server.server_info.clone()) else {
            self.server_text.set("Serveur : version inconnue.");
            return;
        };
        start(async move {
            let text = match read().await {
                Ok(info) => {
                    let major = |version: &str| version.split('.').next().map(str::to_owned);
                    let refusal = if major(&info.contract) == major(&contract_version::full()) {
                        ""
                    } else {
                        " · INCOMPATIBLE avec ce poste"
                    };
                    let address = screen.session.api_base.as_ref().map(ToString::to_string).unwrap_or_default();
                    format!("Serveur {} · contrat {}{refusal} · {address}", info.version, info.contract)
                }
                Err(error) => {
                    screen.has_asked_server.set(false);
                    format!("Serveur : version illisible ({error})")
                }
            };
            screen.server_text.set(text);
        });
    }

    fn show_from_palette(&self, about: bool) {
        let Some(shell) = self.shell.upgrade() else { return };
        if about {
            shell.navigate(self.base.key);
            self.query.set("");
            self.select(HelpSection::is_about);
        } else {
            shell.open_help();
        }
    }
}

impl Screen for HelpScreenViewModel {
    fn base(&self) -> &ScreenViewModel {
        &self.base
    }

    fn antenna_keys_active(&self) -> bool {
        false
    }

    fn attached(&self, shell: &Rc<ShellViewModel>) {
        self.rebuild(shell, "antenne");
    }

    fn on_activated(&self) {
        self.read_server_version();
    }

    fn show_part(&self, part: &str) {
        self.show_for(part);
    }

    fn handle_key(&self, chord: &KeyChord, _in_text_input: bool) -> bool {
        const CONTROL: KeyModifiers = KeyModifiers::CONTROL;

        if is(chord, "F", CONTROL) {
            self.focus_search_requested.raise(&());
            return true;
        }
        let (next, previous) = (is(chord, "PageDown", CONTROL), is(chord, "PageUp", CONTROL));
        if next || previous {
            let (sections, selected) = (self.sections.get(), self.selected.get());
            let at = sections.iter().position(|section| *section == selected).unwrap_or(0);
            let step = if next { 1 } else { sections.len() - 1 };
            self.query.set("");
            self.selected.set(sections[(at + step) % sections.len()].clone());
            return true;
        }
        if is(chord, "Escape", KeyModifiers::NONE) {
            if self.is_searching() {
                self.query.set("");
            } else if let Some(shell) = self.shell.upgrade() {
                shell.navigate(&self.return_to());
            }
            return true;
        }
        // Deja dans l'aide.
        is(chord, "F1", KeyModifiers::NONE)
    }

    fn palette(&self) -> Vec<PaletteCommand> {
        let show = |about: bool| Command::new(&self.this, move |screen: &Self| screen.show_from_palette(about));
        vec![
            PaletteCommand::new("Aide : touches de l'écran courant", "Aide", "Icon.keyboard", show(false))
                .gesture(shortcut_catalog::display("Ctrl+F1"))
                .keywords("raccourcis clavier"),
            PaletteCommand::new("Aide : à propos (version, licences)", "Aide", "Icon.info", show(true))
                .keywords("version contrat licences"),
        ]
    }
}
