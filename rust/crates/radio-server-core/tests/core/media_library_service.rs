//! Porte de `MediaLibraryServiceTests.cs`.

use std::collections::HashMap;

use chrono::TimeDelta;
use radio_contracts::{DateTime, ItemKind, MediaItemDto, MediaQueryDto, MediaSearchRequest, MediaUpdateRequest, week_masks};
use radio_server_core::MediaLibraryService;
use radio_server_data::{AsRunEntry, Category, MediaItem, VirtualFolderItem, media_search, normalize_search_text};

use super::shelf::Shelf;
use crate::common::invalid;

struct Fixture {
    shelf: Shelf,
    classics: i32,
    current: i32,
    club: i32,
    hit: i64,
    old: i64,
    missing: i64,
    jingle: i64,
}

fn days_ago(days: i64) -> DateTime {
    DateTime::utc_now() - TimeDelta::days(days)
}

impl Fixture {
    async fn new() -> Self {
        let shelf = Shelf::new().await;
        let category = async |code: &str, name: &str, sort_order, parent_id| {
            let mut row = Category {
                station_id: shelf.station,
                code: code.into(),
                name: name.into(),
                kind: ItemKind::Music,
                sort_order,
                parent_id,
                ..Default::default()
            };
            shelf.db().context().add(&mut row).await.unwrap();
            row.id
        };
        let classics = category("CLASSIQUES", "Classiques", 1, None).await;
        let current = category("CURRENT", "Nouveautés", 0, None).await;
        let club = category("CLUB", "Club", 2, Some(classics)).await;
        let folder = shelf.folder_in(shelf.station, "Sélection").await;
        let new = |artist: &str, title: &str, category_id, kind| MediaItem {
            artist: artist.into(),
            search_text: normalize_search_text(&[Some(artist), Some(title)]),
            added_at: days_ago(30),
            year: Some(2020),
            ..shelf.item(title, category_id, kind)
        };
        let music = ItemKind::Music;
        let hit = MediaItem {
            added_at: days_ago(1),
            play_count: 3,
            last_played_at: Some(days_ago(1)),
            ..new("Angèle", "Bruxelles", Some(current), music)
        };
        let hit = shelf.add_item(hit).await;
        let old = shelf.add_item(new("Téléphone", "Un autre monde", Some(classics), music)).await;
        shelf.add_item(new("DJ Goja", "Mi Chico", Some(club), music)).await;
        let missing = MediaItem {
            is_missing: true,
            ..new("Perdu", "Fichier absent", Some(current), music)
        };
        let missing = shelf.add_item(missing).await;
        let disabled = MediaItem {
            is_enabled: false,
            ..new("Dormant", "Hors diffusion", Some(classics), music)
        };
        shelf.add_item(disabled).await;
        let jingle = shelf.add_item(new("Antenne", "Jingle top", None, ItemKind::Jingle)).await;
        let mut db = shelf.db().context();
        let mut member = VirtualFolderItem {
            virtual_folder_id: folder,
            media_item_id: hit,
            ..Default::default()
        };
        db.add(&mut member).await.unwrap();
        for (days, played_ms, source, client_key) in [
            (1, 180_000, "server", "a"),
            (10, 170_000, "client", "b"),
            (40, 180_000, "server", "c"),
        ] {
            let mut play = AsRunEntry {
                station_id: shelf.station,
                media_item_id: Some(hit),
                kind: music,
                title: "Bruxelles".into(),
                artist: "Angèle".into(),
                started_at_utc: days_ago(days),
                ended_at_utc: Some(days_ago(days) + TimeDelta::minutes(3)),
                played_ms,
                source: source.into(),
                client_key: client_key.into(),
                ..Default::default()
            };
            db.add(&mut play).await.unwrap();
        }
        Fixture {
            shelf,
            classics,
            current,
            club,
            hit,
            old,
            missing,
            jingle,
        }
    }

    async fn page(&self, query: MediaQueryDto) -> (i32, Vec<MediaItemDto>) {
        let page = self.shelf.library().page(self.shelf.station, &query).await.unwrap();
        (page.total, page.items)
    }

    async fn titles(&self, query: MediaQueryDto) -> Vec<String> {
        let mut titles: Vec<String> = self.page(query).await.1.into_iter().map(|i| i.title).collect();
        titles.sort();
        titles
    }

    /// Un element de plus, ajoute il y a longtemps.
    fn extra(&self, title: &str, category_id: i32, kind: ItemKind) -> MediaItem {
        MediaItem {
            artist: "Antenne".into(),
            duration_ms: 30_000,
            search_text: normalize_search_text(&[Some("Antenne"), Some(title)]),
            added_at: days_ago(30),
            auto_cue_out_ms: None,
            ..self.shelf.item(title, Some(category_id), kind)
        }
    }
}

