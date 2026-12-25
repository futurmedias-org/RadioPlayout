//! Ordre des stations voulu sur un poste (`ClientConfig::station_order`), par code de station, sans regard à la casse. Porte de `StationOrdering.cs`. Règles :
//!
//! - les stations dont le code est dans l'ordre du poste viennent d'abord, dans cet ordre ;
//! - une station inconnue (ajoutée au compte depuis, ou jamais rangée) vient ensuite, dans l'ordre du serveur ;
//! - un code de l'ordre qui n'est plus dans la liste (station retirée du compte, autre compte sur ce poste) ne compte pas, mais reste gardé : la station retrouve sa place si elle revient.

use std::collections::HashSet;

use radio_contracts::text;

/// Codes gardés au plus : un poste partagé par beaucoup de comptes ne fait pas grossir son fichier sans fin.
pub const MAX_CODES: usize = 200;

/// Les stations dans l'ordre du poste, puis les inconnues dans l'ordre du serveur.
pub fn sort<T>(stations: impl IntoIterator<Item = T>, code: impl Fn(&T) -> &str, preferred: &[String]) -> Vec<T> {
    let mut list: Vec<T> = stations.into_iter().collect();
    // Tri stable : à rang égal (inconnues), l'ordre du serveur.
    list.sort_by_key(|s| {
        preferred
            .iter()
            .position(|p| text::eq_ignore_case(p, code(s)))
            .unwrap_or(usize::MAX)
    });
    list
}

/// Nouvel ordre du poste après un rangement : les codes affichés, dans leur nouvel ordre, puis ceux de l'ancien ordre qui ne sont pas affichés (stations absentes de ce compte), dans
/// l'ordre où ils étaient.
pub fn merge<S: AsRef<str>>(shown: &[S], previous: &[String]) -> Vec<String> {
    clean(clean(shown).iter().map(String::as_str).chain(previous.iter().map(String::as_str)))
}

/// Codes lus d'un fichier : sans vide ni doublon (le premier compte), bornés à [`MAX_CODES`].
pub fn clean<S: AsRef<str>>(codes: impl IntoIterator<Item = S>) -> Vec<String> {
    let mut seen = HashSet::new();
    codes
        .into_iter()
        .filter_map(|raw| {
            let code = raw.as_ref().trim();
            (!code.is_empty() && seen.insert(text::upper(code))).then(|| code.to_owned())
        })
        .take(MAX_CODES)
        .collect()
}
