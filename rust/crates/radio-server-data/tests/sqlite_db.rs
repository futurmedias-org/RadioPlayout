//! Base SQLite de test : schema, contraintes, recherche, marqueurs effectifs. Portage de `SqliteDbTests.cs`.

mod common;

use common::{TestDatabase, add_station, item};
use radio_contracts::{DateTime, ItemKind, MediaSearchRequest};
use radio_server_data::*;

fn search(station_id: i32, text: &str) -> MediaSearchRequest {
    MediaSearchRequest {
        station_id,
        text: Some(text.into()),
        ..Default::default()
    }
}

fn sorted<T: Ord>(values: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut values: Vec<T> = values.into_iter().collect();
    values.sort();
    values
}

#[tokio::test]
async fn station_code_is_unique() {
    let database = TestDatabase::new().await;
    add_station(&database.db, "RADIO").await;
    let mut other = Station {
        code: "RADIO".into(),
        name: "Autre".into(),
        ..Default::default()
    };
    let error = database.db.context().add(&mut other).await.unwrap_err();
    assert!(matches!(error, DbError::Update(_)), "{error}");
}

#[tokio::test]
async fn same_file_path_cannot_be_inserted_twice_in_a_station_but_can_in_another() {
    let database = TestDatabase::new().await;
    let (a, b) = (add_station(&database.db, "A").await, add_station(&database.db, "B").await);
    let mut ctx = database.db.context();
    ctx.add_range(&mut [item(a, "x", "y", r"C:\music\a.mp3"), item(b, "x", "y", r"C:\music\a.mp3")])
        .await
        .unwrap();
    assert!(matches!(
        ctx.add(&mut item(a, "x", "y", r"C:\music\a.mp3")).await,
        Err(DbError::Update(_))
    ));
    // meme chemin, casse differente (Windows)
    let other_case = ctx.add(&mut item(a, "x", "y", r"c:\MUSIC\a.mp3")).await;
    assert_eq!(other_case.is_err(), cfg!(windows));
}

#[tokio::test]
async fn search_normalizes_accents_and_case_and_filters_kind() {
    let database = TestDatabase::new().await;
    let st = add_station(&database.db, "S").await;
    let mut ctx = database.db.context();
    let jingle = MediaItem {
        kind: ItemKind::Jingle,
        ..item(st, "ID", "Jingle Angèle promo", "/m/3.wav")
    };
    ctx.add_range(&mut [
        item(st, "Angèle", "Bruxelles je t'aime", "/m/1.flac"),
        item(st, "Stromae", "Alors on danse", "/m/2.flac"),
        jingle,
    ])
    .await
    .unwrap();

    let all = media_search::run(&mut ctx, &search(st, "angele")).await.unwrap();
    assert_eq!(sorted(all.iter().map(|m| m.file_path.as_str())), ["/m/1.flac", "/m/3.wav"]);

    let music = MediaSearchRequest {
        kind: Some(ItemKind::Music),
        ..search(st, "ANGÈLE bruxelles")
    };
    let music = media_search::run(&mut ctx, &music).await.unwrap();
    assert_eq!(music.iter().map(|m| m.artist.as_str()).collect::<Vec<_>>(), ["Angèle"]);

    let none = media_search::run(&mut ctx, &search(st, "angele stromae")).await.unwrap();
    assert!(none.is_empty(), "tous les mots sont requis");
}

#[tokio::test]
async fn search_excludes_missing_and_expired_by_default() {
    let database = TestDatabase::new().await;
    let st = add_station(&database.db, "S").await;
    let day = 24 * 3_600_000;
    let missing = MediaItem {
        is_missing: true,
        ..item(st, "a", "missing", "/m/1.mp3")
    };
    let expired = MediaItem {
        end_date: Some(DateTime::utc_now().add_ms(-day)),
        ..item(st, "a", "expired", "/m/2.mp3")
    };
    let future = MediaItem {
        start_date: Some(DateTime::utc_now().add_ms(day)),
        ..item(st, "a", "future", "/m/3.mp3")
    };
    let mut ctx = database.db.context();
    ctx.add_range(&mut [missing, expired, future, item(st, "a", "ok", "/m/4.mp3")])
        .await
        .unwrap();

    let playable = media_search::run(&mut ctx, &search(st, "")).await.unwrap();
    assert_eq!(playable.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["ok"]);
    let all = MediaSearchRequest {
        include_missing: true,
        include_expired: true,
        ..search(st, "")
    };
    assert_eq!(media_search::run(&mut ctx, &all).await.unwrap().len(), 4);
}

