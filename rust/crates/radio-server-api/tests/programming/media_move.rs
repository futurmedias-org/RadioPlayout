//! `POST S/media/move`, `/media/move/undo`, `/media/categories` et les dossiers (contrats 1.19, 1.33 et 1.36) : roles, audit en une ligne, une seule version de
//! synchronisation. Portage de `Api/MediaMoveApiTests.cs`.

use radio_contracts::{
    ClockSlotKind, MediaCategoryMembershipRequest, MediaCategoryMembershipResultDto, MediaItemDto, MediaMoveRequest, MediaMoveResultDto,
    MediaMoveUndoDto, MediaPageDto, MediaTreeDto, MediaTreeNodeDto, SyncVersionsDto, VirtualFolderCreateRequest, VirtualFolderDto,
    VirtualFolderMoveRequest, VirtualFolderMoveResultDto, sync_domains,
};
use radio_server_data::{AuditRow, Category, Clock, ClockSlot, MediaItem, PickSource, hash_path, params};

use crate::common::wire::Answer;
use crate::common::{Http, TestDatabase, add_station, audit, sql};
use crate::{Desk, S, body};

/// La categorie GOLD tient 60 titres, CLUB est vide.
struct World {
    database: TestDatabase,
    station_id: i32,
    gold: i32,
    club: i32,
    ids: Vec<i64>,
    desk: Desk,
}

impl World {
    async fn new() -> Self {
        let database = TestDatabase::new().await;
        let station_id = add_station(&database.db, "RADIO", "Ma radio").await;
        let mut db = database.db.context();
        let mut categories = [("GOLD", "Gold"), ("CLUB", "Club")].map(|(code, name)| Category {
            station_id,
            code: code.into(),
            name: name.into(),
            ..Default::default()
        });
        db.add_range(&mut categories).await.unwrap();
        let [gold, club] = categories.map(|c| c.id);
        let title = |i| MediaItem {
            station_id,
            category_id: Some(gold),
            title: format!("Titre {i}"),
            artist: "Artiste".into(),
            file_path: format!("/m/{i}.mp3"),
            file_path_hash: hash_path(&format!("/m/{i}.mp3")),
            duration_ms: 180_000,
            search_text: "x".into(),
            ..Default::default()
        };
        let mut items: Vec<MediaItem> = (0..60).map(title).collect();
        db.add_range(&mut items).await.unwrap();
        World {
            desk: Desk::start(&database.db).await,
            ids: items.iter().map(|i| i.id).collect(),
            database,
            station_id,
            gold,
            club,
        }
    }

    fn to_club(&self, count: usize) -> MediaMoveRequest {
        MediaMoveRequest {
            ids: self.ids[..count].to_vec(),
            category_id: Some(self.club),
            ..Default::default()
        }
    }

    fn to_folder(&self, count: usize, folder: &VirtualFolderDto) -> MediaMoveRequest {
        MediaMoveRequest {
            ids: self.ids[..count].to_vec(),
            folder_id: Some(folder.id),
            ..Default::default()
        }
    }

    async fn count_in(&self, category: i32) -> i64 {
        let mut db = self.database.db.context();
        let items = db.query::<MediaItem>();
        items.filter("`CategoryId` = ?", params![category]).count().await.unwrap()
    }

    async fn audit(&self, action: &str) -> Vec<AuditRow> {
        audit(&self.database.db, action).await
    }

    async fn successes(&self, action: &str) -> Vec<bool> {
        self.audit(action).await.iter().map(|a| a.success).collect()
    }
}

async fn send(http: &Http, route: &str, dto: &impl serde::Serialize) -> Answer {
    http.post(&format!("{S}/media/{route}"), body(dto)).await
}

async fn media_move(http: &Http, request: &MediaMoveRequest) -> MediaMoveResultDto {
    send(http, "move", request).await.dto()
}

async fn version(http: &Http) -> i64 {
    let sync: SyncVersionsDto = http.get(&format!("{S}/sync")).await.dto();
    sync.versions[sync_domains::MEDIA]
}

fn named(name: &str, parent_id: Option<i32>) -> VirtualFolderCreateRequest {
    VirtualFolderCreateRequest {
        name: name.into(),
        parent_id,
    }
}

async fn create(http: &Http, name: &str, parent_id: Option<i32>) -> VirtualFolderDto {
    send(http, "folders", &named(name, parent_id)).await.dto()
}

async fn move_folder(http: &Http, id: i32, parent_id: Option<i32>, confirmed: bool) -> Answer {
    let request = VirtualFolderMoveRequest { parent_id, confirmed };
    send(http, &format!("folders/{id}/move"), &request).await
}

async fn nodes(http: &Http) -> Vec<MediaTreeNodeDto> {
    http.get(&format!("{S}/media/tree")).await.dto::<MediaTreeDto>().nodes
}

