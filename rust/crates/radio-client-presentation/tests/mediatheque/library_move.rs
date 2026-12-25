//! Ranger la mediatheque comme dans l'Explorateur : une longue liste triee, un filtre d'arbre, le glisser vers l'arbre, « Déplacer vers… » (F6), les
//! dossiers virtuels, Ctrl+Z, et ce que voient un animateur ou un serveur trop ancien.

use std::{rc::Rc, sync::Arc};

use async_trait::async_trait;
use radio_client_core::{Error, Result, api::api_media_store::ApiMediaStore, media_store::MediaStore};
use radio_client_presentation::{
    services::{category_order, demo_media_store::DemoMediaStore},
    view_models::{
        MediaMoveTarget,
        media_browser_view_model::{DROP_HOVER_DELAY, TREE_FILTER_MINIMUM},
    },
};
use radio_contracts::{
    CategoryDto, DateTime, ItemKind, MediaDetailDto, MediaHistoryDto, MediaItemDto, MediaMoveRequest, MediaMoveResultDto, MediaPageDto,
    MediaQueryDto, MediaTreeDto, MediaTreeNodeDto, MediaUpdateRequest, UserRole, media_move_rules,
};

use crate::{
    api_server::{ApiServer, refusal, served},
    harness::wait_until,
    library::Library,
    support::{browser, can, category, done, find, item, rest, run, tree_node},
};

/// Une station migree : 128 categories en familles numerotees, en noms libres, des depots et des poubelles mis a part, de la casse et des accents melanges,
/// beaucoup de vides.
fn add_long_catalog(demo: &DemoMediaStore) {
    use ItemKind::{Ad, Command, Jingle, Music, Other, Stream, Sweeper, Voicetrack};
    const BLUE: &str = "#4A90E2";
    const AMBER: &str = "#E8A33D";
    const RED: &str = "#EF4444";
    const GREEN: &str = "#10B981";
    const GREY: &str = "#9CA3AF";
    let next = std::cell::Cell::new(100);
    let add = |name: &str, parent: Option<i32>, kind: ItemKind, items: usize, color: &str| {
        let id = next.replace(next.get() + 1);
        demo.add_category(category(id, &format!("C{id}"), name, kind, Some(color), parent), items);
        id
    };
    let family = |names: &[&str], parent: i32, kind: ItemKind, items: usize, color: &str| {
        for name in names {
            add(name, Some(parent), kind, items, color);
        }
    };
    let music = add("1 Musique longue", None, Music, 0, BLUE);
    for (name, items) in [
        ("1 Nouvelles", 3),
        ("2 Succès", 4),
        ("3 Courants", 3),
        ("4 Récurrents", 5),
        ("5 Classiques", 6),
        ("6 Danse", 4),
        ("10 Reprises", 2),
        ("Classiques à part", 2),
        ("Z Ajouts", 0),
        ("Z Hors diffusion", 3),
    ] {
        add(name, Some(music), Music, items, BLUE);
    }
    let nested = add("Z Sélections", Some(music), Music, 1, BLUE);
    family(&["été", "Fête", "groupe A", "groupe b", "Nouveau dossier"], nested, Music, 1, BLUE);
    let club = add("1-1 Musique de club", None, Music, 0, BLUE);
    let clubs = [
        "Afro",
        "Basse",
        "Club",
        "Disco",
        "Dur",
        "House",
        "Mélodique",
        "Techno",
        "Trance",
        "z Trance sortie",
    ];
    family(&clubs, club, Music, 2, BLUE);
    let imaging = add("2 Habillage de la station", None, Jingle, 0, AMBER);
    family(
        &["1 Jingles", "2 Voix d'habillage", "Rampes", "Tops horaires"],
        imaging,
        Jingle,
        2,
        AMBER,
    );
    add(">Corbeille", Some(imaging), Jingle, 3, AMBER);
    add("Sweepers vides", Some(imaging), Sweeper, 0, AMBER);
    let imaging_club = add("2-2 Habillage de club", None, Jingle, 0, AMBER);
    family(&["Jingles", "Liners", "Rampes", "Sweepers"], imaging_club, Jingle, 1, AMBER);
    add("3 Chroniques", None, Other, 2, GREY);
    let ads = add("4 Pub", None, Ad, 0, RED);
    family(
        &["Compactes", "Écrans", "Promo", "Spot 09/03 au 20/03", "Spot 10/03 au 23/03"],
        ads,
        Ad,
        2,
        RED,
    );
    add(">Corbeille", Some(ads), Ad, 2, RED);
    add("5 Voix intemporelles", None, Voicetrack, 0, GREEN);
    let voices = add("6 Voix", None, Voicetrack, 0, GREEN);
    for name in ["_Dépôt Ada", "_Dépôt Bob", "_Dépôt Cléo", "Non classées"] {
        add(name, Some(voices), Voicetrack, if name == "_Dépôt Bob" { 2 } else { 0 }, GREEN);
    }
    let guests = add("7 Invités", None, Other, 0, GREY);
    family(&["_Dépôt Dan", "_Dépôt Eva"], guests, Other, 0, GREY);
    let sounds = add("8 Bruitages", None, Other, 0, GREY);
    let noises = "alarme|Ambiance|ambiance de rue|animaux|applaudissements|bébé|cloche|corps|cris|discours|eau|Éclats|feu|foule|horreur|instrument|ménage|\
                  moteur|musique|orage|ordinateur|pluie|quiz|rire|route|sirène|train|transition|vent|voiture";
    for name in noises.split('|') {
        add(name, Some(sounds), Other, usize::from(name != "cris"), GREY);
    }
    add("9 Émissions", None, Music, 0, BLUE);
    add("10 Archives", None, Music, 2, BLUE);
    add("Flux", None, Stream, 0, GREY);
    add("_Rediffusions", None, Other, 2, GREY);
    add("_Scripts", None, Command, 0, GREY);
    let extra = add("Catégories de fin", None, Music, 0, BLUE);
    while next.get() < 228 {
        add(&format!("Sous-catégorie {}", next.get() - 100), Some(extra), Music, 0, BLUE);
    }
}

