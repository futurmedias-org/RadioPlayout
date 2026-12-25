//! Elements supprimes de la mediatheque : leurs lignes dans les heures a venir.

use std::collections::{BTreeSet, HashMap};

use radio_contracts::{CuePointsDto, DateTime, ItemKind, voice_slot_rules, voice_track_conventions};
use radio_server_data::{DbError, list, params};
use radio_server_encoders::BoxFuture;

use super::SchedulingService;
use super::log_editing::{Author, Edit, EditRequest, EditTarget, LoadedHourEdit, Mutation, remove_line};
use super::screens::MAIN;
use crate::error::CoreError;
use crate::grid_time::floor_hour;
use crate::media_deletion_service::{DeletedItems, DeletedItemsReport, DeletedItemsScheduler};
use crate::scheduling::dotnet::{DotnetRandom, universal};
use crate::scheduling::error::{Result, SchedulingError};
use crate::scheduling::log_generator::PlannedEntry;

/// Au plus autant d'identifiants par requete.
const CHUNK: usize = 1000;

/// Lignes d'une heure dont l'element a ete supprime.
struct ReplaceDeleted<'a> {
    /// Element supprime et sa categorie.
    items: &'a HashMap<i64, Option<i32>>,
    replaced: i32,
    removed: i32,
}

impl Mutation for ReplaceDeleted<'_> {
    type Error = SchedulingError;

    async fn apply(&mut self, edit: &mut Edit<'_>) -> Result<(), SchedulingError> {
        // Une relance de la transaction (MariaDB) rejoue la modification : les compteurs repartent de zero.
        (self.replaced, self.removed) = (0, 0);
        let mut i = 0;
        while i < edit.list.len() {
            i += usize::from(self.line(edit, i).await?);
        }
        Ok(())
    }
}

impl ReplaceDeleted<'_> {
    /// Traite la ligne `i` ; faux si elle est partie (la suivante a pris son rang).
    async fn line(&mut self, edit: &mut Edit<'_>, i: usize) -> Result<bool, SchedulingError> {
        let old = &mut edit.list[i];
        // Heure chargee : seulement les lignes ajoutees au log depuis le chargement, jamais ce que la playlist joue deja.
        let on_air = edit.hour.state == 1 && !edit.rows.iter().any(|r| Some(r.id) == old.row_id && r.state == 0);
        if old.screen_list_id.is_some() || on_air {
            return Ok(true);
        }
        let Some(category) = old.media_item_id.and_then(|id| self.items.get(&id)).copied() else {
            if old
                .overlay
                .as_ref()
                .and_then(|v| v.media_item_id)
                .is_some_and(|id| self.items.contains_key(&id))
            {
                old.overlay = None;
                let gone = "voix posée retirée : supprimée de la médiathèque";
                old.note = Some(match old.note.as_deref().filter(|n| !n.is_empty()) {
                    Some(note) => format!("{note} · {gone}"),
                    None => gone.to_owned(),
                });
                self.removed += 1;
            }
            return Ok(true);
        };
        let old = old.clone();
        if old.voice_slot_ms.is_some() {
            // Emplacement prevu par l'horloge : il redevient « à enregistrer », comme « Vider ».
            edit.list[i] = empty_voice_slot(&old);
            PlannedEntry::restore_revised(edit.list, old.voice_slot_revision.as_ref());
            self.removed += 1;
            return Ok(true);
        }
        if let Some(slot) = old.clock_slot_id.filter(|_| old.kind != ItemKind::Voicetrack) {
            let source = edit.slot_source(slot, category).await?;
            let at = old.scheduled_at_utc;
            let previous = i.checked_sub(1).and_then(|i| edit.list[i].candidate.clone());
            let picked = match source.is_empty() {
                true => None,
                false => edit.draw(&source, at, previous.as_deref(), None, &mut DotnetRandom::shared()).item,
            };
            if let Some(item) = picked {
                let voice = if old.overlay.is_some() { " · voix posée retirée" } else { "" };
                edit.list[i] = PlannedEntry {
                    timing: old.timing,
                    fixed_time_utc: old.fixed_time_utc,
                    clock_slot_id: old.clock_slot_id,
                    source_label: old.source_label,
                    note: Some(format!("remplacé : élément supprimé de la médiathèque{voice}")),
                    scheduled_at_utc: at,
                    ..PlannedEntry::from_candidate(&item)
                };
                // Deux remplacants d'une meme heure respectent la separation entre eux.
                edit.ctx.generation.history.record(&item, at);
                PlannedEntry::restore_revised(edit.list, old.voice_slot_revision.as_ref());
                self.replaced += 1;
                return Ok(true);
            }
        }
        remove_line(edit.list, i);
        self.removed += 1;
        Ok(false)
    }
}

