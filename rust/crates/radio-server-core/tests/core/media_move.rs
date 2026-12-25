//! Porte de `MediaMoveTests.cs` et de `FolderMoveMariaDbTests.cs`, moins les regles pures (tests de `radio-contracts`) et le test qui genere des
//! heures (programmation). Ranger sans toucher aux fichiers (contrat 1.19, complement ADR-0035) : une categorie est unique par element, un dossier
//! virtuel est une appartenance, un seul appel et une seule version de synchronisation, une confirmation seulement quand elle se justifie, un scan qui
//! ne remet rien en place.

use std::collections::HashMap;

use chrono::TimeDelta;
use radio_audio::CancellationToken;
use radio_contracts::{
    DateTime, ItemKind, MediaMoveRequest, MediaMoveUndoDto, MediaMoveUndoGroupDto, VirtualFolderMoveResultDto, media_move_rules,
    virtual_folder_move_rules,
};
use radio_server_core::administration::MediaAdminService;
use radio_server_data::scanning::{MediaScanner, ScanOptions};
use radio_server_data::{Category, MediaItem, RadioDb, ScanRoot, VirtualFolder, params};

use super::shelf::{Shelf, confirmed, from_category, from_folder, to_category, to_folder};
use crate::common::{TempDir, add_station, invalid, maria, refused, sql, touch, write_wav};

struct Fixture {
    shelf: Shelf,
    station: i32,
    gold: i32,
    club: i32,
    jingles: i32,
    flux: i32,
    divers: i32,
    foreign_category: i32,
    selection: i32,
    summer: i32,
    foreign_folder: i32,
    a: i64,
    b: i64,
    c: i64,
    stream: i64,
}

async fn fixture() -> Fixture {
    let shelf = Shelf::new().await;
    let other = add_station(shelf.db(), "AUTRE").await;
    let gold = shelf.category("Gold", ItemKind::Music).await;
    let club = shelf.category("Club", ItemKind::Music).await;
    Fixture {
        station: shelf.station,
        gold,
        club,
        jingles: shelf.category("Jingles", ItemKind::Jingle).await,
        flux: shelf.category("Flux", ItemKind::Stream).await,
        divers: shelf.category("Divers", ItemKind::Other).await,
        foreign_category: shelf.category_in(other, "Ailleurs", ItemKind::Music, None).await,
        selection: shelf.folder_in(shelf.station, "Sélection").await,
        summer: shelf.folder_in(shelf.station, "Été").await,
        foreign_folder: shelf.folder_in(other, "Ailleurs").await,
        a: shelf.add("a", Some(gold), ItemKind::Music).await,
        b: shelf.add("b", Some(gold), ItemKind::Music).await,
        c: shelf.add("c", Some(club), ItemKind::Music).await,
        stream: shelf.add("s", Some(gold), ItemKind::Stream).await,
        shelf,
    }
}

fn from_to(ids: &[i64], from_folder_id: i32, folder_id: Option<i32>) -> MediaMoveRequest {
    MediaMoveRequest {
        ids: ids.to_vec(),
        folder_id,
        from_folder_id: Some(from_folder_id),
        ..Default::default()
    }
}

impl Fixture {
    async fn undo(&self, undo: &MediaMoveUndoDto) {
        self.shelf.library().undo_move(self.station, undo).await.unwrap();
    }

    async fn refuses(&self, request: MediaMoveRequest) {
        invalid(self.shelf.library().move_items(self.station, &request).await);
    }

    /// Cree un dossier, et rend son numero.
    async fn folder(&self, name: &str, parent: Option<i32>) -> i32 {
        let created = self.shelf.admin().create_folder(self.station, Some(name), parent).await;
        created.unwrap().id
    }

    async fn move_folder(&self, id: i32, parent: Option<i32>) -> VirtualFolderMoveResultDto {
        let moved = self.shelf.admin().move_folder(self.station, id, parent, false).await;
        moved.unwrap().unwrap()
    }

