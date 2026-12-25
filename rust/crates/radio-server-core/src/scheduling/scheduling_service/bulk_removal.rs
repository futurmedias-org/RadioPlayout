//! Porte de `SchedulingService.BulkRemoval.cs` : retrait groupe de lignes du log (contrat 1.32, complement ADR-0011 du 2026-11-17).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;

use radio_contracts::{DateTime, LogEntriesRemovalDto, LogEntryRemovalLineDto, LogHourDto, log_bulk_removal};
use radio_server_data::{DbError, LogEntryRow, LogHourRow, SyncBatch, TransactionError, list, params};

use super::log_editing::{Author, Edit, EditRequest, EditTarget, Mutation, remove_line};
use super::{BulkHook, SchedulingService};
use crate::error::CoreError;
use crate::scheduling::dotnet::universal;
use crate::scheduling::error::{Result, SchedulingError};
use crate::support::distinct;

/// Au plus autant d'identifiants par requete.
const CHUNK: usize = 500;

/// Une ligne demandee, telle que lue avant le retrait.
#[derive(Debug, Clone)]
struct Wanted {
    id: i64,
    artist: String,
    title: String,
}

/// Les lignes demandees d'une heure.
struct WantedHour {
    hour_id: i64,
    hour: DateTime,
    list_id: i32,
    state: i32,
    rows: Vec<Wanted>,
}

impl WantedHour {
    fn line(&self, row: &Wanted, reason: Option<&str>) -> LogEntryRemovalLineDto {
        LogEntryRemovalLineDto {
            entry_id: row.id,
            hour_start_utc: Some(self.hour),
            artist: row.artist.clone(),
            title: row.title.clone(),
            reason: reason.map(str::to_owned),
        }
    }

    fn all(&self, reason: &str) -> impl Iterator<Item = LogEntryRemovalLineDto> {
        self.rows.iter().map(move |r| self.line(r, Some(reason)))
    }
}

/// Fin d'un essai sans ecriture.
enum BulkError {
    /// Aucune ligne demandee ne peut partir : la modification est abandonnee avant toute ecriture.
    Nothing,
    Edit(SchedulingError),
}

impl From<SchedulingError> for BulkError {
    fn from(error: SchedulingError) -> Self {
        BulkError::Edit(error)
    }
}

impl From<DbError> for BulkError {
    fn from(error: DbError) -> Self {
        BulkError::Edit(error.into())
    }
}

impl TransactionError for BulkError {
    fn db_error(&self) -> Option<&DbError> {
        match self {
            BulkError::Nothing => None,
            BulkError::Edit(error) => error.db_error(),
        }
    }
}

/// Un essai de retrait dans une heure ; ses champs disent, apres une panne, ce qu'il allait ecrire.
struct RemoveLines<'a> {
    wanted: &'a WantedHour,
    now_utc: DateTime,
    attempt: i32,
    hook: Option<&'a BulkHook>,
    gone: Vec<LogEntryRemovalLineDto>,
    stay: Vec<LogEntryRemovalLineDto>,
    /// Version, auteur et instant que cet essai ecrira dans l'heure.
    mark: Option<(i32, Option<String>, Option<DateTime>)>,
}