fn long() -> Library {
    Library::with_store(add_long_catalog)
}

fn index_of(names: &[String], wanted: &str) -> usize {
    names
        .iter()
        .position(|name| name == wanted)
        .unwrap_or_else(|| panic!("{wanted} : absent"))
}

fn category_of(l: &Library, id: i64) -> Option<i32> {
    l.detail(id).unwrap().category_id
}

// ------------------------------------------------------------------ le tri, sur une longue liste

#[test]
fn a_long_list_reads_numbers_first_then_names_then_what_is_set_aside_and_every_list_follows() {
    let l = long();
    let nodes: Vec<_> = l.browser.nodes.to_vec().into_iter().filter(|node| node.is_category()).collect();
    assert!(
        nodes.len() > 128,
        "une longue liste : les categories de demonstration et 128 de plus"
    );
    assert!(l.browser.show_tree_filter.get());

    let shown = l.browser.visible_nodes.to_vec();
    let roots: Vec<String> = shown
        .iter()
        .filter(|node| node.is_category() && node.parent().is_none_or(|parent| !parent.is_category()))
        .map(|node| node.display_label().to_owned())
        .collect();
    let is_numbered = |name: &String| name.starts_with(|first: char| first.is_ascii_digit());
    let numbered: Vec<String> = roots.iter().take_while(|name| is_numbered(name)).cloned().collect();
    crate::support::assert_in_order(
        &numbered,
        &[
            "1 Musique longue",
            "1-1 Musique de club",
            "2 Habillage de la station",
            "2-2 Habillage de club",
            "3 Chroniques",
            "4 Pub",
            "6 Voix",
            "8 Bruitages",
            "10 Archives",
        ],
    );
    let aside: Vec<_> = roots.iter().skip_while(|name| !name.starts_with('_')).collect();
    assert!(
        aside.iter().all(|name| name.starts_with('_')),
        "ce qu'un signe met a part vient apres tout le reste"
    );
    assert!(aside.iter().any(|name| *name == "_Rediffusions"));
    assert!(
        index_of(&roots, "Bruitages") > index_of(&roots, "10 Archives"),
        "les noms viennent apres les numeros"
    );
    let children = |label: &str| -> Vec<String> {
        let children = l.node(label).children();
        children.iter().map(|child| child.display_label().to_owned()).collect()
    };
    assert_eq!(
        children("1 Musique longue"),
        [
            "1 Nouvelles",
            "2 Succès",
            "3 Courants",
            "4 Récurrents",
            "5 Classiques",
            "6 Danse",
            "10 Reprises",
            "Classiques à part",
            "Z Ajouts",
            "Z Hors diffusion",
            "Z Sélections"
        ]
    );
    assert_eq!(children("2 Habillage de la station").last().unwrap(), ">Corbeille");

    // Un ordre seulement : les listes de choix de la bande AJOUTS et de la fiche suivent l'arbre.
    let offered = l.browser.imports.categories.to_vec();
    let tree: Vec<i32> = nodes.iter().map(|node| node.dto().category_id.unwrap()).collect();
    assert_eq!(offered.iter().map(|category| category.id).collect::<Vec<_>>(), tree);
    let all: Vec<CategoryDto> = offered.iter().map(|category| (***category).clone()).collect();
    let first = all.iter().find(|category| category.name == "1 Nouvelles").unwrap();
    assert_eq!(category_order::path(first, &all), "1 Musique longue › 1 Nouvelles");
}