    /// Dossiers de la station : chemin, parent.
    async fn folders(&self) -> HashMap<String, Option<i32>> {
        let mut db = self.shelf.db().context();
        let rows = db.query::<VirtualFolder>().filter("`StationId` = ?", params![self.station]);
        rows.to_list().await.unwrap().into_iter().map(|f| (f.path, f.parent_id)).collect()
    }
}

// ------------------------------------------------------------------ categorie

#[tokio::test]
async fn changing_category_keeps_the_file_and_undo_puts_each_item_back() {
    let f = fixture().await;
    let path = f.shelf.read(f.a).await.file_path;
    let r = f.shelf.move_items(to_category(&[f.a, f.c], f.jingles)).await;
    assert!(r.applied);
    assert_eq!(r.moved, 2);
    assert_eq!(
        r.kind_changed, 2,
        "la musique rangee dans l'habillage en prend la nature, comme a l'ajout d'un fichier"
    );
    let a = f.shelf.read(f.a).await;
    assert_eq!((a.category_id, a.kind), (Some(f.jingles), ItemKind::Jingle));
    assert_eq!(a.file_path, path, "le classement ne touche jamais au fichier");

    f.undo(&r.undo.unwrap()).await;
    let a = f.shelf.read(f.a).await;
    // Chacun retrouve sa categorie, meme venu de categories differentes.
    assert_eq!((a.category_id, a.kind), (Some(f.gold), ItemKind::Music));
    assert_eq!(f.shelf.read(f.c).await.category_id, Some(f.club));
}

#[tokio::test]
async fn items_already_in_the_category_are_counted_apart_and_undo_leaves_them_alone() {
    let f = fixture().await;
    let r = f.shelf.move_items(to_category(&[f.a, f.c], f.club)).await;
    assert_eq!((r.moved, r.unchanged), (1, 1));
    let ids: Vec<i64> = r.undo.unwrap().categories.into_iter().flat_map(|g| g.ids).collect();
    assert_eq!(ids, [f.a]);

    let nothing = f.shelf.move_items(to_category(&[f.c], f.club)).await;
    assert_eq!(nothing.moved, 0);
    assert!(nothing.undo.is_none(), "rien a defaire");
}

#[tokio::test]
async fn a_stream_or_a_category_of_another_nature_never_changes_what_an_item_is() {
    let f = fixture().await;
    for (id, category, kind) in [
        (f.stream, f.club, ItemKind::Stream),
        (f.a, f.divers, ItemKind::Music),
        (f.b, f.flux, ItemKind::Music), // un fichier de musique ne devient pas un flux
    ] {
        assert_eq!(f.shelf.move_items(to_category(&[id], category)).await.kind_changed, 0);
        assert_eq!(f.shelf.read(id).await.kind, kind);
    }
}

// ------------------------------------------------------------------ dossiers virtuels

#[tokio::test]
async fn from_a_category_an_item_joins_the_folder_and_keeps_its_category() {
    let f = fixture().await;
    let r = f.shelf.move_items(to_folder(&[f.a, f.b], f.selection)).await;
    assert_eq!(r.moved, 2);
    assert_eq!(f.shelf.members(f.selection).await, [f.a, f.b]);
    assert_eq!(f.shelf.read(f.a).await.category_id, Some(f.gold));

    f.undo(&r.undo.unwrap()).await;
    assert!(f.shelf.members(f.selection).await.is_empty());
}

#[tokio::test]
async fn between_folders_the_item_leaves_the_origin_and_undo_only_takes_out_what_came_in() {
    let f = fixture().await;
    f.shelf.move_items(to_folder(&[f.a, f.b], f.selection)).await;
    f.shelf.move_items(to_folder(&[f.b], f.summer)).await;

    let r = f.shelf.move_items(from_to(&[f.a, f.b], f.selection, Some(f.summer))).await;
    assert_eq!(r.moved, 2, "les deux quittent l'origine");
    assert!(f.shelf.members(f.selection).await.is_empty());
    assert_eq!(f.shelf.members(f.summer).await, [f.a, f.b]);
    let undo = r.undo.unwrap();
    assert_eq!(undo.folder_added, [f.a], "b etait deja dans le dossier cible");

    f.undo(&undo).await;
    assert_eq!(f.shelf.members(f.selection).await, [f.a, f.b]);
    assert_eq!(
        f.shelf.members(f.summer).await,
        [f.b],
        "b y etait deja avant le deplacement : il y reste"
    );
}

