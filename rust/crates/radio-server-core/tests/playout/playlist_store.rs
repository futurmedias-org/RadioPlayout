//! Porte de `PlaylistStoreTests.cs`, moins le changement de cle d'une ancienne base SQLite (`radio-server-data`). Persistance differentielle : une
//! transition d'etat reecrit une ligne, pas toute la playlist.

use std::sync::Arc;
use std::time::Duration;

use radio_automation::{EntryOrigin, EntryStatus, Playlist, PlaylistEntry, playlist_dto_mapping};
use radio_contracts::{CuePointsDto, DateTime, DateTimeKind};
use radio_server_core::{DurableWriter, PlaylistStore};
use radio_server_data::{LogEntryRow, LogHourRow, PlaylistEntryRow, RadioDb, params};

use crate::common::playout::{fast_writer, seed};
use crate::common::{TestDatabase, add_station, maria};

fn entry(i: usize) -> PlaylistEntry {
    PlaylistEntry {
        title: format!("Titre {i}"),
        artist: "A".into(),
        file_path: format!("/m/{i}.flac"),
        duration_ms: 180_000,
        cues: CuePointsDto {
            cue_out_ms: Some(180_000),
            ..Default::default()
        },
        ..Default::default()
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
        let station = add_station(&database.db, "PL").await;
        let writer = fast_writer(&database.db);
        Fixture { database, station, writer }
    }

    fn db(&self) -> &RadioDb {
        &self.database.db
    }

    async fn load(&self) -> Arc<Playlist> {
        PlaylistStore::new(self.station, self.db(), Arc::clone(&self.writer))
            .load()
            .await
            .unwrap()
    }

    async fn flush(&self) {
        assert!(self.writer.flush(Duration::from_secs(10)).await);
    }

    async fn rows(&self) -> Vec<PlaylistEntryRow> {
        rows(self.db(), self.station).await
    }

    /// Lignes ecrites depuis `since`, dans l'ordre de la playlist.
    async fn written_since(&self, since: DateTime) -> Vec<i64> {
        self.rows()
            .await
            .iter()
            .filter(|r| r.updated_at_utc > since)
            .map(|r| r.id)
            .collect()
    }
}

async fn rows(db: &RadioDb, station: i32) -> Vec<PlaylistEntryRow> {
    let mut db = db.context();
    let query = db.query::<PlaylistEntryRow>().filter("`StationId` = ?", params![station]);
    query.order_by("`Sequence`").to_list().await.unwrap()
}

/// Un instant sans aucune ecriture autour.
async fn mark() -> DateTime {
    tokio::time::sleep(Duration::from_millis(20)).await;
    let now = DateTime::utc_now();
    tokio::time::sleep(Duration::from_millis(20)).await;
    now
}

#[tokio::test]
async fn only_changed_rows_are_rewritten_and_removed_pending_rows_are_deleted() {
    let fixture = Fixture::new().await;
    let playlist = fixture.load().await;
    for i in 0..300 {
        playlist.append(entry(i));
    }
    fixture.flush().await;
    assert_eq!(fixture.rows().await.len(), 300);

    let since = mark().await;
    let target = playlist.snapshot()[5].id;
    playlist.mutate(|list| {
        let line = list.iter().find(|e| e.id() == target).unwrap();
        line.update(|e| {
            e.status = EntryStatus::Playing;
            e.started_at_utc = Some(DateTime::utc_now());
        });
    });
    fixture.flush().await;
    assert_eq!(fixture.written_since(since).await, [target]);
    assert_eq!(fixture.rows().await[5].status, EntryStatus::Playing.value());

    // Retrait d'un element en attente : sa ligne disparait, les suivants changent de sequence (et eux seuls sont reecrits).
    let since = mark().await;
    let removed = playlist.snapshot()[10].id;
    assert!(playlist.remove(removed));
    fixture.flush().await;
    let rows = fixture.rows().await;
    assert!(rows.iter().all(|r| r.id != removed));
    assert_eq!(
        fixture.written_since(since).await.len(),
        289,
        "les elements apres la position 10 changent de sequence"
    );
    assert_eq!(rows.len(), 299);
}

