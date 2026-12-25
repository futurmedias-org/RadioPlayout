//! « Charger une heure » du poste (complement ADR-0011 du 2026-11-04).

use std::sync::Arc;

use chrono::TimeDelta;
use indexmap::IndexSet;
use radio_automation::EntryStatus;
use radio_contracts::DateTime;

use super::loading::take;
use super::{
    LoaderPlaylist, LogLoader, clear_time, drop_empty_voice_slots, main_hour, passed, save_playlist_ids, screen_codes, screen_ids,
    time_zone, to_lines, to_the_end,
};
use crate::grid_time::floor_hour;
use crate::scheduling::dotnet::hm;
use crate::scheduling::error::Result;
use crate::scheduling::loaded_hour_tail::handover_utc;

/// Issue de « Charger une heure ».
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HourLoad {
    pub ok: bool,
    /// Lignes a jouer ajoutees.
    pub added: usize,
    /// Lignes arrivees expirees.
    pub expired: usize,
    /// Lignes a venir remplacees.
    pub replaced: usize,
    pub refusal: Option<String>,
}

impl HourLoad {
    fn refused(why: &str) -> Result<Self> {
        Ok(HourLoad {
            refusal: Some(why.to_owned()),
            ..HourLoad::default()
        })
    }
}

const ALL_PASSED: &str = "toutes les lignes de cette heure sont passées : chargez-la en entier";

impl LogLoader {
    /// « Charger une heure » : l'heure principale `hour_start_utc`, chargee ou non.
    ///
    /// - L'heure en cours **remplace tout ce qui reste a venir** (l'element a l'antenne va au bout) ; les heures a venir ainsi retirees reviennent a leur heure (H:45).
    ///   Calee sur l'heure (`at_current_time`), la reference est l'instant ou l'element a l'antenne laissera la place : les lignes dont la suivante aura deja du
    ///   commencer arrivent « expirées » (sautees, jamais jouees) et l'heure reprend a la ligne prevue a cet instant, les heures fixes plus loin dans l'heure gardees.
    /// - Une autre heure part en suivant, devant ce qui reste a venir, et remplace seulement ses propres lignes encore a venir.
    ///
    /// En entier, l'heure perd ses heures fixes (hors de sa place, un top ferait attendre ou sauter). Une heure vide est d'abord regeneree d'apres la grille. Rien
    /// n'est retire de la playlist tant que l'heure demandee n'est pas jouable.
    pub async fn load_hour(
        &self,
        station_id: i32,
        store: &Arc<dyn LoaderPlaylist>,
        hour_start_utc: DateTime,
        now_utc: DateTime,
        at_current_time: bool,
    ) -> Result<HourLoad> {
        let (loader, store) = (self.clone(), Arc::clone(store));
        let hour = floor_hour(hour_start_utc);
        to_the_end(async move { loader.load_one(station_id, &*store, hour, now_utc, at_current_time).await }).await
    }

