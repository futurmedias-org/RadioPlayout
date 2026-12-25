//! Chargement automatique, bouton « Charger l'heure suivante », heures rendues.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use chrono::TimeDelta;
use indexmap::IndexSet;
use radio_automation::{EntryStatus, EntryTiming};
use radio_contracts::{DateTime, LogListDto, TimeZone};
use radio_server_data::{LogHourRow, list, params};

use super::free_hours::{has_free_hour_note, without_free_hour_note};
use super::{
    LoadedLine, LoaderPlaylist, LogLoader, Memory, drop_empty_voice_slots, free_among, hours_to_come, passed, save_hours,
    save_playlist_ids, screen_codes, screen_ids, strip_free_hour_times, time_zone, to_lines, to_the_end,
};
use crate::error::CoreError;
use crate::grid_time::floor_hour;
use crate::scheduling::dotnet::{hm, hms};
use crate::scheduling::error::{Result, SchedulingError};
use crate::scheduling::scheduling_service::{GenerationOptions, SchedulingService, StoredHour};

/// Horizon par defaut du chargement automatique (--horizon) : l'heure suivante arrive vers H:45.
pub const DEFAULT_HORIZON: TimeDelta = TimeDelta::minutes(15);

/// Resultat d'un chargement a la demande.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NextHourLoad {
    /// Lignes ajoutees.
    pub added: usize,
    /// Heure chargee ; `None` : plus rien de planifie.
    pub hour_start_utc: Option<DateTime>,
}

impl LogLoader {
    /// Charge des maintenant la prochaine heure planifiee de la liste principale (bouton « Charger l'heure suivante » de la playlist), sans attendre l'horizon
    /// automatique. Les heures dues avant elle partent avec (meme regle et meme insertion que le chargement automatique).
    pub async fn load_next_hour(&self, station_id: i32, store: &Arc<dyn LoaderPlaylist>, now_utc: DateTime) -> Result<NextHourLoad> {
        // Jamais plus loin que l'heure d'apres : pendant un trou de programmation, le bouton chargeait la premiere heure planifiee des jours plus tard, qui etait
        // ensuite marquee chargee et sautee le moment venu (silence a minuit le 01/10).
        let (from, to) = (now_utc - TimeDelta::hours(1), floor_hour(now_utc) + TimeDelta::hours(2));
        let mut db = self.db.context();
        let next = db
            .query::<LogHourRow>()
            .filter(
                "`StationId` = ? AND `LogListId` = 0 AND `State` = 0 AND `HourStartUtc` >= ? AND `HourStartUtc` <= ?",
                params![station_id, from, to],
            )
            .order_by("`HourStartUtc`")
            .column::<DateTime>("`HourStartUtc`")
            .await?;
        drop(db);
        let Some(next) = next else {
            return Ok(NextHourLoad {
                added: 0,
                hour_start_utc: None,
            });
        };
        let minute = TimeDelta::minutes(1);
        let horizon = (next - now_utc + minute).max(minute);
        Ok(NextHourLoad {
            added: self.load_due_hours(station_id, store, now_utc, horizon).await?,
            hour_start_utc: Some(next),
        })
    }

    /// Charge les heures planifiees dont le debut est avant `now_utc` + `horizon` et qui ne sont pas terminees. Retourne le nombre de lignes ajoutees.
    pub async fn load_due_hours(
        &self,
        station_id: i32,
        store: &Arc<dyn LoaderPlaylist>,
        now_utc: DateTime,
        horizon: TimeDelta,
    ) -> Result<usize> {
        let (loader, store) = (self.clone(), Arc::clone(store));
        to_the_end(async move {
            // Une seule insertion a la fois : le chargement periodique et le bouton de la playlist lisent l'etat en base puis ecrivent.
            let mut memory = loader.gate.lock().await;
            loader.load_due(station_id, &*store, now_utc, horizon, &mut memory).await
        })
        .await
    }

