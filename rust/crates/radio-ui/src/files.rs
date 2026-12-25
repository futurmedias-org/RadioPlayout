//! Les selecteurs de fichiers, derriere un trait : un essai repond a la place de l'operateur, la fenetre ouvre ceux du systeme.

use std::{
    path::{Path, PathBuf},
    pin::Pin,
};

/// Reponse de l'operateur, attendue sans bloquer l'interface : `Dispatcher::spawn` l'attend.
pub type Answer<T> = Pin<Box<dyn Future<Output = T>>>;

/// Selecteurs de fichiers. `None` si l'operateur annule. `patterns` choisit les fichiers montres (`*.wav`) ; vide : tous.
pub trait FilePicker {
    fn pick_file(&self, title: &str, patterns: &[&str], folder: Option<&Path>) -> Answer<Option<PathBuf>>;

    fn pick_files(&self, title: &str, patterns: &[&str], folder: Option<&Path>) -> Answer<Option<Vec<PathBuf>>>;

    /// Nom et place d'un fichier a ecrire. Le systeme demande lui-meme s'il faut remplacer celui qui existe.
    fn save_file(&self, title: &str, suggested_name: &str, patterns: &[&str]) -> Answer<Option<PathBuf>>;

    fn pick_folder(&self, title: &str, folder: Option<&Path>) -> Answer<Option<PathBuf>>;
}

/// Extensions de filtres `*.wav`. Vide si l'un d'eux laisse tout passer : aucun filtre n'est alors pose.
#[cfg_attr(not(feature = "window"), allow(dead_code))]
pub(crate) fn extensions(patterns: &[&str]) -> Vec<String> {
    let extension = |pattern: &&str| pattern.trim().strip_prefix("*.").filter(|name| *name != "*").map(str::to_owned);
    patterns.iter().map(extension).collect::<Option<_>>().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::extensions;

    #[test]
    fn patterns_become_extensions() {
        assert_eq!(extensions(&["*.wav", "*.mp3"]), ["wav", "mp3"]);
        assert!(extensions(&["*.wav", "*.*"]).is_empty());
        assert!(extensions(&[]).is_empty());
    }
}