#[tokio::test]
async fn taking_items_out_of_a_folder_alone_leaves_them_in_the_library() {
    let f = fixture().await;
    f.shelf.move_items(to_folder(&[f.a, f.b], f.selection)).await;
    let r = f.shelf.move_items(from_to(&[f.a], f.selection, None)).await;
    assert_eq!(r.moved, 1);
    assert_eq!(f.shelf.members(f.selection).await, [f.b]);
    assert_eq!(f.shelf.read(f.a).await.category_id, Some(f.gold));
}

#[tokio::test]
async fn folders_are_created_listed_in_the_tree_and_deleted_without_touching_their_items() {
    let f = fixture().await;
    let admin = f.shelf.admin();
    let created = admin.create_folder(f.station, Some("  À écouter  "), None).await.unwrap();
    assert_eq!((created.name.as_str(), created.path.as_str()), ("À écouter", "/À écouter"));
    let again = admin.create_folder(f.station, Some("à ÉCOUTER"), None).await;
    assert!(refused(again).contains("existe déjà"));
    invalid(admin.create_folder(f.station, Some("   "), None).await);
    invalid(admin.create_folder(f.station, Some("a/b"), None).await);
    invalid(admin.create_folder(f.station, Some("x"), Some(f.foreign_folder)).await);
    let tree = f.shelf.library().tree(f.station).await.unwrap();
    assert!(tree.nodes.iter().any(|n| n.folder_id == Some(created.id) && n.label == "À écouter"));

    f.shelf.move_items(to_folder(&[f.a], created.id)).await;
    assert!(admin.delete_folder(f.station, created.id).await.unwrap());
    assert!(f.shelf.members(created.id).await.is_empty());
    assert!(f.shelf.read(f.a).await.is_enabled, "seule l'appartenance part");
    assert!(!admin.delete_folder(f.station, created.id).await.unwrap(), "deja supprime");
    assert!(
        !admin.delete_folder(f.station, f.foreign_folder).await.unwrap(),
        "dossier d'une autre station"
    );
}

// ------------------------------------------------------------------ deplacer un dossier (contrat 1.36)

#[tokio::test]
async fn a_folder_moves_with_its_subfolders_and_items_and_their_paths_follow() {
    let f = fixture().await;
    let rock = f.folder("Rock", Some(f.selection)).await;
    let years = f.folder("Années 80", Some(rock)).await;
    f.shelf.move_items(to_folder(&[f.a], years)).await;

    let moved = f.move_folder(rock, Some(f.summer)).await.folder.unwrap();
    assert_eq!((moved.parent_id, moved.path.as_str()), (Some(f.summer), "/Été/Rock"));
    let folders = f.folders().await;
    assert!(folders.contains_key("/Été/Rock"));
    assert_eq!(
        folders["/Été/Rock/Années 80"],
        Some(rock),
        "le sous-dossier suit et garde son parent"
    );
    assert!(folders.keys().all(|k| !k.starts_with("/Sélection/")));
    assert_eq!(f.shelf.members(years).await, [f.a]);
    let tree = f.shelf.library().tree(f.station).await.unwrap();
    let node = tree.nodes.iter().find(|n| n.folder_id == Some(rock)).unwrap();
    assert_eq!(node.parent_key, Some(format!("fol:{}", f.summer)));

    let root = f.move_folder(rock, None).await.folder.unwrap();
    assert_eq!((root.parent_id, root.path.as_str()), (None, "/Rock"));
    assert!(f.folders().await.contains_key("/Rock/Années 80"));
}