    async fn load_due(
        &self,
        station_id: i32,
        store: &dyn LoaderPlaylist,
        now_utc: DateTime,
        horizon: TimeDelta,
        memory: &mut Memory,
    ) -> Result<usize> {
        let (from, to) = (now_utc - TimeDelta::hours(1), now_utc + horizon);
        self.refill_empty_hours(station_id, from, to, memory).await?;
        let mut db = self.db.context();
        let db = &mut db;
        let due = "`StationId` = ? AND `LogListId` = 0 AND `State` = 0 AND `HourStartUtc` < ? AND `HourStartUtc` >= ?";
        let due = db
            .query::<LogHourRow>()
            .filter(due, params![station_id, to, from])
            .order_by("`HourStartUtc`");
        let hours = StoredHour::list(due).await?;
        if hours.is_empty() {
            return Ok(0);
        }
        let mut added = 0;
        let on_air = store.playlist().with(|list| hours_to_come(list));
        let mut cold = !store
            .playlist()
            .with(|list| list.iter().any(|e| e.is_pending() || e.status() == EntryStatus::Playing));
        let mut tz: Option<TimeZone> = None;
        let mut incidents = Vec::new();
        // Heures libres a l'antenne, en attente ou chargees dans cette passe : sans elles (cas courant), rien de nouveau ne s'execute.
        let mut free_hours: HashSet<DateTime> = free_among(db, station_id, &on_air).await?;
        free_hours.extend(hours.iter().filter(|h| h.hour.is_free).map(|h| h.hour.hour_start_utc));
        for mut hour in hours {
            let start = hour.hour.hour_start_utc;
            // La garde le sait sans lecture (marquee ensuite : `set_loaded_hour_free` tient la memoire a jour).
            self.remember_free(station_id, start, hour.hour.is_free);
            if tz.is_none() && (!free_hours.is_empty() || hour.lines.iter().any(|r| r.is_empty_voice_slot())) {
                tz = Some(time_zone(db, station_id).await?);
            }
            let zone = tz.unwrap_or(TimeZone::UTC);
            if !free_hours.is_empty() {
                let after = self
                    .load_after_free_hour(db, station_id, store, &mut hour, &free_hours, now_utc, zone, &mut incidents, memory)
                    .await?;
                if let Some(n) = after {
                    added += n;
                    continue;
                }
            }
            take(&mut hour);
            let mut skipped = 0;
            if cold && start < now_utc {
                // Reprise en cours d'heure : on saute les lignes dont la suivante aurait deja du commencer (la derniere : dont la fin est passee).
                skipped = passed(&hour.lines, now_utc);
                hour.lines[..skipped].iter_mut().for_each(|r| r.state = 3);
                if skipped > 0 {
                    let resume = hour.lines.get(skipped).map_or(now_utc, |r| r.scheduled_at_utc);
                    tracing::info!(
                        "Heure {} UTC entamee au demarrage : {skipped} ligne(s) passee(s) sautee(s), reprise a {} UTC",
                        hm(start),
                        hms(resume)
                    );
                }
                cold = false;
            }
            // Ecrans integres par un creneau Ecran (complement ADR-0011 du 2026-09-30) : leurs lignes arrivent avec l'heure, groupees sous le nom de l'ecran
            // (`screen`), note = code de la liste comme l'action InsertList (l'as-run remonte a l'ecran d'origine).
            let codes = screen_codes(db, station_id, &screen_ids(hour.lines.iter().map(|r| &**r))).await?;
            let mut lines: Vec<LoadedLine> = to_lines(&hour.lines, start, &codes).split_off(skipped);
            if hour.hour.is_free {
                strip_free_hour_times(&hour.lines, &mut lines); // heure libre a son heure : elle part a son top, rien ne la coupe ensuite
            }
            let lines = drop_empty_voice_slots(&mut hour.lines, lines, zone, now_utc, &mut incidents);
            // 1) base d'abord (les emplacements vides retires gardent leur etat 3 « sautée ») ; l'heure n'est chargee que telle qu'elle a ete lue : une edition
            // passee entre la lecture et ici (ecran deplace, ligne deplacee) la fait relire au tour suivant, rien n'entre dans la playlist.
            for line in &lines {
                hour.lines[line.row].state = 1;
            }
            if !self.take_hour(db, &mut hour).await? {
                incidents.clear();
                tracing::info!("Heure {} UTC modifiee pendant son chargement : relue au prochain tour", hm(start));
                continue;
            }
            self.raise_incidents(&mut incidents);
            // 2) puis playlist (memoire + ecriture differee), en un seul ajout groupe, a sa place : un evenement, une ecriture.
            let inserted = store.playlist().insert_hour(start, lines.iter().map(|l| l.entry.clone()));
            if inserted.is_empty() {
                if !lines.is_empty() {
                    tracing::warn!("Heure {} UTC deja presente dans la playlist : pas de seconde insertion", hm(start));
                }
                continue;
            }
            for (line, entry) in lines.iter().zip(&inserted) {
                hour.lines[line.row].playlist_entry_id = Some(entry.id());
            }
            save_playlist_ids(db, station_id, &mut hour).await;
            added += lines.len();
            let soft_tops = lines
                .iter()
                .any(|l| hour.lines[l.row].timing == EntryTiming::Soft.value() && l.entry.timing == EntryTiming::Hard);
            tracing::info!(
                "Heure {} UTC chargee dans la playlist : {} element(s) ({}){}",
                hm(start),
                lines.len(),
                hour.hour.clock_name.as_deref().unwrap_or_default(),
                if soft_tops {
                    " ; repere souple du debut d'heure joue comme heure fixe"
                } else {
                    ""
                }
            );
        }
        Ok(added)
    }

