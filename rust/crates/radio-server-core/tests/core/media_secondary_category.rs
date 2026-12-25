//! Porte de `MediaSecondaryCategoryTests.cs`, moins les regles pures (tests de `radio-contracts`) et le schema SQLite (tests de
//! `radio-server-data`). Categories secondaires (contrat 1.33, complement ADR-0006 du 2026-11-17) : ajouter et retirer sans deplacer, refus nommes,
//! une fiche modifiee par un poste plus ancien qui garde ses categories secondaires, un deplacement vers une categorie secondaire qui en fait la
//! principale (et l'annulation qui la rend).

use std::sync::Arc;

use radio_contracts::{
    DateTime, ItemKind, MediaCategoryMembershipRequest, MediaDeleteRequest, MediaDetailDto, MediaMoveUndoDto, MediaQueryDto,
    MediaUpdateRequest, media_category_rules,
};
use radio_server_core::DeletionAuthor;
use radio_server_data::{MediaItemCategory, params};

use super::shelf::{Shelf, to_category};
use crate::common::{add_station, invalid, refused, sql};

struct Fixture {
    shelf: Shelf,
    hit: i32,
    club: i32,
    club_sub: i32,
    jingles: i32,
    elsewhere: i32,
    a: i64,
    b: i64,
    c: i64,
    jingle: i64,
    stream: i64,
    orphan: i64,
}

async fn fixture() -> Fixture {
    let shelf = Shelf::new().await;
    let other = add_station(shelf.db(), "AUTRE").await;
    let hit = shelf.category("HIT", ItemKind::Music).await;
    let club = shelf.category("DANSE", ItemKind::Music).await;
    let jingles = shelf.category("JIN", ItemKind::Jingle).await;
    let elsewhere = shelf.category_in(other, "AILLEURS", ItemKind::Music, None).await;
    let club_sub = shelf.category_in(shelf.station, "DANSE90", ItemKind::Music, Some(club)).await;
    let a = shelf.add("Titre a", Some(hit), ItemKind::Music).await;
    let b = shelf.add("Titre b", Some(hit), ItemKind::Music).await;
    let c = shelf.add("Titre c", Some(club), ItemKind::Music).await;
    let jingle = shelf.add("Titre j", Some(jingles), ItemKind::Jingle).await;
    let stream = shelf.add("Titre s", Some(hit), ItemKind::Stream).await;
    let orphan = shelf.add("Titre o", None, ItemKind::Music).await;
    Fixture {
        shelf,
        hit,
        club,
        club_sub,
        jingles,
        elsewhere,
        a,
        b,
        c,
        jingle,
        stream,
        orphan,
    }
}

impl Fixture {
    async fn secondary(&self, id: i64) -> Vec<i32> {
        self.shelf.categories_of(id).await.1
    }

    async fn primary(&self, id: i64) -> Option<i32> {
        self.shelf.categories_of(id).await.0
    }
}

/// La fiche telle qu'un poste 1.30 la renvoie : sans les categories secondaires, qui n'existent pas dans sa demande.
fn put(d: &MediaDetailDto) -> MediaUpdateRequest {
    let d = d.clone();
    MediaUpdateRequest {
        title: d.title,
        artist: d.artist,
        album: d.album,
        album_artist: d.album_artist,
        year: d.year,
        genre: d.genre,
        label: d.label,
        publisher: d.publisher,
        author: d.author,
        composer: d.composer,
        isrc: d.isrc,
        language: d.language,
        bpm: d.bpm,
        mood: d.mood,
        energy: d.energy,
        comment: d.comment,
        kind: d.kind,
        category_id: d.category_id,
        is_enabled: d.is_enabled,
        start_date: d.start_date,
        end_date: d.end_date,
        daypart_hours_mask: d.daypart_hours_mask,
        daypart_days_mask: d.daypart_days_mask,
        gain_override_db: d.gain_override_db,
        week_mask: d.week_mask,
    }
}

