use std::path::{Path, PathBuf};

use super::settings_file;

radio_contracts::record! {
    /// Preferences de l'ecran Piges propres au poste, dans `airchecks.json`.
    pub struct AircheckSettings {
        /// Dernier dossier de telechargement.
        pub last_folder: Option<String>,
    }
}

impl AircheckSettings {
    /// Lit le fichier. Absent ou abime : les preferences par defaut.
    pub async fn load(path: PathBuf) -> Self {
        let mut settings: Self = settings_file::load(path).await;
        settings.last_folder = settings.last_folder.filter(|folder| !folder.trim().is_empty());
        settings
    }

    /// Ecrit le fichier, sans attendre.
    pub fn save(&self, path: &Path) {
        settings_file::save(path, self);
    }
}
