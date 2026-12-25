//! Une heure de log lue pour etre modifiee : son entete et ses lignes, suivies.

use std::collections::HashMap;

use radio_server_data::{DbError, LogEntryRow, LogHourRow, Query, SaveChanges, Tracked};

use crate::scheduling::catalog::MediaCatalog;
use crate::scheduling::log_generator::PlannedEntry;
use crate::scheduling::scheduling_mapping as mapping;

/// Entete et lignes d'une heure, avec ce qui a change depuis la lecture. Rien ne s'ecrit avant [`stage`](Self::stage).
#[derive(Debug, Clone)]
pub(crate) struct StoredHour {
    /// L'entete ; ses lignes sont dans `lines`.
    pub hour: Tracked<LogHourRow>,
    /// Lignes en base, dans l'ordre de leur position.
    pub lines: Vec<Tracked<LogEntryRow>>,
    added: Vec<LogEntryRow>,
    removed: Vec<Tracked<LogEntryRow>>,
}

impl StoredHour {
    pub async fn first(query: Query<'_, LogHourRow>) -> Result<Option<Self>, DbError> {
        Ok(query.include().first().await?.map(Self::new))
    }

    pub async fn list(query: Query<'_, LogHourRow>) -> Result<Vec<Self>, DbError> {
        Ok(query.include().to_list().await?.into_iter().map(Self::new).collect())
    }

    pub fn new(mut hour: LogHourRow) -> Self {
        let mut lines = std::mem::take(&mut hour.entries);
        lines.sort_by_key(|e| e.position);
        StoredHour {
            hour: Tracked::new(hour),
            lines: lines.into_iter().map(Tracked::new).collect(),
            added: Vec::new(),
            removed: Vec::new(),
        }
    }

    pub fn planned(&self, catalog: Option<&MediaCatalog>) -> Vec<PlannedEntry> {
        let candidate = |r: &LogEntryRow| catalog.zip(r.media_item_id).and_then(|(catalog, id)| catalog.by_id(id));
        self.lines.iter().map(|r| PlannedEntry::from_row(r, candidate(r))).collect()
    }

    /// Reecrit les lignes : lignes conservees mises a jour, nouvelles ajoutees, disparues supprimees.
    pub fn rewrite(&mut self, list: &[PlannedEntry], station_id: i32) {
        let mut by_id: HashMap<i64, Tracked<LogEntryRow>> = std::mem::take(&mut self.lines).into_iter().map(|r| (r.id, r)).collect();
        for (e, position) in list.iter().zip(0..) {
            match e.row_id.and_then(|id| by_id.remove(&id)) {
                Some(mut row) => {
                    mapping::apply_to_row(&mut row, e, position);
                    self.lines.push(row);
                }
                None => self.added.push(mapping::to_row(e, station_id, self.hour.id, position)),
            }
        }
        self.removed.extend(by_id.into_values());
    }

    /// Retire les lignes que `gone` designe.
    pub fn remove_where(&mut self, gone: impl Fn(&LogEntryRow) -> bool) {
        let lines = std::mem::take(&mut self.lines);
        let (removed, kept): (Vec<_>, Vec<_>) = lines.into_iter().partition(|r| gone(r));
        self.lines = kept;
        self.removed.extend(removed);
    }

    /// Ajoute des lignes, pas encore en base.
    pub fn add(&mut self, rows: impl IntoIterator<Item = LogEntryRow>) {
        self.added.extend(rows);
    }

    /// Joint les modifications a un enregistrement.
    pub fn stage<'a>(&'a mut self, save: &mut SaveChanges<'a>) {
        for row in &self.removed {
            save.remove(row.original());
        }
        save.update(&mut self.hour).update_range(&mut self.lines).add_range(&mut self.added);
    }

    /// L'heure et ses lignes, dans l'ordre.
    pub fn into_row(self) -> LogHourRow {
        let mut entries: Vec<LogEntryRow> = self.lines.into_iter().map(Tracked::into_inner).chain(self.added).collect();
        entries.sort_by_key(|e| e.position);
        LogHourRow {
            entries,
            ..self.hour.into_inner()
        }
    }
}