#[test]
fn a_small_station_has_no_filter_field() {
    let store = TinyStore::new(
        vec![
            tree_node("all", None, "Tout", 0),
            tree_node("categories", None, "Catégories", 0),
            MediaTreeNodeDto {
                category_id: Some(1),
                ..tree_node("cat:1", Some("categories"), "A · Musique", 0)
            },
        ],
        Vec::new(),
        None,
    );
    let vm = browser(store, |options| options.can_edit = true);
    done!(vm.initialize());
    rest(&vm);
    let targets = vm.nodes.to_vec().iter().filter(|node| node.is_move_target()).count();
    assert!(targets < TREE_FILTER_MINIMUM);
    assert!(!vm.show_tree_filter.get(), "quelques dossiers se lisent d'un coup d'oeil");
}

// ------------------------------------------------------------------ le filtre

#[test]
fn the_filter_finds_a_folder_with_its_parents_even_empty_and_comes_back_clean() {
    let l = long();
    let vm = &l.browser;
    l.lib.focus_in_tree_filter.set(true);
    vm.tree_filter.set("ECLATS");
    assert_eq!(vm.tree_filter_summary.get(), "1 dossier");
    assert!(
        l.is_shown("8 Bruitages") && l.is_shown("Éclats"),
        "accents et casse ignores, avec son parent pour le situer"
    );
    assert!(!l.node("Éclats").is_dimmed.get());
    assert!(l.node("8 Bruitages").is_dimmed.get(), "le parent ne fait que situer");

    vm.tree_filter.set("cris");
    assert!(
        l.is_shown("cris"),
        "on cherche ce nom-la : le dire absent parce qu'il est vide serait faux"
    );
    assert_eq!(l.node("cris").count.get(), 0);

    vm.tree_filter.set("bruit moteur");
    assert_eq!(
        vm.tree_filter_summary.get(),
        "1 dossier",
        "les mots se cherchent dans tout le chemin"
    );

    vm.tree_filter.set("n'existe pas");
    assert_eq!(vm.tree_filter_summary.get(), "Aucun dossier pour « n'existe pas »");

    // Entrée : le premier trouve devient courant, la liste le montre, le focus passe aux resultats.
    let focused = Rc::new(std::cell::Cell::new(false));
    let seen = focused.clone();
    std::mem::forget(l.lib.focus_results_requested.subscribe(move |()| seen.set(true)));
    vm.tree_filter.set("Danse");
    assert!(l.type_key("Return"));
    l.rest();
    assert_eq!(vm.selected_node.get().unwrap().display_label(), "6 Danse");
    assert!(!vm.items.is_empty());
    assert!(focused.get());

    // Échap dans le filtre : il s'efface, l'arbre revient comme il etait (rien n'a ete deplie pour de bon).
    assert!(l.type_key("Escape"));
    assert_eq!(vm.tree_filter.get(), "");
    assert_eq!(vm.tree_filter_summary.get(), "");
    assert!(l.is_shown("6 Danse"), "le dossier courant reste visible");
    assert!(!l.node("Éclats").is_expandable.get());
    assert!(l.node("8 Bruitages").is_expandable.get(), "les chevrons reviennent");
    assert!(!l.is_shown("Éclats"), "8 Bruitages est de nouveau replie");
}