#[tokio::test]
async fn a_folder_does_not_go_into_itself_nor_into_one_of_its_subfolders() {
    let f = fixture().await;
    let admin = f.shelf.admin();
    let rock = f.folder("Rock", Some(f.selection)).await;
    let years = f.folder("Années 80", Some(rock)).await;
    let itself = admin.move_folder(f.station, f.selection, Some(f.selection), false).await;
    assert!(refused(itself).contains("ne peut pas aller dans lui-même"));
    let below = admin.move_folder(f.station, f.selection, Some(years), false).await;
    assert!(refused(below).contains("sous-dossiers"));
    assert!(f.folders().await.contains_key("/Sélection/Rock/Années 80"), "rien n'a bouge");
}

#[tokio::test]
async fn a_name_already_taken_in_the_destination_is_refused_and_unknown_folders_are_said() {
    let f = fixture().await;
    let admin = f.shelf.admin();
    f.folder("rock", Some(f.summer)).await;
    let rock = f.folder("Rock", Some(f.selection)).await;
    let taken = refused(admin.move_folder(f.station, rock, Some(f.summer), false).await);
    assert!(taken.contains("existe déjà") && taken.contains("« Été »"), "{taken}");
    let unknown = invalid(admin.move_folder(f.station, rock, Some(f.foreign_folder), false).await);
    assert!(unknown.contains("inconnu"));
    assert!(admin.move_folder(f.station, 999_999, None, false).await.unwrap().is_none());
    let foreign = admin.move_folder(f.station, f.foreign_folder, None, false).await.unwrap();
    assert!(foreign.is_none(), "dossier d'une autre station");
    let same = f.move_folder(rock, Some(f.selection)).await.folder.unwrap();
    assert_eq!(same.path, "/Sélection/Rock", "deja a cette place : rien ne change");
}

/// Deux deplacements croises, A dans B et B dans A, lances ensemble. Sans le verrou des dossiers de la station, les deux lisaient l'etat d'avant et
/// faisaient une boucle de parents : les deux dossiers disparaissaient de l'arbre. Avec lui, le second attend, relit et est refuse.
async fn crossed_moves(db: &RadioDb, station: i32, a: i32, b: i32) {
    let admin = MediaAdminService::new(db);
    let race = |id, parent| {
        let admin = admin.clone();
        tokio::spawn(async move { admin.move_folder(station, id, Some(parent), true).await })
    };
    let (first, second) = (race(a, b), race(b, a));
    let outcomes = [first.await.unwrap(), second.await.unwrap()];
    assert_eq!(
        outcomes.iter().filter(|o| o.is_ok()).count(),
        1,
        "un seul des deux deplacements croises passe"
    );
    let loser = outcomes.into_iter().find(Result::is_err).unwrap();
    assert!(refused(loser).contains("ne peut pas aller dans lui-même"));
    let mut context = db.context();
    let rows = context.query::<VirtualFolder>().filter("`StationId` = ?", params![station]);
    let parents: HashMap<i32, Option<i32>> = rows.to_list().await.unwrap().into_iter().map(|f| (f.id, f.parent_id)).collect();
    let looped = virtual_folder_move_rules::is_inside_itself(a, parents[&a], |id| parents.get(&id).copied().flatten());
    assert!(!looped, "aucune boucle de parents");
    assert!(parents[&a].is_none() || parents[&b].is_none(), "un des deux reste a la racine");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_crossed_moves_at_the_same_time_never_make_a_loop() {
    let f = fixture().await;
    for _ in 0..20 {
        crossed_moves(f.shelf.db(), f.station, f.selection, f.summer).await;
        reset_folders(f.shelf.db()).await;
    }
}

/// SQLite fait deja passer les ecritures l'une apres l'autre ; MariaDB, non.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_crossed_moves_wait_for_each_other_and_never_make_a_loop_on_mariadb() {
    let Some(maria) = maria().await else { return };
    let station = add_station(&maria.db, "CROISE").await;
    let folder = async |name: &str| {
        let created = MediaAdminService::new(&maria.db).create_folder(station, Some(name), None).await;
        created.unwrap().id
    };
    let (a, b) = (folder("A").await, folder("Z").await);
    for _ in 0..20 {
        crossed_moves(&maria.db, station, a, b).await;
        reset_folders(&maria.db).await;
    }
    maria.drop().await;
}

