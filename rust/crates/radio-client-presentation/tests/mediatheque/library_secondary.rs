//! Un titre dans plusieurs categories (contrat 1.33) : « Ajouter aussi à… », glisser avec Ctrl, « Retirer de », la marque « aussi ici », la fiche, l'annulation,
//! et rien face a un serveur plus ancien.

use radio_client_core::{Error, media_store::MediaStore};
use radio_client_presentation::{
    library::MediaLibraryScreenViewModel,
    view_models::{KindValue, MediaMoveTarget},
};
use radio_contracts::{DateTime, ItemKind, MediaCategoryMembershipRequest, MediaCategoryMembershipResultDto, MediaPageDto, MediaQueryDto};

use crate::{
    api_server::{ApiServer, ok, served},
    harness::{settle, wait_until},
    library::{Library, Row},
    support::{can, done, find, run},
};

fn target(id: i32, name: &str) -> MediaMoveTarget {
    MediaMoveTarget {
        is_folder: false,
        id,
        name: name.to_owned(),
    }
}

fn row(l: &Library, id: i64) -> Row {
    find(&l.browser.items, |row| row.id() == id)
}

/// Le premier titre de Gold, choisi.
fn gold_title(l: &Library) -> Row {
    l.select_named("Gold");
    let rows = l.first_rows(1);
    l.select_rows(&rows);
    rows[0].clone()
}

/// « Ajouter aussi à… » par le menu, la destination choisie au filtre et Entrée.
fn also_add_with_picker(l: &Library, filter: &str) {
    run(&l.browser.also_add_to_command);
    l.lib.move_picker.get().unwrap().filter.set(filter);
    assert!(l.type_key("Return"));
    wait_until("la fermeture du choix", || !l.lib.is_move_picker_open());
    l.rest();
}

/// F2 sur la ligne choisie.
fn open_with_f2(l: &Library, id: i64) -> std::rc::Rc<radio_client_presentation::view_models::MediaDetailViewModel> {
    l.select_rows(&[row(l, id)]);
    assert!(l.press("F2"));
    l.sheet()
}

fn move_to(l: &Library, row: &Row, target: MediaMoveTarget) {
    let (vm, rows) = (l.browser.clone(), [row.clone()]);
    assert!(done!(vm.move_rows(&rows, &target)));
    l.rest();
}

#[test]
fn also_add_keeps_the_primary_category_and_the_title_shows_in_both_marked_as_also_here() {
    let l = Library::new();
    let id = gold_title(&l).id();
    assert!(l.browser.shows_secondary_gestures());
    assert!(run(&l.browser.also_add_to_command));
    let picker = l.lib.move_picker.get().unwrap();
    assert!(picker.is_also());
    assert!(picker.title().starts_with("Ajouter « ") && picker.title().ends_with("aussi à…"));
    let targets = picker.targets.to_vec();
    assert!(
        targets.iter().all(|target| target.is_category()),
        "un dossier se range deja sans rien remplacer"
    );
    assert!(
        find(&picker.targets, |row| row.target.id == 3).is_current,
        "Gold est deja sa categorie"
    );
    assert_eq!(picker.confirm_label(), "Ajouter aussi");
    picker.filter.set("Nouveautés");
    for part in ["aussi à « Nouveautés »", "catégorie principale", "séparations"] {
        assert!(picker.preview().contains(part), "{}", picker.preview());
    }
    assert!(l.type_key("Return"));
    wait_until("la fermeture du choix", || !l.lib.is_move_picker_open());
    l.rest();

    assert_eq!(l.detail(id).unwrap().category_id, Some(3), "le titre n'est pas deplace");
    assert_eq!(l.secondary_of(id), [1]);
    assert!(l.notice().contains("ajouté aussi à « Nouveautés »") && l.notice().contains("catégorie principale"));
    let in_gold = row(&l, id);
    assert!(!in_gold.is_secondary_here(), "dans Gold, c'est sa categorie principale");
    assert!(in_gold.show_secondary_count());
    assert_eq!(in_gold.secondary_count_text(), "+1");
    assert!(in_gold.category_hint().contains("aussi dans : Nouveautés"));
    let node = l.node("Nouveautés");
    assert!(node.count_text().ends_with("+ 1"));
    assert!(node.secondary_count_hint().unwrap().contains("aussi dans cette catégorie"));

    l.select_named("Nouveautés");
    let there = row(&l, id);
    assert!(there.is_secondary_here());
    assert_eq!(there.category_name(), "Gold", "la colonne dit ou il est range");
}