// ------------------------------------------------------------------ les dossiers vides

#[test]
fn empty_categories_keep_their_toggle_keep_their_place_and_show_up_as_drop_targets_during_a_drag() {
    let l = long();
    let vm = &l.browser;
    vm.set_expanded(&l.node("1 Musique longue"), true);
    assert!(vm.show_empty_categories.get(), "montrees par defaut depuis le 2026-11-07");
    let shown = l.shown();
    assert_eq!(
        index_of(&shown, "Z Ajouts"),
        index_of(&shown, "Classiques à part") + 1,
        "un dossier vide reste a sa place : la liste ne saute pas"
    );
    assert!(l.node("Z Ajouts").is_dimmed.get(), "il s'efface sans disparaitre");
    assert!(!l.node("1 Nouvelles").is_dimmed.get());
    vm.show_empty_categories.set(false);
    assert!(!l.is_shown("Z Ajouts"), "decochee : masquee");
    assert!(!l.is_shown("5 Voix intemporelles"));

    l.lib.is_dragging_rows.set(true);
    assert!(l.is_shown("Z Ajouts"), "pendant un glisser, une categorie vide est une cible");
    assert!(l.lib.drop_hint.get().contains("Le fichier ne bouge pas"));
    l.lib.is_dragging_rows.set(false);
    assert!(!l.is_shown("Z Ajouts"), "le geste fini, la bascule redit ce qu'elle disait");
}

// ------------------------------------------------------------------ deposer sur l'arbre

#[test]
fn rows_dropped_on_a_category_change_category_and_ctrl_z_puts_them_back() {
    let l = Library::new();
    l.select_named("Gold");
    let rows = l.first_rows(3);
    let ids: Vec<i64> = rows.iter().map(|row| row.id()).collect();
    let path = rows[0].file_path().to_owned();
    l.select_rows(&rows);
    let calls = l.store.move_calls();

    assert!(l.drop_on(&rows, &l.node("Nouveautés")));
    assert_eq!(
        l.store.move_calls(),
        calls + 1,
        "un geste, un appel, quel que soit le nombre de lignes"
    );
    assert!(ids.iter().all(|id| category_of(&l, *id) == Some(1)));
    assert_eq!(
        l.detail(ids[0]).unwrap().file_path,
        path,
        "c'est un classement : le fichier ne bouge pas"
    );
    assert!(!ids.iter().any(|id| l.has_row(*id)), "les lignes quittent la liste de Gold");
    for part in [
        "3 éléments déplacés vers « Nouveautés »",
        "prochaine génération",
        "déjà générées",
        "playlist",
    ] {
        assert!(l.notice().contains(part), "{}", l.notice());
    }

    assert!(l.press("Ctrl+Z"));
    l.rest();
    assert!(ids.iter().all(|id| category_of(&l, *id) == Some(3)));
    assert!(ids.iter().all(|id| l.has_row(*id)), "Ctrl+Z les remet dans la liste");
    assert!(l.status().contains("annulé"));
    assert!(!l.browser.has_move_notice());
}