    async fn load_one(
        &self,
        station_id: i32,
        store: &dyn LoaderPlaylist,
        hour: DateTime,
        now_utc: DateTime,
        at_current_time: bool,
    ) -> Result<HourLoad> {
        let playlist = store.playlist();
        let replace_all = hour == floor_hour(now_utc);
        let mut memory = self.gate.lock().await;
        self.refill_empty_hours(station_id, hour, hour + TimeDelta::hours(1), &mut memory)
            .await?;
        let mut db = self.db.context();
        let db = &mut db;
        let Some(mut row) = main_hour(db, station_id, hour).await? else {
            return HourLoad::refused("heure pas encore générée : générez la programmation d'abord");
        };
        if row.lines.is_empty() {
            return HourLoad::refused("heure vide : la grille ne lui donne aucune horloge");
        }
        // Calee sur l'heure : meme regle que la reprise en cours d'heure (une ligne expire quand la suivante aurait deja du commencer), a l'instant ou l'heure partira
        // vraiment (fin de l'element a l'antenne quand elle remplace la suite).
        let starts_at = if at_current_time && replace_all {
            playlist.with(|list| handover_utc(list, now_utc))
        } else {
            now_utc
        };
        let expired = if at_current_time { passed(&row.lines, starts_at) } else { 0 };
        if expired == row.lines.len() {
            return HourLoad::refused(ALL_PASSED);
        }
        let screens = screen_ids(row.lines.iter().map(|r| &**r));
        let codes = screen_codes(db, station_id, &screens).await?;
        let mut incidents = Vec::new();
        let tz = time_zone(db, station_id).await?;
        let lines = to_lines(&row.lines, hour, &codes);
        let mut lines = drop_empty_voice_slots(&mut row.lines, lines, tz, now_utc, &mut incidents);
        for line in lines.iter_mut().filter(|l| l.row < expired) {
            let e = &mut line.entry;
            e.status = EntryStatus::Skipped;
            e.note = Some(match e.note.as_deref().filter(|n| !n.is_empty()) {
                Some(note) => format!("{note} · expiré"),
                None => "expiré".to_owned(),
            });
        }
        let is_skipped = |e: &radio_automation::PlaylistEntry| e.status == EntryStatus::Skipped;
        let Some(first_play) = lines.iter().position(|l| !is_skipped(&l.entry)) else {
            return HourLoad::refused(ALL_PASSED);
        };
        for (i, line) in lines.iter_mut().enumerate() {
            // Hors de sa place, une heure fixe ferait attendre ou sauter : l'heure entiere part a la suite. Calee, la ligne due au depart part tout de suite (son
            // heure est passee) ; les heures fixes plus loin dans l'heure restent.
            let e = &mut line.entry;
            let due = i == first_play && e.fixed_time_utc.or(e.scheduled_at_utc).is_none_or(|at| at <= starts_at);
            if !at_current_time || due || is_skipped(e) {
                clear_time(e);
            }
        }
        let skipped = lines.iter().filter(|l| is_skipped(&l.entry)).count();

        // 1) base d'abord, comme le chargement automatique, d'un seul tenant et seulement si l'heure est telle qu'elle a ete lue. Rien n'est retire de la playlist
        // avant : modifiee entre-temps, ou ecriture en echec, la playlist reste telle quelle.
        take(&mut row);
        for line in &lines {
            row.lines[line.row].state = if is_skipped(&line.entry) { 3 } else { 1 };
        }
        if !self.take_hour(db, &mut row).await? {
            return HourLoad::refused("l'heure vient d'être modifiée ou chargée ailleurs : relisez-la, puis recommencez");
        }

        // L'heure est jouable et ecrite : ce qu'elle remplace part maintenant (tout ce qui reste a venir pour l'heure en cours, sinon ses propres lignes).
        let gone = |e: &radio_automation::PlaylistEntry| e.log_hour_utc.filter(|h| e.is_pending() && (replace_all || *h == hour));
        let mut removed_hours: IndexSet<DateTime> = playlist.with(|list| list.iter().filter_map(|e| e.with(gone)).collect());
        let replaced = if replace_all {
            playlist.clear_pending()
        } else {
            playlist.remove_pending(|e| e.log_hour_utc() == Some(hour))
        };
        self.raise_incidents(&mut incidents);
        // 2) puis playlist, en un seul ajout groupe
        let inserted = playlist.insert_hour_next(hour, lines.iter().map(|l| l.entry.clone()));
        if inserted.is_empty() {
            return Ok(HourLoad {
                replaced,
                refusal: Some("des lignes de cette heure viennent d'arriver dans la playlist".into()),
                ..HourLoad::default()
            });
        }
        for (line, entry) in lines.iter().zip(&inserted) {
            row.lines[line.row].playlist_entry_id = Some(entry.id());
        }
        save_playlist_ids(db, station_id, &mut row).await;
        // Les heures a venir remplacees reviennent a leur heure (H:45).
        removed_hours.shift_remove(&hour);
        self.release(station_id, store, removed_hours, now_utc).await?;
        let added = inserted.len() - skipped;
        tracing::info!(
            "Heure {} UTC chargee a la demande{} : {added} element(s) a jouer, {skipped} expire(s), {replaced} remplace(s) ({})",
            hm(hour),
            if at_current_time { " (calee sur l'heure)" } else { " (entiere)" },
            row.hour.clock_name.as_deref().unwrap_or_default()
        );
        Ok(HourLoad {
            ok: true,
            added,
            expired: skipped,
            replaced,
            refusal: None,
        })
    }
}
