//! Porte des tests de `MariaDbFixture.cs` sur la mediatheque : le meme comportement sur le vrai moteur.

use std::collections::HashSet;

use chrono::TimeDelta;
use radio_contracts::{DateTime, ItemKind, MediaMoveRequest, MediaQueryDto, sync_domains};
use radio_server_core::MediaLibraryService;
use radio_server_core::administration::MediaAdminService;
use radio_server_data::{Category, Clock, ClockSlot, MediaItem, PickSource, RadioDb, VirtualFolderItem, params, sync_versions};

use crate::common::{add_station, item, maria};

async fn category(db: &RadioDb, station_id: i32, code: &str, kind: ItemKind) -> i32 {
    let mut row = Category {
        station_id,
        code: code.into(),
        name: code.into(),
        kind,
        ..Default::default()
    };
    db.context().add(&mut row).await.unwrap();
    row.id
}

async fn add_all(db: &RadioDb, rows: &mut [MediaItem]) {
    let mut context = db.context();
    let mut save = context.save();
    save.add_range(rows);
    save.commit().await.unwrap();
}

/// Sur le vrai moteur : le total n'est pas borne a 1 000, y compris en plein texte, et chaque dossier liste ce que l'arbre compte.
#[tokio::test]
async fn media_pages_count_everything_and_list_what_the_tree_counts_on_mariadb() {
    let Some(maria) = maria().await else { return };
    let db = &maria.db;
    let station = add_station(db, "PAGES").await;
    let ads = category(db, station, "PUB", ItemKind::Ad).await;
    let ended = category(db, station, "ETE", ItemKind::Ad).await;
    let row = |title: &str, category_id, kind| MediaItem {
        category_id: Some(category_id),
        kind,
        ..item(station, "Antenne", title, &format!("/pg/{title}"))
    };
    let mut rows: Vec<_> = (0..1_100).map(|i| row(&format!("Titre {i:04}"), ads, ItemKind::Other)).collect();
    rows.push(MediaItem {
        end_date: Some(DateTime::utc_now() - TimeDelta::days(90)),
        ..row("Spot passe", ended, ItemKind::Ad)
    });
    add_all(db, &mut rows).await;

    let library = MediaLibraryService::new(db);
    let page = async |q: MediaQueryDto| library.page(station, &q).await.unwrap();
    let tree = library.tree(station).await.unwrap();
    let live = |filter: Option<&str>| matches!(filter, Some("live" | "expired"));
    let mut checked = 0;
    for n in tree.nodes.iter().filter(|n| n.category_id.is_some() || live(n.filter.as_deref())) {
        let q = MediaQueryDto {
            kind: n.kind,
            category_id: n.category_id,
            filter: n.filter.clone(),
            ..Default::default()
        };
        assert_eq!(page(q).await.total, n.count, "le noeud « {} »", n.label);
        checked += 1;
    }
    assert!(checked >= 3, "{checked}");
    let in_ads = MediaQueryDto {
        category_id: Some(ads),
        ..Default::default()
    };
    assert_eq!(page(in_ads.clone()).await.total, 1_100);
    let text = MediaQueryDto {
        text: Some("antenne titre".into()),
        ..Default::default()
    };
    assert_eq!(page(text).await.total, 1_100, "plein texte");
    let last = page(MediaQueryDto {
        order_by: Some("title".into()),
        skip: 1_000,
        take: 500,
        ..in_ads.clone()
    })
    .await;
    assert_eq!(last.items.len(), 100);
    assert!(last.items.iter().all(|i| i.kind == ItemKind::Other));

    // Tous ex aequo sur la cle de tri : d'une page a l'autre, aucune ligne ne saute ni ne revient.
    let mut ids = Vec::new();
    for skip in [0, 500, 1_000] {
        let q = MediaQueryDto {
            order_by: Some("year".into()),
            skip,
            take: 500,
            ..in_ads.clone()
        };
        ids.extend(page(q).await.items.iter().map(|i| i.id));
    }
    assert_eq!((ids.len(), ids.iter().collect::<HashSet<_>>().len()), (1_100, 1_100));
    maria.drop().await;
}