#[test]
fn dropping_on_the_category_they_are_already_in_is_refused_with_a_sentence() {
    let l = Library::new();
    l.select_named("Gold");
    let lib = &l.lib;
    let rows = [find(&l.browser.items, |row| row.dto().category_id == Some(3))];
    let now = DateTime::utc_now();
    let preview = |label: &str| lib.preview_drop_on_node(&rows, Some(&l.node(label)), now, false);
    lib.is_dragging_rows.set(true);
    assert!(!preview("Gold"));
    assert_eq!(lib.drop_hint.get(), "Déjà dans « Gold ».");
    let all = find(&l.browser.nodes, |node| node.key() == "all");
    assert!(
        !lib.preview_drop_on_node(&rows, Some(&all), now, false),
        "Tout n'est pas une destination"
    );
    assert!(preview("Club"));
    let hint = lib.drop_hint.get();
    assert!(hint.contains("vers « Club »") && hint.contains("déjà générées"));
    lib.is_dragging_rows.set(false);
    let calls = l.store.move_calls();
    assert!(!l.drop_on(&rows, &l.node("Gold")));
    assert_eq!(l.store.move_calls(), calls);
}

#[test]
fn a_folded_family_opens_when_a_drag_hovers_it_and_only_after_a_moment() {
    let l = Library::new();
    let vm = &l.browser;
    let family = l.node("Bruitages");
    assert!(!family.is_expanded.get());
    let start = DateTime::utc(2026, 1, 1, 12, 0, 0);
    vm.set_rows_drag_active(true);
    vm.drop_hover(Some(&family), start);
    vm.drop_hover(Some(&family), start.add_ms(100));
    assert!(!family.is_expanded.get(), "un passage ne deplie rien");
    let delay = DROP_HOVER_DELAY.ticks() / 10_000;
    vm.drop_hover(Some(&family), start.add_ms(delay));
    assert!(family.is_expanded.get());
    assert!(l.is_shown("Ambiances"), "sinon on n'atteint pas ses sous-categories");

    vm.drop_hover(Some(&l.node("Gold")), start);
    vm.drop_hover(Some(&family), start.add_ms(5_000));
    vm.set_rows_drag_active(false);
}

/// La part du modele : ce que la vue emporte quand on appuie sur une ligne de la selection.
#[test]
fn dragging_a_row_of_a_selection_takes_the_whole_selection() {
    let l = Library::new();
    let rows = l.first_rows(4);
    l.select_rows(&rows[..3]);
    assert_eq!(l.lib.drag_rows(&rows[1]).len(), 3);
    assert_eq!(l.lib.drag_rows(&rows[3]), [rows[3].clone()], "hors de la selection : elle seule");
}

// ------------------------------------------------------------------ « Déplacer vers… »

#[test]
fn f6_lists_every_destination_filters_at_the_keyboard_and_moves_on_enter() {
    let l = long();
    l.select_named("Gold");
    let row = l.browser.items.get(0).unwrap();
    l.select_rows(std::slice::from_ref(&row));

    assert!(l.press("F6"));
    let picker = l.lib.move_picker.get().expect("F6 ouvre le choix");
    assert!(picker.title().starts_with("Déplacer « "));
    find(&picker.targets, |target| target.label == "Z Ajouts");
    find(&picker.targets, |target| target.is_folder() && target.label == "Sélection semaine");
    let destinations = l.browser.nodes.to_vec().iter().filter(|node| node.is_move_target()).count();
    assert_eq!(picker.targets.len(), destinations);
    assert!(find(&picker.targets, |target| target.target.id == 3 && !target.is_folder()).is_current);
    assert!(!picker.can_confirm(), "rien de choisi d'avance sans filtre");

    picker.filter.set("habillage liners");
    let labels: Vec<_> = picker.targets.to_vec().iter().map(|target| target.label.clone()).collect();
    assert_eq!(labels, ["2-2 Habillage de club › Liners"]);
    assert!(
        picker.selected.get().is_some(),
        "le filtre prepare la premiere destination pour Entrée"
    );
    assert!(picker.preview().contains("vers « Liners »") && picker.preview().contains("déjà générées"));

    picker.filter.set("bruit");
    let first = picker.selected.get().unwrap();
    assert!(l.type_key("Down"));
    assert!(
        !Rc::ptr_eq(&picker.selected.get().unwrap(), &first),
        "↓ change de destination sans quitter le filtre"
    );
    assert!(l.type_key("Up"));
    assert!(Rc::ptr_eq(&picker.selected.get().unwrap(), &first));

    picker.filter.set("Récurrents");
    assert!(l.type_key("Return"));
    wait_until("la fermeture du choix", || !l.lib.is_move_picker_open());
    l.rest();
    assert!(l.browser.selected_item.get().is_some(), "une ligne voisine devient courante");
    assert_eq!(l.detail(row.id()).unwrap().category_name.as_deref(), Some("4 Récurrents"));
    assert!(l.notice().contains("vers « 4 Récurrents »"));

    assert!(l.press("F6"));
    assert!(l.lib.is_move_picker_open());
    assert!(l.type_key("Escape"));
    assert!(!l.lib.is_move_picker_open(), "Échap ferme sans rien deplacer");
}

