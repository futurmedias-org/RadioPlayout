//! Porte de `PlaylistRetentionServerTests.cs`. Ce que la retention retire de la memoire disparait aussi de PlaylistEntries (l'as-run reste l'historique) et
//! n'est pas ressuscite au redemarrage.

use std::sync::Arc;
use std::time::Duration;

use chrono::TimeDelta;
use radio_automation::playlist_retention::{self, DEFAULT_MAX_PLAYED};
use radio_automation::{EntryStatus, Playlist, PlaylistEntry, SystemClock};
use radio_contracts::{CuePointsDto, DateTime, LockHolderKind, TimeZone};
use radio_server_core::{AirLockService, DurableWriter, LockRequest, PlaylistStore, StationPlayoutOptions};
use radio_server_data::{PlaylistEntryRow, params};

use crate::common::playout::{Process, fast_writer, server_options};
use crate::common::{TestDatabase, add_station};

const HOUR_START: (i32, u32, u32, u32) = (2026, 9, 23, 13);

fn hour_start() -> DateTime {
    let (year, month, day, hour) = HOUR_START;
    DateTime::utc(year, month, day, hour, 0, 0)
}

fn queued(title: &str) -> PlaylistEntry {
    PlaylistEntry {
        title: title.into(),
        artist: "A".into(),
        file_path: format!("/m/{title}.flac"),
        duration_ms: 180_000,
        cues: CuePointsDto {
            cue_out_ms: Some(180_000),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn done(title: &str, status: EntryStatus, ended: DateTime) -> PlaylistEntry {
    PlaylistEntry {
        status,
        started_at_utc: Some(ended - TimeDelta::minutes(3)),
        ended_at_utc: Some(ended),
        ..queued(title)
    }
}

struct Fixture {
    database: TestDatabase,
    station: i32,
    writer: Arc<DurableWriter>,
}

impl Fixture {
    async fn new() -> Self {
        let database = TestDatabase::new().await;
        let station = add_station(&database.db, "RET").await;
        let writer = fast_writer(&database.db);
        Fixture { database, station, writer }
    }

    async fn load(&self) -> Arc<Playlist> {
        let store = PlaylistStore::new(self.station, &self.database.db, Arc::clone(&self.writer));
        store.load().await.unwrap()
    }

    async fn rows(&self) -> Vec<PlaylistEntryRow> {
        assert!(self.writer.flush(Duration::from_secs(10)).await);
        let mut db = self.database.db.context();
        let rows = db.query::<PlaylistEntryRow>().filter("`StationId` = ?", params![self.station]);
        rows.order_by("`Sequence`").to_list().await.unwrap()
    }

    async fn saved(&self) -> Vec<String> {
        self.rows().await.into_iter().map(|r| r.title).collect()
    }
}

fn titles(playlist: &Playlist) -> Vec<String> {
    playlist.snapshot().into_iter().map(|e| e.title).collect()
}

fn statuses(playlist: &Playlist) -> Vec<EntryStatus> {
    playlist.snapshot().iter().map(|e| e.status).collect()
}

#[tokio::test]
async fn purged_played_rows_are_deleted_and_not_reloaded_at_next_start() {
    let fixture = Fixture::new().await;
    let playlist = fixture.load().await;
    let hour = hour_start();
    playlist.append(done("vieux-1", EntryStatus::Played, hour - TimeDelta::minutes(30)));
    playlist.append(done("vieux-2", EntryStatus::Skipped, hour - TimeDelta::minutes(2)));
    playlist.append(done("vieux-3", EntryStatus::Error, hour - TimeDelta::seconds(1)));
    playlist.append(done("heure-courante", EntryStatus::Played, hour + TimeDelta::minutes(4)));
    playlist.append(queued("a-venir"));
    assert_eq!(fixture.saved().await.len(), 5);

    assert_eq!(playlist_retention::apply(&playlist, hour, DEFAULT_MAX_PLAYED), 3);
    assert_eq!(
        fixture.saved().await,
        ["heure-courante", "a-venir"],
        "les lignes purgees ne restent pas en base (l'as-run est l'historique)"
    );

    // Redemarrage : un nouveau magasin ne ressuscite rien.
    let reloaded = fixture.load().await;
    assert_eq!(titles(&reloaded), ["heure-courante", "a-venir"]);
    assert_eq!(statuses(&reloaded), [EntryStatus::Played, EntryStatus::Queued]);
}

/// Les lignes rechargees doivent etre connues de la comparaison, sinon la premiere passe de l'arbitre les retire de la memoire sans les supprimer de la base et
/// elles reviennent a chaque redemarrage, en s'accumulant.
#[tokio::test]
async fn rows_reloaded_at_start_are_deleted_when_the_first_retention_pass_prunes_them() {
    let fixture = Fixture::new().await;
    let hour = hour_start();
    let first = fixture.load().await;
    first.append(done("vieux-1", EntryStatus::Played, hour - TimeDelta::minutes(30)));
    first.append(done("vieux-2", EntryStatus::Skipped, hour - TimeDelta::minutes(2)));
    first.append(done("heure-courante", EntryStatus::Played, hour + TimeDelta::minutes(4)));
    first.append(queued("a-venir"));
    assert_eq!(fixture.saved().await.len(), 4);
    let written_at = DateTime::utc_now();

    let restarted = fixture.load().await;
    assert_eq!(titles(&restarted), ["vieux-1", "vieux-2", "heure-courante", "a-venir"]);

    // Un ajout ne reecrit pas les lignes rechargees telles quelles (la comparaison part de l'etat en base).
    restarted.append(queued("nouveau"));
    let rewritten = fixture.rows().await.into_iter().filter(|r| r.updated_at_utc > written_at);
    assert_eq!(
        rewritten.map(|r| r.title).collect::<Vec<_>>(),
        ["nouveau"],
        "seule la nouvelle ligne est ecrite"
    );

    assert_eq!(playlist_retention::apply(&restarted, hour, DEFAULT_MAX_PLAYED), 2);
    assert_eq!(fixture.saved().await, ["heure-courante", "a-venir", "nouveau"]);

    // Troisieme demarrage : rien ne revient.
    let third = fixture.load().await;
    assert_eq!(titles(&third), ["heure-courante", "a-venir", "nouveau"]);
    assert_eq!(statuses(&third), [EntryStatus::Played, EntryStatus::Queued, EntryStatus::Queued]);
}

/// Les lignes terminees au-dela de la fenetre rechargee ne sont jamais vues par la comparaison : le chargement les supprime.
#[tokio::test]
async fn done_rows_beyond_the_reload_window_are_deleted_at_load() {
    let fixture = Fixture::new().await;
    let ended = hour_start() + TimeDelta::minutes(5);
    let first = fixture.load().await;
    let total = PlaylistStore::LOADED_DONE_WINDOW + 5;
    for i in 0..total {
        first.append(done(
            &format!("j-{i:02}"),
            EntryStatus::Played,
            ended + TimeDelta::seconds(i as i64),
        ));
    }
    first.append(queued("a-venir"));
    assert_eq!(fixture.saved().await.len(), total + 1);

    let restarted = fixture.load().await;
    let reloaded = titles(&restarted);
    assert_eq!(reloaded.len(), PlaylistStore::LOADED_DONE_WINDOW + 1);
    assert_eq!(reloaded[0], "j-05", "les 5 plus anciennes ne sont pas rechargees");
    assert_eq!(reloaded.last().unwrap(), "a-venir");
    assert_eq!(
        fixture.saved().await,
        reloaded,
        "les lignes terminees hors fenetre sont supprimees de la base au chargement"
    );

    // Les lignes rechargees ont perdu 5 positions (sequences 5..55 en base, 0..50 en memoire) : le premier changement les renumerote.
    restarted.append(queued("nouveau"));
    let sequences: Vec<i32> = fixture.rows().await.iter().map(|r| r.sequence).collect();
    let expected: Vec<i32> = (0..PlaylistStore::LOADED_DONE_WINDOW as i32 + 2).collect();
    assert_eq!(sequences, expected, "les positions en base suivent la memoire");
}

#[tokio::test(flavor = "multi_thread")]
async fn service_prunes_the_previous_hour_in_memory_and_in_the_database() {
    let fixture = Fixture::new().await;
    // Un studio fictif tient l'antenne : le serveur reste en veille ; l'automation est arretee.
    let locks = AirLockService::new(&fixture.database.db);
    let studio = LockRequest {
        station_id: fixture.station,
        holder_id: "studio-test",
        holder_name: "Studio test",
        kind: LockHolderKind::Client,
        lease: Duration::from_secs(3600),
        force: false,
    };
    assert!(locks.try_acquire(&studio).await.unwrap().granted);
    let zone = "Etc/GMT-2".parse::<TimeZone>().unwrap();
    let options = StationPlayoutOptions {
        time_zone: zone,
        ..server_options()
    };
    let process = Process::start(&fixture.database.db, fixture.station, "RET", Arc::new(SystemClock), options).await;
    process.service.prepare_shutdown().await;

    // « Maintenant » fictif dans trois heures : la purge automatique de l'arbitre (horloge reelle) ne voit rien d'ancien, seul l'appel du test decide.
    let now = DateTime::utc_now() + TimeDelta::hours(3);
    let hour = playlist_retention::hour_start_utc(now, zone);
    let playlist = process.service.store().playlist();
    playlist.append(done("heure-precedente", EntryStatus::Played, hour - TimeDelta::minutes(10)));
    playlist.append(done("heure-courante", EntryStatus::Played, hour + TimeDelta::minutes(1)));
    playlist.append(queued("a-venir"));
    process.flushed().await;

    assert_eq!(process.service.prune_played(now), 1);
    let shown = |process: &Process| {
        process
            .service
            .get_state()
            .playlist
            .into_iter()
            .map(|e| e.title)
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(&process), ["heure-courante", "a-venir"]);
    process.flushed().await;
    assert_eq!(fixture.saved().await, ["heure-courante", "a-venir"]);
    assert_eq!(
        titles(&*fixture.load().await),
        ["heure-courante", "a-venir"],
        "pas ressuscitee au redemarrage"
    );

    // Passage a l'heure suivante : l'heure courante devient l'heure precedente et disparait ; la suite reste.
    let later = now + TimeDelta::hours(1);
    assert_eq!(process.service.prune_played(later), 1);
    assert_eq!(shown(&process), ["a-venir"]);
    assert_eq!(process.service.prune_played(later), 0);
    process.stop().await;
}