#[tokio::test]
async fn moving_items_takes_one_transaction_and_one_version_on_mariadb() {
    let Some(maria) = maria().await else { return };
    let db = &maria.db;
    let station = add_station(db, "RANGE").await;
    let gold = category(db, station, "GOLD", ItemKind::Music).await;
    let club = category(db, station, "JIN", ItemKind::Jingle).await;
    let mut rows: Vec<_> = (0..1200)
        .map(|i| MediaItem {
            category_id: Some(gold),
            ..item(station, "Artiste", &format!("Titre {i}"), &format!("/mv/{i}.mp3"))
        })
        .collect();
    add_all(db, &mut rows).await;
    let ids: Vec<i64> = rows.iter().map(|m| m.id).collect();
    let mut clock = Clock {
        station_id: station,
        code: "MATIN".into(),
        name: "Matin".into(),
        slots: vec![ClockSlot {
            position: 1,
            kind: radio_contracts::ClockSlotKind::Pick,
            source: PickSource {
                category_id: Some(gold),
                ..Default::default()
            },
            ..Default::default()
        }],
        ..Default::default()
    };
    db.context().add(&mut clock).await.unwrap();

    let version = async || sync_versions::read(&mut db.context(), station).await.unwrap()[sync_domains::MEDIA];
    let shelved = async |category: i32, kind: ItemKind| {
        let filter = "`StationId` = ? AND `CategoryId` = ? AND `Kind` = ?";
        let found = db
            .context()
            .query::<MediaItem>()
            .filter(filter, params![station, category, kind])
            .count()
            .await;
        found.unwrap()
    };
    let in_folder = async |folder: i32| {
        let found = db
            .context()
            .query::<VirtualFolderItem>()
            .filter("`VirtualFolderId` = ?", params![folder])
            .count()
            .await;
        found.unwrap()
    };
    let library = MediaLibraryService::new(db);
    let admin = MediaAdminService::new(db);
    let to_club = |confirmed| MediaMoveRequest {
        ids: ids.clone(),
        category_id: Some(club),
        confirmed,
        ..Default::default()
    };

    // Plus d'un paquet d'identifiants, des requetes EXISTS/IN reelles, la reprise de MariaDB.
    let asked = library.move_items(station, &to_club(false)).await.unwrap();
    assert!(!asked.applied);
    assert!(asked.confirm_detail.unwrap().contains("l'horloge MATIN"));
    let before = version().await;
    let moved = library.move_items(station, &to_club(true)).await.unwrap();
    assert_eq!((moved.moved, moved.kind_changed), (1200, 1200));
    assert_eq!(version().await, before + 1);
    assert_eq!(shelved(club, ItemKind::Jingle).await, 1200);

    let before = version().await;
    library.undo_move(station, &moved.undo.unwrap()).await.unwrap();
    assert_eq!(version().await, before + 1);
    assert_eq!(shelved(gold, ItemKind::Music).await, 1200);

    let summer = admin.create_folder(station, Some("Sélection été"), None).await.unwrap().id;
    let covers = admin.create_folder(station, Some("Reprises"), None).await.unwrap().id;
    let to_folder = |folder_id, from_folder_id| MediaMoveRequest {
        ids: ids.clone(),
        folder_id: Some(folder_id),
        from_folder_id,
        ..Default::default()
    };
    let before = version().await;
    assert_eq!(library.move_items(station, &to_folder(summer, None)).await.unwrap().moved, 1200);
    assert_eq!(version().await, before + 1);
    let before = version().await;
    let between = library.move_items(station, &to_folder(covers, Some(summer))).await.unwrap();
    assert_eq!(between.moved, 1200);
    assert_eq!(version().await, before + 1);
    assert_eq!((in_folder(summer).await, in_folder(covers).await), (0, 1200));
    library.undo_move(station, &between.undo.unwrap()).await.unwrap();
    assert_eq!(in_folder(summer).await, 1200);
    assert!(admin.delete_folder(station, summer).await.unwrap());
    assert_eq!(shelved(gold, ItemKind::Music).await, 1200);
    maria.drop().await;
}
