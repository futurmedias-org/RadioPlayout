//! Une base SQLite d'une version plus ancienne est completee a l'ouverture, sans perdre une ligne : les cas « base d'avant » de plusieurs tests du C#.

mod common;

use common::{TestDatabase, add_station, item, sql};
use radio_contracts::DateTime;
use radio_server_data::*;

/// Retire `old`, verifie que `T` n'est plus lisible, puis complete la base deux fois.
async fn completed<T: Entity>(old: &[&str]) -> TestDatabase {
    let database = TestDatabase::new().await;
    for statement in old {
        sql(&database.db, statement).await;
    }
    assert!(
        database.db.context().query::<T>().to_list().await.is_err(),
        "la base du test a bien l'ancienne forme"
    );
    database.db.initialize_schema().await.unwrap();
    database.db.initialize_schema().await.unwrap();
    assert!(database.db.context().query::<T>().to_list().await.unwrap().is_empty());
    database
}

/// `PlaylistStoreTests` : la cle des lignes devient (station, numero).
#[tokio::test]
async fn an_older_sqlite_database_gets_the_new_key_and_keeps_its_lines() {
    let database = TestDatabase::new().await;
    let db = &database.db;
    let mut ctx = db.context();
    let of_table = "SELECT `sql` FROM sqlite_master WHERE `tbl_name` = 'PlaylistEntries' AND `type` = ? AND `sql` IS NOT NULL";
    let create = ctx.scalar::<String>(of_table, &params!["table"]).await.unwrap().unwrap();
    let indexes = ctx.rows::<String>(of_table, &params!["index"]).await.unwrap();
    let old = create
        .replace(r#"CONSTRAINT "PK_PlaylistEntries" PRIMARY KEY ("StationId", "Id"),"#, "")
        .replace(r#"CONSTRAINT "PK_PlaylistEntries" PRIMARY KEY ("StationId", "Id")"#, "")
        .replace(
            r#""Id" INTEGER NOT NULL"#,
            r#""Id" INTEGER NOT NULL CONSTRAINT "PK_PlaylistEntries" PRIMARY KEY"#,
        );
    let old = old.trim_end_matches([')', ' ', '\n', ',']).to_owned() + ")";
    sql(db, "DROP TABLE `PlaylistEntries`").await;
    sql(db, &old).await;
    for index in &indexes {
        sql(db, index).await;
    }
    let mut kept = PlaylistEntryRow {
        id: 5,
        station_id: 1,
        title: "Gardee".into(),
        artist: "A".into(),
        file_path: "/m/a.flac".into(),
        duration_ms: 1000,
        ..Default::default()
    };
    ctx.add(&mut kept).await.unwrap();
    let keys = "SELECT `name` FROM pragma_table_info('PlaylistEntries') WHERE `pk` > 0 ORDER BY `pk`";
    assert_eq!(
        ctx.rows::<String>(keys, &[]).await.unwrap(),
        ["Id"],
        "la base du test a bien l'ancienne forme"
    );
    for _ in 0..2 {
        db.initialize_schema().await.unwrap();
        let mut ctx = db.context();
        assert_eq!(ctx.rows::<String>(keys, &[]).await.unwrap(), ["StationId", "Id"]);
        assert_eq!(
            ctx.query::<PlaylistEntryRow>().to_list().await.unwrap(),
            std::slice::from_ref(&kept)
        );
        assert_eq!(
            ctx.rows::<String>(of_table, &params!["index"]).await.unwrap().len(),
            2,
            "les index sont recrees"
        );
    }
}

/// `AircheckArchiveServiceTests`.
#[tokio::test]
async fn an_existing_sqlite_database_gets_the_table_and_its_unique_index() {
    let database = completed::<AircheckArchiveRow>(&["DROP TABLE `AircheckArchive`"]).await;
    let row = || AircheckArchiveRow {
        station_code: "RADIO".into(),
        local_date: DateTime::utc(2026, 9, 30, 0, 0, 0).date(),
        hour: 5,
        ..Default::default()
    };
    let mut ctx = database.db.context();
    ctx.add(&mut row()).await.unwrap();
    assert!(
        matches!(ctx.add(&mut row()).await, Err(DbError::Update(_))),
        "une ligne par station, journée et heure"
    );
}

/// `ClockConditionServiceTests`.
#[tokio::test]
async fn an_sqlite_database_from_before_1_30_gets_the_table_of_cases() {
    let database = completed::<ClockSlotBranch>(&["DROP TABLE `ClockSlotBranches`"]).await;
    let mut ctx = database.db.context();
    let slot = ClockSlot {
        branches: vec![
            ClockSlotBranch {
                days_mask: 1,
                ..Default::default()
            },
            ClockSlotBranch {
                position: 1,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let station_id = add_station(&database.db, "RADIO").await;
    let mut clock = Clock {
        station_id,
        code: "JOUR".into(),
        name: "Jour".into(),
        slots: vec![slot],
        ..Default::default()
    };
    ctx.add(&mut clock).await.unwrap();
    assert_eq!(ctx.query::<Clock>().include().first().await.unwrap().unwrap(), clock);
    ctx.query::<Clock>().delete().await.unwrap();
    assert_eq!(
        ctx.query::<ClockSlotBranch>().count().await.unwrap(),
        0,
        "la clé étrangère en cascade est là aussi"
    );
}

/// `MediaSecondaryCategoryTests`.
#[tokio::test]
async fn an_existing_sqlite_database_receives_the_table() {
    completed::<MediaItemCategory>(&["DROP TABLE `MediaItemCategories`"]).await;
}

/// `AlertHubTests`.
#[tokio::test]
async fn an_older_sqlite_base_receives_the_table() {
    completed::<AlertWebhookRow>(&["DROP TABLE `AlertWebhooks`"]).await;
}

/// `RelayTests`, `FreeHourServiceTests`.
#[tokio::test]
async fn an_older_sqlite_database_receives_the_column_and_its_hours_stay_ordinary() {
    completed::<EncoderProfileRow>(&["ALTER TABLE `EncoderProfiles` DROP COLUMN `RelayFromMount`"]).await;
    let database = TestDatabase::new().await;
    let station_id = add_station(&database.db, "RADIO").await;
    let mut hour = LogHourRow {
        station_id,
        hour_start_utc: DateTime::utc(2026, 11, 11, 19, 0, 0),
        ..Default::default()
    };
    let mut ctx = database.db.context();
    ctx.add(&mut hour).await.unwrap();
    sql(&database.db, "ALTER TABLE `LogHours` DROP COLUMN `IsFree`").await;
    database.db.initialize_schema().await.unwrap();
    database.db.initialize_schema().await.unwrap();
    assert_eq!(ctx.query::<LogHourRow>().to_list().await.unwrap(), [hour]);
}

/// `MediaCueServiceTests`.
#[tokio::test]
async fn an_older_sqlite_database_receives_the_columns_and_its_markers_stay_automatic() {
    let database = TestDatabase::new().await;
    let st = add_station(&database.db, "RADIO").await;
    let mut ctx = database.db.context();
    ctx.add(&mut MediaItem {
        auto_segue_ms: Some(181_000),
        ..item(st, "A", "T", "/m/1.wav")
    })
    .await
    .unwrap();
    for column in ["NoIntro", "NoOutro", "NoSegue"] {
        sql(&database.db, &format!("ALTER TABLE `MediaItems` DROP COLUMN `{column}`")).await;
    }
    assert!(ctx.query::<MediaItem>().to_list().await.is_err());
    database.db.initialize_schema().await.unwrap();
    database.db.initialize_schema().await.unwrap();
    let mut row = ctx.query::<MediaItem>().tracked_first().await.unwrap().unwrap();
    assert_eq!(
        row.effective_cues().segue_ms,
        Some(181_000),
        "un element d'avant la colonne reste automatique"
    );
    row.no_segue = true;
    ctx.update(&mut row).await.unwrap();
    assert_eq!(
        ctx.query::<MediaItem>().first().await.unwrap().unwrap().effective_cues().segue_ms,
        None
    );
}