#[test]
fn many_items_ask_first_and_cancelling_writes_nothing() {
    let many = usize::try_from(media_move_rules::CONFIRM_THRESHOLD).unwrap();
    let l = Library::with_store(|store| {
        store.add_category(category(50, "LOT", "Lot à ranger", ItemKind::Music, None, None), many);
    });
    l.select_named("Lot à ranger");
    let rows = l.browser.items.to_vec();
    assert_eq!(rows.len(), many);
    let drop = |confirm: bool| -> String {
        let (lib, moved, gold) = (l.lib.clone(), rows.clone(), l.node("Gold"));
        let over = Rc::new(std::cell::Cell::new(false));
        let ended = over.clone();
        radio_client_presentation::abstractions::start(async move {
            lib.drop_on_node(&moved, &gold, false).await;
            ended.set(true);
        });
        let question = l.post.answer(confirm);
        wait_until("la fin du depot", || over.get());
        l.rest();
        question
    };

    drop(false);
    assert_eq!(category_of(&l, rows[0].id()), Some(50), "Annuler : rien n'est ecrit");
    assert!(!l.browser.has_move_notice());

    let question = drop(true);
    assert!(
        question.contains(&format!("{many} éléments")) && question.contains("« Gold »"),
        "{question}"
    );
    assert_eq!(category_of(&l, rows[0].id()), Some(3));
}

// ------------------------------------------------------------------ dossiers virtuels

#[test]
fn a_folder_receives_from_a_category_and_takes_away_when_moved_between_folders() {
    const WEEK: &str = "Sélection semaine";
    const SUMMER: &str = "Été 2026";
    let l = Library::new();
    let count = |label: &str| l.folder(label).count.get();
    l.select_named("Gold");
    let rows = l.first_rows(2);
    l.select_rows(&rows);
    let before = count(WEEK);

    assert!(l.drop_on(&rows, &l.folder(WEEK)));
    assert_eq!(count(WEEK), before + 2);
    assert!(
        rows.iter().all(|row| l.has_row(row.id())),
        "depuis une categorie : on ajoute, les lignes restent ou elles sont"
    );
    assert_eq!(category_of(&l, rows[0].id()), Some(3), "un dossier ne change pas la categorie");
    assert!(l.notice().contains("2 éléments ajoutés au dossier « Sélection semaine »"));

    // Depuis ce dossier : vers un autre, ils le quittent ; vers une categorie, ils y restent.
    l.select(&l.folder(WEEK));
    assert!(l.browser.shows_folder());
    assert!(rows.iter().all(|row| l.has_row(row.id())));
    let moved = [find(&l.browser.items, |row| row.id() == rows[0].id())];
    let id = moved[0].id();
    l.select_rows(&moved);
    let summer = count(SUMMER);
    let week = l.folder(WEEK);
    assert!(
        !l.lib.preview_drop_on_node(&moved, Some(&week), DateTime::utc_now(), false),
        "deja dedans"
    );
    assert!(l.drop_on(&moved, &l.folder(SUMMER)));
    assert_eq!(count(SUMMER), summer + 1);
    assert_eq!(count(WEEK), before + 1);
    assert!(!l.has_row(id), "il a quitte ce dossier");
    assert!(l.notice().contains("vers le dossier « Été 2026 »"));

    // Ctrl+Z remet les deux appartenances.
    assert!(l.press("Ctrl+Z"));
    l.rest();
    assert_eq!(count(SUMMER), summer);
    assert_eq!(count(WEEK), before + 2);
    assert!(l.has_row(id));

    // Retirer du dossier : la ligne en sort et reste en mediatheque.
    l.select_rows(&[find(&l.browser.items, |row| row.id() == id)]);
    assert_eq!(l.browser.take_out_of_folder_label(), "Retirer du dossier « Sélection semaine »");
    assert!(run(&l.browser.take_out_of_folder_command));
    l.rest();
    assert!(!l.has_row(id));
    assert!(l.detail(id).is_some());
    assert!(l.notice().contains("retiré du dossier") && l.notice().contains("reste en médiathèque"));
}