async fn reset_folders(db: &RadioDb) {
    let path = if db.is_mysql() { "CONCAT('/', `Name`)" } else { "'/' || `Name`" };
    sql(db, &format!("UPDATE `VirtualFolders` SET `ParentId` = NULL, `Path` = {path}")).await;
}

#[tokio::test]
async fn the_subtree_follows_parent_links_and_a_stale_path_is_repaired() {
    let f = fixture().await;
    let rock = f.folder("Rock", Some(f.selection)).await;
    // Cree pendant un deplacement de « Sélection » sous l'ancien chemin : son parent est bon, son chemin perime.
    let mut stale = VirtualFolder {
        station_id: f.station,
        parent_id: Some(rock),
        name: "X".into(),
        path: "/Ailleurs/Rock/X".into(),
        ..Default::default()
    };
    f.shelf.db().context().add(&mut stale).await.unwrap();
    let moved = f.move_folder(rock, Some(f.summer)).await.folder.unwrap();
    assert_eq!(moved.path, "/Été/Rock");
    assert!(
        f.folders().await.contains_key("/Été/Rock/X"),
        "le sous-arbre se suit par ParentId, et son chemin est recalcule"
    );
    f.folder("X", Some(f.selection)).await;
    assert!(
        f.folders().await.contains_key("/Sélection/X"),
        "plus de chemin fantome qui refuse a tort"
    );
}

#[tokio::test]
async fn moving_a_folder_out_of_or_into_a_folder_a_clock_draws_from_asks_first() {
    let f = fixture().await;
    let rock = f.folder("Rock", Some(f.selection)).await;
    f.shelf.move_items(to_folder(&[f.a, f.b], rock)).await;
    f.shelf.clock("MATIN", from_folder(f.selection)).await;
    f.shelf.sequence("SOIR", from_folder(f.summer)).await;
    let asked = f.move_folder(rock, Some(f.summer)).await;
    assert!(
        !asked.applied,
        "une horloge tire dans l'ancien dossier, une sequence dans le nouveau"
    );
    assert_eq!(asked.confirm_question.unwrap(), "Déplacer le dossier « Rock » dans « Été » ?");
    let detail = asked.confirm_detail.unwrap();
    for part in [
        "l'horloge MATIN",
        "la séquence SOIR",
        "ses 2 éléments quittent « Sélection » et entrent dans « Été »",
    ] {
        assert!(detail.contains(part), "{detail}");
    }
    assert_eq!(
        f.folders().await["/Sélection/Rock"],
        Some(f.selection),
        "rien n'est ecrit avant la confirmation"
    );

    let moved = f.shelf.admin().move_folder(f.station, rock, Some(f.summer), true).await;
    assert!(moved.unwrap().unwrap().applied);
    // Entre deux freres sous « Été » (que tire SOIR) : l'ancetre commun garde son sous-arbre, rien ne change pour SOIR, pas de question.
    let sister = f.folder("Sœur", Some(f.summer)).await;
    assert!(f.move_folder(rock, Some(sister)).await.applied);
    let empty = f.folder("Vide", Some(f.selection)).await;
    let moved = f.move_folder(empty, Some(f.summer)).await;
    assert!(moved.applied, "un dossier sans element ne change rien a ce qui est tire");
}

