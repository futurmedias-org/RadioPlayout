//! Petits fichiers de preferences du poste, a cote de `client.json` : lus hors du fil de l'interface, ecrits sans attendre. Une erreur ne gene jamais
//! l'exploitation.

use std::{
    io,
    path::{Path, PathBuf},
};

use serde::{Serialize, de::DeserializeOwned};

use super::presentation_json;
use crate::abstractions::{Answer, blocking, write_to_disk};

/// Preferences du fichier ; absent ou abime : celles par defaut.
pub(crate) fn read<T: DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| {
            presentation_json::SETTINGS
                .from_str::<Option<T>>(text.trim_start_matches('\u{feff}'))
                .ok()?
        })
        .unwrap_or_default()
}

/// [`read`] sans bloquer le fil de l'interface.
pub(crate) async fn load<T: DeserializeOwned + Default + Send + 'static>(path: PathBuf) -> T {
    blocking(move || read(&path)).await.unwrap_or_default()
}

/// Ecrit le fichier d'un coup, apres les ecritures deja demandees.
pub(crate) fn save<T: Serialize>(path: &Path, preferences: &T) {
    let json = match presentation_json::SETTINGS.to_vec(preferences) {
        Ok(json) => json,
        Err(error) => {
            tracing::warn!("{} : {error}", path.display());
            return;
        }
    };
    let path = path.to_owned();
    write_to_disk(move || {
        if let Err(error) = replace(&path, &json) {
            tracing::warn!("{} non enregistré : {error}", path.display());
        }
    });
}

/// Fait une ecriture a son tour, apres celles deja demandees, et rend son resultat. `None` : elle n'a pas pu se faire.
pub(crate) fn written<T: Send + 'static>(write: impl FnOnce() -> T + Send + 'static) -> Answer<Option<T>> {
    let (reply, answer) = tokio::sync::oneshot::channel();
    write_to_disk(move || {
        // Faite meme si plus personne n'attend.
        let _ = reply.send(write());
    });
    Box::pin(async move { answer.await.ok() })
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