#[tokio::test]
async fn adding_to_a_category_keeps_the_primary_category_and_counts_what_was_already_there() {
    let f = fixture().await;
    let before = f.shelf.media_version().await;
    let r = f.shelf.also_in(f.club, &[f.a, f.b]).await;
    assert_eq!(r.changed, 2);
    assert!(r.refused.is_empty());
    assert_eq!(f.secondary(f.a).await, [f.club]);
    assert_eq!(f.primary(f.a).await, Some(f.hit), "le titre n'est pas deplace");
    assert_eq!(
        f.shelf.media_version().await,
        before + 1,
        "un seul changement de mediatheque pour les postes"
    );

    let again = f.shelf.also_in(f.club, &[f.a, 999_999_999]).await;
    assert_eq!((again.changed, again.unchanged), (0, 1));
    assert_eq!(again.ignored, 1, "un identifiant inconnu de la station est ignore");
}

#[tokio::test]
async fn refusals_name_the_reason_and_write_nothing_for_those_items() {
    let f = fixture().await;
    let r = f.shelf.also_in(f.club, &[f.c, f.jingle, f.stream, f.orphan, f.a]).await;
    assert_eq!(r.changed, 1, "seul le titre de musique d'une autre categorie entre");
    assert_eq!(r.refused.len(), 4);
    let refusal = |id| r.refused.iter().find(|x| x.id == id).unwrap();
    assert_eq!(refusal(f.c).reason, media_category_rules::REFUSED_ALREADY_PRIMARY);
    assert_eq!(refusal(f.jingle).reason, media_category_rules::REFUSED_KIND);
    assert_eq!(refusal(f.stream).reason, media_category_rules::REFUSED_KIND);
    assert_eq!(refusal(f.orphan).reason, media_category_rules::REFUSED_NO_PRIMARY);
    assert_eq!(refusal(f.c).label, "Artiste — Titre c");
    assert!(f.secondary(f.jingle).await.is_empty());
    assert!(f.secondary(f.stream).await.is_empty());

    // On ne retire pas un titre de sa categorie principale : on le deplace.
    let primary = f.shelf.no_more_in(f.hit, &[f.a]).await;
    assert_eq!(primary.changed, 0);
    assert_eq!(primary.refused[0].reason, media_category_rules::REFUSED_PRIMARY);

    let request = MediaCategoryMembershipRequest {
        ids: vec![f.a],
        category_id: f.elsewhere,
        remove: false,
    };
    let foreign = f.shelf.library().set_secondary_category(f.shelf.station, &request).await;
    assert!(invalid(foreign).contains("inconnue pour cette station"));
}

#[tokio::test]
async fn removing_takes_the_item_out_of_the_secondary_category_only() {
    let f = fixture().await;
    f.shelf.also_in(f.club, &[f.a, f.b]).await;
    let r = f.shelf.no_more_in(f.club, &[f.a, f.c]).await;
    assert_eq!(r.changed, 1);
    let ids: Vec<i64> = r.refused.iter().map(|x| x.id).collect();
    assert_eq!(ids, [f.c], "DANSE est la categorie principale de c");
    assert!(f.secondary(f.a).await.is_empty());
    assert_eq!(f.secondary(f.b).await, [f.club]);
    assert_eq!(f.shelf.no_more_in(f.club, &[f.a]).await.unchanged, 1, "deja dehors");
}

#[tokio::test]
async fn a_put_from_an_older_poste_never_erases_secondary_categories() {
    let f = fixture().await;
    let library = f.shelf.library();
    f.shelf.also_in(f.club, &[f.a]).await;
    let detail = library.detail(f.a).await.unwrap().unwrap();
    assert_eq!(detail.secondary_category_ids, Some(vec![f.club]));
    let request = MediaUpdateRequest {
        title: "Nouveau titre".into(),
        ..put(&detail)
    };
    let after = library.update(f.a, &request).await.unwrap();
    assert_eq!(after.title, "Nouveau titre");
    assert_eq!(after.secondary_category_ids, Some(vec![f.club]));
    assert_eq!(f.secondary(f.a).await, [f.club]);

    // La categorie secondaire qui devient principale par la fiche en sort : jamais les deux a la fois.
    let request = MediaUpdateRequest {
        category_id: Some(f.club),
        ..request
    };
    let promoted = library.update(f.a, &request).await.unwrap();
    assert_eq!(promoted.category_id, Some(f.club));
    assert_eq!(promoted.secondary_category_ids, Some(Vec::new()));
    assert!(f.secondary(f.a).await.is_empty());
}

