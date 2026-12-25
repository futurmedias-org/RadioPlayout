//! Ce qui compte comme un refus de la base : la partie base de `DurableWriterTests.cs`, sur de vraies erreurs de SQLite.

mod common;

use std::io;

use common::{TestDatabase, add_category, add_station, item, sql};
use radio_server_data::*;

#[tokio::test]
async fn only_a_constraint_counts_as_a_refusal() {
    let database = TestDatabase::new().await;
    let st = add_station(&database.db, "RADIO").await;
    let mut ctx = database.db.context();

    // SQLITE_CONSTRAINT : doublon, cle etrangere, colonne obligatoire.
    ctx.add(&mut item(st, "a", "b", "/1")).await.unwrap();
    for refused in [
        ctx.add(&mut item(st, "a", "b", "/1")).await,
        ctx.add(&mut item(st + 1, "a", "b", "/2")).await,
    ] {
        let error = refused.unwrap_err();
        assert_eq!(error.sqlite_code(), Some(19));
        assert!(is_refused_write(&error), "{error}");
    }

    // SQLITE_BUSY : la base est occupee, l'ecriture passera.
    let hurried = RadioDb::open(DbProvider::Sqlite, &format!("{};Default Timeout=1", database.connection_string)).unwrap();
    ctx.begin_transaction().await.unwrap();
    ctx.add(&mut item(st, "a", "b", "/3")).await.unwrap();
    let error = hurried.context().add(&mut item(st, "a", "b", "/4")).await.unwrap_err();
    assert_eq!(error.sqlite_code(), Some(5));
    assert!(!is_refused_write(&error), "{error}");
    ctx.rollback().await;

    // SQLITE_FULL : disque plein, l'ecriture passera quand il y aura de la place.
    let mut full = hurried.context();
    full.begin_transaction().await.unwrap();
    full.execute("PRAGMA max_page_count = 1", &[]).await.unwrap();
    let big = MediaItem {
        waveform_peaks: Some(vec![1; 1 << 20]),
        ..item(st, "a", "b", "/5")
    };
    let error = full.add(&mut big.clone()).await.unwrap_err();
    assert_eq!(error.sqlite_code(), Some(13));
    assert!(!is_refused_write(&error), "{error}");
    full.rollback().await;
    drop(full);
    hurried.close().await;
    add_category(&database.db, st, "ENSUITE").await;
}

#[tokio::test]
async fn a_network_failure_is_never_a_refusal() {
    assert!(!is_refused_write(&DbError::Connection(sqlx::Error::Io(io::Error::other(
        "connexion perdue"
    )))));
    assert!(!is_refused_write(&DbError::Timeout(30)));
    assert!(
        is_refused_write(&DbError::Concurrency),
        "relancer n'y changera rien : la ligne n'existe plus"
    );

    // Personne n'ecoute sur ce port : l'erreur vient vite, sans attendre un delai d'ouverture.
    let absent = RadioDb::open(DbProvider::MariaDb, "Server=127.0.0.1;Port=1;User=x;Database=x").unwrap();
    let mut ctx = absent.context();
    let error = ctx.begin_transaction().await.unwrap_err();
    assert!(matches!(error, DbError::Connection(_)), "{error}");
    assert!(!is_refused_write(&error));

    let database = TestDatabase::new().await;
    sql(&database.db, "DROP TABLE `Incidents`").await;
    assert!(!is_refused_write(
        &database.db.context().query::<IncidentRow>().count().await.unwrap_err()
    ));
}