impl Mutation for RemoveLines<'_> {
    type Error = BulkError;

    async fn apply(&mut self, edit: &mut Edit<'_>) -> Result<(), BulkError> {
        let hour = self.wanted.hour;
        self.gone.clear();
        self.stay.clear();
        self.mark = Some((edit.hour.version, edit.hour.edited_by.clone(), edit.hour.edited_at_utc));
        if let Some(hook) = self.hook {
            hook(hour, self.attempt, false).await?;
        }
        // Dans l'ordre de l'heure : une heure fixe reportee sur une ligne elle-meme retiree passe a la suivante.
        let mut rows: Vec<&Wanted> = self.wanted.rows.iter().collect();
        let rank: HashMap<i64, usize> = edit.list.iter().enumerate().filter_map(|(i, e)| Some((e.row_id?, i))).collect();
        rows.sort_by_key(|r| rank.get(&r.id));
        for row in rows {
            let Some(index) = edit.list.iter().position(|e| e.row_id == Some(row.id)) else {
                self.stay.push(self.wanted.line(row, Some(log_bulk_removal::KEPT_UNKNOWN)));
                continue;
            };
            let e = &edit.list[index];
            let empty_slot = e.voice_slot_ms.is_some() && e.media_item_id.is_none();
            let voice = log_bulk_removal::has_recorded_voice(e.kind, empty_slot, e.overlay.is_some());
            let refusal = log_bulk_removal::refusal(false, e.screen_list_id.is_some(), voice, e.scheduled_at_utc, self.now_utc);
            let line = LogEntryRemovalLineDto {
                entry_id: row.id,
                hour_start_utc: Some(hour),
                artist: e.artist.clone(),
                title: e.title.clone(),
                reason: refusal.map(str::to_owned),
            };
            if refusal.is_some() {
                self.stay.push(line);
            } else {
                remove_line(edit.list, index);
                self.gone.push(line);
            }
        }
        if self.gone.is_empty() {
            return Err(BulkError::Nothing); // rien n'est ecrit : ni version, ni auteur
        }
        if let Some(hook) = self.hook {
            hook(hour, self.attempt, true).await?;
        }
        Ok(())
    }
}

/// Bilan du retrait.
#[derive(Default)]
struct Outcome {
    hours: Vec<LogHourDto>,
    removed: Vec<LogEntryRemovalLineDto>,
    kept: Vec<LogEntryRemovalLineDto>,
}

/// Ce que la base contient apres une panne : l'ecriture de l'essai a eu lieu ou non, et les lignes demandees encore presentes.
struct Reread {
    written: bool,
    present: HashSet<i64>,
}

