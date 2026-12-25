//! Acces aux fichiers de l'interface (`avares://Application/Dossier/Fichier`) : AXAML, polices, images.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// Source des fichiers de l'interface : embarques dans le programme, ou lus sur le disque pendant le developpement et les tests.
pub trait Assets {
    /// Contenu d'un fichier, par son adresse absolue.
    fn load(&self, uri: &str) -> Option<Vec<u8>>;

    /// Adresses absolues des fichiers d'un dossier.
    fn list(&self, folder: &str) -> Vec<String>;
}

/// Fichiers lus sur le disque, chaque application (`avares://Nom/`) ayant son dossier.
#[derive(Debug, Default)]
pub struct FolderAssets {
    roots: HashMap<String, PathBuf>,
}

impl FolderAssets {
    pub fn new() -> Self {
        Self::default()
    }

    /// Associe le dossier d'une application.
    pub fn with(mut self, application: &str, root: impl Into<PathBuf>) -> Self {
        self.roots.insert(application.to_owned(), root.into());
        self
    }

    fn path(&self, uri: &str) -> Option<PathBuf> {
        let (application, path) = split(uri)?;
        let path = Path::new(path);
        // Un fichier ne sort jamais du dossier de son application.
        path.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
            .then(|| self.roots.get(application).map(|root| root.join(path)))?
    }
}

impl Assets for FolderAssets {
    fn load(&self, uri: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(uri)?).ok()
    }

    fn list(&self, folder: &str) -> Vec<String> {
        let Some(entries) = self.path(folder).and_then(|path| std::fs::read_dir(path).ok()) else {
            return Vec::new();
        };
        let mut uris: Vec<String> = entries
            .flatten()
            .filter_map(|entry| Some(format!("{}/{}", folder.trim_end_matches('/'), entry.file_name().to_str()?)))
            .collect();
        uris.sort();
        uris
    }
}

/// Application et chemin d'une adresse `avares://`.
fn split(uri: &str) -> Option<(&str, &str)> {
    uri.strip_prefix("avares://")?.split_once('/')
}

/// Adresse absolue d'un fichier cite par un autre : `avares://...`, `/Dossier/Fichier` ou relative.
pub fn resolve(base: &str, uri: &str) -> String {
    if uri.contains("://") {
        return uri.to_owned();
    }
    let Some((application, path)) = split(base) else {
        return uri.to_owned();
    };
    if uri.starts_with('/') {
        return format!("avares://{application}{uri}");
    }
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    for part in uri.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("avares://{application}/{}", parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_resolved_like_avalonia() {
        let base = "avares://Radio/Design/Styles/Boutons.axaml";
        assert_eq!(resolve(base, "/Design/Tokens.axaml"), "avares://Radio/Design/Tokens.axaml");
        assert_eq!(resolve(base, "../Icons.axaml"), "avares://Radio/Design/Icons.axaml");
        assert_eq!(resolve(base, "avares://Autre/A.xaml"), "avares://Autre/A.xaml");
    }

    #[test]
    fn a_file_never_leaves_its_folder() {
        let assets = FolderAssets::new().with("Radio", env!("CARGO_MANIFEST_DIR"));
        assert!(assets.load("avares://Radio/Cargo.toml").is_some());
        assert!(assets.load("avares://Radio/../Cargo.toml").is_none());
    }
}