#[tokio::test]
async fn a_write_refused_by_the_database_becomes_a_written_refusal() {
    let f = fixture().await;
    // La base qui refuse l'ecriture d'un dossier (index unique selon sa collation, cle etrangere).
    for event in ["INSERT", "UPDATE"] {
        let trigger =
            format!("CREATE TRIGGER `non{event}` BEFORE {event} ON `VirtualFolders` BEGIN SELECT RAISE(ABORT, 'Duplicate entry'); END");
        sql(f.shelf.db(), &trigger).await;
    }
    let admin = f.shelf.admin();
    let created = admin.create_folder(f.station, Some("Ete"), None).await;
    assert_eq!(refused(created), MediaAdminService::FOLDER_WRITE_REFUSED);
    let moved = admin.move_folder(f.station, f.summer, Some(f.selection), true).await;
    assert_eq!(refused(moved), MediaAdminService::FOLDER_WRITE_REFUSED);
}

#[tokio::test]
async fn a_folder_used_by_a_clock_is_not_deleted() {
    let f = fixture().await;
    f.shelf.clock("MATIN", from_folder(f.selection)).await;
    f.shelf.sequence("SOIR", from_folder(f.summer)).await;
    let admin = f.shelf.admin();
    assert!(refused(admin.delete_folder(f.station, f.selection).await).contains("horloges MATIN"));
    assert!(refused(admin.delete_folder(f.station, f.summer).await).contains("séquences SOIR"));
}

// ------------------------------------------------------------------ une station, une demande

#[tokio::test]
async fn another_station_is_never_touched() {
    let f = fixture().await;
    let other = MediaItem {
        station_id: f.station + 1,
        ..f.shelf.item("ailleurs", Some(f.foreign_category), ItemKind::Music)
    };
    let foreign = f.shelf.add_item(other).await;
    let r = f.shelf.move_items(to_category(&[f.a, foreign], f.club)).await;
    assert_eq!((r.moved, r.ignored), (1, 1));
    assert_eq!(f.shelf.read(foreign).await.category_id, Some(f.foreign_category));

    f.refuses(to_category(&[f.a], f.foreign_category)).await;
    f.refuses(to_folder(&[f.a], f.foreign_folder)).await;
    f.refuses(from_to(&[f.a], f.foreign_folder, None)).await;

    let forged = MediaMoveUndoDto {
        categories: vec![MediaMoveUndoGroupDto {
            category_id: Some(f.gold),
            kind: ItemKind::Music,
            ids: vec![foreign],
        }],
        ..Default::default()
    };
    f.undo(&forged).await;
    let category = f.shelf.read(foreign).await.category_id;
    assert_eq!(
        category,
        Some(f.foreign_category),
        "une annulation forgee ne touche pas une autre station"
    );
}

#[tokio::test]
async fn an_empty_or_aimless_request_is_refused() {
    let f = fixture().await;
    f.refuses(to_category(&[], f.club)).await;
    f.refuses(MediaMoveRequest {
        ids: vec![f.a],
        ..Default::default()
    })
    .await;
    f.refuses(from_to(&[f.a], f.summer, Some(f.summer))).await;
    let many: Vec<i64> = (1..=i64::from(media_move_rules::MAX_ITEMS) + 1).collect();
    f.refuses(to_category(&many, f.club)).await;
}

// ------------------------------------------------------------------ un seul increment, une seule transaction

#[tokio::test]
async fn moving_500_items_takes_one_call_and_one_sync_version() {
    let f = fixture().await;
    let ids = f.shelf.seed(500, f.gold).await;
    let before = f.shelf.media_version().await;
    let r = f.shelf.move_items(confirmed(to_category(&ids, f.club))).await;
    assert_eq!(r.moved, 500);
    assert_eq!(f.shelf.media_version().await, before + 1);
    let mut db = f.shelf.db().context();
    let moved = db.query::<MediaItem>().filter("`CategoryId` = ?", params![f.club]).count();
    assert_eq!(moved.await.unwrap(), 501);

    f.undo(&r.undo.unwrap()).await;
    assert_eq!(f.shelf.media_version().await, before + 2);

    let folder = f.shelf.move_items(to_folder(&ids, f.summer)).await;
    assert_eq!(folder.moved, 500);
    assert_eq!(
        f.shelf.media_version().await,
        before + 3,
        "l'appartenance aussi : une seule version pour les 500 lignes"
    );
    f.shelf.move_items(from_to(&ids, f.summer, Some(f.selection))).await;
    assert_eq!(f.shelf.media_version().await, before + 4);
}