#[test]
fn remove_from_this_category_takes_out_only_the_lines_marked_also_here() {
    let l = Library::new();
    let id = gold_title(&l).id();
    also_add_with_picker(&l, "Nouveautés");
    l.select_named("Nouveautés");
    let also = row(&l, id);
    let own = find(&l.browser.items, |row| !row.is_secondary_here());
    assert!(l.browser.shows_remove_from_category());
    assert_eq!(l.browser.remove_from_category_label(), "Retirer de « Nouveautés »");

    l.select_rows(std::slice::from_ref(&own));
    let remove = &l.browser.remove_from_category_command;
    assert!(!can(remove), "une ligne rangee ici se deplace, elle ne se retire pas");
    l.select_rows(&[also, own.clone()]);
    let calls = l.store.secondary_calls();
    assert!(run(remove));
    l.rest();

    assert_eq!(l.store.secondary_calls(), calls + 1);
    assert!(l.secondary_of(id).is_empty());
    assert_eq!(l.detail(id).unwrap().category_id, Some(3));
    assert_eq!(
        l.detail(own.id()).unwrap().category_id,
        Some(1),
        "la ligne rangee ici n'a pas bouge"
    );
    assert!(!l.has_row(id) && l.has_row(own.id()));
    for part in [
        "retiré de « Nouveautés »",
        "reste dans sa catégorie principale",
        "1 élément rangé ici n'a pas bougé",
    ] {
        assert!(l.notice().contains(part), "{}", l.notice());
    }
}

#[test]
fn a_drag_with_ctrl_adds_the_category_instead_of_replacing_it() {
    let l = Library::new();
    l.select_named("Gold");
    let rows = l.first_rows(2);
    let ids: Vec<i64> = rows.iter().map(|row| row.id()).collect();
    l.select_rows(&rows);
    let (moves, adds) = (l.store.move_calls(), l.store.secondary_calls());

    let news = l.node("Nouveautés");
    assert!(l.lib.preview_drop_on_node(&rows, Some(&news), DateTime::utc_now(), true));
    assert!(l.lib.drop_hint.get().contains("aussi à « Nouveautés »"));
    assert!(l.drop_with(&rows, &news, true));

    assert_eq!(l.store.move_calls(), moves, "rien n'est deplace");
    assert_eq!(l.store.secondary_calls(), adds + 1, "un geste, un appel");
    for id in &ids {
        assert_eq!(l.detail(*id).unwrap().category_id, Some(3));
        assert_eq!(l.secondary_of(*id), [1]);
        assert!(l.has_row(*id), "les lignes restent dans Gold");
    }
    let hint = l.lib.default_drop_hint();
    assert!(hint.contains(MediaLibraryScreenViewModel::also_modifier_text()) && hint.contains("elle s'ajoute"));

    // Ctrl+Z defait l'ajout, comme un deplacement.
    assert_eq!(l.browser.undo_label(), "Annuler l'ajout à « Nouveautés »");
    assert!(l.press("Ctrl+Z"));
    l.rest();
    assert!(ids.iter().all(|id| l.secondary_of(*id).is_empty()));
    assert!(l.status().contains("Ajout annulé"));
    assert_eq!(l.store.move_calls(), moves);
}

#[test]
fn the_sheet_lists_the_categories_and_saving_it_keeps_the_secondary_ones() {
    let l = Library::new();
    let id = gold_title(&l).id();
    also_add_with_picker(&l, "Nouveautés");
    let sheet = open_with_f2(&l, id);
    assert!(sheet.has_secondary_categories());
    assert_eq!(sheet.secondary_categories_text(), "Aussi dans : Nouveautés");
    assert_eq!(sheet.categories_text(), "Gold (principale), Nouveautés");
    assert!(sheet.summary_text().contains("Gold (+ Nouveautés)"));
    let tags = sheet.secondary_tags.to_vec();
    assert_eq!(tags.iter().map(|tag| tag.name.as_str()).collect::<Vec<_>>(), ["Nouveautés"]);

    sheet.comment.set("Version radio");
    assert!(sheet.is_dirty());
    assert!(l.type_key("Ctrl+S"));
    wait_until("l'enregistrement", || !sheet.is_dirty() && !sheet.is_busy.get());
    assert_eq!(l.secondary_of(id), [1], "la fiche n'efface jamais les categories secondaires");
    assert_eq!(sheet.secondary_categories_text(), "Aussi dans : Nouveautés");
}

/// Un titre devenu jingle ne reste pas dans une categorie de musique : une source de musique le tirerait.
#[test]
fn moving_a_title_into_sound_effects_drops_its_music_secondary_categories_and_says_so() {
    let l = Library::new();
    let id = gold_title(&l).id();
    l.also_in(id, 1);
    l.select_named("Gold");
    move_to(&l, &row(&l, id), target(12, "Impacts"));
    assert_eq!(l.detail(id).unwrap().kind, ItemKind::Jingle);
    assert!(l.secondary_of(id).is_empty());
    assert!(l.notice().contains("1 catégorie secondaire retirée") && l.notice().contains("nature"));
}