    /// Heures a venir que « Vider la playlist » vient de retirer (plus aucune de leurs lignes dans la playlist) : rendues au chargement automatique (etat « a
    /// charger »), elles reviennent a leur heure (H:45) au lieu d'etre perdues. L'heure en cours et les heures passees restent chargees : on les recharge avec
    /// « Charger une heure ». Retourne le nombre d'heures rendues.
    pub async fn release_removed_hours(
        &self,
        station_id: i32,
        store: &Arc<dyn LoaderPlaylist>,
        hour_starts_utc: impl IntoIterator<Item = DateTime>,
        now_utc: DateTime,
    ) -> Result<usize> {
        let hours: IndexSet<DateTime> = hour_starts_utc.into_iter().collect();
        let (loader, store) = (self.clone(), Arc::clone(store));
        to_the_end(async move {
            let _memory = loader.gate.lock().await;
            loader.release(station_id, &*store, hours, now_utc).await
        })
        .await
    }

    pub(super) async fn release(
        &self,
        station_id: i32,
        store: &dyn LoaderPlaylist,
        mut hours: IndexSet<DateTime>,
        now_utc: DateTime,
    ) -> Result<usize> {
        let current = floor_hour(now_utc);
        let present: HashSet<DateTime> = store.playlist().with(|list| list.iter().filter_map(|e| e.log_hour_utc()).collect());
        hours.retain(|h| *h > current && !present.contains(h));
        if hours.is_empty() {
            return Ok(0);
        }
        let mut db = self.db.context();
        let loaded = "`StationId` = ? AND `LogListId` = 0 AND `State` = 1 AND `HourStartUtc` IN ?";
        let loaded = db
            .query::<LogHourRow>()
            .filter(loaded, params![station_id, list(hours.iter().copied())]);
        let mut rows = StoredHour::list(loaded).await?;
        for h in &mut rows {
            h.hour.state = 0;
            // Rendue : plus rien de charge a suivre.
            h.hour.loaded_version = None;
            h.hour.dropped_entry_ids = None;
            for e in &mut h.lines {
                if e.state == 1 {
                    e.state = 0;
                    e.playlist_entry_id = None;
                } else if e.state == 3 && has_free_hour_note(e) {
                    // Sautee a cause d'une heure libre : rendue aussi, sans sa note ; l'heure revient par le chemin qui s'appliquera a ce moment-la.
                    e.state = 0;
                    e.note = without_free_hour_note(e.note.as_deref()).map(str::to_owned);
                }
            }
            crate::support::lock(&self.free_known).remove(&(station_id, h.hour.hour_start_utc));
        }
        save_hours(&mut db, &mut rows).await?;
        if !rows.is_empty() {
            let names: Vec<String> = rows.iter().map(|h| format!("{} UTC", hm(h.hour.hour_start_utc))).collect();
            tracing::info!(
                "Playlist : {} heure(s) a venir retiree(s), rendue(s) au chargement automatique ({})",
                rows.len(),
                names.join(", ")
            );
        }
        Ok(rows.len())
    }