impl SchedulingService {
    /// Retire d'un coup les lignes `entry_ids` (une ou plusieurs heures, une meme liste ou non). Chaque ligne est jugee seule avec
    /// [`log_bulk_removal::refusal`] a `now_utc` : heure chargee, ligne d'un ecran pub integre, ligne deja passee ou commencee, voix enregistree. Les lignes protegees
    /// restent, les autres partent, avec les regles de « Retirer » (heure fixe reportee sur la suivante, marqueurs rendus au precedent d'un emplacement voice track
    /// rempli). Une ecriture par heure touchee (transaction de l'heure : version, auteur, poste, conflits recalcules, comme toute edition) ; une heure dont rien ne
    /// part n'est pas ecrite. Les heures se font l'une apres l'autre, sans s'arreter si le poste coupe : la reponse perdue, le poste relit. Rend les heures modifiees a
    /// jour, les lignes retirees et les lignes gardees avec leur raison (refus du serveur pour toute une heure compris). Refus : demande vide ou trop grande.
    pub async fn remove_entries(
        &self,
        station_id: i32,
        entry_ids: &[i64],
        now_utc: DateTime,
        author: Author<'_>,
    ) -> Result<LogEntriesRemovalDto> {
        let ids = distinct(entry_ids);
        if ids.is_empty() {
            return Err(CoreError::argument("Aucune ligne à retirer."));
        }
        if ids.len() > log_bulk_removal::MAX_LINES as usize {
            return Err(CoreError::argument(format!(
                "Trop de lignes d'un coup ({}) : {} au plus.",
                ids.len(),
                log_bulk_removal::MAX_LINES
            )));
        }
        let mut db = self.db.context();
        let mut hours: BTreeMap<(DateTime, i32, i64), WantedHour> = BTreeMap::new();
        let mut known = HashSet::new();
        for chunk in ids.chunks(CHUNK) {
            let rows = db
                .rows::<(i64, i64, DateTime, i32, i32, String, String)>(
                    "SELECT e.`Id`, e.`LogHourId`, h.`HourStartUtc`, h.`LogListId`, h.`State`, e.`Artist`, e.`Title` FROM `LogEntries` e \
                     JOIN `LogHours` h ON h.`Id` = e.`LogHourId` WHERE e.`StationId` = ? AND e.`Id` IN ?",
                    &params![station_id, list(chunk)],
                )
                .await?;
            for (id, hour_id, hour, list_id, state, artist, title) in rows {
                known.insert(id);
                let wanted = hours.entry((hour, list_id, hour_id)).or_insert_with(|| WantedHour {
                    hour_id,
                    hour,
                    list_id,
                    state,
                    rows: Vec::new(),
                });
                wanted.rows.push(Wanted { id, artist, title });
            }
        }
        drop(db);
        let mut outcome = Outcome::default();
        outcome
            .kept
            .extend(ids.iter().filter(|id| !known.contains(id)).map(|id| LogEntryRemovalLineDto {
                entry_id: *id,
                reason: Some(log_bulk_removal::KEPT_UNKNOWN.to_owned()),
                ..LogEntryRemovalLineDto::default()
            }));

        // A partir d'ici, plus d'arret sur demande du poste : chaque heure est ecrite en entier ou pas du tout, et le bilan reste juste.
        let (service, by, from) = (self.clone(), author.by.map(str::to_owned), author.from.map(str::to_owned));
        let work = async move {
            let author = Author {
                by: by.as_deref(),
                from: from.as_deref(),
            };
            for wanted in hours.into_values() {
                service.remove_from_hour(station_id, &wanted, now_utc, author, &mut outcome).await?;
            }
            Ok::<_, CoreError>(outcome)
        };
        let mut outcome = match tokio::spawn(SyncBatch::inherit(work)).await {
            Ok(outcome) => outcome?,
            Err(error) => return Err(CoreError::Io(io::Error::other(error))),
        };
        // Les lignes gardees dans l'ordre de la demande : le poste les nomme comme l'operateur les a choisies.
        let order: HashMap<i64, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        outcome.removed.sort_by_key(|l| order.get(&l.entry_id));
        outcome.kept.sort_by_key(|l| order.get(&l.entry_id));
        tracing::info!(
            "Retrait groupé par {} : {} ligne(s) retirée(s) dans {} heure(s), {} gardée(s)",
            author.name(),
            outcome.removed.len(),
            outcome.hours.len(),
            outcome.kept.len()
        );
        Ok(LogEntriesRemovalDto {
            hours: outcome.hours,
            removed: outcome.removed,
            kept: outcome.kept,
        })
    }

