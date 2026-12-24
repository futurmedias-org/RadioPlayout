//! Enregistrements, jeton de concurrence et transactions : ce que les services du serveur attendent du contexte.

mod common;

use common::{TestDatabase, add_station, item, maria};
use radio_audio::CancellationToken;
use radio_contracts::{DateTime, MediaSearchRequest};
use radio_server_data::scanning::{MediaScanner, ScanOptions};
use radio_server_data::*;

async fn on_each_database(test: impl AsyncFn(&RadioDb)) {
    let sqlite = TestDatabase::new().await;
    test(&sqlite.db).await;
    if let Some(maria) = maria() {
        maria.db.initialize_schema().await.unwrap();
        test(&maria.db).await;
        maria.drop().await;
    }
}

#[tokio::test]
async fn an_update_writes_the_changed_columns_and_refuses_a_stale_row() {
    on_each_database(async |db| {
        let st = add_station(db, "A").await;
        let mut ctx = db.context();
        let mut lock = AirLock {
            station_id: st,
            holder_name: Some("un".into()),
            ..Default::default()
        };
        ctx.add(&mut lock).await.unwrap();
        let find = "`StationId` = ?";
        let mut first = ctx
            .query::<AirLock>()
            .filter(find, params![st])
            .tracked_first()
            .await
            .unwrap()
            .unwrap();
        let mut second = first.clone();

        first.holder_name = Some("deux".into());
        first.row_version += 1;
        assert_eq!(first.modified(), ["HolderName", "RowVersion"]);
        ctx.update(&mut first).await.unwrap();
        assert!(first.modified().is_empty(), "la ligne enregistree devient la reference");

        second.holder_name = Some("trois".into());
        second.row_version += 1;
        let error = ctx.update(&mut second).await.unwrap_err();
        assert!(matches!(error, DbError::Concurrency));
        assert_eq!(
            second.modified(),
            ["HolderName", "RowVersion"],
            "un echec laisse la ligne a reecrire"
        );
        assert_eq!(
            ctx.query::<AirLock>()
                .filter(find, params![st])
                .first()
                .await
                .unwrap()
                .unwrap()
                .holder_name
                .as_deref(),
            Some("deux")
        );

        // Un UPDATE compte les lignes trouvees, pas celles dont une valeur change.
        let same = ctx
            .query::<AirLock>()
            .filter(find, params![st])
            .update("`HolderName` = ?", params!["deux"])
            .await
            .unwrap();
        assert_eq!(same, 1);
        assert!(matches!(ctx.remove(second.original()).await, Err(DbError::Concurrency)));
        ctx.remove(first.original()).await.unwrap();
        assert!(!ctx.query::<AirLock>().any().await.unwrap());
    })
    .await;
}

#[tokio::test]
async fn a_save_is_all_or_nothing_and_keeps_an_open_transaction_usable() {
    on_each_database(async |db| {
        let st = add_station(db, "A").await;
        let mut ctx = db.context();
        let mut rows = [item(st, "a", "1", "/1"), item(st, "a", "2", "/2"), item(st, "a", "2", "/2")];
        assert!(is_refused_write(&ctx.add_range(&mut rows).await.unwrap_err()));
        assert_eq!(rows[0].id, 0, "les lignes de l'appelant ne changent pas");
        assert_eq!(ctx.query::<MediaItem>().count().await.unwrap(), 0);

        ctx.begin_transaction().await.unwrap();
        ctx.add(&mut item(st, "a", "0", "/0")).await.unwrap();
        assert!(ctx.add_range(&mut rows).await.is_err());
        ctx.add_range(&mut rows[..2]).await.unwrap();
        ctx.commit().await.unwrap();
        assert_eq!(
            ctx.query::<MediaItem>()
                .order_by("`Id`")
                .columns::<String>("`Title`")
                .await
                .unwrap(),
            ["0", "1", "2"]
        );
        assert!(rows[0].id > 0 && rows[1].id > rows[0].id);
    })
    .await;
}