#[tokio::test]
async fn moving_into_a_secondary_category_makes_it_primary_and_undo_gives_it_back() {
    let f = fixture().await;
    let library = f.shelf.library();
    f.shelf.also_in(f.club, &[f.a]).await;
    let r = f.shelf.move_items(to_category(&[f.a, f.b], f.club)).await;
    assert_eq!(r.moved, 2);
    assert!(f.secondary(f.a).await.is_empty(), "devenue principale");
    let undo = r.undo.unwrap();
    assert_eq!(undo.secondary_category_id, Some(f.club));
    assert_eq!(undo.was_secondary, Some(vec![f.a]));

    library.undo_move(f.shelf.station, &undo).await.unwrap();
    assert_eq!((f.primary(f.a).await, f.primary(f.b).await), (Some(f.hit), Some(f.hit)));
    assert_eq!(f.secondary(f.a).await, [f.club]);
    assert!(f.secondary(f.b).await.is_empty(), "b n'etait pas dans DANSE avant le deplacement");

    // Une annulation venue d'un poste plus ancien (sans les deux champs) remet les categories principales et rien d'autre.
    let again = f.shelf.move_items(to_category(&[f.a], f.club)).await;
    let undo = MediaMoveUndoDto {
        secondary_category_id: None,
        was_secondary: None,
        ..again.undo.unwrap()
    };
    library.undo_move(f.shelf.station, &undo).await.unwrap();
    assert!(f.secondary(f.a).await.is_empty());
}

#[tokio::test]
async fn tree_pages_and_detail_show_the_secondary_categories_only_to_a_poste_that_asks() {
    let f = fixture().await;
    let library = f.shelf.library();
    f.shelf.also_in(f.club_sub, &[f.a]).await;
    f.shelf.also_in(f.club, &[f.b]).await;
    let tree = library.tree(f.shelf.station).await.unwrap();
    let node = |id| tree.nodes.iter().find(|n| n.category_id == Some(id)).unwrap();
    assert_eq!(node(f.club).count, 1, "le compteur principal ne change pas");
    assert_eq!(node(f.club).secondary_count, 2, "a par la sous-categorie, b directement");
    assert_eq!(node(f.club_sub).secondary_count, 1);
    assert_eq!(node(f.hit).secondary_count, 0);

    let page = async |category_id, include_secondary| {
        let query = MediaQueryDto {
            category_id: Some(category_id),
            include_secondary,
            ..Default::default()
        };
        let mut page = library.page(f.shelf.station, &query).await.unwrap();
        page.items.sort_by_key(|i| i.id);
        page
    };
    let ids = |items: &[radio_contracts::MediaItemDto]| items.iter().map(|i| i.id).collect::<Vec<_>>();
    // Un poste plus ancien ne demande pas les secondaires : la categorie principale seule.
    assert_eq!(ids(&page(f.club, false).await.items), [f.c]);
    let asked = page(f.club, true).await;
    assert_eq!(asked.total, 3);
    assert_eq!(ids(&asked.items), [f.a, f.b, f.c]);
    assert_eq!(asked.items[0].secondary_category_ids, Some(vec![f.club_sub]));
    assert_eq!(asked.items[0].category_id, Some(f.hit));
    assert_eq!(asked.items[2].secondary_category_ids, Some(Vec::new()));
    assert_eq!(ids(&page(f.club_sub, true).await.items), [f.a]);

    let detail = library.detail(f.a).await.unwrap().unwrap();
    assert_eq!(detail.secondary_category_ids, Some(vec![f.club_sub]));
}