#[test]
fn a_folder_is_created_from_the_screen_or_from_the_picker_and_deleted_with_a_confirmation() {
    let l = Library::new();
    let lib = &l.lib;
    run(&lib.new_folder_command);
    assert!(lib.is_folder_prompt_open.get());
    assert!(!can(&lib.create_folder_command), "un nom d'abord");
    lib.folder_name.set("Sélection semaine");
    assert!(l.type_key("Return"));
    wait_until("la reponse", || !lib.create_folder_command.is_running());
    l.rest();
    assert!(lib.is_folder_prompt_open.get(), "le nom est pris : la saisie reste ouverte");
    assert!(l.status().contains("existe déjà"));
    lib.folder_name.set("10 à écouter");
    assert!(l.type_key("Return"));
    wait_until("la fermeture", || !lib.is_folder_prompt_open.get());
    l.rest();
    let nodes = l.browser.nodes.to_vec();
    let folders: Vec<_> = nodes
        .iter()
        .filter(|node| node.is_folder())
        .map(|node| node.display_label())
        .collect();
    assert_eq!(folders, ["10 à écouter", "Été 2026", "Sélection semaine"]);

    l.select_rows(&l.first_rows(1));
    run(&l.browser.move_to_command);
    let picker = lib.move_picker.get().unwrap();
    run(&lib.new_folder_command);
    lib.folder_name.set("Depuis le choix");
    assert!(run(&lib.create_folder_command));
    l.rest();
    assert_eq!(
        picker.selected.get().unwrap().target.name,
        "Depuis le choix",
        "le dossier cree est la destination"
    );
    assert!(picker.can_confirm());
    assert_eq!(picker.confirm_label(), "Ajouter au dossier");
    assert!(run(&picker.confirm_command));
    l.rest();
    assert_eq!(l.folder("Depuis le choix").count.get(), 1);

    l.select(&l.folder("Depuis le choix"));
    assert_eq!(l.browser.delete_folder_label(), "Supprimer le dossier « Depuis le choix »…");
    l.run_answering(&l.browser.delete_folder_command, true);
    assert!(!l.has_node("Depuis le choix"));
    assert_eq!(l.browser.selected_node.get().unwrap().key(), "all");
}

// ------------------------------------------------------------------ roles et serveur

#[test]
fn a_host_sees_no_way_to_move_and_is_told_why() {
    let l = Library::of_role(UserRole::Host);
    let rows = l.first_rows(1);
    l.select_rows(&rows);
    assert!(!l.browser.can_move());
    assert!(!can(&l.browser.move_to_command));
    l.press("F6");
    assert!(!l.lib.is_move_picker_open());
    assert!(!can(&l.lib.new_folder_command));
    l.lib.is_dragging_rows.set(true);
    assert!(!l.lib.preview_drop_on_node(&rows, Some(&l.node("Club")), DateTime::utc_now(), false));
    let hint = l.lib.drop_hint.get();
    assert!(hint.contains("classer la médiathèque") && !hint.contains("programmateur"), "{hint}");
    l.lib.is_dragging_rows.set(false);
}

