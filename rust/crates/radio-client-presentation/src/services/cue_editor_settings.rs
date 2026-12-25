use std::path::{Path, PathBuf};

use super::settings_file;

radio_contracts::record! {
    /// Preferences de l'editeur de cue propres au poste, dans `cue-editor.json`.
    pub struct CueEditorSettings {
        /// Volet « Avancé » ouvert a la prochaine ouverture.
        pub show_advanced: bool,
        /// Forme d'onde normalisee ; faux : echelle 1:1.
        pub wave_normalized: bool = true,
    }
}

impl CueEditorSettings {
    /// Lit le fichier. Absent ou abime : les preferences par defaut.
    pub async fn load(path: PathBuf) -> Self {
        settings_file::load(path).await
    }

    /// Ecrit le fichier, sans attendre.
    pub fn save(&self, path: &Path) {
        settings_file::save(path, self);
    }
}