#[tokio::test]
async fn a_category_that_holds_secondary_items_cannot_be_deleted_and_a_deleted_item_leaves_no_line() {
    let f = fixture().await;
    let admin = f.shelf.admin();
    f.shelf.also_in(f.club, &[f.a]).await;
    let blockers = admin.category_delete_blockers(f.shelf.station).await.unwrap();
    assert!(blockers[&f.club].iter().any(|r| r.contains("en catégorie secondaire")));
    f.shelf.no_more_in(f.club, &[f.a]).await;
    f.shelf.also_in(f.club_sub, &[f.a]).await;
    let kept = refused(admin.delete_category(f.shelf.station, f.club_sub).await);
    assert!(kept.contains("en catégorie secondaire"));

    let request = MediaDeleteRequest {
        ids: vec![f.a],
        confirmed: true,
    };
    let (deletion, author) = (f.shelf.deletion(), DeletionAuthor::default());
    let deleted = deletion.delete(f.shelf.station, &request, &author).await.unwrap();
    assert_eq!(deleted.deleted.len(), 1);
    let mut db = f.shelf.db().context();
    let left = db.query::<MediaItemCategory>().filter("`MediaItemId` = ?", params![f.a]);
    assert!(!left.any().await.unwrap());
    assert!(
        admin.delete_category(f.shelf.station, f.club_sub).await.unwrap(),
        "plus rien ne la retient"
    );
}

// ------------------------------------------------------------------ relecture : nature changee, annulation, classement en lot, ajout simultane

#[tokio::test]
async fn moving_into_jingles_drops_the_music_secondary_categories_and_says_so() {
    let f = fixture().await;
    f.shelf.also_in(f.club, &[f.a]).await;
    let r = f.shelf.move_items(to_category(&[f.a], f.jingles)).await;
    assert_eq!(r.kind_changed, 1);
    assert_eq!(
        r.secondary_removed, 1,
        "un jingle ne reste pas dans une categorie de musique : une source « Danse » le tirerait"
    );
    assert!(f.secondary(f.a).await.is_empty());
    assert_eq!(f.shelf.read(f.a).await.kind, ItemKind::Jingle);
}

#[tokio::test]
async fn a_sheet_that_changes_the_nature_drops_the_secondary_categories_it_no_longer_admits() {
    let f = fixture().await;
    let library = f.shelf.library();
    f.shelf.also_in(f.club, &[f.a]).await;
    let detail = library.detail(f.a).await.unwrap().unwrap();
    let request = MediaUpdateRequest {
        kind: ItemKind::Jingle,
        ..put(&detail)
    };
    let after = library.update(f.a, &request).await.unwrap();
    assert_eq!(after.secondary_category_ids, Some(Vec::new()), "la fiche rendue le montre");
    assert!(f.secondary(f.a).await.is_empty());
}

#[tokio::test]
async fn batch_classification_drops_the_line_that_becomes_primary_and_those_of_another_nature() {
    let f = fixture().await;
    let library = f.shelf.library();
    f.shelf.also_in(f.club, &[f.a, f.b]).await;
    let first = library.assign_category(f.shelf.station, &[f.a], f.club, true).await.unwrap();
    assert_eq!((first.moved, first.kind_changed, first.secondary_removed), (1, 0, 0));
    assert!(f.secondary(f.a).await.is_empty(), "DANSE devenue principale n'est plus secondaire");

    let second = library.assign_category(f.shelf.station, &[f.b], f.jingles, true).await.unwrap();
    assert_eq!((second.kind_changed, second.secondary_removed), (1, 1));
    assert!(
        f.secondary(f.b).await.is_empty(),
        "un jingle ne reste pas dans une categorie de musique"
    );
}

#[tokio::test]
async fn undoing_a_move_into_jingles_drops_the_jingle_secondary_added_meanwhile() {
    let f = fixture().await;
    let more = f.shelf.category("JIN2", ItemKind::Jingle).await;
    let r = f.shelf.move_items(to_category(&[f.a], f.jingles)).await;
    let added = f.shelf.also_in(more, &[f.a]).await.changed;
    assert_eq!(
        added, 1,
        "devenu jingle, il peut entrer dans une autre categorie de jingles (un autre poste)"
    );
    let undone = f.shelf.library().undo_move(f.shelf.station, &r.undo.unwrap()).await.unwrap();
    assert_eq!(
        undone.secondary_removed, 1,
        "redevenu musique, il ne reste pas dans une categorie de jingles"
    );
    assert!(f.secondary(f.a).await.is_empty());
    assert_eq!(f.shelf.read(f.a).await.kind, ItemKind::Music);
}

