use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use radio_automation::{EntryOrigin, EntryStatus, EntryTiming, Playlist, PlaylistEntry};
use radio_contracts::{CuePointsDto, DateTime, DateTimeKind, text};
use radio_server_data::{
    DbError, LogEntryRow, MediaItem, PlaylistEntryRow, RadioDb, RadioDbContext, Tracked, VoiceOverlayColumns, list, params,
};
use radio_server_encoders::BoxFuture;

use crate::durable_writer::DurableWriter;
use crate::error::Result;
use crate::media_deletion_service::LivePlaylistEntry;
use crate::scheduling::log_loader::LoaderPlaylist;
use crate::support::lock;

/// Playlist persistante d'une station : chargee en memoire au demarrage (l'antenne tourne ensuite sans la base), chaque changement est ecrit en differe
/// par le [`DurableWriter`].
///
/// La playlist existe, vide, des la creation ; [`load`](Self::load) la remplit. Avant, rien n'est ecrit en base.
pub struct PlaylistStore {
    db: RadioDb,
    station_id: i32,
    playlist: Arc<Playlist>,
    persisted: Arc<Persisted>,
}

/// Ce que la base contient, ecritures en file comprises. Son verrou couvre la comparaison et la mise en file : les ecritures partent dans l'ordre des changements,
/// quel que soit le thread qui les annonce.
struct Persisted {
    station_id: i32,
    writer: Arc<DurableWriter>,
    lines: Mutex<Option<Lines>>,
}

struct Lines {
    version: i32,
    by_id: HashMap<i64, (i32, PlaylistEntry)>,
}

impl PlaylistStore {
    /// Nombre de lignes terminees rechargees au demarrage (affichage) ; les plus anciennes sont supprimees de la base.
    pub const LOADED_DONE_WINDOW: usize = 50;

    pub fn new(station_id: i32, db: &RadioDb, writer: Arc<DurableWriter>) -> Self {
        let playlist = Arc::new(Playlist::new());
        let persisted = Arc::new(Persisted {
            station_id,
            writer,
            lines: Mutex::new(None),
        });
        let (store, live) = (Arc::clone(&persisted), Arc::downgrade(&playlist));
        playlist.changed.subscribe(move |()| store.on_changed(&live));
        PlaylistStore {
            db: db.clone(),
            station_id,
            playlist,
            persisted,
        }
    }

    pub fn playlist(&self) -> &Arc<Playlist> {
        &self.playlist
    }

    /// Attend que les changements de la playlist soient ecrits en base (ecriture differee) ; faux si ce n'est pas fait dans le delai, ou si la base en a ecarte.
    pub async fn flush(&self, timeout: Duration) -> bool {
        self.persisted.writer.flush_written(timeout).await
    }

    /// Charge la playlist (elements non termines + les [`LOADED_DONE_WINDOW`](Self::LOADED_DONE_WINDOW) derniers termines pour l'affichage). La retention du service
    /// ([`playlist_retention`](radio_automation::playlist_retention)) reduit ensuite cet historique a l'heure locale en cours ; les lignes terminees plus anciennes
    /// que cette fenetre ne seront jamais rechargees, elles sont supprimees de la base ici.
    pub async fn load(&self) -> Result<Arc<Playlist>> {
        let station = self.station_id;
        let mut db = self.db.context();
        let rows = db
            .query::<PlaylistEntryRow>()
            .filter("`StationId` = ?", params![station])
            .order_by("`Sequence`, `Id`")
            .to_list()
            .await?;
        // Liens en attente du log : un identifiant pre-attribue par un rechargement coupe n'est jamais redonne.
        let linked: Option<i64> = db
            .query::<LogEntryRow>()
            .filter(
                "`StationId` = ? AND `State` = 0 AND `PlaylistEntryId` IS NOT NULL",
                params![station],
            )
            .column::<Option<i64>>("MAX(`PlaylistEntryId`)")
            .await?
            .flatten();
        let highest = rows.iter().map(|r| r.id).max().unwrap_or(0).max(linked.unwrap_or(0));

        let (done, pending): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| r.status >= EntryStatus::Played.value());
        let done = &done[done.len().saturating_sub(Self::LOADED_DONE_WINDOW)..];
        let mut lines = HashMap::new();
        let mut entries = Vec::with_capacity(done.len() + pending.len());
        for row in done.iter().chain(&pending) {
            let mut entry = Self::to_entry(row);
            // Etat tel qu'il est en base : la suite ne reecrit que ce qui change, et surtout voit disparaitre ces lignes (retention, « Retirer les joues ») pour les
            // supprimer de PlaylistEntries.
            lines.insert(entry.id, (row.sequence, entry.clone()));
            // Etats transitoires laisses par l'arret : ce qui etait precharge redevient en attente. Ce qui etait a l'antenne le RESTE (avant le 2026-10-03 il etait
            // marque joue « interrompu » et la reprise lancait le suivant : chaque redemarrage sautait le titre en cours). La premiere prise d'antenne le reprend a sa
            // position (AutomationEngine::resume_after_restart) ou le termine « interrompu (redémarrage) » ; en attendant, la base garde l'etat d'avant (un second arret
            // le retrouve).
            if entry.status == EntryStatus::Loaded {
                entry.status = EntryStatus::Queued;
            }
            entries.push(entry.into());
        }

