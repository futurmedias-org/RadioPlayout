//! Playlist d'antenne des tests : en memoire, ecrite en base a la demande comme le ferait `PlaylistStore`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_automation::{EntryRef, Playlist, PlaylistEntry};
use radio_server_core::scheduling::log_loader::LoaderPlaylist;
use radio_server_data::{PlaylistEntryRow, RadioDb, VoiceOverlayColumns, params};
use radio_server_encoders::BoxFuture;

pub struct MemoryStore {
    station_id: i32,
    db: RadioDb,
    playlist: Arc<Playlist>,
    written: Mutex<i32>,
    unreachable: AtomicBool,
}

impl MemoryStore {
    pub fn new(station_id: i32, db: &RadioDb) -> Self {
        MemoryStore {
            station_id,
            db: db.clone(),
            playlist: Arc::default(),
            written: Mutex::new(-1),
            unreachable: AtomicBool::new(false),
        }
    }

    /// La playlist elle-meme, pour y brancher le moteur ([`super::air::AirSimulation::on`]).
    pub fn shared(&self) -> Arc<Playlist> {
        self.playlist.clone()
    }

    /// L'ecriture differee de la playlist n'aboutit plus : sa base est injoignable.
    pub fn cut_writes(&self) {
        self.unreachable.store(true, Ordering::Relaxed);
    }

    pub fn list(&self) -> Vec<PlaylistEntry> {
        self.playlist.snapshot()
    }

    /// Change des lignes sur place, comme le moteur.
    pub fn edit<T>(&self, change: impl FnOnce(&mut Vec<EntryRef>) -> T) -> T {
        self.playlist.mutate(change)
    }

    async fn write(&self) {
        let version = self.playlist.version();
        if std::mem::replace(&mut *self.written.lock().unwrap(), version) == version {
            return;
        }
        let mut db = self.db.context();
        db.query::<PlaylistEntryRow>()
            .filter("`StationId` = ?", params![self.station_id])
            .delete()
            .await
            .unwrap();
        let mut rows: Vec<PlaylistEntryRow> = self
            .playlist
            .snapshot()
            .iter()
            .enumerate()
            .map(|(i, e)| row(self.station_id, i, e))
            .collect();
        db.add_range(&mut rows).await.unwrap();
    }
}

impl LoaderPlaylist for MemoryStore {
    fn playlist(&self) -> &Playlist {
        &self.playlist
    }

    fn flush(&self, _timeout: Duration) -> BoxFuture<'_, bool> {
        Box::pin(async {
            if self.unreachable.load(Ordering::Relaxed) {
                return false;
            }
            self.write().await;
            true
        })
    }
}

fn row(station_id: i32, sequence: usize, e: &PlaylistEntry) -> PlaylistEntryRow {
    let mut row = PlaylistEntryRow {
        id: e.id,
        station_id,
        sequence: sequence as i32,
        media_item_id: e.media_item_id,
        kind: e.kind,
        title: e.title.clone(),
        artist: e.artist.clone(),
        file_path: e.file_path.clone(),
        duration_ms: e.duration_ms,
        cue_in_ms: e.cues.cue_in_ms,
        cue_out_ms: e.cues.cue_out_ms,
        segue_ms: e.cues.segue_ms,
        intro_end_ms: e.cues.intro_end_ms,
        outro_start_ms: e.cues.outro_start_ms,
        fade_out_ms: e.fade_out_ms,
        gain_db: e.cues.gain_db,
        timing: e.timing.value(),
        fixed_time_utc: e.fixed_time_utc,
        status: e.status.value(),
        scheduled_at_utc: e.scheduled_at_utc,
        started_at_utc: e.started_at_utc,
        ended_at_utc: e.ended_at_utc,
        note: e.note.clone(),
        origin: e.origin.value(),
        log_hour_utc: e.log_hour_utc,
        screen: e.screen.clone(),
        air_anchor_utc: e.air_anchor_utc,
        air_stopped_at_utc: e.air_stopped_at_utc,
        ..Default::default()
    };
    row.write_overlay(e.overlay.as_ref());
    row.write_duck(e.duck.as_ref());
    row
}
