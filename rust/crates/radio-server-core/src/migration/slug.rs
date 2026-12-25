//! Morceau de `Migration/MairListImporter.cs` dont la correspondance a besoin : le code tire d'un nom.

use std::sync::LazyLock;

use radio_contracts::text::{len, truncate, upper};
use radio_server_data::normalize_search_text;
use regex::Regex;

static NUMBER_PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\d\-\s]+([A-Z])").expect("motif"));
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("motif"));

/// Code court a partir d'un nom : sans accents, majuscules, sans le prefixe numerique (« 1 Nouveauté » → NOUVEAUTE), `max` caracteres au plus (32 pour
/// un code de categorie, d'horloge ou de sequence).
pub fn slug(name: &str, max: usize) -> String {
    let name = upper(normalize_search_text(&[Some(name)]).trim());
    let name = NUMBER_PREFIX.replace(&name, "$1");
    let name = SPACES.replace_all(&name, "_");
    let name = Some(name.trim_matches('_')).filter(|n| !n.is_empty()).unwrap_or("X");
    if len(name) > max {
        truncate(name, max).trim_end_matches('_')
    } else {
        name
    }
    .to_owned()
}
