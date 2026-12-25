//! Migrations et comportement propres a MariaDB : la partie base de `MariaDbFixture.cs`. Ignores sans `RADIO_TEST_MARIADB`.

mod common;

use common::{add_station, item, maria};
use radio_contracts::{DateTime, MediaSearchRequest};
use radio_server_data::*;

#[tokio::test]
async fn migrations_apply_on_a_fresh_database_and_are_idempotent() {
    let Some(maria) = maria() else { return };
    let db = &maria.db;
    assert_eq!(
        migrations::pending_migrations(db).await.unwrap(),
        migrations::known_migrations().collect::<Vec<_>>()
    );
    db.initialize_schema().await.unwrap();
    assert!(migrations::pending_migrations(db).await.unwrap().is_empty());
    db.initialize_schema().await.unwrap();
    assert_eq!(
        migrations::applied_migrations(db).await.unwrap(),
        migrations::known_migrations().collect::<Vec<_>>()
    );
    assert!(db.is_mysql());
    maria.drop().await;
}

#[tokio::test]
async fn fulltext_search_and_constraints_work_on_mariadb() {
    let Some(maria) = maria() else { return };
    maria.db.initialize_schema().await.unwrap();
    let st = add_station(&maria.db, "FT").await;
    let mut ctx = maria.db.context();
    let mut items = [
        item(st, "Angèle", "Bruxelles je t'aime", "/ft/1.flac"),
        item(st, "Stromae", "Alors on danse", "/ft/2.flac"),
        item(st, "Clara Luciani", "Respire encore", "/ft/3.flac"),
    ];
    ctx.add_range(&mut items).await.unwrap();
    for (text, expected) in [
        ("brux ang", vec!["Angèle"]),
        ("stromae danse", vec!["Stromae"]),
        ("stromae luciani", vec![]),
    ] {
        let request = MediaSearchRequest {
            station_id: st,
            text: Some(text.into()),
            ..Default::default()
        };
        let hits = media_search::run(&mut ctx, &request).await.unwrap();
        assert_eq!(hits.iter().map(|m| m.artist.as_str()).collect::<Vec<_>>(), expected, "{text}");
        assert_eq!(media_search::count(&mut ctx, &request).await.unwrap(), expected.len() as i64);
        assert_eq!(media_search::page_items(&mut ctx, &request).await.unwrap().len(), expected.len());
    }
    let error = ctx.add(&mut item(st, "dup", "dup", "/ft/1.flac")).await.unwrap_err();
    assert!(matches!(error, DbError::Update(_)), "chemin unique par station");
    assert!(is_refused_write(&error));

    let station = ctx.query::<Station>().first().await.unwrap().unwrap();
    ctx.remove(&station).await.unwrap();
    assert_eq!(ctx.query::<MediaItem>().count().await.unwrap(), 0, "cascade");
    maria.drop().await;
}

/// Heure libre : une image plus ancienne (flux de secours, retour arriere) cree une heure sans connaitre la colonne, elle vaut faux ; le drapeau s'ecrit
/// et se relit, et repasse a faux.
#[tokio::test]
async fn the_free_hour_column_defaults_to_false_for_an_older_image_on_mariadb() {
    let Some(maria) = maria() else { return };
    maria.db.initialize_schema().await.unwrap();
    let st = add_station(&maria.db, "FH").await;
    let hour = DateTime::utc(2026, 11, 11, 19, 0, 0);
    let mut ctx = maria.db.context();
    let insert = "INSERT INTO LogHours (StationId, HourStartUtc, GeneratedAtUtc, PlannedMs, DeltaMs, ScreensMs, State, ConflictsJson, LogListId, IsManuallyEdited, Version) VALUES (?, ?, ?, 0, 0, 0, 0, '[]', 0, 0, 1)";
    ctx.execute(insert, &params![st, hour, hour]).await.unwrap();
    let mut row = ctx.query::<LogHourRow>().tracked_first().await.unwrap().unwrap();
    assert!(!row.is_free, "defaut 0 en base");
    assert_eq!(row.hour_start_utc, hour);
    row.is_free = true;
    let mut others = [1, 2].map(|h| LogHourRow {
        station_id: st,
        hour_start_utc: hour.add_ms(h * 3_600_000),
        is_free: h == 1,
        ..Default::default()
    });
    let mut save = ctx.save();
    save.update(&mut row).add_range(&mut others);
    assert_eq!(save.commit().await.unwrap(), 3);
    assert_eq!(
        ctx.query::<LogHourRow>()
            .order_by("`HourStartUtc`")
            .columns::<bool>("`IsFree`")
            .await
            .unwrap(),
        [true, true, false]
    );
    row.is_free = false;
    ctx.update(&mut row).await.unwrap();
    let again = ctx
        .query::<LogHourRow>()
        .filter("`HourStartUtc` = ?", params![hour])
        .first()
        .await
        .unwrap()
        .unwrap();
    assert!(!again.is_free);
    maria.drop().await;
}

/// Un interblocage rejoue la transaction depuis le debut (strategie de reprise d'EF) : les deux finissent, rien n'est perdu.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deadlock_replays_the_transaction() {
    let Some(maria) = maria() else { return };
    maria.db.initialize_schema().await.unwrap();
    let ids = [add_station(&maria.db, "A").await, add_station(&maria.db, "B").await];
    let both_locked = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let tasks = [ids, [ids[1], ids[0]]].map(|[first, second]| {
        let (db, both_locked) = (maria.db.clone(), both_locked.clone());
        tokio::spawn(async move {
            let mut ctx = db.context();
            let mut runs = 0;
            transaction!(ctx, {
                runs += 1;
                for (i, id) in [first, second].into_iter().enumerate() {
                    ctx.query::<Station>()
                        .filter("`Id` = ?", params![id])
                        .update("`Name` = CONCAT(`Name`, '+')", params![])
                        .await?;
                    if i == 0 && runs == 1 {
                        both_locked.wait().await;
                    }
                }
                Ok::<_, DbError>(())
            })
            .unwrap();
            runs
        })
    });
    let mut runs = 0;
    for task in tasks {
        runs += task.await.unwrap();
    }
    assert_eq!(runs, 3, "l'un des deux a recommence");
    let names = maria
        .db
        .context()
        .query::<Station>()
        .order_by("`Id`")
        .columns::<String>("`Name`")
        .await
        .unwrap();
    assert_eq!(names, ["A++", "B++"]);
    maria.drop().await;
}