#[tokio::test(flavor = "multi_thread")]
async fn a_programmer_moves_in_one_call_with_one_audit_line_and_one_sync_version() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let before = version(&prog).await;

    let mut request = w.to_club(60);
    let asked = media_move(&prog, &request).await;
    assert!(!asked.applied, "60 elements : le serveur demande confirmation");
    assert!(asked.confirm_question.unwrap().contains("60 éléments"));
    assert!(w.audit("media.move").await.is_empty(), "une question n'ecrit rien");

    request.confirmed = true;
    let moved = media_move(&prog, &request).await;
    assert_eq!(moved.moved, 60);
    assert_eq!(version(&prog).await, before + 1);
    let lines = w.audit("media.move").await;
    let [line] = &lines[..] else {
        panic!("{} lignes d'audit", lines.len())
    };
    assert_eq!((line.user.as_str(), line.station_id), ("prog", Some(w.station_id)));
    let details = line.details.as_deref().unwrap();
    assert!(
        details.contains("60 déplacés") && details.contains(&format!("catégorie n° {}", w.club)),
        "{details}"
    );

    let undone: MediaMoveResultDto = send(&prog, "move/undo", &moved.undo.unwrap()).await.dto();
    assert_eq!(undone.moved, 60);
    assert_eq!((w.count_in(w.gold).await, w.audit("media.move.undo").await.len()), (60, 1));
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_cannot_move_nor_manage_folders() {
    let w = World::new().await;
    let host = w.desk.login("julie").await;
    send(&host, "move", &w.to_club(1)).await.refusal(403);
    send(&host, "move/undo", &MediaMoveUndoDto::default()).await.refusal(403);
    send(&host, "folders", &named("X", None)).await.refusal(403);
    host.delete(&format!("{S}/media/folders/1")).await.refusal(403);
    move_folder(&host, 1, None, false).await.refusal(403);
    assert_eq!(w.count_in(w.club).await, 0);
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn refusals_come_back_written_and_audited() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let unknown = MediaMoveRequest {
        category_id: Some(999_999),
        ..w.to_club(1)
    };
    let bad = send(&prog, "move", &unknown).await.refusal(400).detail.unwrap();
    assert!(bad.contains("Catégorie n° 999999 inconnue"), "{bad}");
    assert_eq!(w.successes("media.move").await, [false]);
    w.desk.stop().await;
}

