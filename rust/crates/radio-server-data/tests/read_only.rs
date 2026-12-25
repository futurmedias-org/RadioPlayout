//! Garde en lecture seule du secours : la partie base de `Secours/SecoursReadOnlyTests.cs` (ADR-0051).

mod common;

use common::{TestDatabase, add_station};
use radio_server_data::*;

#[tokio::test]
async fn every_way_of_writing_is_refused() {
    let database = TestDatabase::new().await;
    add_station(&database.db, "RADIO").await;
    let guarded = database.db.guarded(ReadOnlyCommandGuard::default());
    let mut db = guarded.context();
    let refused = |result: Result<(), DbError>| assert!(matches!(result, Err(DbError::ReadOnly(_))), "{result:?}");

    refused(
        db.add(&mut Station {
            code: "AUTRE".into(),
            name: "Autre".into(),
            ..Default::default()
        })
        .await,
    );
    refused(db.query::<AirLock>().filter("`StationId` = 1", params![]).delete().await.map(drop));
    refused(db.query::<Station>().update("`Name` = ?", params!["x"]).await.map(drop));
    refused(db.execute("INSERT INTO Incidents (StationId) VALUES (1)", &[]).await.map(drop));
    refused(db.execute("SELECT 1; DELETE FROM Stations", &[]).await.map(drop));
    refused(db.scalar::<i64>("DELETE FROM Stations RETURNING `Id`", &[]).await.map(drop));

    assert_eq!(
        database.db.context().query::<Station>().count().await.unwrap(),
        1,
        "rien n'est passe"
    );
    assert_eq!(db.query::<Station>().count().await.unwrap(), 1, "une lecture passe");
}

#[test]
fn only_plain_reads_pass() {
    for (sql, expected) in [
        ("SELECT * FROM x", true),
        ("  select 1;", true),
        ("SELECT 1; SELECT 2;", true),
        ("-- commentaire\nSELECT 1", true),
        ("/* TagWith */ SELECT 1", true),
        ("SHOW TABLES", true),
        ("PRAGMA table_info('x')", true),
        ("PRAGMA journal_mode = WAL", false),
        ("UPDATE x SET y = 1", false),
        ("DELETE FROM x", false),
        ("INSERT INTO x VALUES (1)", false),
        ("REPLACE INTO x VALUES (1)", false),
        ("CREATE TABLE x (y int)", false),
        ("SELECT 1; DROP TABLE x", false),
        ("SELECT * FROM x FOR UPDATE", false),
        ("SELECT * FROM x LOCK IN SHARE MODE", false),
    ] {
        assert_eq!(ReadOnlyCommandGuard::is_read_only(sql), expected, "{sql}");
    }
}