#[tokio::test]
async fn children_are_written_with_their_parent_and_read_on_demand() {
    on_each_database(async |db| {
        let st = add_station(db, "A").await;
        let mut ctx = db.context();
        let condition = ClockSlot {
            position: 1,
            branches: vec![
                ClockSlotBranch {
                    position: 0,
                    days_mask: 3,
                    ..Default::default()
                },
                ClockSlotBranch {
                    position: 1,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut clock = Clock {
            station_id: st,
            code: "H".into(),
            name: "H".into(),
            slots: vec![ClockSlot::default(), condition],
            ..Default::default()
        };
        ctx.add(&mut clock).await.unwrap();
        assert!(clock.slots.iter().all(|s| s.id > 0 && s.clock_id == clock.id));

        assert!(ctx.query::<Clock>().first().await.unwrap().unwrap().slots.is_empty());
        let read = ctx.query::<Clock>().include().first().await.unwrap().unwrap();
        assert_eq!(read.slots, clock.slots);
        assert_eq!(read.slots[1].branches.len(), 2);
        // Les cas d'un creneau viennent avec lui, sans le demander.
        assert_eq!(
            ctx.query::<ClockSlot>()
                .order_by("`Id` DESC")
                .first()
                .await
                .unwrap()
                .unwrap()
                .branches
                .len(),
            2
        );
    })
    .await;
}

#[tokio::test]
async fn a_transaction_is_rolled_back_on_error_or_on_demand_and_can_run_in_a_task() {
    on_each_database(async |db| {
        let st = add_station(db, "A").await;
        let db = db.clone();
        // Le travail d'une transaction est `Send` : les services tournent sur l'executeur a plusieurs fils.
        let task = tokio::spawn(async move {
            let mut ctx = db.context();
            let failed = transaction!(ctx, {
                ctx.add(&mut item(st, "a", "1", "/1")).await?;
                ctx.add(&mut item(st, "a", "1", "/1")).await
            });
            assert!(matches!(failed, Err(DbError::Update(_))));
            assert!(!ctx.in_transaction());
            let given_up = transaction!(ctx, {
                ctx.add(&mut item(st, "a", "1", "/1")).await?;
                ctx.rollback().await;
                Ok::<_, DbError>(7)
            });
            assert_eq!(given_up.unwrap(), 7);
            {
                let mut dropped = db.context();
                dropped.begin_transaction().await.unwrap();
                dropped.add(&mut item(st, "a", "1", "/1")).await.unwrap();
            }
            assert_eq!(ctx.query::<MediaItem>().count().await.unwrap(), 0);
        });
        task.await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn lists_and_dates_go_through_parameters() {
    on_each_database(async |db| {
        let st = add_station(db, "A").await;
        let mut ctx = db.context();
        let mut rows: Vec<MediaItem> = (0..1200).map(|i| item(st, "a", &i.to_string(), &format!("/{i}"))).collect();
        ctx.add_range(&mut rows).await.unwrap();
        let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
        for (list_of, expected) in [(&ids[..], 1200), (&ids[..3], 3), (&[][..], 0)] {
            assert_eq!(
                ctx.query::<MediaItem>()
                    .filter("`Id` IN ?", params![list(list_of)])
                    .count()
                    .await
                    .unwrap(),
                expected
            );
            let others = ctx
                .query::<MediaItem>()
                .filter("`Id` NOT IN ?", params![list(list_of)])
                .count()
                .await
                .unwrap();
            assert_eq!(others, 1200 - expected);
        }
        let now = DateTime::utc_now();
        let old = ctx
            .query::<MediaItem>()
            .filter("`AddedAt` > ?", params![now.add_ms(60_000)])
            .count()
            .await
            .unwrap();
        assert_eq!(old, 0);
        assert_eq!(
            ctx.query::<MediaItem>()
                .filter("`AddedAt` > ?", params![now.add_ms(-60_000)])
                .count()
                .await
                .unwrap(),
            1200
        );
    })
    .await;
}

/// Tout travail de ce module tourne dans une tache ou une route HTTP : ses futurs sont `Send`, sans quoi ceci ne compile pas.
#[tokio::test]
async fn every_operation_can_run_in_a_task() {
    fn sendable<F: Future + Send>(future: F) -> F {
        future
    }
    let database = TestDatabase::new().await;
    let db = &database.db;
    let (mut ctx, cancel) = (db.context(), CancellationToken::new());
    let settings = ServerSettingsStore::new(db);
    let scanner = MediaScanner::new(db.clone(), None);
    let root = ScanRoot {
        path: "/nulle/part".into(),
        ..Default::default()
    };
    sendable(db.initialize_schema()).await.unwrap();
    sendable(iam_accounts::migrate(db)).await.unwrap();
    sendable(settings.set("a", "1")).await.unwrap();
    assert_eq!(sendable(settings.get_many(&["a"])).await.unwrap()["a"], "1");
    sendable(media_search::page_items(&mut ctx, &MediaSearchRequest::default()))
        .await
        .unwrap();
    sendable(ctx.query::<Clock>().include().to_list()).await.unwrap();
    sendable(sync_versions::mark_changed(&mut ctx, 1, &["log"])).await;
    sendable(SyncBatch::run(db, settings.remove("a"))).await.unwrap();
    // Une racine absente (disque non monte) est un echec note, pas une mediatheque vide.
    let run = sendable(scanner.scan(&root, &ScanOptions::default(), None, &cancel)).await.unwrap();
    assert_eq!((run.errors, run.missing, run.notes.as_deref()), (1, 0, Some("/nulle/part")));
    assert!(
        sendable(scanner.scan_file(&root, "/nulle/part/a.wav", true, false, &cancel))
            .await
            .unwrap()
            .is_none()
    );
}