/// Un poste plus ancien ne demande pas les categories secondaires : il ne voit que la principale.
#[tokio::test(flavor = "multi_thread")]
async fn secondary_categories_go_through_one_audited_call_and_only_a_post_that_asks_sees_them_in_a_page() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let before = version(&prog).await;
    let member = |count: usize, remove| MediaCategoryMembershipRequest {
        ids: w.ids[..count].to_vec(),
        category_id: w.club,
        remove,
    };
    let added: MediaCategoryMembershipResultDto = send(&prog, "categories", &member(3, false)).await.dto();
    assert_eq!(added.changed, 3);
    assert_eq!(version(&prog).await, before + 1);

    let page = async |more: &str| {
        let route = format!("{S}/media/page?category={}{more}", w.club);
        prog.get(&route).await.dto::<MediaPageDto>()
    };
    assert_eq!(page("").await.total, 0);
    let mut items = page("&secondary=true").await.items;
    items.sort_by_key(|i| i.id);
    assert_eq!(items.iter().map(|i| i.id).collect::<Vec<_>>(), w.ids[..3]);
    let secondary = Some(vec![w.club]);
    assert!(
        items
            .iter()
            .all(|i| i.category_id == Some(w.gold) && i.secondary_category_ids == secondary)
    );
    let item: MediaItemDto = prog.get(&format!("/api/media/{}", w.ids[0])).await.dto();
    assert_eq!(item.secondary_category_ids, secondary);
    let club = nodes(&prog).await.into_iter().find(|n| n.category_id == Some(w.club));
    assert_eq!(club.unwrap().secondary_count, 3);

    let removed: MediaCategoryMembershipResultDto = send(&prog, "categories", &member(1, true)).await.dto();
    assert_eq!(removed.changed, 1);
    let lines = w.audit("media.categories").await;
    let details: Vec<&str> = lines.iter().map(|a| a.details.as_deref().unwrap()).collect();
    assert!(
        matches!(details[..], [a, r]
            if a.contains("3 ajoutés") && a.contains(&format!("catégorie n° {}", w.club)) && r.contains("1 retirés")),
        "{details:?}"
    );
    let host = w.desk.login("julie").await;
    send(&host, "categories", &member(1, false)).await.refusal(403);
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_are_created_then_receive_items_then_are_deleted() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let folder = create(&prog, "À écouter", None).await;
    assert_eq!(folder.path, "/À écouter");
    send(&prog, "folders", &named("À écouter", None)).await.refusal(409);

    let moved = media_move(&prog, &w.to_folder(60, &folder)).await;
    assert_eq!(moved.moved, 60, "un dossier qu'aucune horloge ne tire ne se confirme pas");
    let node = async || nodes(&prog).await.into_iter().find(|n| n.folder_id == Some(folder.id));
    assert_eq!(node().await.unwrap().count, 60);

    assert!(prog.delete(&format!("{S}/media/folders/{}", folder.id)).await.dto::<bool>());
    assert_eq!(node().await, None);
    assert_eq!(w.successes("folder.create").await, [true, false]);
    assert_eq!(w.successes("folder.delete").await, [true]);
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_moves_through_the_api_with_one_audit_line_and_refusals_come_back_written() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let a = create(&prog, "A", None).await.id;
    let b = create(&prog, "B", None).await.id;
    let child = create(&prog, "Enfant", Some(a)).await.id;
    let before = version(&prog).await;

    let moved: VirtualFolderMoveResultDto = move_folder(&prog, a, Some(b), false).await.dto();
    let moved = moved.folder.unwrap();
    assert_eq!((moved.path.as_str(), moved.parent_id), ("/B/A", Some(b)));
    assert!(version(&prog).await > before, "les autres postes relisent l'arbre");
    let tree = nodes(&prog).await;
    let parent = |id| {
        let node = tree.iter().find(|n| n.folder_id == Some(id)).unwrap();
        node.parent_key.clone().unwrap()
    };
    assert_eq!((parent(a), parent(child)), (format!("fol:{b}"), format!("fol:{a}")));

    let inside = move_folder(&prog, b, Some(child), false).await.refusal(409).detail.unwrap();
    assert!(inside.contains("ne peut pas aller dans lui-même"), "{inside}");
    // Un dossier inconnu est un 404 ecrit, pas une route absente.
    move_folder(&prog, 999_999, None, false).await.refusal(404);
    move_folder(&prog, a, Some(999_999), false).await.refusal(400);

    let root: VirtualFolderMoveResultDto = move_folder(&prog, a, None, false).await.dto();
    assert_eq!(root.folder.unwrap().path, "/A");
    assert_eq!(w.successes("folder.move").await, [true, false, false, false, true]);
    let audit = w.audit("folder.move").await;
    let details = audit[0].details.as_deref().unwrap();
    for part in ["« /A »", &format!("dans le dossier n° {b}"), "« /B/A »"] {
        assert!(details.contains(part), "{details}");
    }
    assert!(audit[4].details.as_deref().unwrap().contains("à la racine"));
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_that_changes_what_a_clock_draws_is_asked_first_and_only_the_confirmed_one_is_audited() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let a = create(&prog, "A", None).await.id;
    let b = create(&prog, "B", None).await.id;
    let child = create(&prog, "Enfant", Some(a)).await;
    media_move(&prog, &w.to_folder(3, &child)).await;
    let mut db = w.database.db.context();
    let mut clock = Clock {
        station_id: w.station_id,
        code: "MATIN".into(),
        name: "Matin".into(),
        ..Default::default()
    };
    db.add(&mut clock).await.unwrap();
    let mut slot = ClockSlot {
        clock_id: clock.id,
        position: 1,
        kind: ClockSlotKind::Pick,
        source: PickSource {
            virtual_folder_id: Some(a),
            ..Default::default()
        },
        ..Default::default()
    };
    db.add(&mut slot).await.unwrap();

    let asked: VirtualFolderMoveResultDto = move_folder(&prog, child.id, Some(b), false).await.dto();
    assert!(!asked.applied);
    assert!(asked.confirm_detail.unwrap().contains("l'horloge MATIN"));
    let done: VirtualFolderMoveResultDto = move_folder(&prog, child.id, Some(b), true).await.dto();
    assert_eq!(done.folder.unwrap().path, "/B/Enfant");
    assert_eq!(w.successes("folder.move").await, [true], "la question ne s'audite pas");
    w.desk.stop().await;
}

/// La base refuse l'ecriture d'un dossier (index unique selon sa collation, cle etrangere) : un refus ecrit, pas un 500 sans corps.
#[tokio::test(flavor = "multi_thread")]
async fn a_write_refused_by_the_database_is_a_written_409_and_is_audited() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let folder = create(&prog, "Été", None).await.id;
    let other = create(&prog, "Autre", None).await.id;
    for event in ["INSERT", "UPDATE"] {
        let trigger =
            format!("CREATE TRIGGER `non{event}` BEFORE {event} ON `VirtualFolders` BEGIN SELECT RAISE(ABORT, 'Duplicate entry'); END");
        sql(&w.database.db, &trigger).await;
    }
    send(&prog, "folders", &named("Ete", None)).await.refusal(409);
    let refused = move_folder(&prog, folder, Some(other), true).await.refusal(409).detail.unwrap();
    assert!(refused.contains("La base a refusé ce dossier"), "{refused}");
    assert_eq!(w.successes("folder.create").await, [true, true, false]);
    assert_eq!(w.successes("folder.move").await, [false]);
    w.desk.stop().await;
}