#[tokio::test]
async fn nothing_changed_means_no_sync_version() {
    let f = fixture().await;
    let before = f.shelf.media_version().await;
    f.shelf.move_items(to_category(&[f.c], f.club)).await;
    assert_eq!(f.shelf.media_version().await, before);
}

#[tokio::test]
async fn a_refused_folder_leaves_the_category_as_it_was() {
    let f = fixture().await;
    // Refus avant la transaction : ni categorie ni dossier ne changent.
    f.refuses(MediaMoveRequest {
        folder_id: Some(f.foreign_folder),
        ..to_category(&[f.a], f.club)
    })
    .await;
    assert_eq!(f.shelf.read(f.a).await.category_id, Some(f.gold));
}

// ------------------------------------------------------------------ confirmation seulement quand elle se justifie

#[tokio::test]
async fn a_common_gesture_asks_nothing_even_between_categories_a_clock_draws_from() {
    let f = fixture().await;
    f.shelf.clock("MATIN", from_category(f.gold)).await;
    f.shelf.clock("SOIR", from_category(f.club)).await;
    let r = f.shelf.move_items(to_category(&[f.a], f.club)).await;
    assert!(r.applied, "Gold garde de quoi tirer");
    assert_eq!(f.shelf.read(f.a).await.category_id, Some(f.club));
}

#[tokio::test]
async fn emptying_a_category_a_clock_draws_from_asks_first_and_writes_nothing() {
    let f = fixture().await;
    f.shelf.clock("MATIN", from_category(f.club)).await;
    let r = f.shelf.move_items(to_category(&[f.c], f.gold)).await;
    assert!(!r.applied);
    assert_eq!(r.moved, 0);
    assert_eq!(r.confirm_question.unwrap(), "Déplacer cet élément vers « Gold » ?");
    let detail = r.confirm_detail.unwrap();
    for part in ["« Club »", "l'horloge MATIN", "heures déjà générées"] {
        assert!(detail.contains(part), "{detail}");
    }
    assert_eq!(
        f.shelf.read(f.c).await.category_id,
        Some(f.club),
        "rien n'est ecrit avant la reponse"
    );

    assert_eq!(f.shelf.move_items(confirmed(to_category(&[f.c], f.gold))).await.moved, 1);
    assert_eq!(f.shelf.read(f.c).await.category_id, Some(f.gold));
}

#[tokio::test]
async fn a_sequence_counts_as_much_as_a_clock_and_a_parent_source_includes_its_children() {
    let f = fixture().await;
    let family = f.shelf.category("Famille", ItemKind::Music).await;
    let mut db = f.shelf.db().context();
    let club = db.query::<Category>().filter("`Id` = ?", params![f.club]);
    club.update("`ParentId` = ?", params![family]).await.unwrap();
    f.shelf.sequence("STD", from_category(family)).await;
    let r = f.shelf.move_items(to_category(&[f.c], f.gold)).await;
    assert!(!r.applied, "la sequence tire dans la famille, et Club en etait le dernier element");
    let detail = r.confirm_detail.unwrap();
    assert!(detail.contains("« Famille »") && detail.contains("la séquence STD"), "{detail}");
}