/// La version C# ne compare pas ces champs : la base gardait l'ancienne valeur jusqu'au prochain changement d'etat de la ligne, un redemarrage la rendait.
#[tokio::test]
async fn a_change_of_gain_intro_outro_or_title_alone_is_written() {
    let fixture = Fixture::new().await;
    let playlist = fixture.load().await;
    let lines: Vec<_> = (0..4).map(|i| playlist.append(entry(i))).collect();
    fixture.flush().await;

    let since = mark().await;
    let change = |i: usize, change: &dyn Fn(&mut PlaylistEntry)| playlist.mutate(|_| lines[i].update(|e| change(e)));
    change(0, &|e| e.cues.gain_db = -3.5);
    change(1, &|e| e.cues.intro_end_ms = Some(12_000));
    change(2, &|e| e.cues.outro_start_ms = Some(170_000));
    change(3, &|e| e.title = "Titre corrige".into());
    fixture.flush().await;

    assert_eq!(fixture.written_since(since).await.len(), 4);
    let rows = fixture.rows().await;
    assert_eq!(rows[0].gain_db, -3.5);
    assert_eq!(rows[1].intro_end_ms, Some(12_000));
    assert_eq!(rows[2].outro_start_ms, Some(170_000));
    assert_eq!(rows[3].title, "Titre corrige");
}

/// Banc a 3 stations, « Base de données DÉGRADÉ, 7 écriture(s) en attente » : chaque playlist numerote ses lignes depuis 1, la cle primaire ne valait que pour
/// l'identifiant. La ligne de la deuxieme station etait refusee (doublon), restait en tete de sa file et tout ce qui suivait attendait.
#[tokio::test]
async fn two_stations_can_number_their_lines_alike_in_one_database() {
    let database = TestDatabase::new().await;
    two_stations(&database.db).await;
}

#[tokio::test]
async fn two_stations_keep_their_lines_in_one_mariadb_database() {
    let Some(maria) = maria().await else { return };
    two_stations(&maria.db).await;
    maria.drop().await;
}

async fn two_stations(db: &RadioDb) {
    let stations = [add_station(db, "PL").await, add_station(db, "PL2").await];
    let writers = [fast_writer(db), fast_writer(db)];
    let first = PlaylistStore::new(stations[0], db, Arc::clone(&writers[0])).load().await.unwrap();
    let second = PlaylistStore::new(stations[1], db, Arc::clone(&writers[1])).load().await.unwrap();
    for i in 0..7 {
        first.append(entry(i));
        second.append(entry(100 + i));
    }
    for writer in &writers {
        assert!(writer.flush(Duration::from_secs(10)).await, "aucune ligne ne reste en file");
        assert!(!writer.is_degraded(), "la base repond : rien n'est degrade");
        assert_eq!(writer.dropped(), 0, "aucune ligne n'est perdue");
    }

    let same = first.snapshot()[3].id;
    assert_eq!(second.snapshot()[3].id, same, "chaque playlist numerote ses lignes");
    second.mutate(|list| list[3].set_note("seulement la deuxieme".to_owned()));
    assert!(writers[1].flush(Duration::from_secs(10)).await);
    let (first, second) = (rows(db, stations[0]).await, rows(db, stations[1]).await);
    assert_eq!((first.len(), second.len()), (7, 7));
    assert_eq!(first[3].note, None, "chacune ne touche que ses lignes");
    assert_eq!(second[3].note.as_deref(), Some("seulement la deuxieme"));
    for writer in writers {
        writer.dispose().await;
    }
}