    /// Heures principales vides a charger (generees avant que la grille ait des horloges, generation de la nuit manquee) : regenerees d'apres la grille juste avant
    /// leur chargement, plutot que de laisser l'antenne a la musique de secours. Un essai par heure (sans horloge ni modele, elle reste vide) ; generation deja en
    /// cours ailleurs (verrou) : nouvel essai au passage suivant.
    pub(super) async fn refill_empty_hours(&self, station_id: i32, from: DateTime, to: DateTime, memory: &mut Memory) -> Result<()> {
        let Some(scheduling) = &self.scheduling else { return Ok(()) };
        memory.refill_tried.retain(|(_, hour)| *hour >= from - TimeDelta::hours(2));
        let empty = "`StationId` = ? AND `LogListId` = 0 AND `State` = 0 AND NOT `IsManuallyEdited` AND `HourStartUtc` < ? AND `HourStartUtc` >= ? \
                     AND NOT EXISTS (SELECT 1 FROM `LogEntries` WHERE `LogEntries`.`LogHourId` = `LogHours`.`Id`)";
        let mut db = self.db.context();
        let empty = db
            .query::<LogHourRow>()
            .filter(empty, params![station_id, to, from])
            .order_by("`HourStartUtc`");
        for hour in empty.columns::<DateTime>("`HourStartUtc`").await? {
            if !memory.refill_tried.insert((station_id, hour)) {
                continue;
            }
            match refill(scheduling, station_id, hour).await {
                Ok(0) => tracing::warn!(
                    "Heure {} UTC vide : la grille ne lui donne ni horloge ni modèle, elle reste vide",
                    hm(hour)
                ),
                Ok(lines) => tracing::info!(
                    "Heure {} UTC vide : regénérée d'après la grille avant son chargement ({lines} élément(s))",
                    hm(hour)
                ),
                Err(error) => {
                    if matches!(error, SchedulingError::GenerationBusy(_)) {
                        memory.refill_tried.remove(&(station_id, hour));
                    }
                    tracing::warn!("Heure {} UTC vide non regénérée : {}", hm(hour), CoreError::from(error));
                }
            }
        }
        Ok(())
    }
}

/// Marque une heure chargee : la playlist joue cette version du log.
pub(super) fn take(hour: &mut StoredHour) {
    let h = &mut hour.hour;
    h.state = 1;
    h.loaded_version = Some(h.version);
    h.dropped_entry_ids = None;
}

/// Regenere une heure vide ; rend le nombre de lignes de la liste principale.
async fn refill(scheduling: &SchedulingService, station_id: i32, hour: DateTime) -> Result<i32, SchedulingError> {
    let options = GenerationOptions {
        overwrite: false,
        requested_by: Some("chargement (heure vide)".into()),
        all_lists: true,
        lock_wait: Some(Duration::from_secs(5)),
        ..GenerationOptions::default()
    };
    let report = scheduling.generate(station_id, hour, hour + TimeDelta::hours(1), &options).await?;
    let main = report.lists.iter().flatten().find(|l| l.log_list_id == LogListDto::MAIN_ID);
    Ok(main.map_or(report.entries, |l| l.entries))
}
