use std::{path::PathBuf, pin::Pin};

use url::Url;

/// Reponse de l'operateur, attendue sans bloquer le fil de l'interface.
pub type Answer<T> = Pin<Box<dyn Future<Output = T>>>;

/// Presse-papiers du poste (texte seul : un mot de passe genere, un chemin, un releve de trames).
pub trait ClipboardService {
    fn set_text(&self, text: &str) -> Answer<()>;
}

/// Ouverture d'une adresse dans le navigateur du poste. Faux si rien n'a pu etre ouvert.
pub trait BrowserLauncher {
    fn open(&self, url: &Url) -> bool;
}

/// Ouverture d'un dossier dans le gestionnaire de fichiers. Faux s'il n'existe pas ou n'a pas pu etre ouvert.
pub trait FolderLauncher {
    fn open_folder(&self, path: &str) -> bool;
}

/// Selecteurs de fichiers. `None` si l'operateur annule ; `patterns` vide : tous les fichiers.
pub trait FilePickerService {
    fn pick_file(&self, title: &str, patterns: &[&str], initial_directory: Option<&str>) -> Answer<Option<PathBuf>>;

    /// Plusieurs fichiers a ouvrir. Par defaut, un seul.
    fn pick_files(&self, title: &str, patterns: &[&str]) -> Answer<Option<Vec<PathBuf>>> {
        let one = self.pick_file(title, patterns, None);
        Box::pin(async move { one.await.map(|path| vec![path]) })
    }

    fn save_file(&self, title: &str, suggested_name: &str, patterns: &[&str]) -> Answer<Option<PathBuf>>;

    fn pick_folder(&self, title: &str, initial_directory: Option<&str>) -> Answer<Option<PathBuf>>;
}
