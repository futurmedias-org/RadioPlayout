//! Porte de `SeparationIndex.cs`.

use std::collections::HashMap;

use radio_audio::TimeSpan;
use radio_contracts::DateTime;

use super::catalog::Candidate;

/// Historique des passages (diffuses ou planifies) par cle : element, titre, artiste, album.
/// Repond a « y a-t-il un passage de cette cle a moins de X de cet instant ? » dans les deux sens (avant et apres),
/// ce qui permet de regenerer une heure au milieu d'un log deja planifie.
#[derive(Debug, Clone, Default)]
pub struct SeparationIndex {
    /// Instants tries, en unites de 100 ns.
    by_key: HashMap<String, Vec<i64>>,
}

impl SeparationIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn count(&self) -> usize {
        self.by_key.values().map(Vec::len).sum()
    }

    pub fn add(&mut self, key: &str, at_utc: DateTime) {
        if key.is_empty() {
            return;
        }
        let at = at_utc.ticks();
        if let Some(list) = self.by_key.get_mut(key) {
            list.insert(list.partition_point(|t| *t < at), at);
        } else {
            self.by_key.insert(key.to_owned(), vec![at]);
        }
    }

    pub fn remove(&mut self, key: &str, at_utc: DateTime) -> bool {
        let Some(list) = self.by_key.get_mut(key) else { return false };
        let Ok(i) = list.binary_search(&at_utc.ticks()) else { return false };
        list.remove(i);
        true
    }

    /// Distance au passage le plus proche (avant ou apres), `None` si aucun.
    pub fn nearest_distance(&self, key: &str, at_utc: DateTime) -> Option<TimeSpan> {
        self.nearest_offset(key, at_utc)
            .map(|offset| TimeSpan::from_ticks(offset.ticks().abs()))
    }

    /// Ecart signe au passage le plus proche : negatif = passe avant l'instant (« il y a »), positif = deja programme apres (« plus tard »), zero = au
    /// meme instant ; `None` si aucun. A egale distance, celui d'apres.
    pub fn nearest_offset(&self, key: &str, at_utc: DateTime) -> Option<TimeSpan> {
        let list = self.by_key.get(key)?;
        let at = at_utc.ticks();
        let i = list.partition_point(|t| *t < at);
        let after = list.get(i).map(|t| t - at);
        let before = i.checked_sub(1).map(|i| list[i] - at);
        match (before, after) {
            (Some(before), Some(after)) => Some(if -before < after { before } else { after }),
            (before, after) => before.or(after),
        }
        .map(TimeSpan::from_ticks)
    }

    pub fn has_within(&self, key: &str, at_utc: DateTime, window: TimeSpan) -> bool {
        window > TimeSpan::ZERO && self.nearest_distance(key, at_utc).is_some_and(|d| d < window)
    }

    // --- Cles ---
    pub fn item_key(id: i64) -> String {
        format!("i:{id}")
    }

    pub fn title_key(title_key: &str) -> String {
        format!("t:{title_key}")
    }

    pub fn artist_key(artist_key: &str) -> String {
        if artist_key.is_empty() {
            String::new()
        } else {
            format!("a:{artist_key}")
        }
    }

    pub fn album_key(album_key: &str) -> String {
        if album_key.is_empty() {
            String::new()
        } else {
            format!("l:{album_key}")
        }
    }

    /// Enregistre un passage d'un candidat sous toutes ses cles.
    pub fn record(&mut self, c: &Candidate, at_utc: DateTime) {
        for key in [&c.keys.item, &c.keys.title, &c.keys.artist, &c.keys.album] {
            self.add(key, at_utc);
        }
    }

    pub fn forget(&mut self, c: &Candidate, at_utc: DateTime) {
        for key in [&c.keys.item, &c.keys.title, &c.keys.artist, &c.keys.album] {
            self.remove(key, at_utc);
        }
    }
}