        // Lignes terminees hors fenetre : jamais rechargees, donc jamais vues par la comparaison ; sans ce nettoyage elles s'accumuleraient en base a chaque
        // redemarrage (fuites anterieures a la retention comprises). L'as-run reste l'historique.
        let keep = list(done.iter().map(|r| r.id));
        let orphans = db
            .query::<PlaylistEntryRow>()
            .filter("`StationId` = ? AND `Status` >= 3 AND `Id` NOT IN ?", params![station, keep])
            .delete()
            .await?;

        // Hors service le temps du remplissage : rien de ce qui vient de la base n'y repart.
        *lock(&self.persisted.lines) = None;
        let count = entries.len();
        self.playlist.mutate(|list| *list = entries);
        while self.playlist.new_id() <= highest {}
        *lock(&self.persisted.lines) = Some(Lines {
            version: self.playlist.version(),
            by_id: lines,
        });
        tracing::info!("Playlist station {station} chargee : {count} elements ({orphans} ligne(s) terminee(s) hors fenetre supprimee(s))");
        Ok(Arc::clone(&self.playlist))
    }

    /// Les lignes vues de la suppression d'un media ([`LivePlaylist`](crate::LivePlaylist)).
    pub fn live_entries(&self) -> Vec<LivePlaylistEntry> {
        let entry = |e: &PlaylistEntry| LivePlaylistEntry {
            media_item_id: e.media_item_id,
            overlay_media_item_id: e.overlay.as_ref().and_then(|o| o.media_item_id),
            status: e.status.value(),
        };
        self.playlist.with(|list| list.iter().map(|e| e.with(entry)).collect())
    }

    /// Ajoute des elements de la mediatheque en fin de playlist.
    pub fn append_media<'m>(&self, items: impl IntoIterator<Item = &'m MediaItem>, timing: EntryTiming, fixed_time_utc: Option<DateTime>) {
        for item in items {
            self.playlist.append(Self::from_media(item, timing, fixed_time_utc));
        }
    }
}

impl PlaylistStore {
    pub fn from_media(m: &MediaItem, timing: EntryTiming, fixed_time_utc: Option<DateTime>) -> PlaylistEntry {
        let cues = m.effective_cues();
        PlaylistEntry {
            media_item_id: Some(m.id),
            kind: m.kind,
            title: m.title.clone(),
            artist: m.artist.clone(),
            file_path: m.file_path.clone(),
            duration_ms: m.duration_ms,
            timing,
            fixed_time_utc,
            fade_out_ms: cues.fade_out_ms.unwrap_or(3000),
            cues,
            ..PlaylistEntry::default()
        }
    }

    pub fn to_entry(r: &PlaylistEntryRow) -> PlaylistEntry {
        let utc = |at: Option<DateTime>| at.map(|at| at.with_kind(DateTimeKind::Utc));
        PlaylistEntry {
            id: r.id,
            media_item_id: r.media_item_id,
            kind: r.kind,
            title: r.title.clone(),
            artist: r.artist.clone(),
            file_path: r.file_path.clone(),
            duration_ms: r.duration_ms,
            cues: CuePointsDto {
                cue_in_ms: r.cue_in_ms,
                cue_out_ms: r.cue_out_ms,
                intro_end_ms: r.intro_end_ms,
                outro_start_ms: r.outro_start_ms,
                segue_ms: r.segue_ms,
                fade_out_ms: Some(r.fade_out_ms),
                gain_db: r.gain_db,
                ..CuePointsDto::default()
            },
            timing: EntryTiming::from_value(r.timing),
            fixed_time_utc: r.fixed_time_utc,
            fade_out_ms: r.fade_out_ms,
            status: EntryStatus::from_value(r.status),
            scheduled_at_utc: r.scheduled_at_utc,
            started_at_utc: r.started_at_utc,
            ended_at_utc: r.ended_at_utc,
            note: r.note.clone(),
            origin: match EntryOrigin::from_value(r.origin) {
                EntryOrigin::Unknown(_) => EntryOrigin::Other,
                known => known,
            },
            log_hour_utc: utc(r.log_hour_utc),
            screen: r.screen.clone(),
            overlay: r.read_overlay(),
            duck: r.read_duck(), // voix posee et baisse sous la voix (complement ADR-0014 du 2026-10-01)
            // Reprise apres redemarrage (complement ADR-0008 du 2026-10-03) : la base rend des dates sans fuseau, ce sont des UTC.
            air_anchor_utc: utc(r.air_anchor_utc),
            air_stopped_at_utc: utc(r.air_stopped_at_utc),
        }
    }
}

impl LoaderPlaylist for PlaylistStore {
    fn playlist(&self) -> &Playlist {
        &self.playlist
    }

