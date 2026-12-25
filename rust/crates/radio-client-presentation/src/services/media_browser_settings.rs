use std::{
    cell::RefCell,
    collections::HashSet,
    io,
    path::{Path, PathBuf},
};

use radio_client_core::client_folders;
use radio_contracts::text;

use super::presentation_json;
use crate::abstractions::write_to_disk;

/// Cles de tri connues du navigateur (serveur ou local) ; une cle inconnue retombe sur « artist ».
pub const SORT_KEYS: [&str; 11] = [
    "kind",
    "artist",
    "title",
    "album",
    "duration",
    "intro",
    "year",
    "category",
    "lastplayed",
    "playcount",
    "added",
];
/// Au-dela, les plus anciennes cles depliees sont oubliees (plusieurs antennes partagent le fichier).
pub const MAX_EXPANDED_NODES: usize = 500;
/// Largeur de colonne en dessous de laquelle une valeur lue est ignoree (colonne illisible : largeur par defaut de la vue).
pub const MIN_COLUMN_WIDTH: f64 = 40.0;

radio_contracts::record! {
    /// Une colonne de la liste de resultats : cle de tri et largeur, dans l'ordre d'affichage.
    pub struct MediaColumnLayout {
        pub key: String,
        pub width: f64,
    }
}

radio_contracts::record! {
    /// Tri courant, volet de details, largeur du volet gauche, colonnes, dossiers deplies de l'arbre et categories vides.
    pub struct MediaBrowserPreferences {
        pub sort_key: String = "artist".to_owned(),
        pub sort_descending: bool,
        pub detail_visible: bool = true,
        pub left_pane_width: f64 = 240.0,
        pub columns: Option<Vec<MediaColumnLayout>> = Some(Vec::new()),
        /// Cles des noeuds deplies (« cat:12 ») ; par defaut tout est replie.
        pub expanded_nodes: Option<Vec<String>> = Some(Vec::new()),
        /// Masquer les categories sans element diffusable. Par defaut elles se montrent, attenuees. L'ancienne cle « showEmptyCategories », ecrite a false
        /// par tous les postes, est ignoree.
        pub hide_empty_categories: bool,
    }
}

impl MediaBrowserPreferences {
    /// Borne les valeurs lues (cle de tri connue, largeurs positives, colonnes dedoublonnees).
    pub fn normalize(&mut self) {
        self.sort_key = self.sort_key.to_lowercase();
        if !SORT_KEYS.contains(&self.sort_key.as_str()) {
            self.sort_key = "artist".to_owned();
        }
        if !(120.0..=1200.0).contains(&self.left_pane_width) {
            self.left_pane_width = 240.0;
        }
        let mut seen = HashSet::new();
        let columns = self.columns.get_or_insert_default();
        columns.retain(|column| {
            !column.key.trim().is_empty() && seen.insert(text::upper(&column.key)) && (MIN_COLUMN_WIDTH..=2000.0).contains(&column.width)
        });
        let mut keys = HashSet::new();
        let nodes = self.expanded_nodes.get_or_insert_default();
        nodes.retain(|key| !key.trim().is_empty() && text::len(key) <= 64 && keys.insert(key.clone()));
        let forgotten = nodes.len().saturating_sub(MAX_EXPANDED_NODES);
        nodes.drain(..forgotten);
    }

    pub fn columns(&self) -> &[MediaColumnLayout] {
        self.columns.as_deref().unwrap_or_default()
    }

    pub fn expanded_nodes(&self) -> &[String] {
        self.expanded_nodes.as_deref().unwrap_or_default()
    }
}

/// Preferences du navigateur de mediatheque propres au poste, dans `media-browser.json`. La vue lit et ecrit la disposition des colonnes, le modele de vue le
/// tri et le volet.
#[derive(Debug)]
pub struct MediaBrowserSettings {
    preferences: RefCell<MediaBrowserPreferences>,
    path: PathBuf,
}

impl MediaBrowserSettings {
    pub fn default_path() -> PathBuf {
        client_folders::settings_dir().join("media-browser.json")
    }

    /// Lit le fichier : jamais sur le fil de l'interface. Absent ou abime : les preferences par defaut.
    pub fn load(path: PathBuf) -> Self {
        let mut preferences: MediaBrowserPreferences = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| {
                let json = text.trim_start_matches('\u{feff}');
                presentation_json::SETTINGS.from_str::<Option<MediaBrowserPreferences>>(json).ok()?
            })
            .unwrap_or_default();
        preferences.normalize();
        Self {
            preferences: RefCell::new(preferences),
            path,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn get(&self) -> MediaBrowserPreferences {
        self.preferences.borrow().clone()
    }

    /// Change les preferences, sans les ecrire.
    pub fn update(&self, change: impl FnOnce(&mut MediaBrowserPreferences)) {
        change(&mut self.preferences.borrow_mut());
    }

    /// Ecrit le fichier, sans attendre. Un echec n'est que journalise : la memorisation ne doit pas gener l'exploitation.
    pub fn save(&self) {
        let json = match presentation_json::SETTINGS.to_vec(&*self.preferences.borrow()) {
            Ok(json) => json,
            Err(error) => {
                tracing::warn!("Préférences de la médiathèque : {error}");
                return;
            }
        };
        let path = self.path.clone();
        write_to_disk(move || {
            if let Err(error) = replace(&path, &json) {
                tracing::warn!("Préférences de la médiathèque non enregistrées : {error}");
            }
        });
    }
}

fn replace(path: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    std::fs::write(&temporary, content)?;
    std::fs::rename(&temporary, path)
}
