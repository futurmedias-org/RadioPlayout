//! Ce que la mediatheque partage avec le reste du poste : synchronisation entre postes, volet du LOG, volume de pre-ecoute.

use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use radio_client_presentation::{
    library::MediaLibraryScreenViewModel,
    programming::ProgrammingScreenViewModel,
    services::MediaBrowserSettings,
    session::{ServerLinks, SessionIdentity, SessionStores, StationSession},
    shell::{ScreenModules, ScreenSite},
    view_models::CategoryTreePickerViewModel,
};
use radio_contracts::{ItemKind, sync_domains};
use radio_ui::{
    model::{Dispatcher, ToValue},
    value::Value,
};

use crate::{
    harness::{DemoPost, PostOptions, settle, wait_until},
    library::{KEY, Library},
    support::*,
};

/// La session du poste, avec cette mediatheque.
fn session_with(site: &ScreenSite, media: Arc<ListStore>) -> Rc<StationSession> {
    let demo = &site.session;
    let stores = SessionStores {
        cues: demo.cues.clone(),
        media,
        log: demo.log.clone(),
        voice_tracks: demo.voice_tracks.clone(),
        airchecks: demo.airchecks.clone(),
    };
    let identity = SessionIdentity {
        is_demo: false,
        station_id: 1,
        station_code: "DEMO".to_owned(),
        user_name: "prog".to_owned(),
        access: demo.access(),
        api_base: None,
    };
    StationSession::new(demo.main.clone(), demo.cartwall.clone(), stores, identity, ServerLinks::default())
}

/// Un message « sync » relit en silence l'arbre et la liste, sans perdre le noeud, la recherche ni la ligne ; un ecran ferme attend sa prochaine ouverture.
#[test]
fn a_categories_sync_reloads_the_library_tree_and_results_without_losing_the_node_the_search_or_the_selection() {
    let categories = vec![
        category(1, "GOLD", "Gold", ItemKind::Music, Some("#D97706"), None),
        category(2, "CURRENT", "Nouveautés", ItemKind::Music, Some("#3B82F6"), None),
    ];
    let items = (1..=30).map(|i| {
        item(
            i,
            &format!("Artiste {i:02}"),
            &format!("Titre {i:02}"),
            180,
            Some(if i % 2 == 0 { 1 } else { 2 }),
        )
    });
    let store = ListStore::new(categories, items.collect());
    let opened = Rc::new(RefCell::new(None));
    let screens = ScreenModules::default().with(KEY, {
        let (store, opened) = (store.clone(), opened.clone());
        move |site| {
            let session = session_with(site, store.clone());
            opened.replace(Some(session.clone()));
            let settings = MediaBrowserSettings::load(site.data_dir.join("media-browser.json"));
            let site = ScreenSite {
                session,
                clock: site.clock.clone(),
                dialogs: site.dialogs.clone(),
                files: site.files.clone(),
                clipboard: site.clipboard.clone(),
                folders: site.folders.clone(),
                data_dir: site.data_dir.clone(),
                config: site.config.clone(),
                shell: site.shell.clone(),
            };
            MediaLibraryScreenViewModel::new(&site, Rc::new(settings))
        }
    });
    let post = DemoPost::open(PostOptions {
        screens,
        ..PostOptions::default()
    });
    let session = opened.take().unwrap();
    let lib: Rc<MediaLibraryScreenViewModel> = post.shell.screen(KEY).unwrap();
    let browser = &lib.browser;
    post.shell.navigate(KEY);
    wait_until("la premiere lecture", || !browser.nodes.is_empty() && !browser.is_busy.get());

    // L'operateur : la categorie Gold, une recherche, une ligne choisie.
    browser.selected_node.set(node(browser, "cat:1"));
    post.tick_until("la categorie", || browser.items.len() == 15 && !browser.is_busy.get());
    browser.search_text.set("Artiste 1".to_owned());
    post.tick_until("la recherche", || {
        sorted_ids(browser) == [10, 12, 14, 16, 18] && !browser.is_busy.get()
    });
    let gold = browser.selected_node.get().unwrap();
    let chosen = row(browser, 14);
    browser.selected_item.set(chosen.clone());
    let untouched = row(browser, 12);
    let visible_before = browser.visible_nodes.len();

    // Ailleurs : une categorie creee dans l'administration, un titre ajoute a Gold, un titre de Gold renomme.
    store
        .categories()
        .push(category(3, "ETE", "Été 2026", ItemKind::Music, Some("#10B981"), None));
    store.items().push(item(31, "Artiste 1 bis", "Nouveau titre", 180, Some(1)));
    store.items().push(item(32, "Autre", "Pour l'été", 180, Some(3)));
    store.items()[15].title = "Titre 16 (radio edit)".to_owned();
    session.sync.notify([sync_domains::CATEGORIES]);
    let has_node = |key: &str| browser.nodes.to_vec().iter().any(|node| node.key() == key);
    post.tick_until("la relecture", || has_node("cat:3") && sorted_ids(browser).contains(&31));

    assert_eq!(browser.visible_nodes.len(), visible_before + 1);
    assert!(
        Rc::ptr_eq(&browser.selected_node.get().unwrap(), &gold),
        "le noeud courant reste le meme"
    );
    assert_eq!(browser.search_text.get(), "Artiste 1");
    assert_eq!(sorted_ids(browser), [10, 12, 14, 16, 18, 31]);
    assert!(
        Rc::ptr_eq(&browser.selected_item.get().unwrap(), &chosen),
        "la ligne choisie est gardee"
    );
    assert!(Rc::ptr_eq(&row(browser, 12), &untouched), "une ligne inchangee garde son instance");
    assert_eq!(
        row(browser, 16).title(),
        "Titre 16 (radio edit)",
        "une ligne changee ailleurs est relue"
    );
    assert!(!browser.is_busy.get());

    // Ecran ferme : aucune requete maintenant ; a la prochaine ouverture, la mediatheque se relit.
    post.shell.navigate("antenne");
    let pages = store.queries().len();
    store.categories().push(category(4, "HIVER", "Hiver", ItemKind::Music, None, None));
    session.sync.notify([sync_domains::CATEGORIES, sync_domains::MEDIA]);
    for _ in 0..10 {
        post.tick(1);
        settle();
    }
    assert_eq!(store.queries().len(), pages, "un ecran ferme ne lit rien");
    assert!(!has_node("cat:4"));
    post.shell.navigate(KEY);
    post.tick_until("la relecture a l'ouverture", || has_node("cat:4"));
    assert!(Rc::ptr_eq(&browser.selected_node.get().unwrap(), &gold));
    post.close();
}

