//! Versions de synchronisation des postes : la partie base de `Api/SyncVersionsTests.cs` (contrat 1.14, ADR-0048).

mod common;

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use common::{TestDatabase, add_category, add_station, item, maria};
use radio_contracts::{ClockSlotKind, DateTime, sync_domains};
use radio_server_data::*;

async fn version(db: &RadioDb, station_id: i32, domain: &str) -> i64 {
    sync_versions::read(&mut db.context(), station_id).await.unwrap()[domain]
}

async fn add_media(db: &RadioDb, station_id: i32, prefix: &str, count: usize) {
    let mut items: Vec<_> = (0..count)
        .map(|i| item(station_id, "Artiste", &format!("{prefix} {i}"), &format!("/{prefix}/{i}.wav")))
        .collect();
    db.context().add_range(&mut items).await.unwrap();
}

#[tokio::test]
async fn every_domain_starts_at_zero_and_the_full_set_is_always_listed() {
    let database = TestDatabase::new().await;
    let st = add_station(&database.db, "RADIO").await;
    let versions = sync_versions::read(&mut database.db.context(), st).await.unwrap();
    assert_eq!(versions.keys().collect::<Vec<_>>(), sync_domains::ALL);
    assert!(versions.values().all(|v| *v == 0));
}

#[tokio::test]
async fn a_category_created_by_the_service_or_by_a_context_built_like_the_cli_increments_categories_once_each() {
    let database = TestDatabase::new().await;
    let (st, other) = (add_station(&database.db, "RADIO").await, add_station(&database.db, "AUTRE").await);
    add_category(&database.db, st, "GOLD").await;
    assert_eq!(version(&database.db, st, "categories").await, 1);
    // Un autre processus : une autre ouverture de la meme base.
    let cli = RadioDb::open(DbProvider::Sqlite, &database.connection_string).unwrap();
    add_category(&cli, st, "CURRENT").await;
    assert_eq!(version(&database.db, st, "categories").await, 2);
    assert_eq!(version(&database.db, st, "media").await, 0, "rien d'autre n'a change");
    let others = sync_versions::read(&mut cli.context(), other).await.unwrap();
    assert!(others.values().all(|v| *v == 0), "l'autre station ne bouge pas");
    cli.close().await;
}

#[tokio::test]
async fn each_programming_domain_is_incremented_by_what_touches_it_and_child_rows_find_their_station() {
    let database = TestDatabase::new().await;
    let db = &database.db;
    let st = add_station(db, "RADIO").await;
    let music = add_category(db, st, "MUS").await;
    add_media(db, st, "m", 40).await;
    assert_eq!(
        version(db, st, "media").await,
        1,
        "40 elements en un enregistrement : un seul increment"
    );

    let mut ctx = db.context();
    let mut clock = Clock {
        station_id: st,
        code: "MATIN".into(),
        name: "Matin".into(),
        slots: vec![ClockSlot::default()],
        ..Default::default()
    };
    ctx.add(&mut clock).await.unwrap();
    assert_eq!(version(db, st, "clocks").await, 1);
    // Creneaux seuls (l'horloge elle-meme ne change pas) : la station est retrouvee par l'horloge.
    let branches = vec![ClockSlotBranch {
        days_mask: 1,
        ..Default::default()
    }];
    let mut slot = ClockSlot {
        clock_id: clock.id,
        position: 1,
        kind: ClockSlotKind::Marker,
        branches,
        ..Default::default()
    };
    ctx.add(&mut slot).await.unwrap();
    assert_eq!(version(db, st, "clocks").await, 2);

    ctx.add(&mut CategoryRule {
        category_id: music,
        ..Default::default()
    })
    .await
    .unwrap();
    assert_eq!(
        version(db, st, "rules").await,
        1,
        "surcharge d'une categorie retrouvee par la categorie"
    );
    assert_eq!(
        version(db, st, "categories").await,
        1,
        "seule la creation de la categorie l'a touchee"
    );

    // Une suppression en masse n'est pas vue : elle se signale a la main, dans la transaction.
    transaction!(ctx, {
        ctx.query::<ClockSlot>().filter("`ClockId` = ?", params![clock.id]).delete().await?;
        sync_versions::mark_changed(&mut ctx, st, &[sync_domains::CLOCKS, sync_domains::GRID]).await;
        assert_eq!(
            ctx.query::<SyncVersionRow>().filter("`Domain` = 'grid'", params![]).count().await?,
            0
        );
        Ok::<_, DbError>(())
    })
    .unwrap();
    assert_eq!((version(db, st, "clocks").await, version(db, st, "grid").await), (3, 1));
}

#[tokio::test]
async fn air_statistics_and_the_versions_table_itself_increment_nothing() {
    let database = TestDatabase::new().await;
    let db = &database.db;
    let st = add_station(db, "RADIO").await;
    add_category(db, st, "MUS").await;
    add_media(db, st, "m", 3).await;
    let mut ctx = db.context();
    // Passage a l'antenne (as-run) : dernier passage et compteur seulement.
    let mut m = ctx.query::<MediaItem>().tracked_first().await.unwrap().unwrap();
    m.last_played_at = Some(DateTime::utc_now());
    m.play_count += 1;
    ctx.update(&mut m).await.unwrap();
    let mut own = SyncVersionRow {
        station_id: st,
        domain: "essai".into(),
        version: 1,
        updated_at_utc: DateTime::utc_now(),
    };
    ctx.add(&mut own).await.unwrap();
    let versions = sync_versions::read(&mut ctx, st).await.unwrap();
    assert_eq!(
        (versions["media"], versions.values().sum::<i64>()),
        (1, 2),
        "la categorie et le premier ajout seulement"
    );

    m.title = "Titre corrigé".into();
    ctx.update(&mut m).await.unwrap();
    assert_eq!(version(db, st, "media").await, 2, "une vraie modification de la fiche compte");
}