#[tokio::test]
async fn origin_and_log_hour_survive_a_restart() {
    let fixture = Fixture::new().await;
    let hour = DateTime::utc(2026, 9, 25, 19, 0, 0);
    let playlist = fixture.load().await;
    playlist.insert_hour(hour, [entry(1), entry(2)]);
    playlist.append(PlaylistEntry {
        origin: EntryOrigin::Manual,
        ..entry(3)
    });
    fixture.flush().await;

    let reloaded = fixture.load().await.snapshot();
    let marks: Vec<_> = reloaded.iter().map(|e| (e.origin, e.log_hour_utc)).collect();
    let expected = [
        (EntryOrigin::Log, Some(hour)),
        (EntryOrigin::Log, Some(hour)),
        (EntryOrigin::Manual, None),
    ];
    assert_eq!(marks, expected);
    assert_eq!(reloaded[0].log_hour_utc.unwrap().kind(), DateTimeKind::Utc);
    let dto = playlist_dto_mapping::to_dto(&reloaded[2]);
    assert_eq!(
        dto.origin,
        EntryOrigin::Manual.value(),
        "le poste qui prend l'antenne en studio local garde le marqueur (contrat 1.4)"
    );
    let back = playlist_dto_mapping::from_dto(&playlist_dto_mapping::to_dto(&reloaded[0]));
    assert_eq!(back.log_hour_utc, Some(hour));
}

#[tokio::test]
async fn the_on_air_line_stays_on_air_across_a_restart_with_its_resume_anchor() {
    // Complement ADR-0008 du 2026-10-03 : avant, le chargement marquait la ligne a l'antenne « interrompu (redemarrage) » (jouee) et la reprise lancait la
    // suivante ; elle reste a l'antenne pour que la premiere prise d'antenne la reprenne a sa position.
    let fixture = Fixture::new().await;
    let started = DateTime::utc(2026, 10, 1, 19, 41, 7).add_ms(250);
    let done = PlaylistEntry {
        status: EntryStatus::Played,
        started_at_utc: Some(started.add_ms(-180_000)),
        ended_at_utc: Some(started),
        ..entry(0)
    };
    let on_air = PlaylistEntry {
        status: EntryStatus::Playing,
        started_at_utc: Some(started),
        air_anchor_utc: Some(started.add_ms(40)),
        air_stopped_at_utc: Some(started.add_ms(67_000)),
        ..entry(1)
    };
    let loaded = PlaylistEntry {
        status: EntryStatus::Loaded,
        ..entry(2)
    };
    let ids = seed(fixture.db(), fixture.station, [done, on_air, loaded]).await;

    let reloaded = fixture.load().await.snapshot();
    let on_air = reloaded.iter().find(|e| e.id == ids[1]).unwrap();
    assert_eq!(on_air.status, EntryStatus::Playing, "plus jamais marquee jouee au chargement");
    assert_eq!(on_air.note, None);
    assert_eq!(on_air.started_at_utc, Some(started));
    assert_eq!(on_air.air_anchor_utc, Some(started.add_ms(40)));
    assert_eq!(on_air.air_anchor_utc.unwrap().kind(), DateTimeKind::Utc);
    assert_eq!(on_air.air_stopped_at_utc, Some(started.add_ms(67_000)));
    let loaded = reloaded.iter().find(|e| e.id == ids[2]).unwrap();
    assert_eq!(loaded.status, EntryStatus::Queued, "precharge = de nouveau en attente (inchange)");
    fixture.flush().await;
    assert_eq!(
        fixture.rows().await[1].status,
        EntryStatus::Playing.value(),
        "rien n'est reecrit avant la reprise : un second arret retrouve la ligne"
    );
}

#[tokio::test]
async fn an_identifier_reserved_by_an_interrupted_reload_is_never_given_again() {
    let fixture = Fixture::new().await;
    let station = fixture.station;
    let mut hour = LogHourRow {
        station_id: station,
        ..Default::default()
    };
    fixture.db().context().add(&mut hour).await.unwrap();
    let mut line = LogEntryRow {
        station_id: station,
        log_hour_id: hour.id,
        title: "T".into(),
        playlist_entry_id: Some(41),
        ..Default::default()
    };
    fixture.db().context().add(&mut line).await.unwrap();
    let playlist = fixture.load().await;
    assert!(playlist.append(entry(1)).id() > 41);
}