    /// Une panne (base verrouillee, ecriture concurrente d'un autre poste, erreur apres l'ecriture) ne coupe pas la demande : l'heure est relue, rejouee une fois si
    /// rien n'y a ete ecrit, puis classee ligne par ligne d'apres ce que la base contient vraiment.
    async fn remove_from_hour(
        &self,
        station_id: i32,
        wanted: &WantedHour,
        now_utc: DateTime,
        author: Author<'_>,
        outcome: &mut Outcome,
    ) -> Result<()> {
        if wanted.state == 1 {
            outcome.kept.extend(wanted.all(log_bulk_removal::KEPT_LOADED));
            return Ok(());
        }
        let target = EditTarget::Hour {
            hour_start_utc: wanted.hour,
            log_list_id: wanted.list_id,
        };
        for attempt in 1.. {
            let mut remove = RemoveLines {
                wanted,
                now_utc,
                attempt,
                hook: self.before_bulk_hour.as_ref(),
                gone: Vec::new(),
                stay: Vec::new(),
                mark: None,
            };
            let result = self.edit(station_id, EditRequest::new(target, author), &mut remove).await;
            let RemoveLines { gone, stay, mark, .. } = remove;
            let error = match result {
                Ok(hour) => {
                    outcome.hours.push(hour);
                    outcome.removed.extend(gone);
                    outcome.kept.extend(stay);
                    break;
                }
                Err(BulkError::Nothing) => {
                    outcome.kept.extend(stay);
                    break;
                }
                Err(BulkError::Edit(error)) => CoreError::from(error),
            };
            if let CoreError::InvalidOperation(reason) | CoreError::Argument(reason) = &error {
                // Refus de l'heure entiere (chargee entre-temps, disparue) : rien n'y a ete ecrit.
                let mut db = self.db.context();
                let loaded = db
                    .query::<LogHourRow>()
                    .filter("`Id` = ? AND `State` = 1", params![wanted.hour_id])
                    .any()
                    .await?;
                outcome
                    .kept
                    .extend(wanted.all(if loaded { log_bulk_removal::KEPT_LOADED } else { reason }));
                break;
            }
            let hour = universal(wanted.hour);
            tracing::warn!(
                "Retrait groupé : heure {hour} (liste {}), essai {attempt} en échec : {error}",
                wanted.list_id
            );
            let Reread { written, present } = match self.reread(wanted, mark.as_ref()).await {
                Ok(reread) => reread,
                Err(error) => {
                    // Ni ecriture sure ni relecture : le poste relira l'heure, jamais « refusée ».
                    tracing::warn!("Retrait groupé : heure {hour} non relue après la panne : {error}");
                    outcome.kept.extend(wanted.all(log_bulk_removal::KEPT_UNCERTAIN));
                    break;
                }
            };
            if !written && attempt == 1 {
                continue; // rien d'ecrit par nous : rejouee une fois depuis la base relue (autre poste, verrou passager)
            }
            // Chaque ligne demandee est classee, meme si la panne est arrivee avant le tri (lecture de l'heure, contexte de tirage).
            for row in &wanted.rows {
                let of = |lines: &[LogEntryRemovalLineDto]| lines.iter().find(|l| l.entry_id == row.id).cloned();
                if let Some(line) = of(&stay) {
                    outcome.kept.push(line);
                } else if present.contains(&row.id) {
                    outcome.kept.push(wanted.line(row, Some(log_bulk_removal::KEPT_SERVER_ERROR)));
                } else if let Some(line) = of(&gone).filter(|_| written) {
                    outcome.removed.push(line);
                } else {
                    outcome.kept.push(wanted.line(row, Some(log_bulk_removal::KEPT_UNKNOWN))); // retiree par un autre poste
                }
            }
            if written {
                match self.hour(station_id, wanted.hour, wanted.list_id).await {
                    Ok(now) => outcome.hours.extend(now),
                    Err(error) => tracing::warn!("Retrait groupé : heure {hour} écrite mais non relue : {error}"), // le poste relira
                }
            }
            break;
        }
        Ok(())
    }

    /// Notre ecriture a-t-elle eu lieu ? L'heure relue le dit (version, auteur et instant que cet essai a poses), jamais l'absence des lignes : un autre poste a pu
    /// retirer l'une d'elles pendant ce retrait.
    async fn reread(&self, wanted: &WantedHour, mark: Option<&(i32, Option<String>, Option<DateTime>)>) -> Result<Reread> {
        let mut db = self.db.context();
        let row = db
            .query::<LogHourRow>()
            .filter("`Id` = ?", params![wanted.hour_id])
            .column::<(i32, Option<String>, Option<DateTime>)>("`Version`, `EditedBy`, `EditedAtUtc`")
            .await?;
        let written = mark.zip(row.as_ref()).is_some_and(|((version, by, at), (now, now_by, now_at))| {
            let same_time = at.zip(*now_at).is_some_and(|(a, b)| (b - a).num_milliseconds() == 0);
            version == now && by == now_by && same_time
        });
        let ids = list(wanted.rows.iter().map(|r| r.id));
        let present = db
            .query::<LogEntryRow>()
            .filter("`Id` IN ?", params![ids])
            .columns::<i64>("`Id`")
            .await?;
        Ok(Reread {
            written,
            present: present.into_iter().collect(),
        })
    }
}