#[tokio::test]
async fn station_settings_count_but_the_generation_lock_and_the_measured_latency_do_not() {
    let database = TestDatabase::new().await;
    let db = &database.db;
    let st = add_station(db, "RADIO").await;
    let store = ServerSettingsStore::new(db);
    store
        .set(&ServerSettingsStore::filler_short_key("RADIO"), "COMBLAGES")
        .await
        .unwrap();
    assert_eq!(version(db, st, "settings").await, 1);
    store
        .set(&ServerSettingsStore::stereo_tool_latency_key("RADIO"), "abc:1024")
        .await
        .unwrap();
    store.set("scheduling.lock:RADIO", "essai").await.unwrap();
    assert_eq!(version(db, st, "settings").await, 1);
    let mut ctx = db.context();
    let mut station = ctx.query::<Station>().tracked_first().await.unwrap().unwrap();
    station.name = "Ma radio FM".into();
    ctx.update(&mut station).await.unwrap();
    assert_eq!(version(db, st, "settings").await, 2);
}

#[tokio::test]
async fn a_transaction_or_a_batch_increments_each_domain_once_and_a_rollback_increments_nothing() {
    let database = TestDatabase::new().await;
    let db = &database.db;
    let st = add_station(db, "RADIO").await;
    add_category(db, st, "MUS").await;
    let signals = Arc::new(Mutex::new(0));
    let _signal = {
        let signals = Arc::clone(&signals);
        SyncSignal::subscribe(move |station| *signals.lock().unwrap() += i32::from(station == st))
    };
    let mut ctx = db.context();
    ctx.begin_transaction().await.unwrap();
    for i in 0..3 {
        ctx.add(&mut item(st, "A", "T", &format!("/tx/{i}.wav"))).await.unwrap();
    }
    assert_eq!(version(db, st, "media").await, 0, "rien avant la validation");
    ctx.commit().await.unwrap();
    assert_eq!(version(db, st, "media").await, 1);

    ctx.begin_transaction().await.unwrap();
    ctx.add(&mut Category {
        station_id: st,
        code: "ANNULEE".into(),
        name: "Annulée".into(),
        ..Default::default()
    })
    .await
    .unwrap();
    ctx.rollback().await;
    assert_eq!(version(db, st, "categories").await, 1, "transaction annulee");

    SyncBatch::run(db, async {
        for i in 0..4 {
            add_category(db, st, &format!("LOT{i}")).await;
        }
        SyncBatch::run(db, add_media(db, st, "a", 5)).await;
        let other = db.clone();
        tokio::spawn(SyncBatch::inherit(async move { add_media(&other, st, "b", 5).await }))
            .await
            .unwrap();
        assert_eq!(version(db, st, "categories").await, 1, "le lot n'incremente qu'a sa fermeture");
    })
    .await;
    assert_eq!((version(db, st, "categories").await, version(db, st, "media").await), (2, 2));
}

#[tokio::test]
async fn an_old_sqlite_database_gets_the_versions_table_from_migrate() {
    let database = TestDatabase::new().await;
    let db = &database.db;
    common::sql(db, "DROP TABLE `SyncVersions`").await;
    // L'increment echoue sans la table : journalise, l'enregistrement passe quand meme.
    let st = add_station(db, "VIEILLE").await;
    assert_eq!(db.context().query::<Station>().count().await.unwrap(), 1);
    db.initialize_schema().await.unwrap();
    db.initialize_schema().await.unwrap();
    add_category(db, st, "A").await;
    assert_eq!(version(db, st, "categories").await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sync_versions_table_is_migrated_and_incremented_atomically_on_mariadb() {
    let Some(maria) = maria() else { return };
    maria.db.initialize_schema().await.unwrap();
    let st = add_station(&maria.db, "SY").await;
    assert!(
        sync_versions::read(&mut maria.db.context(), st)
            .await
            .unwrap()
            .values()
            .all(|v| *v == 0)
    );
    add_category(&maria.db, st, "GOLD").await;
    add_category(&maria.db, st, "CURRENT").await;
    assert_eq!(version(&maria.db, st, "categories").await, 2);

    let mut ctx = maria.db.context();
    let runs = AtomicI32::new(0);
    transaction!(ctx, {
        runs.fetch_add(1, Ordering::Relaxed);
        for code in ["TX1", "TX2"] {
            ctx.add(&mut Category {
                station_id: st,
                code: code.into(),
                name: code.into(),
                ..Default::default()
            })
            .await?;
        }
        Ok::<_, DbError>(())
    })
    .unwrap();
    assert_eq!((version(&maria.db, st, "categories").await, runs.into_inner()), (3, 1));

    // Increments concurrents (plusieurs processus) : aucun perdu.
    let tasks: Vec<_> = (0..8)
        .map(|i| {
            let db = maria.db.clone();
            tokio::spawn(async move { add_category(&db, st, &format!("PAR{i}")).await })
        })
        .collect();
    for task in tasks {
        task.await.unwrap();
    }
    assert_eq!(version(&maria.db, st, "categories").await, 11);
    let domains = maria
        .db
        .context()
        .query::<SyncVersionRow>()
        .columns::<String>("`Domain`")
        .await
        .unwrap();
    assert_eq!(domains, ["categories"]);
    maria.drop().await;
}