/// Double-clic et F2 dans le volet Médiathèque du LOG ouvrent la fiche dans l'ecran Médiathèque et n'inserent rien ; Entrée garde l'insertion.
#[test]
fn a_sheet_asked_in_the_log_media_pane_opens_in_the_library_and_inserts_nothing() {
    let post = DemoPost::open(PostOptions {
        screens: crate::library::screens().with("programmation", ProgrammingScreenViewModel::new),
        ..PostOptions::default()
    });
    let programming: Rc<ProgrammingScreenViewModel> = post.shell.screen("programmation").unwrap();
    let lib: Rc<MediaLibraryScreenViewModel> = post.shell.screen(KEY).unwrap();
    post.shell.navigate("programmation");
    post.tick_until("le journal", || !programming.log.entries.is_empty());
    programming.log.is_media_open.set(true);
    let media = programming.log_page.media.clone().unwrap();
    post.tick_until("le volet", || media.items.len() > 2 && !media.is_busy.get());
    let present: Vec<_> = media.items.to_vec().into_iter().filter(|row| !row.is_missing()).take(2).collect();
    let (lines, playlist) = (programming.log.entries.len(), post.main().playlist.len());

    // Double-clic : la fiche est celle de la ligne visee, pas de la selection d'avant.
    media.selected_item.set(present[0].clone());
    media.open_row_detail_command.execute(&present[1].to_value());
    post.tick_until("la fiche", || lib.sheet.get().is_some_and(|sheet| sheet.is_loaded.get()));
    assert_eq!(post.shell.current_screen().unwrap().base().key, KEY);
    assert_eq!(lib.sheet.get().unwrap().media_item_id, present[1].id());

    // F2 : celle de la ligne choisie.
    post.shell.navigate("programmation");
    media.open_detail_command.execute(&Value::Null);
    post.tick_until("l'autre fiche", || {
        lib.sheet.get().is_some_and(|sheet| sheet.media_item_id == present[0].id())
    });
    assert_eq!(post.shell.current_screen().unwrap().base().key, KEY);
    assert_eq!(
        (programming.log.entries.len(), post.main().playlist.len()),
        (lines, playlist),
        "rien ne s'insere"
    );
    assert!(!media.is_pfl_playing(), "la pre-ecoute reste a Ctrl+P");

    // Les deux ecrans se connaissent sans se retenir.
    let gone = (Rc::downgrade(&lib), Rc::downgrade(&programming), Rc::downgrade(&media));
    post.close();
    drop((post, lib, programming, media, present));
    wait_until("les deux ecrans", || {
        Dispatcher::advance(Duration::from_secs(60));
        gone.0.strong_count() + gone.1.strong_count() + gone.2.strong_count() == 0
    });
}

/// La grille ouvre la fiche de la ligne double-cliquee, quelle que soit la selection, sans rien inserer.
#[test]
fn double_click_on_a_search_result_opens_its_sheet_and_inserts_nothing() {
    let l = Library::new();
    let rows = l.first_rows(2);
    l.browser.selected_item.set(rows[1].clone());
    let playlist = l.post.main().playlist.len();
    l.browser.open_row_detail_command.execute(&rows[0].to_value());
    l.rest();
    assert_eq!(l.sheet().media_item_id, rows[0].id());
    assert_eq!(l.post.main().playlist.len(), playlist);
    assert!(!l.browser.is_pfl_playing());
}

#[test]
fn clicking_the_added_header_sorts_by_date_added() {
    let l = Library::new();
    l.browser.sort_command.execute(&Value::text("added"));
    l.rest();
    assert_eq!(l.browser.sort_key.get(), "added");
}

#[test]
fn the_pfl_volume_is_the_one_of_the_antenna_screen() {
    let l = Library::new();
    let (here, antenna) = (
        l.browser.pfl_volume.clone().unwrap(),
        l.post.shell.antenne.pfl_volume.clone().unwrap(),
    );
    assert!(Rc::ptr_eq(&here, &antenna));
}

/// Le choix d'une categorie, ouvert puis abandonne par un editeur, ne laisse rien.
#[test]
fn a_dropped_category_picker_is_freed_with_its_rows() {
    let picker = CategoryTreePickerViewModel::new();
    picker.set_categories(&[
        category(1, "GOLD", "Gold", ItemKind::Music, None, None),
        category(2, "CLUB", "Club", ItemKind::Music, None, Some(1)),
    ]);
    picker.open();
    picker.search.set("club".to_owned());
    settle();
    let rows: Vec<_> = picker.rows.to_vec().iter().map(Rc::downgrade).collect();
    assert!(!rows.is_empty());
    let gone = Rc::downgrade(&picker);
    drop(picker);
    settle();
    assert!(gone.upgrade().is_none() && rows.iter().all(|row| row.upgrade().is_none()));
}
