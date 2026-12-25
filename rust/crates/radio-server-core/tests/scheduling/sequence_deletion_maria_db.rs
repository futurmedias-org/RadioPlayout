//! Porte de `SequenceDeletionMariaDbTests.cs` : la suppression d'une sequence et les ecritures qui la citent, sur MariaDB (verrous de ligne). Les memes entrelacements
//! forces que sur SQLite, sur une station neuve ; ignores sans `RADIO_TEST_MARIADB`.

use radio_contracts::{ItemKind, MusicTemplateDto};
use radio_server_core::CoreError;
use radio_server_core::scheduling::SchedulingService;
use radio_server_data::RadioDb;

use super::library_station::{
    add_category_of, add_station_named, assert_no_dangling_reference, block, cell, clock, fill, sequence, source,
};
use super::sequence_deletion::{Writer, citing, deletion_during_write, write_during_deletion};
use crate::common::maria;

struct Setup {
    station: i32,
    clock: i32,
    /// La sequence « COURSE ».
    seq: MusicTemplateDto,
}

/// Une station neuve : une categorie musicale, une horloge STD ; sa sequence « COURSE ».
async fn station(db: &RadioDb, code: &str) -> Setup {
    let station = add_station_named(db, code, "Ma radio").await;
    let music = add_category_of(db, station, "MUS", ItemKind::Music).await;
    let svc = SchedulingService::new(db.clone());
    let std = clock(station, "STD", "Standard", vec![fill(0, "Musique", source(music))]);
    let clock = svc.save_clock(&std, None).await.unwrap().id;
    let seq = svc.save_template(&sequence(station, "COURSE", "Course", music)).await.unwrap();
    Setup { station, clock, seq }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_citing_the_sequence_during_its_deletion_waits_on_the_row_lock_and_is_then_refused() {
    let Some(base) = maria().await else { return };
    for writer in Writer::ALL {
        let s = station(&base.db, &format!("{writer:?}")).await;
        write_during_deletion(&base.db, s.station, s.clock, s.seq.id, writer).await;
    }
    base.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_during_a_write_citing_the_sequence_waits_on_the_row_lock_and_is_then_refused() {
    let Some(base) = maria().await else { return };
    for writer in Writer::ALL {
        let s = station(&base.db, &format!("{writer:?}")).await;
        deletion_during_write(&base.db, s.station, s.clock, s.seq.id, writer).await;
    }
    base.drop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn writes_and_deletions_racing_freely_on_mariadb_never_leave_a_reference_or_an_internal_error() {
    let Some(base) = maria().await else { return };
    let s = station(&base.db, "RADIO").await;
    let svc = SchedulingService::new(base.db.clone());
    let copy = async |code: String| {
        let dto = MusicTemplateDto {
            id: 0,
            code,
            ..s.seq.clone()
        };
        svc.save_template(&dto).await.unwrap().id
    };
    let (station_id, std) = (s.station, s.clock);
    for i in 0..25 {
        let seq = if i == 0 { s.seq.id } else { copy(format!("R{i:02}")).await };
        let other = copy(format!("O{i:02}")).await;
        // Sequences croisees dans un ordre different : une ecriture n'en bloque jamais une autre pour toujours.
        let (a, b, c) = (svc.clone(), svc.clone(), svc.clone());
        let grid = [citing(cell(2, 5, std), seq), citing(cell(2, 6, std), other)];
        let crossed = clock(station_id, &format!("X{i:02}"), "X", vec![block(0, other), block(1, seq)]);
        let tasks = [
            tokio::spawn(async move { a.set_grid(station_id, &grid).await }),
            tokio::spawn(async move { b.save_clock(&crossed, None).await.map(drop) }),
            tokio::spawn(async move { c.delete_template(station_id, seq).await.map(drop) }),
        ];
        for task in tasks {
            match task.await.unwrap() {
                Ok(()) | Err(CoreError::Argument(_) | CoreError::InvalidOperation(_)) => {} // refus metier, avec sa phrase
                Err(error) => panic!("tour {i} : {error:?}"),
            }
        }
        assert_no_dangling_reference(&base.db, seq).await;
        svc.set_grid(station_id, &[cell(2, 5, std), cell(2, 6, std)]).await.unwrap();
    }
    base.drop().await;
}