fn in_category(id: i32) -> MediaQueryDto {
    MediaQueryDto {
        category_id: Some(id),
        ..Default::default()
    }
}

fn filter(name: &str) -> MediaQueryDto {
    MediaQueryDto {
        filter: Some(name.into()),
        ..Default::default()
    }
}

fn text(text: &str) -> MediaQueryDto {
    MediaQueryDto {
        text: Some(text.into()),
        ..Default::default()
    }
}

#[tokio::test]
async fn tree_counts_categories_with_children_folders_kinds_and_special_states() {
    let f = Fixture::new().await;
    let tree = f.shelf.library().tree(f.shelf.station).await.unwrap();
    assert_eq!(tree.total, 4, "hit, old, club, jingle ; le manquant et le desactive sont exclus");
    let folders: Vec<i32> = tree.nodes.iter().filter(|n| n.folder_id.is_some()).map(|n| n.count).collect();
    assert_eq!(folders, [1]);
    let nodes: HashMap<String, _> = tree.nodes.into_iter().map(|n| (n.key.clone(), n)).collect();
    let classics = format!("cat:{}", f.classics);
    assert_eq!(nodes[&classics].count, 2, "Classiques compte Club, sa sous-categorie");
    assert_eq!(nodes[&format!("cat:{}", f.club)].parent_key, Some(classics));
    assert_eq!(nodes[&format!("cat:{}", f.current)].count, 1, "le manquant ne compte pas");
    assert!(nodes.contains_key("folders"));
    for key in ["kind:Jingle", "missing", "disabled", "recent"] {
        assert_eq!(nodes[key].count, 1, "{key}");
    }
}

#[tokio::test]
async fn pages_filter_sort_and_count_the_total() {
    let f = Fixture::new().await;
    let by_title = |skip| MediaQueryDto {
        order_by: Some("title".into()),
        skip,
        take: 2,
        ..Default::default()
    };
    let (total, first) = f.page(by_title(0)).await;
    assert_eq!((total, first.len()), (4, 2));
    assert!(first[0].title < first[1].title);
    let (_, second) = f.page(by_title(2)).await;
    assert_eq!(second.len(), 2);
    assert!(second.iter().all(|i| first.iter().all(|j| j.id != i.id)));

    assert_eq!(f.titles(in_category(f.club)).await, ["Mi Chico"]);
    // Un dossier montre aussi ses sous-dossiers, comme son compteur dans l'arbre.
    assert_eq!(f.titles(in_category(f.classics)).await, ["Mi Chico", "Un autre monde"]);
    assert_eq!(f.page(in_category(f.classics)).await.0, 2);
    let family = [
        (1, None),
        (2, Some(1)),
        (3, Some(2)),
        (4, None),
        (5, Some(5)),
        (6, Some(3)),
        (3, Some(6)),
    ];
    assert_eq!(MediaLibraryService::self_and_descendants(1, &family), [1, 2, 3, 6]);
    let jingles = MediaQueryDto {
        kind: Some(ItemKind::Jingle),
        ..Default::default()
    };
    let ids = async |query| f.page(query).await.1.iter().map(|i| i.id).collect::<Vec<_>>();
    assert_eq!(ids(jingles).await, [f.jingle]);
    assert_eq!(ids(filter("missing")).await, [f.missing]);
    assert_eq!(f.titles(filter("disabled")).await, ["Hors diffusion"]);
    assert_eq!(f.page(filter("all")).await.0, 6);
    assert_eq!(ids(text("angele brux")).await, [f.hit], "tous les mots, sans accents");
    assert_eq!(f.page(text("introuvable")).await.0, 0);
}