#[tokio::test]
async fn undo_never_leaves_the_restored_primary_category_also_as_secondary() {
    let f = fixture().await;
    let r = f.shelf.move_items(to_category(&[f.a], f.club)).await;
    f.shelf.also_in(f.hit, &[f.a]).await; // un autre poste l'ajoute aussi a HIT pendant qu'il est dans DANSE
    assert_eq!(f.secondary(f.a).await, [f.hit]);
    f.shelf.library().undo_move(f.shelf.station, &r.undo.unwrap()).await.unwrap();
    assert_eq!(f.primary(f.a).await, Some(f.hit));
    assert!(
        f.secondary(f.a).await.is_empty(),
        "HIT redevenue principale n'est pas aussi secondaire"
    );
}

#[tokio::test]
async fn adding_the_same_pair_at_the_same_time_as_another_poste_is_not_an_error() {
    let f = fixture().await;
    let mut library = f.shelf.library();
    // L'autre poste ecrit la ligne entre la lecture et l'ecriture de celui-ci.
    let club = f.club;
    library.set_before_secondary_insert(Arc::new(move |db, ids| {
        Box::pin(async move {
            let row = params![ids[0], club, DateTime::utc_now()];
            let sql = "INSERT INTO `MediaItemCategories` (`MediaItemId`, `CategoryId`, `AddedAt`) VALUES (?, ?, ?)";
            db.execute(sql, &row).await.unwrap();
        })
    }));
    let request = MediaCategoryMembershipRequest {
        ids: vec![f.a, f.b],
        category_id: f.club,
        remove: false,
    };
    let r = library.set_secondary_category(f.shelf.station, &request).await.unwrap();
    assert_eq!(
        r.changed, 1,
        "la ligne de a existait deja : ce n'est pas cette demande qui l'a ajoutee"
    );
    assert_eq!(r.unchanged, 1);
    assert_eq!(
        r.changed_ids,
        Some(vec![f.b]),
        "une annulation ne retire que ce que cette demande a ajoute"
    );
    assert_eq!(f.secondary(f.a).await, [f.club]);
    assert_eq!(f.secondary(f.b).await, [f.club], "l'autre element de la demande est bien ajoute");
}

#[tokio::test]
async fn the_result_names_exactly_the_items_added_so_a_poste_undoes_only_those() {
    let f = fixture().await;
    f.shelf.also_in(f.club, &[f.a]).await;
    let r = f.shelf.also_in(f.club, &[f.a, f.b, f.c]).await;
    assert_eq!(r.changed_ids, Some(vec![f.b]));
}

#[tokio::test]
async fn a_title_in_two_sub_categories_of_the_same_family_counts_once() {
    let f = fixture().await;
    f.shelf.also_in(f.club, &[f.a]).await;
    f.shelf.also_in(f.club_sub, &[f.a]).await;
    f.shelf.also_in(f.club_sub, &[f.b]).await;
    let tree = f.shelf.library().tree(f.shelf.station).await.unwrap();
    let count = |id| tree.nodes.iter().find(|n| n.category_id == Some(id)).unwrap().secondary_count;
    assert_eq!(count(f.club), 2, "a une fois malgre ses deux lignes, b par la sous-categorie");
    assert_eq!(count(f.club_sub), 2);
}

#[tokio::test]
async fn an_existing_sqlite_database_receives_the_table() {
    let f = fixture().await;
    sql(f.shelf.db(), "DROP TABLE `MediaItemCategories`").await;
    f.shelf.db().initialize_schema().await.unwrap();
    assert_eq!(f.shelf.also_in(f.club, &[f.a]).await.changed, 1);
}