#[tokio::test]
async fn fifty_items_ask_first_but_only_when_the_rotation_is_touched() {
    let f = fixture().await;
    let threshold = media_move_rules::CONFIRM_THRESHOLD as usize;
    let ids = f.shelf.seed(threshold, f.gold).await;
    let r = f.shelf.move_items(to_category(&ids, f.club)).await;
    assert!(!r.applied);
    let question = r.confirm_question.unwrap();
    assert!(
        question.contains(&format!("{threshold} éléments")) && question.contains("« Club »"),
        "{question}"
    );
    assert!(r.confirm_detail.unwrap().contains("ne bougent pas sur le disque"));
    assert_eq!(f.shelf.read(ids[0]).await.category_id, Some(f.gold));

    let below = f.shelf.seed(threshold - 1, f.gold).await;
    assert!(f.shelf.move_items(to_category(&below, f.club)).await.applied);
    let folder = f.shelf.move_items(to_folder(&ids, f.selection)).await;
    assert!(folder.applied, "aucune horloge ne tire dans ce dossier");
}

#[tokio::test]
async fn a_folder_a_clock_draws_from_asks_like_a_category() {
    let f = fixture().await;
    let threshold = media_move_rules::CONFIRM_THRESHOLD;
    f.shelf.clock("NUIT", from_folder(f.selection)).await;
    let ids = f.shelf.seed(threshold as usize, f.gold).await;
    let asked = f.shelf.move_items(to_folder(&ids, f.selection)).await;
    assert!(!asked.applied, "la rotation est touchee");
    assert_eq!(f.shelf.move_items(confirmed(to_folder(&ids, f.selection))).await.moved, threshold);

    let last = f.shelf.move_items(from_to(&ids, f.selection, None)).await;
    assert!(!last.applied, "le dossier n'aurait plus rien a tirer");
    let detail = last.confirm_detail.unwrap();
    assert!(detail.contains("« Sélection »") && detail.contains("l'horloge NUIT"), "{detail}");
}

// ------------------------------------------------------------------ le scan

#[tokio::test]
async fn a_new_scan_does_not_put_a_moved_item_back() {
    let f = fixture().await;
    let dir = TempDir::new("move");
    let file = dir.join("Artiste - Titre.wav");
    write_wav(&file, 1.0, 0.2, 440.0);
    let mut root = ScanRoot {
        station_id: f.station,
        path: dir.text(),
        default_kind: ItemKind::Music,
        default_category_id: Some(f.gold),
        ..Default::default()
    };
    f.shelf.db().context().add(&mut root).await.unwrap();
    let scanner = MediaScanner::new(f.shelf.db().clone(), None);
    let cancel = CancellationToken::new();
    let options = ScanOptions::default();
    let scan = || scanner.scan(&root, &options, None, &cancel);
    let path = file.to_str().unwrap();
    scan().await.unwrap();
    let mut db = f.shelf.db().context();
    let found = db.query::<MediaItem>().filter("`FilePath` = ?", params![path]);
    let id = found.first().await.unwrap().unwrap().id;
    let category = f.shelf.read(id).await.category_id;
    assert_eq!(category, Some(f.gold), "la racine de scan donne sa categorie a un element nouveau");

    f.shelf.move_items(to_category(&[id], f.jingles)).await;
    f.shelf.move_items(to_folder(&[id], f.selection)).await;

    // Scan sans changement, puis fichier modifie (tags et analyse relus), par le scan complet comme par la surveillance.
    scan().await.unwrap();
    assert_eq!(f.shelf.read(id).await.category_id, Some(f.jingles));
    write_wav(&file, 2.0, 0.3, 440.0);
    touch(&file, DateTime::utc_now() + TimeDelta::minutes(1));
    assert_eq!(scan().await.unwrap().updated, 1);
    let item = f.shelf.read(id).await;
    assert_eq!(
        item.category_id,
        Some(f.jingles),
        "le scan ne fixe la categorie que d'un element nouveau"
    );
    assert_eq!(item.kind, ItemKind::Jingle);
    touch(&file, DateTime::utc_now() + TimeDelta::minutes(2));
    scanner.scan_file(&root, path, false, false, &cancel).await.unwrap();
    assert_eq!(f.shelf.read(id).await.category_id, Some(f.jingles));
    assert_eq!(f.shelf.members(f.selection).await, [id], "l'appartenance au dossier non plus");
}
