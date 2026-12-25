//! JSON des reglages memorises par le poste et des evenements pousses par le serveur.

use radio_contracts::json::{self, Options};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Reglages memorises dans le dossier du poste : les fichiers existants se relisent a l'identique.
pub const SETTINGS: Options = json::FILE;

/// Lit un evenement du WebSocket ; `None` pour un contenu `null`.
pub fn event<T: DeserializeOwned>(data: &Value) -> serde_json::Result<Option<T>> {
    if data.is_null() {
        Ok(None)
    } else {
        json::WEB.from_str(&data.to_string()).map(Some)
    }
}