#[tokio::test]
async fn virtual_folders_are_independent_of_disk_and_filter_search() {
    let database = TestDatabase::new().await;
    let st = add_station(&database.db, "S").await;
    let mut ctx = database.db.context();
    let mut root = VirtualFolder {
        station_id: st,
        name: "Musique".into(),
        path: "/Musique".into(),
        ..Default::default()
    };
    ctx.add(&mut root).await.unwrap();
    let mut classics = VirtualFolder {
        name: "Classiques".into(),
        path: "/Musique/Classiques".into(),
        parent_id: Some(root.id),
        id: 0,
        ..root.clone()
    };
    ctx.add(&mut classics).await.unwrap();
    let mut items = [item(st, "a", "1", "/x/1.mp3"), item(st, "a", "2", "/y/2.mp3")];
    ctx.add_range(&mut items).await.unwrap();
    let mut placed = VirtualFolderItem {
        virtual_folder_id: classics.id,
        media_item_id: items[1].id,
        ..Default::default()
    };
    ctx.add(&mut placed).await.unwrap();

    let inside = MediaSearchRequest {
        station_id: st,
        virtual_folder_id: Some(classics.id),
        ..Default::default()
    };
    let inside = media_search::run(&mut ctx, &inside).await.unwrap();
    assert_eq!(inside.iter().map(|m| m.id).collect::<Vec<_>>(), [items[1].id]);
}

/// Toutes les formes de requete s'executent, et la page sans forme d'onde donne les memes lignes.
#[tokio::test]
async fn pages_are_sorted_and_carry_their_secondary_categories() {
    let database = TestDatabase::new().await;
    let st = add_station(&database.db, "S").await;
    let (main, second) = (
        common::add_category(&database.db, st, "A").await,
        common::add_category(&database.db, st, "B").await,
    );
    let mut ctx = database.db.context();
    let mut items: Vec<MediaItem> = (0..5)
        .map(|i| MediaItem {
            category_id: Some(main),
            year: Some(2000 + i / 2),
            waveform_peaks: Some(vec![1; 64]),
            ..item(st, "Artiste", &format!("Titre {i}"), &format!("/m/{i}.mp3"))
        })
        .collect();
    ctx.add_range(&mut items).await.unwrap();
    ctx.add(&mut MediaItemCategory {
        media_item_id: items[3].id,
        category_id: second,
        ..Default::default()
    })
    .await
    .unwrap();

    for order in [
        "artist",
        "title",
        "year",
        "added",
        "lastplayed",
        "duration",
        "album",
        "kind",
        "autre",
    ] {
        for descending in [false, true] {
            let r = MediaSearchRequest {
                station_id: st,
                order_by: Some(order.into()),
                descending,
                ..Default::default()
            };
            let page = media_search::page_items(&mut ctx, &r).await.unwrap();
            let full = media_search::run(&mut ctx, &r).await.unwrap();
            assert_eq!(
                page.iter().map(|m| m.id).collect::<Vec<_>>(),
                full.iter().map(|m| m.id).collect::<Vec<_>>()
            );
            assert!(full.iter().all(|m| m.waveform_peaks.is_some()));
            let title = page.iter().map(|m| m.title.as_str()).collect::<String>();
            if order == "year" {
                let expected = if descending {
                    "Titre 4Titre 2Titre 3Titre 0Titre 1"
                } else {
                    "Titre 0Titre 1Titre 2Titre 3Titre 4"
                };
                assert_eq!(title, expected);
            }
        }
    }
    let secondary = MediaSearchRequest {
        station_id: st,
        category_id: Some(second),
        include_secondary: true,
        take: 0,
        ..Default::default()
    };
    let page = media_search::page_items(&mut ctx, &secondary).await.unwrap();
    assert_eq!(
        page.iter().map(|m| (m.id, m.secondary_category_ids.clone())).collect::<Vec<_>>(),
        [(items[3].id, Some(vec![second]))]
    );
    assert_eq!(
        media_search::count(
            &mut ctx,
            &MediaSearchRequest {
                include_secondary: false,
                ..secondary
            }
        )
        .await
        .unwrap(),
        0
    );
    for filter in ["missing", "disabled", "trash", "expired", "recent", "all"] {
        let r = MediaSearchRequest {
            station_id: st,
            filter: Some(filter.into()),
            take: 2,
            ..Default::default()
        };
        let expected = if matches!(filter, "recent" | "all") { 5 } else { 0 };
        assert_eq!(media_search::count(&mut ctx, &r).await.unwrap(), expected, "{filter}");
        assert_eq!(
            media_search::run(&mut ctx, &r).await.unwrap().len(),
            expected.min(2) as usize,
            "{filter}"
        );
    }
}