#[test]
fn a_server_older_than_1_19_gets_a_written_message_not_a_failure() {
    // Route inconnue : 404 sans corps.
    let server = ApiServer::new("1.18", |_| None);
    let store = server.store();
    assert!(store.can_move_media(), "le role suffit : c'est le serveur qui ne sait pas");
    let request = || MediaMoveRequest {
        ids: vec![1],
        category_id: Some(2),
        ..MediaMoveRequest::default()
    };
    let ask = |request: MediaMoveRequest| {
        let store = store.clone();
        served(async move { store.move_media(&request).await }).unwrap_err()
    };
    let refused = ask(request());
    assert!(matches!(refused, Error::NotSupported(_)));
    let said = refused.to_string();
    assert!(said.contains("trop ancien") && said.contains("1.19") && said.contains("mettez-le à jour"));
    let folders = store.clone();
    let refused = served(async move { folders.create_folder("X", None).await }).unwrap_err();
    assert!(matches!(refused, Error::NotSupported(_)));

    // La phrase arrive a l'ecran : la liste ne bouge pas, rien n'est annule a tort.
    let nodes = vec![MediaTreeNodeDto {
        filter: Some("live".to_owned()),
        ..tree_node("all", None, "Tout", 1)
    }];
    let vm = browser(
        TinyStore::new(nodes, vec![item(1, "Artiste", "Titre", 1, Some(2))], Some(store.clone())),
        |options| {
            options.can_edit = true;
            options.can_classify = true;
        },
    );
    done!(vm.initialize());
    rest(&vm);
    let rows = vm.items.to_vec();
    assert_eq!(rows.len(), 1);
    let target = MediaMoveTarget {
        is_folder: false,
        id: 1,
        name: "Musique".to_owned(),
    };
    assert!(!done!(vm.move_rows(&rows, &target)));
    assert!(vm.has_error.get());
    assert!(vm.status.get().contains("trop ancien") && vm.status.get().contains("Rien n'a changé"));
    assert!(!vm.has_move_notice());
    assert!(!can(&vm.undo_last_command));

    // Une erreur du serveur garde son message : ce n'est pas une route absente.
    *server.respond.lock().unwrap() = Box::new(|_| refusal(404, "station inconnue", "RADIO"));
    let said = ask(request());
    assert!(said.api().is_some() && said.to_string().contains("station inconnue"), "{said}");
}

/// Un arbre et des lignes fixes ; les deplacements vont au vrai magasin de l'API.
struct TinyStore {
    nodes: Vec<MediaTreeNodeDto>,
    items: Vec<MediaItemDto>,
    api: Option<Arc<ApiMediaStore>>,
}

impl TinyStore {
    fn new(nodes: Vec<MediaTreeNodeDto>, items: Vec<MediaItemDto>, api: Option<Arc<ApiMediaStore>>) -> Arc<Self> {
        Arc::new(Self { nodes, items, api })
    }
}

#[async_trait]
impl MediaStore for TinyStore {
    fn can_move_media(&self) -> bool {
        self.api.is_some()
    }

    async fn move_media(&self, request: &MediaMoveRequest) -> Result<MediaMoveResultDto> {
        self.api.as_ref().unwrap().move_media(request).await
    }

    async fn tree(&self) -> Result<MediaTreeDto> {
        Ok(MediaTreeDto {
            station_id: 1,
            nodes: self.nodes.clone(),
            ..MediaTreeDto::default()
        })
    }

    async fn page(&self, _query: &MediaQueryDto) -> Result<MediaPageDto> {
        Ok(MediaPageDto {
            total: self.items.len().try_into().unwrap(),
            items: self.items.clone(),
            ..MediaPageDto::default()
        })
    }

    async fn detail(&self, _media_item_id: i64) -> Result<Option<MediaDetailDto>> {
        Ok(None)
    }

    async fn history(&self, _media_item_id: i64, _take: i32) -> Result<Option<MediaHistoryDto>> {
        Ok(None)
    }

    async fn update(&self, _media_item_id: i64, _request: &MediaUpdateRequest) -> Result<MediaDetailDto> {
        Err(Error::NotSupported("lecture seule".to_owned()))
    }

    async fn categories(&self) -> Result<Vec<CategoryDto>> {
        Ok(vec![
            category(1, "A", "Musique", ItemKind::Music, None, None),
            category(2, "B", "Gold", ItemKind::Music, None, None),
        ])
    }
}