#[test]
fn undoing_an_add_removes_only_what_this_gesture_added() {
    let l = Library::new();
    l.select_named("Gold");
    let rows = l.first_rows(2);
    // Deja la, ajoute par un autre poste.
    l.also_in(rows[0].id(), 1);
    let (vm, news) = (l.browser.clone(), target(1, "Nouveautés"));
    let added = rows.clone();
    assert!(done!(vm.also_add_rows(&added, &news)));
    l.rest();
    assert_eq!(l.secondary_of(rows[1].id()), [1]);
    assert!(run(&l.browser.undo_last_command));
    l.rest();
    assert_eq!(
        l.secondary_of(rows[0].id()),
        [1],
        "il y etait avant ce geste : l'annulation n'y touche pas"
    );
    assert!(l.secondary_of(rows[1].id()).is_empty());
}

#[test]
fn saving_a_sheet_that_changes_the_nature_says_which_secondary_categories_were_dropped() {
    let l = Library::new();
    let id = gold_title(&l).id();
    l.also_in(id, 1);
    let sheet = open_with_f2(&l, id);
    assert!(sheet.has_secondary_categories());
    sheet.kind.set(KindValue(ItemKind::Jingle));
    assert!(run(&sheet.save_command));
    assert!(!sheet.has_secondary_categories());
    let status = sheet.status.get();
    assert!(status.contains("Plus dans : Nouveautés") && status.contains("nature"), "{status}");
}

#[test]
fn undoing_a_move_into_sound_effects_drops_the_sound_effect_secondary_added_meanwhile_and_says_so() {
    let l = Library::new();
    let title = gold_title(&l);
    move_to(&l, &title, target(12, "Impacts"));
    // Un autre poste : Foule, des jingles.
    l.also_in(title.id(), 13);
    assert!(run(&l.browser.undo_last_command));
    l.rest();
    assert_eq!(l.detail(title.id()).unwrap().kind, ItemKind::Music);
    assert!(
        l.secondary_of(title.id()).is_empty(),
        "redevenu musique, il ne reste pas dans les jingles"
    );
    assert!(l.status().contains("1 catégorie secondaire retirée"));
}

#[test]
fn facing_an_older_server_nothing_is_offered_and_a_ctrl_drag_never_moves() {
    let l = Library::with_store(|store| store.configure(|options| options.knows_secondary_categories = false));
    let title = gold_title(&l);
    assert!(!l.browser.shows_secondary_gestures());
    assert!(!l.browser.shows_remove_from_category());
    assert!(!can(&l.browser.also_add_to_command));
    let query = l.browser.build_query(0, 200);
    assert!(
        !query.include_secondary,
        "un serveur plus ancien ne connait que la categorie principale"
    );
    assert!(!l.lib.default_drop_hint().contains("s'ajoute)"));

    let (moves, rows, news) = (l.store.move_calls(), [title.clone()], l.node("Nouveautés"));
    assert!(!l.lib.preview_drop_on_node(&rows, Some(&news), DateTime::utc_now(), true));
    assert!(l.lib.drop_hint.get().contains("trop ancien"));
    assert!(!l.drop_with(&rows, &news, true));
    assert_eq!(l.store.move_calls(), moves, "Ctrl enfonce ne deplace jamais a la place");
    assert_eq!(l.detail(title.id()).unwrap().category_id, Some(3));
    settle();
    assert!(l.status().contains("trop ancien"));
}

#[test]
fn the_api_store_asks_for_secondary_categories_only_from_a_1_35_server() {
    let request = |remove: bool| MediaCategoryMembershipRequest {
        ids: vec![1],
        category_id: 2,
        remove,
    };
    let old = ApiServer::new("1.30", |_| None);
    let store = old.store();
    assert!(!store.has_secondary_categories());
    let refused = served(async move { store.set_secondary_category(&request(false)).await }).unwrap_err();
    assert!(matches!(refused, Error::NotSupported(_)));
    assert!(refused.to_string().contains("trop ancien") && refused.to_string().contains("1.33"));
    assert!(
        old.requests().is_empty(),
        "rien n'est envoye a un serveur qui ne connait pas la route"
    );

    let recent = ApiServer::new("1.33", |ask| {
        if ask.method == "POST" && ask.path.ends_with("/media/categories") {
            ok(&MediaCategoryMembershipResultDto {
                changed: 1,
                ..MediaCategoryMembershipResultDto::default()
            })
        } else if ask.method == "GET" && ask.path.contains("/media/page") {
            ok(&MediaPageDto::default())
        } else {
            None
        }
    });
    let store = recent.store();
    assert!(store.has_secondary_categories());
    let last = || recent.requests().pop().unwrap();
    let asked = store.clone();
    let result = served(async move { asked.set_secondary_category(&request(true)).await }).unwrap();
    assert_eq!(result.changed, 1);
    assert!(last().body.contains("\"remove\":true") && last().body.contains("\"categoryId\":2"));
    let page = |include_secondary: bool| {
        let query = MediaQueryDto {
            category_id: Some(2),
            include_secondary,
            ..MediaQueryDto::default()
        };
        let store = store.clone();
        served(async move { store.page(&query).await }).unwrap();
        last().path
    };
    let path = page(true);
    assert!(path.contains("category=2") && path.contains("secondary=true"), "{path}");
    assert!(!page(false).contains("secondary"));
}