    fn flush(&self, timeout: Duration) -> BoxFuture<'_, bool> {
        Box::pin(self.flush(timeout))
    }
}

impl Persisted {
    fn on_changed(&self, playlist: &Weak<Playlist>) {
        let Some(playlist) = playlist.upgrade() else { return };
        let mut guard = lock(&self.lines);
        let Some(known) = guard.as_mut() else { return };
        // Lue avant l'instantane : un changement qui s'intercale est annonce ensuite par son propre evenement.
        let version = playlist.version();
        if version == known.version {
            return;
        }
        known.version = version;

        // Comparaison en memoire : lignes ajoutees, modifiees ou deplacees, et lignes disparues. Une transition d'etat = 1 ligne ecrite, pas 400.
        let snapshot = playlist.snapshot();
        let seen: HashSet<i64> = snapshot.iter().map(|e| e.id).collect();
        let mut changed = Vec::new();
        for (sequence, entry) in (0i32..).zip(snapshot) {
            if known.by_id.get(&entry.id).is_none_or(|(s, e)| *s != sequence || *e != entry) {
                known.by_id.insert(entry.id, (sequence, entry.clone()));
                changed.push((sequence, entry));
            }
        }
        let removed: Vec<i64> = known.by_id.keys().filter(|id| !seen.contains(id)).copied().collect();
        for id in &removed {
            known.by_id.remove(id);
        }
        if changed.is_empty() && removed.is_empty() {
            return;
        }

        let station = self.station_id;
        let write = Arc::new((changed, removed));
        self.writer.enqueue(format!("playlist:{station}:{version}"), move |db| {
            let write = Arc::clone(&write);
            Box::pin(async move { write_lines(db, station, &write.0, &write.1).await })
        });
    }
}

async fn write_lines(
    db: &mut RadioDbContext,
    station: i32,
    changed: &[(i32, PlaylistEntry)],
    removed: &[i64],
) -> std::result::Result<(), DbError> {
    let ids = list(changed.iter().map(|(_, e)| e.id).chain(removed.iter().copied()));
    let existing = db
        .query::<PlaylistEntryRow>()
        .filter("`StationId` = ? AND `Id` IN ?", params![station, ids])
        .tracked_list()
        .await?;
    let mut existing: HashMap<i64, Tracked<PlaylistEntryRow>> = existing.into_iter().map(|r| (r.id, r)).collect();
    // Lignes disparues de la playlist en memoire (elements retires, lignes jouees purgees par la retention ou par « Retirer les elements joues ») : leur ligne part
    // aussi, sinon `load` les ressusciterait au prochain demarrage. L'historique de diffusion est l'as-run (et les compteurs des medias), pas PlaylistEntries.
    let gone: Vec<_> = removed.iter().filter_map(|id| existing.remove(id)).collect();
    let (mut updated, mut added) = (Vec::new(), Vec::new());
    for (sequence, entry) in changed {
        match existing.remove(&entry.id) {
            Some(mut row) => {
                apply(&mut row, entry, *sequence);
                updated.push(row);
            }
            None => {
                let mut row = PlaylistEntryRow {
                    id: entry.id,
                    station_id: station,
                    ..Default::default()
                };
                apply(&mut row, entry, *sequence);
                added.push(row);
            }
        }
    }
    let mut save = db.save();
    for row in &gone {
        save.remove(row.original());
    }
    save.update_range(&mut updated).add_range(&mut added);
    save.commit().await?;
    Ok(())
}

fn apply(row: &mut PlaylistEntryRow, e: &PlaylistEntry, sequence: i32) {
    row.sequence = sequence;
    row.media_item_id = e.media_item_id;
    row.kind = e.kind;
    row.title.clone_from(&e.title);
    row.artist.clone_from(&e.artist);
    row.file_path.clone_from(&e.file_path);
    row.duration_ms = e.duration_ms;
    row.cue_in_ms = e.cues.cue_in_ms;
    row.cue_out_ms = e.cues.cue_out_ms;
    row.segue_ms = e.cues.segue_ms;
    row.intro_end_ms = e.cues.intro_end_ms;
    row.outro_start_ms = e.cues.outro_start_ms;
    row.fade_out_ms = e.fade_out_ms;
    row.gain_db = e.cues.gain_db;
    row.timing = e.timing.value();
    row.fixed_time_utc = e.fixed_time_utc;
    row.status = e.status.value();
    row.scheduled_at_utc = e.scheduled_at_utc;
    row.started_at_utc = e.started_at_utc;
    row.ended_at_utc = e.ended_at_utc;
    row.note.clone_from(&e.note);
    row.origin = e.origin.value();
    row.log_hour_utc = e.log_hour_utc;
    row.screen = e.screen.as_deref().map(|s| text::truncate(s, 128).to_owned());
    row.write_overlay(e.overlay.as_ref());
    row.write_duck(e.duck.as_ref());
    row.air_anchor_utc = e.air_anchor_utc;
    row.air_stopped_at_utc = e.air_stopped_at_utc;
    row.updated_at_utc = DateTime::utc_now();
}