#[test]
fn effective_cues_prefer_manual_over_automatic_over_default() {
    let mut m = MediaItem {
        duration_ms: 200_000,
        auto_cue_in_ms: Some(120),
        auto_cue_out_ms: Some(199_000),
        auto_segue_ms: Some(190_000),
        replay_gain_db: Some(-4.5),
        ..Default::default()
    };
    let c = m.effective_cues();
    assert_eq!((c.cue_in_ms, c.cue_out_ms, c.segue_ms), (120, Some(199_000), Some(190_000)));
    assert!((c.gain_db + 4.5).abs() < 1e-4);

    (m.cue_in_ms, m.segue_ms, m.gain_override_db) = (Some(0), Some(185_000), Some(-2.0));
    let c = m.effective_cues();
    assert_eq!((c.cue_in_ms, c.segue_ms), (0, Some(185_000)));
    assert!((c.gain_db + 2.0).abs() < 1e-4);

    let bare = MediaItem {
        duration_ms: 1000,
        ..Default::default()
    };
    assert_eq!(
        bare.effective_cues().cue_out_ms,
        Some(1000),
        "sans analyse, le cue-out est la duree"
    );
}

#[test]
fn search_text_normalization_strips_accents_and_punctuation() {
    let text = normalize_search_text(&[Some("Zaho de Sagazan"), Some("La symphonie des éclairs (Live)")]);
    assert_eq!(text, "zaho de sagazan la symphonie des eclairs live");
    assert_eq!(normalize_search_text(&[None, Some("  ")]), "");
}

#[tokio::test]
async fn deleting_a_station_cascades_to_its_items() {
    let database = TestDatabase::new().await;
    let st = add_station(&database.db, "S").await;
    common::add_category(&database.db, st, "CLASSIQUES").await;
    let mut ctx = database.db.context();
    ctx.add(&mut item(st, "a", "b", "/m/1.mp3")).await.unwrap();
    let station = ctx.query::<Station>().first().await.unwrap().unwrap();
    ctx.remove(&station).await.unwrap();
    assert_eq!(ctx.query::<MediaItem>().count().await.unwrap(), 0);
    assert_eq!(ctx.query::<Category>().count().await.unwrap(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn contexts_used_in_parallel_each_write_through_their_own_connection() {
    // L'API, l'ecrivain differe et l'automation ecrivent en meme temps. Sur une connexion partagee : « database is locked » a l'ouverture
    // d'un contexte, « nested transactions », HTTP 500 au hasard.
    let database = TestDatabase::new().await;
    let st = add_station(&database.db, "S").await;
    let writers = (0..8).map(|w| {
        let db = database.db.clone();
        tokio::spawn(async move {
            for i in 0..25 {
                let mut ctx = db.context();
                transaction!(ctx, {
                    ctx.add(&mut item(st, "a", &format!("{w}-{i}"), &format!("/m/{w}/{i}.mp3"))).await
                })
                .unwrap();
                let count = ctx
                    .query::<MediaItem>()
                    .filter("`StationId` = ?", params![st])
                    .count()
                    .await
                    .unwrap();
                assert!(count > i);
            }
        })
    });
    for writer in writers.collect::<Vec<_>>() {
        writer.await.unwrap();
    }
    assert_eq!(database.db.context().query::<MediaItem>().count().await.unwrap(), 200);
}

#[tokio::test]
async fn production_sqlite_uses_wal_waits_for_the_write_lock_and_keeps_full_sync() {
    let database = TestDatabase::empty();
    let db = RadioDb::open(DbProvider::Sqlite, &format!("{};Default Timeout=12", database.connection_string)).unwrap();
    db.initialize_schema().await.unwrap();
    let mut ctx = db.context();
    assert_eq!(ctx.scalar::<String>("PRAGMA journal_mode", &[]).await.unwrap().unwrap(), "wal");
    let busy = ctx.scalar::<i64>("PRAGMA busy_timeout", &[]).await.unwrap();
    assert_eq!(
        busy,
        Some(12_000),
        "« Default Timeout » de la chaine de connexion, en millisecondes"
    );
    let sync = ctx.scalar::<i64>("PRAGMA synchronous", &[]).await.unwrap();
    assert_eq!(sync, Some(2), "FULL : une ligne validee survit a une coupure de courant");
    db.close().await;
}