/// « Des dossiers avec des elements mais aucun resultat » : un element n'a pas forcement la nature de sa categorie (base importee, fichier range a la
/// main) et peut etre hors de sa periode de diffusion. Le poste envoie les criteres du noeud tels quels : la liste doit montrer ce que le compteur
/// annonce.
#[tokio::test]
async fn every_tree_node_lists_exactly_what_it_counts() {
    let f = Fixture::new().await;
    let past = days_ago(90);
    let station = f.shelf.station;
    let spots = f.shelf.category("PUB", ItemKind::Ad).await;
    let campaign = f.shelf.category("ETE", ItemKind::Ad).await;
    let upcoming = f.shelf.category("FETES", ItemKind::Jingle).await;
    let compact = f.shelf.category_in(station, "COMPACTES", ItemKind::Ad, Some(spots)).await;
    for item in [
        f.extra("Spot garage", spots, ItemKind::Ad),
        f.extra("Enchainement pub", spots, ItemKind::Other),
        f.extra("Generique pub", spots, ItemKind::Jingle),
        f.extra("Compacte matin", compact, ItemKind::Other),
        MediaItem {
            start_date: Some(past - TimeDelta::days(7)),
            end_date: Some(past),
            ..f.extra("Spot soldes", campaign, ItemKind::Ad)
        },
        MediaItem {
            end_date: Some(past),
            ..f.extra("Spot plage", campaign, ItemKind::Other)
        },
        MediaItem {
            start_date: Some(DateTime::utc_now() + TimeDelta::days(60)),
            ..f.extra("Jingle reveillon", upcoming, ItemKind::Jingle)
        },
    ] {
        f.shelf.add_item(item).await;
    }

    let mut nodes = f.shelf.library().tree(station).await.unwrap().nodes;
    let count = |id| nodes.iter().find(|n| n.category_id == Some(id)).unwrap().count;
    assert_eq!([count(spots), count(campaign), count(upcoming)], [4, 2, 1]);
    nodes.retain(|n| n.category_id.is_some() || n.folder_id.is_some() || n.filter.is_some() || n.key.starts_with("kind:"));
    assert!(nodes.len() > 10);
    for n in nodes {
        let query = MediaQueryDto {
            kind: n.kind,
            category_id: n.category_id,
            folder_id: n.folder_id,
            filter: n.filter,
            take: 500,
            ..Default::default()
        };
        let (total, items) = f.page(query).await;
        assert_eq!((total, items.len() as i32), (n.count, n.count), "noeud « {} »", n.label);
    }

    // Le type choisi par l'operateur reste un filtre, y compris dans un dossier.
    let others = MediaQueryDto {
        kind: Some(ItemKind::Other),
        ..in_category(spots)
    };
    assert_eq!(f.titles(others).await, ["Compacte matin", "Enchainement pub"]);

    // La recherche d'antenne (GET S/media/search, CLI) s'en tient aux elements diffusables aujourd'hui.
    for category in [campaign, upcoming] {
        let request = MediaSearchRequest {
            station_id: station,
            category_id: Some(category),
            ..Default::default()
        };
        assert!(media_search::run(&mut f.shelf.db().context(), &request).await.unwrap().is_empty());
    }
}

/// Le total ne s'arrete pas a la taille maximale d'une page : le poste charge la liste jusqu'a ce total, et le compteur de l'arbre le dit aussi.
#[tokio::test]
async fn page_total_is_not_capped_at_one_thousand() {
    let f = Fixture::new().await;
    let big = f.shelf.category("GROS", ItemKind::Music).await;
    let mut rows: Vec<MediaItem> = (0..1203).map(|i| f.extra(&format!("Titre {i:04}"), big, ItemKind::Music)).collect();
    let mut db = f.shelf.db().context();
    let mut save = db.save();
    save.add_range(&mut rows);
    save.commit().await.unwrap();

    let library = f.shelf.library();
    let tree = library.tree(f.shelf.station).await.unwrap();
    assert_eq!(tree.nodes.iter().find(|n| n.category_id == Some(big)).unwrap().count, 1203);
    let by_title = |skip, take| MediaQueryDto {
        order_by: Some("title".into()),
        skip,
        take,
        ..in_category(big)
    };
    let (total, first) = f.page(by_title(0, 200)).await;
    assert_eq!((total, first.len()), (1203, 200));
    assert_eq!(f.titles(by_title(1200, 500)).await, ["Titre 1200", "Titre 1201", "Titre 1202"]);
    let request = MediaSearchRequest {
        station_id: f.shelf.station,
        category_id: Some(big),
        take: 10,
        ..Default::default()
    };
    assert_eq!(library.search(&request).await.unwrap().total, 1203);
}

/// La liste ne lit pas la forme d'onde, mais une ligne reste identique a celle de la fiche complete, reperes compris.
#[tokio::test]
async fn page_rows_match_the_full_record_without_reading_the_waveform() {
    let f = Fixture::new().await;
    let id = f
        .shelf
        .add_item(MediaItem {
            album: Some("Album".into()),
            year: Some(2001),
            loudness_lufs: Some(-14.5),
            play_count: 7,
            last_played_at: Some(days_ago(0) - TimeDelta::hours(2)),
            waveform_peaks: Some(vec![1, 2, 3]),
            start_date: Some(days_ago(1)),
            end_date: Some(days_ago(-1)),
            auto_cue_in_ms: Some(100),
            auto_cue_out_ms: Some(29_000),
            intro_end_ms: Some(8_000),
            intro2_ms: Some(4_000),
            intro3_ms: Some(6_000),
            auto_outro_start_ms: Some(25_000),
            auto_segue_ms: Some(28_000),
            auto_fade_in_ms: Some(50),
            fade_out_ms: Some(900),
            replay_gain_db: Some(-2.5),
            auto_hook_in_ms: Some(10_000),
            auto_hook_out_ms: Some(20_000),
            hook_fade_ms: Some(300),
            loop_in_ms: Some(1_000),
            loop_out_ms: Some(2_000),
            anchor_ms: Some(3_000),
            ..f.extra("Reperes complets", f.current, ItemKind::Music)
        })
        .await;
    let expected = MediaItemDto {
        // Une page rend aussi les categories secondaires (contrat 1.33), vides ici.
        secondary_category_ids: Some(Vec::new()),
        ..media_search::to_dto(&f.shelf.read(id).await)
    };
    let (_, rows) = f.page(text("reperes complets")).await;
    assert_eq!(rows, [expected]);
    assert_eq!(rows[0].cues.anchor_ms, Some(3_000));
}