/// L'emplacement voice track de `old`, a enregistrer.
pub(crate) fn empty_voice_slot(old: &PlannedEntry) -> PlannedEntry {
    let ms = voice_slot_rules::nominal(old.voice_slot_ms);
    PlannedEntry {
        row_id: old.row_id,
        kind: ItemKind::Voicetrack,
        title: voice_slot_rules::title(old.source_label.as_deref()).to_owned(),
        artist: voice_track_conventions::ARTIST.to_owned(),
        duration_ms: ms,
        cues: CuePointsDto {
            cue_out_ms: Some(ms),
            segue_ms: Some(ms),
            fade_out_ms: Some(0),
            ..CuePointsDto::default()
        },
        fade_out_ms: 0,
        air_length_ms: ms,
        timing: old.timing,
        fixed_time_utc: old.fixed_time_utc,
        scheduled_at_utc: old.scheduled_at_utc,
        clock_slot_id: old.clock_slot_id,
        source_label: old.source_label.clone(),
        note: Some(voice_slot_rules::PENDING_NOTE.to_owned()),
        voice_slot_ms: old.voice_slot_ms,
        ..PlannedEntry::default()
    }
}

impl SchedulingService {
    /// Heures planifiees (celle en cours et les suivantes) dont une ligne cite un element supprime, les ecrans d'abord : leurs copies dans les heures principales
    /// suivent avant que celles-ci ne soient relues.
    async fn hours_with(&self, deleted: &DeletedItems) -> Result<BTreeSet<(bool, DateTime, i32)>> {
        let mut db = self.db.context();
        let mut ids: Vec<i64> = deleted.items.keys().copied().collect();
        ids.sort_unstable();
        let mut hours = BTreeSet::new();
        for chunk in ids.chunks(CHUNK) {
            let rows = db
                .rows::<(DateTime, i32)>(
                    "SELECT DISTINCT h.`HourStartUtc`, h.`LogListId` FROM `LogEntries` e JOIN `LogHours` h ON h.`Id` = e.`LogHourId` \
                     WHERE e.`StationId` = ? AND e.`ScreenListId` IS NULL AND (e.`MediaItemId` IN ? OR e.`OverlayMediaItemId` IN ?) \
                     AND (h.`State` <> 1 OR (e.`State` = 0 AND h.`LogListId` = 0 AND h.`LoadedVersion` IS NOT NULL)) AND h.`HourStartUtc` >= ?",
                    &params![deleted.station_id, list(chunk), list(chunk), floor_hour(deleted.now_utc)],
                )
                .await?;
            hours.extend(rows.into_iter().map(|(hour, list)| (list == MAIN, hour, list)));
        }
        Ok(hours)
    }

    /// Elements supprimes de la mediatheque (complement ADR-0035 du 2026-11-07) : leurs lignes dans les heures planifiees de l'heure en cours et des suivantes,
    /// jamais dans une heure chargee dans la playlist ni dans une heure passee. Une ligne d'un creneau de l'horloge est remplacee par un nouveau tirage (source du
    /// creneau titre ou remplissage, sinon la categorie de l'element supprime), regles respectees, comme « Remplacer » ; une ligne sans tirage possible (ajoutee a la
    /// main, importee, voix libre, aucun remplacant) est retiree, son heure fixe passe a la suivante, comme « Retirer » ; un emplacement voice track rempli redevient
    /// vide ; une voix posee pendant une ligne est retiree. Les lignes d'un ecran integre suivent leur ecran. Chaque heure touchee passe « modifiée à la main » (audit
    /// ADR-0031). A appeler apres la suppression des fiches : le catalogue ne les connait plus, aucun tirage ne peut les reprendre.
    pub async fn replace_deleted_items(&self, deleted: &DeletedItems) -> Result<DeletedItemsReport> {
        let mut report = DeletedItemsReport::default();
        if deleted.items.is_empty() {
            return Ok(report);
        }
        let author = Author {
            by: deleted.edited_by.as_deref(),
            from: deleted.edited_from.as_deref(),
        };
        let loaded = LoadedHourEdit {
            not_loaded_rows_only: true,
            ..LoadedHourEdit::new(None, deleted.now_utc)
        };
        for (_, hour_start_utc, log_list_id) in self.hours_with(deleted).await? {
            let request = EditRequest {
                loaded: Some(&loaded),
                ..EditRequest::new(
                    EditTarget::Hour {
                        hour_start_utc,
                        log_list_id,
                    },
                    author,
                )
            };
            let mut replace = ReplaceDeleted {
                items: &deleted.items,
                replaced: 0,
                removed: 0,
            };
            match self.edit(deleted.station_id, request, &mut replace).await.map_err(CoreError::from) {
                Ok(_) => {
                    report.replaced += replace.replaced;
                    report.removed += replace.removed;
                }
                Err(
                    error @ (CoreError::InvalidOperation(_)
                    | CoreError::Argument(_)
                    | CoreError::Db(DbError::Update(_) | DbError::Concurrency)),
                ) => {
                    let which = if log_list_id == MAIN {
                        String::new()
                    } else {
                        format!(" (liste n° {log_list_id})")
                    };
                    let hour = hour_start_utc.naive().format("%Y-%m-%d %H:%M");
                    report.problems.push(format!("heure du {hour} UTC{which} : {error}"));
                    tracing::warn!(
                        "Suppression dans la médiathèque : heure {} (liste {log_list_id}) non mise à jour : {error}",
                        universal(hour_start_utc)
                    );
                }
                Err(error) => return Err(error),
            }
        }
        Ok(report)
    }
}

impl DeletedItemsScheduler for SchedulingService {
    fn replace_deleted_items(&self, deleted: DeletedItems) -> BoxFuture<'_, Result<DeletedItemsReport>> {
        Box::pin(async move { SchedulingService::replace_deleted_items(self, &deleted).await })
    }
}