#[tokio::test]
async fn detail_and_history_aggregate_plays() {
    let f = Fixture::new().await;
    let library = f.shelf.library();
    let detail = library.detail(f.hit).await.unwrap().unwrap();
    assert_eq!(detail.category_name.as_deref(), Some("Nouveautés"));
    assert_eq!(detail.folders.len(), 1);
    assert!(detail.folders[0].contains("Sélection"));
    assert_eq!(detail.cues.cue_out_ms, Some(180_000));
    let history = library.history(f.hit, 10).await.unwrap().unwrap();
    assert_eq!((history.play_count, history.last7_days, history.last30_days), (3, 1, 2));
    assert_eq!(history.entries.len(), 3);
    assert!(history.entries.is_sorted_by(|a, b| a.started_at_utc >= b.started_at_utc));
    assert_eq!(history.entries[1].source, "client");
    assert!(library.detail(999_999).await.unwrap().is_none());
}

#[tokio::test]
async fn update_writes_editable_fields_rebuilds_search_text_and_validates() {
    let f = Fixture::new().await;
    let library = f.shelf.library();
    let before = library.detail(f.old).await.unwrap().unwrap();
    let request = MediaUpdateRequest {
        title: "Un autre monde (live)".into(),
        artist: "Téléphone".into(),
        album: Some("Album".into()),
        year: Some(1984),
        genre: Some("Rock".into()),
        label: Some("Virgin".into()),
        author: Some("Aubert".into()),
        composer: Some("Aubert / Bertignac".into()),
        isrc: Some("frz038400123".into()),
        language: Some("fr".into()),
        bpm: Some(128),
        mood: Some("énergique".into()),
        energy: Some(8),
        comment: Some("classique".into()),
        kind: ItemKind::Music,
        category_id: Some(f.club),
        is_enabled: true,
        gain_override_db: Some(-1.5),
        ..Default::default()
    };
    let after = library.update(f.old, &request).await.unwrap();
    assert_eq!(after.title, "Un autre monde (live)");
    assert_eq!((after.category_id, after.category_name.as_deref()), (Some(f.club), Some("Club")));
    assert_eq!(after.isrc.as_deref(), Some("FRZ038400123"));
    assert_eq!(after.gain_override_db, Some(-1.5));
    assert!(after.updated_at > before.updated_at);

    // Masque 168 h (ADR-0028)
    assert_eq!(after.week_mask, None, "aucune restriction");
    let with_mask = async |mask: &str| {
        let request = MediaUpdateRequest {
            week_mask: Some(mask.to_owned()),
            ..request.clone()
        };
        library.update(f.old, &request).await
    };
    let full = "1".repeat(week_masks::LENGTH as usize);
    let mut sunday = full.clone();
    sunday.replace_range(3..4, "0");
    assert_eq!(with_mask(&sunday).await.unwrap().week_mask, Some(sunday));
    assert_eq!(with_mask(&full).await.unwrap().week_mask, None, "tout a 1 = aucune restriction");
    assert!(invalid(with_mask("0101").await).contains("168"));
    invalid(with_mask(&full.replace('1', "0")).await);
    let found = f.page(text("live")).await.1;
    assert_eq!(found.len(), 1, "le texte de recherche est reconstruit");
    assert_eq!(found[0].id, f.old);

    let untitled = MediaUpdateRequest {
        title: " ".into(),
        ..request.clone()
    };
    assert!(invalid(library.update(f.old, &untitled).await).contains("titre"));
    let misplaced = MediaUpdateRequest {
        category_id: Some(99_999),
        ..request.clone()
    };
    assert!(invalid(library.update(f.old, &misplaced).await).contains("Catégorie"));
    let backwards = MediaUpdateRequest {
        start_date: Some(days_ago(0)),
        end_date: Some(days_ago(1)),
        ..request
    };
    assert!(invalid(library.update(f.old, &backwards).await).contains("fin"));
}
