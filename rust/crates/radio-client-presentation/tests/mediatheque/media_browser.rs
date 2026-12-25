//! Navigateur de mediatheque et fiche : recherche temporisee, chargement complet, tri local, filtres rapides, selection multiple, PFL, insertion, edition,
//! preferences.

use std::{cell::Cell, cell::RefCell, collections::HashMap, rc::Rc, sync::Arc, sync::atomic::Ordering};

use radio_client_core::media_store::MediaStore;
use radio_client_presentation::{
    services::{ManualUiClock, MediaBrowserPreferences, MediaBrowserSettings, MediaColumnLayout, category_order, wording::find_banned},
    view_models::{
        MediaBrowserViewModel, MediaNodeViewModel, MediaRowViewModel,
        media_browser_view_model::{BULK_PAGE_SIZE, PAGE_SIZE, RowPlace, find_new_category, flatten},
    },
};
use radio_contracts::{CuePointsDto, DateTime, ItemKind, MediaDetailDto, MediaItemDto, MediaTreeNodeDto, week_masks};

use crate::{
    harness::{RecordingClipboard, Scratch},
    support::*,
};

struct Bench<S> {
    vm: Rc<MediaBrowserViewModel>,
    store: Arc<S>,
    target: Rc<RecordingTarget>,
    pfl: Rc<FakePfl>,
    clock: Rc<ManualUiClock>,
}

fn bench_with<S: MediaStore + 'static>(store: Arc<S>, auto_load_limit: Option<i32>) -> Bench<S> {
    let (target, pfl, clock) = (
        Rc::new(RecordingTarget::default()),
        Rc::new(FakePfl::default()),
        ManualUiClock::new(),
    );
    let mut options = radio_client_presentation::view_models::MediaBrowserOptions::new(store.clone(), clock.clone());
    options.target = Some(target.clone());
    options.pfl = Some(pfl.clone());
    options.can_edit = true;
    let vm = MediaBrowserViewModel::new(options);
    if let Some(limit) = auto_load_limit {
        vm.auto_load_limit.set(limit);
    }
    done!(vm.initialize());
    rest(&vm);
    Bench {
        vm,
        store,
        target,
        pfl,
        clock,
    }
}

fn demo() -> Bench<RecordingStore> {
    bench_with(RecordingStore::new(), None)
}

fn controlled() -> Bench<ListStore> {
    bench_with(controlled_store(true), None)
}

fn hits() -> Bench<ListStore> {
    bench_with(hits_store(), None)
}

fn folded(names: Vec<String>) -> Vec<String> {
    names.iter().map(|name| category_order::fold(name)).collect()
}

#[track_caller]
fn sort(vm: &MediaBrowserViewModel, key: &str) {
    assert!(run_with(&vm.sort_command, key));
    rest(vm);
}

fn count_changes(vm: &MediaBrowserViewModel) -> Rc<Cell<u32>> {
    let changes = Rc::new(Cell::new(0));
    let seen = changes.clone();
    std::mem::forget(vm.preferences_changed.subscribe(move |()| seen.set(seen.get() + 1)));
    changes
}

#[test]
fn a_failed_read_says_the_library_does_not_answer_until_it_reads_again() {
    let store = FlakyStore::new(true);
    let vm = browser(store.clone(), |options| options.can_edit = true);
    assert!(vm.load_failed.get(), "la liste le dit en grand, avec Réessayer");
    assert!(vm.has_error.get());
    assert_eq!(vm.status.get(), "Médiathèque : connexion refusée");
    store.fail.store(false, Ordering::SeqCst);
    assert!(run(&vm.refresh_command));
    rest(&vm);
    assert!(!vm.load_failed.get());
    assert!(!vm.has_error.get());
    assert!(!vm.items.is_empty());
}

#[test]
fn tree_is_flattened_with_levels_and_every_page_is_loaded_automatically() {
    let Bench { vm, store, .. } = demo();
    assert_eq!(node(&vm, "all").level(), 0);
    assert_eq!(
        node(&vm, "cat:3").level(),
        0,
        "les dossiers de premier niveau passent a la racine, sans l'enveloppe « Catégories »"
    );
    assert_eq!(node(&vm, "cat:4").level(), 1, "Club est sous Gold");
    let keys: Vec<_> = vm.nodes.to_vec().iter().map(|node| node.key().to_owned()).collect();
    assert_in_order(&keys, &["categories", "cat:3", "cat:4"]);
    assert_eq!(node(&vm, "cat:4").parent(), Some(node(&vm, "cat:3")));
    assert_eq!(node(&vm, "cat:3").parent(), None);
    let shown = visible(&vm);
    assert!(
        !shown.iter().any(|key| key == "categories"),
        "l'enveloppe ne gaspille pas un niveau"
    );
    assert!(shown.iter().any(|key| key == "cat:3"));
    assert!(!shown.iter().any(|key| key == "cat:4"), "tout est replie au depart");
    assert!(node(&vm, "cat:3").is_expandable.get(), "Gold a un sous-dossier : chevron");
    assert!(!node(&vm, "cat:3").is_group(), "un dossier n'est pas un titre de groupe");
    assert!(node(&vm, "all").is_group());
    assert_eq!(vm.selected_node.get().unwrap().key(), "all");
    assert!(!vm.items.is_empty());
    assert_eq!(
        vm.items.len() as i32,
        vm.total.get(),
        "le complement est charge automatiquement (pages de 10 dans le magasin de test)"
    );
    assert!(vm.is_complete());
    assert!(!vm.has_more());
    // « Tout » choisi lance deja une recherche, que celle de l'ouverture remplace : comme le C# face a un vrai serveur. Selon le moment, le magasin ne la voit pas.
    let queries = store.queries();
    let opening = queries.iter().rposition(|query| query.skip == 0).unwrap();
    assert!(opening <= 1, "une seule recherche remplacee");
    let queries = &queries[opening..];
    assert_eq!(queries.len() as i32, (vm.total.get() + 9) / 10);
    assert_eq!(queries[0].take, PAGE_SIZE, "la premiere page est courte pour s'afficher vite");
    assert_eq!(queries[1].take, BULK_PAGE_SIZE);
    assert_eq!(queries[1].skip, 10);
}

#[test]
fn nothing_is_summarized_before_the_first_page() {
    let store = RecordingStore::new();
    let options = radio_client_presentation::view_models::MediaBrowserOptions::new(store, ManualUiClock::new());
    let vm = MediaBrowserViewModel::new(options);
    assert_eq!((vm.summary_text(), vm.total_duration_text()), (String::new(), String::new()));
    done!(vm.initialize());
    rest(&vm);
    assert!(vm.summary_text().contains(" · tri : "), "{}", vm.summary_text());
}

#[test]
fn summary_gives_the_exact_count_the_total_duration_and_the_sort() {
    let Bench { vm, .. } = demo();
    let total: i64 = vm.items.to_vec().iter().map(|row| row.duration.ticks()).sum();
    let minutes = total / 10_000_000 / 60;
    assert!(minutes >= 60, "la demonstration dure plus d'une heure");
    assert_eq!(vm.total_duration_text(), format!("{} h {:02} min", minutes / 60, minutes % 60));
    assert_eq!(vm.count_text(), format!("{} éléments", vm.total.get()));
    assert_eq!(
        vm.summary_text(),
        format!("{} · {} · tri : artiste ↑", vm.count_text(), vm.total_duration_text())
    );
}

#[test]
fn above_the_auto_load_limit_only_the_first_page_comes_and_load_more_appends() {
    let Bench { vm, store, .. } = bench_with(RecordingStore::new(), Some(15));
    assert!(vm.total.get() > 15);
    assert_eq!(vm.items.len(), 10);
    assert!(!vm.is_complete());
    assert!(vm.has_more());
    assert_eq!(vm.count_text(), format!("10 chargés sur {}", vm.total.get()));
    assert!(vm.summary_text().starts_with("10 chargés sur"));
    let queries = store.queries().len();
    assert!(run(&vm.load_more_command));
    rest(&vm);
    assert_eq!(vm.items.len(), 20);
    assert_eq!(store.queries().len(), queries + 1);
    assert_eq!(store.queries().last().unwrap().skip, 10);
}

#[test]
fn search_waits_200_ms_of_typing_pause_then_queries_once() {
    let Bench { vm, store, clock, .. } = demo();
    let before = store.queries().len();
    for text in ["ang", "angè", "angèle"] {
        vm.search_text.set(text);
    }
    advance(&clock, 4);
    rest(&vm);
    assert_eq!(store.queries().len(), before, "160 ms : la frappe est en cours");
    advance(&clock, 1);
    rest(&vm);
    let queries = store.queries();
    assert_eq!(queries.len(), before + 1, "200 ms : une seule requete, et tout tient dans une page");
    assert_eq!(queries.last().unwrap().text.as_deref(), Some("angèle"));
    assert!(!vm.items.is_empty());
    assert!(artists(&vm).iter().all(|artist| artist.contains("Angèle")));
    advance(&clock, 10);
    rest(&vm);
    assert_eq!(store.queries().len(), before + 1, "la temporisation ne se rearme pas toute seule");
}

#[test]
fn escape_clears_the_search_first_and_requeries_at_once() {
    let Bench { vm, store, clock, .. } = demo();
    let all = vm.total.get();
    vm.search_text.set("angèle");
    advance(&clock, 6);
    rest(&vm);
    assert!(vm.total.get() < all);
    let queries = store.queries().len();
    assert!(vm.handle_escape(), "la recherche est effacee en premier");
    assert_eq!(vm.search_text.get(), "");
    rest(&vm);
    assert!(store.queries().len() > queries, "sans attendre la temporisation");
    assert_eq!(vm.total.get(), all);
    assert!(!vm.handle_escape(), "plus rien a effacer : la fenetre peut se fermer");
}

#[test]
fn sorting_is_local_once_everything_is_loaded_and_covers_every_column() {
    let Bench { vm, store, .. } = demo();
    select(&vm, "kind:Music");
    assert_eq!(store.queries().last().unwrap().kind, Some(ItemKind::Music));
    let queries = store.queries().len();
    let changes = count_changes(&vm);
    let order_by = || vm.build_query(0, 200).order_by;

    sort(&vm, "title");
    assert_eq!(store.queries().len(), queries, "tout est charge : le tri est local, sans requete");
    assert_eq!(order_by().as_deref(), Some("title"));
    assert!(folded(titles(&vm)).is_sorted());
    sort(&vm, "title");
    assert!(vm.sort_descending.get());
    assert!(folded(titles(&vm)).iter().rev().is_sorted());
    assert_eq!(vm.sort_label(), "titre ↓");

    sort(&vm, "category");
    let rows = || vm.items.to_vec();
    assert!(folded(rows().iter().map(|row| row.category_name().to_owned()).collect()).is_sorted());
    assert_eq!(
        order_by().as_deref(),
        Some("artist"),
        "le serveur ne connait pas ce tri : la requete garde un tri sur"
    );
    sort(&vm, "playcount");
    sort(&vm, "playcount");
    assert!(rows().iter().rev().is_sorted_by_key(|row| row.play_count()));
    sort(&vm, "duration");
    assert!(rows().is_sorted_by_key(|row| row.duration));
    sort(&vm, "year");
    assert!(rows().is_sorted_by_key(|row| row.year().unwrap_or(0)));
    assert!(vm.summary_text().ends_with("tri : année ↑"));
    assert_eq!(changes.get(), 7, "chaque tri est memorise");
    assert_eq!(store.queries().len(), queries);
}

#[test]
fn sorting_before_the_load_is_complete_requeries_when_the_server_knows_the_key() {
    let Bench { vm, store, .. } = bench_with(RecordingStore::new(), Some(15));
    sort(&vm, "title");
    let last = store.queries().pop().unwrap();
    assert_eq!(last.order_by.as_deref(), Some("title"));
    assert!(!last.descending);
    assert!(folded(titles(&vm)).is_sorted());
    let queries = store.queries().len();
    sort(&vm, "playcount");
    assert_eq!(
        store.queries().len(),
        queries,
        "cle inconnue du serveur : tri local des lignes chargees"
    );
    assert!(vm.items.to_vec().is_sorted_by_key(|row| row.play_count()));
}

#[test]
fn quick_filters_change_the_query_or_filter_the_loaded_rows() {
    let Bench { vm, store, .. } = controlled();
    assert_eq!(vm.items.len(), 5, "les fichiers manquants ne sont pas dans « Tout »");
    let count = |key| vm.quick_filter(key).unwrap().count.get();
    let new = vm.quick_filter("new").unwrap();
    assert!(new.is_available.get());
    assert_eq!(
        count("new"),
        Some(2),
        "compteur de la categorie Nouveautés dans l'arbre (manquant exclu)"
    );
    assert_eq!(count("missing"), Some(1));
    assert_eq!(
        count("neverplayed"),
        Some(2),
        "sur les lignes chargees : 2 et 5 (4 est manquant, donc absent)"
    );
    assert_eq!(count("unanalyzed"), Some(1));

    toggle_filter(&vm, "new");
    assert_eq!(vm.active_quick_filter.get(), Some("new"));
    assert_eq!(vm.build_query(0, 200).category_id, Some(1));
    assert_eq!(sorted_ids(&vm), [2, 5]);

    toggle_filter(&vm, "missing");
    assert!(!new.is_selected.get(), "un seul filtre rapide a la fois");
    let query = vm.build_query(0, 200);
    assert_eq!((query.filter.as_deref(), query.category_id), (Some("missing"), None));
    assert_eq!(ids(&vm), [4]);
    assert!(row(&vm, 4).is_missing());

    toggle_filter(&vm, "missing");
    assert_eq!(vm.active_quick_filter.get(), None, "un second clic retire le filtre");
    assert_eq!(vm.items.len(), 5);

    let queries = store.queries().len();
    toggle_filter(&vm, "neverplayed");
    assert_eq!(store.queries().len(), queries, "filtre local : aucune requete");
    assert_eq!(sorted_ids(&vm), [2, 5]);
    assert_eq!(vm.count_text(), "2 sur 5 éléments");
    toggle_filter(&vm, "unanalyzed");
    assert_eq!(ids(&vm), [2]);
    assert!(!row(&vm, 2).is_analyzed());
    assert!(row(&vm, 2).status_hint.contains("Sonie non mesurée"));
    assert_eq!(store.queries().len(), queries);
}

#[test]
fn the_new_releases_filter_disappears_without_a_matching_category() {
    let Bench { vm, .. } = bench_with(controlled_store(false), None);
    assert!(!vm.quick_filter("new").unwrap().is_available.get());
    let named = |id, code, name, parent| category(id, code, name, ItemKind::Music, None, parent);
    assert_eq!(
        find_new_category(&[named(7, "CURRENT", "Nouveautés", None)]),
        Some(7),
        "le nom suffit, accents compris"
    );
    let both = [
        named(8, "NOUVEAUTE_CLUB", "Club", Some(9)),
        named(9, "NOUVEAUTE", "Nouveautés", None),
    ];
    assert_eq!(find_new_category(&both), Some(9), "la categorie racine gagne");
    assert_eq!(find_new_category(&[]), None);
}

#[test]
fn rows_carry_the_category_colour_and_the_written_states() {
    let Bench { vm, .. } = controlled();
    assert_eq!(row(&vm, 1).category_color().as_deref(), Some("#D97706"));
    assert_eq!(row(&vm, 1).category_name(), "Gold");
    assert_eq!(
        row(&vm, 6).category_color(),
        None,
        "sans categorie : la couleur du type prend le relais"
    );
    assert!(row(&vm, 2).status_hint.contains("Sonie non mesurée"));
    assert_eq!(row(&vm, 1).status_hint, "");
    assert_eq!(row(&vm, 1).intro_text, "0:09");
    select(&vm, "everything");
    assert!(row(&vm, 4).status_hint.contains("manquant"));
}

#[test]
fn multi_selection_inserts_in_display_order_and_skips_missing_files() {
    let Bench { vm, target, .. } = controlled();
    select(&vm, "everything");
    let rows: Vec<_> = vm.items.to_vec().into_iter().filter(|row| [1, 4, 5].contains(&row.id())).collect();
    vm.selected_item.set(rows[0].clone());
    vm.set_selected_rows(&[rows[2].clone(), rows[0].clone(), rows[1].clone()]);
    assert_eq!(vm.selection_count(), 3);
    assert!(vm.has_multi_selection());
    assert!(vm.selection_text().starts_with("3 sélectionnés · "));
    let selected: Vec<_> = vm.selected_rows().iter().map(|row| row.id()).collect();
    assert_eq!(selected, [1, 4, 5], "l'ordre affiche est retabli");

    assert!(run(&vm.insert_next_command));
    assert_eq!(
        target.inserted.take(),
        [(5, false), (1, false)],
        "en suivant : du dernier au premier pour garder l'ordre, le manquant est ignore"
    );
    assert!(!vm.has_error.get());
    assert!(vm.status.get().contains("2 éléments ajoutés en suivant"));
    assert!(vm.status.get().contains("1 fichier manquant ignoré"));

    assert!(run(&vm.insert_end_command));
    assert_eq!(target.inserted.take(), [(1, true), (5, true)]);
    assert!(vm.status.get().contains("2 éléments ajoutés en fin"));

    target.refusal.replace(Some("l'antenne est tenue par le studio B".to_owned()));
    assert!(run(&vm.insert_end_command));
    assert_eq!(target.inserted.take().len(), 1, "on s'arrete au premier refus");
    assert!(vm.has_error.get());

    vm.set_selected_rows(&[rows[1].clone()]);
    vm.selected_item.set(rows[1].clone());
    assert!(!can(&vm.insert_next_command), "seul un fichier manquant est selectionne");
}

#[test]
fn copy_path_uses_the_clipboard_writer_and_reports() {
    let Bench { vm, .. } = controlled();
    vm.selected_item.set(vm.items.get(0));
    assert!(!can(&vm.copy_path_command), "pas d'ecriture presse-papiers fournie");
    let clipboard = Rc::new(RecordingClipboard::default());
    let vm = browser(controlled_store(true), |options| options.clipboard = Some(clipboard.clone()));
    rest(&vm);
    let rows = vm.items.to_vec();
    vm.selected_item.set(rows[0].clone());
    assert!(run(&vm.copy_path_command));
    assert_eq!(clipboard.0.borrow().as_deref(), Some(rows[0].file_path()));
    assert!(vm.status.get().starts_with("Chemin copié : "));
    vm.set_selected_rows(&rows[..2]);
    assert!(run(&vm.copy_path_command));
    let lines: Vec<_> = clipboard.0.borrow().as_deref().unwrap().lines().map(str::to_owned).collect();
    assert_eq!(lines, [rows[0].file_path(), rows[1].file_path()]);
    assert_eq!(vm.status.get(), "2 chemins copiés");
}

#[test]
fn cue_editor_and_detail_are_requested_for_the_selected_row() {
    let Bench { vm, .. } = controlled();
    let asked: Rc<RefCell<Vec<(&str, i64)>>> = Rc::default();
    let (cue, detail) = (asked.clone(), asked.clone());
    let _cue = vm.cue_editor_requested.subscribe(move |id| cue.borrow_mut().push(("cue", *id)));
    let _detail = vm.detail_requested.subscribe(move |id| detail.borrow_mut().push(("fiche", *id)));
    assert!(!can(&vm.open_cue_editor_command));
    assert!(!can(&vm.open_detail_command));
    vm.selected_item.set(row(&vm, 3));
    assert!(run(&vm.open_cue_editor_command));
    assert!(run(&vm.open_detail_command));
    assert_eq!(asked.take(), [("cue", 3), ("fiche", 3)]);
    select(&vm, "everything");
    vm.selected_item.set(row(&vm, 4));
    assert!(!can(&vm.open_cue_editor_command), "pas d'editeur de cue sur un fichier manquant");
    assert!(can(&vm.open_detail_command), "la fiche, si : c'est la qu'on repare");
}

#[test]
fn double_click_pfl_switches_rows_and_the_row_shows_the_indicator() {
    let Bench { vm, pfl, clock, .. } = controlled();
    let (a, b) = (row(&vm, 1), row(&vm, 3));
    assert!(run_with(&vm.pfl_row_command, a.clone()));
    assert!(a.is_auditioning.get());
    assert!(vm.is_pfl_playing());
    assert_eq!(vm.pfl_title.get().as_deref(), Some(a.title()));
    assert!(vm.status.get().contains("Pré-écoute"));
    assert!(
        vm.status.get().contains("Ctrl+P"),
        "la pré-écoute est Ctrl+P comme à l'antenne ; Espace ne joue rien dans une liste"
    );
    assert!(run_with(&vm.pfl_row_command, b.clone()));
    assert!(!a.is_auditioning.get());
    assert!(b.is_auditioning.get());
    assert_eq!(*pfl.played.borrow(), [Some(1), Some(3)]);
    assert!(run_with(&vm.pfl_row_command, b.clone()));
    assert!(!vm.is_pfl_playing(), "un second double-clic sur la meme ligne arrete");
    assert!(!b.is_auditioning.get());

    vm.selected_item.set(a.clone());
    assert!(run(&vm.pfl_command));
    assert!(a.is_auditioning.get(), "pre-ecoute de la ligne courante");
    pfl.playing.set(false);
    advance(&clock, 1);
    assert!(!vm.is_pfl_playing(), "fin de lecture detectee par l'horloge de l'interface");
    assert!(!a.is_auditioning.get());
    assert_eq!(vm.pfl_label(), "PFL");
}

#[test]
fn preferences_are_applied_to_the_view_model_and_written_back() {
    let Bench { vm, .. } = controlled();
    let changes = count_changes(&vm);
    vm.apply_settings(MediaBrowserPreferences {
        sort_key: "title".to_owned(),
        sort_descending: true,
        detail_visible: false,
        ..Default::default()
    });
    assert_eq!(changes.get(), 0, "appliquer des preferences ne les reecrit pas");
    assert_eq!(vm.sort_key.get(), "title");
    assert!(vm.sort_descending.get());
    assert!(!vm.is_detail_visible.get());
    assert!(folded(titles(&vm)).iter().rev().is_sorted());
    vm.apply_settings(MediaBrowserPreferences {
        sort_key: "n'importe quoi".to_owned(),
        ..Default::default()
    });
    assert_eq!(vm.sort_key.get(), "artist", "cle inconnue : tri par defaut");
    assert!(vm.is_detail_visible.get(), "les preferences par defaut montrent le volet");
    assert!(run(&vm.toggle_detail_command));
    assert_eq!(changes.get(), 1, "replier le volet a la main est memorise");
    let mut written = MediaBrowserPreferences::default();
    vm.write_settings(&mut written);
    assert_eq!(written.sort_key, "artist");
    assert!(!written.detail_visible);
}

#[test]
fn settings_survive_a_round_trip_and_bad_values_are_dropped() {
    let scratch = Scratch::new();
    let path = scratch.dir().join("reglages").join("media-browser.json");
    let load = || MediaBrowserSettings::load(path.clone());
    let column = |key: &str, width| MediaColumnLayout {
        key: key.to_owned(),
        width,
    };
    let settings = load();
    settings.update(|s| {
        *s = MediaBrowserPreferences {
            sort_key: "duration".to_owned(),
            sort_descending: true,
            detail_visible: false,
            left_pane_width: 300.0,
            hide_empty_categories: true,
            expanded_nodes: Some(["cat:20", "cat:22", "cat:20", " "].map(str::to_owned).to_vec()),
            columns: Some(vec![
                column("title", 420.0),
                column("artist", 200.0),
                column("artist", 12.0),
                column("", 80.0),
            ]),
        };
    });
    settings.save();
    radio_client_presentation::abstractions::flush_disk();
    let back = load();
    assert_eq!(back.path(), path);
    let back = back.get();
    assert_eq!(back.sort_key, "duration");
    assert!(back.sort_descending);
    assert!(!back.detail_visible);
    assert_eq!(back.left_pane_width, 300.0);
    assert_eq!(back.columns(), [column("title", 420.0), column("artist", 200.0)]);
    assert_eq!(
        back.expanded_nodes(),
        ["cat:20", "cat:22"],
        "dossiers deplies dedoublonnes, cles vides retirees"
    );
    assert!(back.hide_empty_categories);

    let write = |json: &str| std::fs::write(&path, json).unwrap();
    write(r#"{ "sortKey": "bogus", "leftPaneWidth": 5, "columns": [ { "key": "year", "width": 99999 } ] }"#);
    let bad = load().get();
    assert_eq!(bad.sort_key, "artist");
    assert_eq!(bad.left_pane_width, 240.0);
    assert!(bad.columns().is_empty());
    assert!(bad.expanded_nodes().is_empty(), "absent du fichier : tout replie");
    assert!(!bad.hide_empty_categories, "categories vides montrees par defaut");
    write(r#"{ "showEmptyCategories": false }"#);
    assert!(
        !load().get().hide_empty_categories,
        "l'ancienne cle, ecrite a false par tous les postes, est ignoree"
    );
    write("pas du json");
    assert_eq!(load().get().sort_key, "artist");
}

#[test]
fn insert_goes_to_the_target_and_missing_files_are_refused() {
    let Bench { vm, target, .. } = demo();
    assert!(!can(&vm.insert_next_command), "rien de selectionne");
    let first = find(&vm.items, |row| !row.is_missing());
    vm.selected_item.set(first.clone());
    assert!(run(&vm.insert_next_command));
    assert!(run(&vm.insert_end_command));
    assert_eq!(target.inserted.take(), [(first.id(), false), (first.id(), true)]);
    assert!(vm.status.get().contains("ajouté"));
    assert!(vm.status.get().contains("cible test"));
    target.refusal.replace(Some("l'antenne est tenue par le studio B".to_owned()));
    assert!(run(&vm.insert_next_command));
    assert!(vm.has_error.get());
    assert!(
        !vm.load_failed.get(),
        "un geste refuse n'est pas une panne de lecture : la liste ne dit pas « La médiathèque ne répond pas »"
    );
    assert!(vm.status.get().contains("studio B"));

    select(&vm, "missing");
    let missing = vm.items.get(0).unwrap();
    assert!(missing.is_missing());
    vm.selected_item.set(missing);
    assert!(!can(&vm.insert_next_command), "un fichier manquant ne s'insere pas");
}

#[test]
fn pfl_plays_the_selected_media_and_toggles_off() {
    let Bench { vm, pfl, clock, .. } = demo();
    let first = vm.items.get(0).unwrap();
    vm.selected_item.set(first.clone());
    assert!(run(&vm.pfl_command));
    assert_eq!(*pfl.played.borrow(), [Some(first.id())]);
    assert!(vm.is_pfl_playing());
    assert!(vm.pfl_label().starts_with("PFL : "));
    pfl.playing.set(false);
    advance(&clock, 1);
    assert!(!vm.is_pfl_playing());
}

#[test]
fn detail_loads_edits_validates_and_saves_then_the_row_is_refreshed() {
    let Bench { vm: browser, store, .. } = demo();
    let music = find(&browser.items, |row| row.kind() == ItemKind::Music);
    let saved = Rc::new(Cell::new(0));
    let vm = sheet(store.clone(), music.id(), true, None);
    let seen = saved.clone();
    let _saved = vm.saved.subscribe(move |id| seen.set(*id));
    done!(vm.load());
    assert!(vm.is_loaded.get());
    assert_eq!(vm.title.get(), music.title());
    assert!(!vm.categories.is_empty());
    assert_eq!(vm.all_week_cells().count(), 168);
    assert!(
        vm.all_week_cells().all(|cell| cell.is_on.get()),
        "aucune restriction = 168 heures diffusables"
    );
    assert!(vm.week_summary().contains("aucune restriction"));
    assert!(!vm.history.is_empty());
    assert!(vm.history_summary.get().contains("passage"));
    let cues = vm.cues_text();
    assert!(cues.contains("début") && cues.contains("enchaînement"));
    assert!(!cues.contains("cue in") && !cues.contains("segue"));
    let markers: Vec<_> = vm.marker_lines().iter().map(|marker| marker.label).collect();
    assert_eq!(markers, ["Début", "Intro", "Outro", "Enchaînement", "Fin", "Fondu de sortie"]);
    let sections: Vec<_> = vm.section_items.iter().map(|section| section.label).collect();
    assert_eq!(sections, ["Identité", "Antenne", "Diffusion", "Fichier", "Historique"]);
    let kind = vm.kind_options.iter().find(|option| option.kind.0 == ItemKind::Music).unwrap();
    assert_eq!(kind.name, "Musique", "jamais « Music » a l'ecran");
    assert!(!vm.is_dirty(), "rien n'a change depuis le chargement");

    vm.year.set("abc");
    assert!(vm.is_dirty(), "fermer demandera confirmation");
    assert!(run(&vm.save_command));
    assert!(vm.has_error.get());
    assert!(vm.status.get().contains("Année"));
    assert!(store.updates().is_empty());

    vm.year.set("1999");
    vm.title.set(format!("{} (édité)", music.title()));
    vm.category.set(find(&vm.categories, |category| category.code == "GOLD"));
    for cell in vm.all_week_cells().filter(|cell| cell.hour < 6) {
        cell.is_on.set(false);
    }
    assert!(run_with(&vm.toggle_week_day_command, 0)); // dimanche : colonne incomplete (0-5 h fermees) -> tout ouvrir
    assert!(run_with(&vm.toggle_week_day_command, 0)); // colonne complete -> tout fermer
    assert_eq!(vm.week_summary(), "108/168 heures diffusables");
    assert!(run(&vm.save_command));
    assert!(!vm.has_error.get(), "{}", vm.status.get());
    let updates = store.updates();
    assert_eq!(updates.len(), 1);
    let request = &updates[0].1;
    assert_eq!(request.year, Some(1999));
    assert_eq!(request.category_id, Some(3));
    assert_eq!(request.daypart_hours_mask, 0xFF_FFFF & !0x3F);
    assert_eq!(request.daypart_days_mask, 0x7E);
    let mask = request.week_mask.as_deref();
    assert_eq!(mask.unwrap().len(), 168);
    assert_eq!(week_masks::count(mask), 108);
    assert!(week_masks::is_allowed(mask, 1, 7));
    assert!(!week_masks::is_allowed(mask, 1, 3));
    assert!(!week_masks::is_allowed(mask, 0, 12));
    assert_eq!(saved.get(), music.id());

    let id = music.id();
    done!(browser.refresh_item(id));
    let fresh = row(&browser, id);
    assert!(fresh.title().ends_with("(édité)"));
    assert_eq!(fresh.category_name(), "Gold");
    assert_eq!(
        fresh.category_color().as_deref(),
        Some("#D97706"),
        "la couleur suit la nouvelle categorie"
    );
}

#[test]
fn read_only_detail_cannot_save() {
    let vm = sheet(RecordingStore::new(), 1, false, None);
    done!(vm.load());
    assert!(vm.is_read_only());
    assert!(!can(&vm.save_command));
}

// ------------------------------------------------------------------ filtres par type

/// « Des dossiers avec des éléments mais aucun résultat » : un élément n'a pas forcément la nature de sa catégorie (base importée, fichier rangé à la main).
/// Un serveur d'avant le correctif pose encore cette nature sur le noeud (`ListStore` l'imite) : ce n'est pas un filtre, le dossier montre ce qu'il compte.
#[test]
fn a_category_lists_everything_it_counts_whatever_the_kind_of_its_items() {
    let of = |id, title: &str, seconds, category, kind| MediaItemDto {
        kind,
        ..item(id, "Antenne", title, seconds, Some(category))
    };
    let store = ListStore::new(
        vec![
            category(7, "PUB", "Publicité", ItemKind::Ad, None, None),
            category(8, "COMPACTES", "Compactés", ItemKind::Ad, None, Some(7)),
        ],
        vec![
            of(1, "Spot", 30, 7, ItemKind::Ad),
            of(2, "Enchaînement", 30, 7, ItemKind::Other),
            of(3, "Générique", 10, 7, ItemKind::Jingle),
            of(4, "Compacté", 120, 8, ItemKind::Other),
        ],
    );
    let vm = browser(store.clone(), |_| {});
    assert_eq!(node(&vm, "cat:7").count.get(), 4);
    select(&vm, "cat:7");
    assert_eq!(
        store.queries().last().unwrap().kind,
        None,
        "la nature d'une catégorie ne filtre pas ce qu'elle contient"
    );
    assert_eq!(vm.items.len(), 4);
    assert_eq!(vm.total.get(), 4);
    select(&vm, "cat:8");
    assert_eq!(titles(&vm), ["Compacté"]);

    // La pastille de type choisie par l'opérateur reste un filtre, y compris dans un dossier.
    select(&vm, "cat:7");
    let chip = vm.kind_chips.iter().find(|chip| chip.kind == Some(ItemKind::Jingle)).unwrap();
    assert!(run_with(&vm.set_kind_command, chip.clone()));
    rest(&vm);
    assert_eq!(vm.build_query(0, 200).kind, Some(ItemKind::Jingle));
    assert_eq!(titles(&vm), ["Générique"]);
    assert_eq!(vm.active_filter_label(), "Jingles");

    assert!(run(&vm.clear_filters_command));
    rest(&vm);
    assert_eq!(vm.active_filter_label(), "");
    assert_eq!(vm.kind_filter(), None);
    assert!(vm.kind_chips[0].is_selected.get());
    assert_eq!(vm.items.len(), 4);
}

fn row_at(item: MediaItemDto, now: DateTime) -> Rc<MediaRowViewModel> {
    MediaRowViewModel::new(item, RowPlace::default(), now)
}

#[test]
fn rows_of_the_other_kind_do_not_show_the_music_code() {
    let of = |kind| {
        let item = MediaItemDto {
            kind,
            ..item(1, "Antenne", "Bruitage", 3, None)
        };
        row_at(item, DateTime::utc_now()).type_label()
    };
    assert_eq!(of(ItemKind::Other), "AUT");
    assert_eq!(of(ItemKind::Music), "MUS");
}

/// Le dossier montre aussi ce qui est hors de sa période : la ligne le dit, un seul état à la fois, le plus utile d'abord.
#[test]
fn rows_outside_their_period_say_so() {
    let now = DateTime::utc(2026, 6, 15, 12, 0, 0);
    let spot = MediaItemDto {
        loudness_lufs: None,
        ..item(1, "Antenne", "Spot", 30, None)
    };
    let in_days = |days: i64| Some(now.add_ms(days * DAY_MS));

    let expired = row_at(
        MediaItemDto {
            end_date: in_days(-1),
            ..spot.clone()
        },
        now,
    );
    assert!(expired.show_expired());
    assert!(!expired.show_upcoming());
    assert!(!expired.show_unanalyzed(), "un seul état dans la colonne");
    assert!(expired.status_hint.contains("14/06/2026") && expired.status_hint.contains("ne se programme plus"));

    let upcoming = row_at(
        MediaItemDto {
            start_date: in_days(10),
            ..spot.clone()
        },
        now,
    );
    assert!(upcoming.show_upcoming());
    assert!(!upcoming.show_expired());
    assert!(upcoming.status_hint.contains("25/06/2026"));

    let current = row_at(
        MediaItemDto {
            start_date: in_days(-1),
            end_date: in_days(1),
            ..spot.clone()
        },
        now,
    );
    assert!(!current.is_expired);
    assert!(!current.is_upcoming);
    assert!(current.show_unanalyzed());

    let missing = row_at(
        MediaItemDto {
            is_missing: true,
            end_date: in_days(-1),
            ..spot
        },
        now,
    );
    assert!(!missing.show_expired(), "le fichier manquant passe d'abord");
    assert!(missing.status_hint.contains("manquant"));
}

#[test]
fn kind_chips_filter_the_query_and_the_tree_node_type_wins() {
    let store = RecordingStore::new();
    let vm = browser(store.clone(), |_| {});
    rest(&vm);
    let labels: Vec<_> = vm.kind_chips.iter().map(|chip| chip.label.clone()).collect();
    assert_eq!(
        labels,
        [
            "Tout",
            "Musique",
            "Jingles",
            "Pubs",
            "Infos",
            "Voice tracks",
            "Tapis",
            "Flux",
            "Commandes"
        ]
    );
    assert!(
        labels.iter().all(|label| find_banned(label).is_empty()),
        "plus de « IDs », « Sweepers », « Beds »"
    );
    assert!(
        !vm.visible_nodes.to_vec().iter().any(|node| node.is_duplicate()),
        "l'arbre ne repete ni les types ni les filtres rapides"
    );
    assert!(visible(&vm).iter().any(|key| key == "all"));
    // Un type present dans la demonstration autre que la musique, et proposé en pastille (l'arbre le liste avec son compteur)
    let chip_of = |kind| vm.kind_chips.iter().find(|chip| chip.kind == Some(kind)).cloned();
    let kind = vm
        .nodes
        .to_vec()
        .iter()
        .filter(|node| node.count.get() > 0)
        .filter_map(|node| node.dto().kind)
        .find(|kind| *kind != ItemKind::Music && chip_of(*kind).is_some())
        .unwrap();
    let chip = chip_of(kind).unwrap();
    assert!(run_with(&vm.set_kind_command, chip.clone()));
    assert!(chip.is_selected.get());
    assert_eq!(vm.kind_chips.iter().filter(|chip| chip.is_selected.get()).count(), 1);
    assert_eq!(vm.build_query(0, 200).kind, Some(kind));
    rest(&vm);
    assert_eq!(
        store.queries().last().unwrap().kind,
        Some(kind),
        "la recherche repart avec le filtre"
    );
    assert!(!vm.items.is_empty());
    assert!(vm.items.to_vec().iter().all(|row| row.kind() == kind));

    vm.selected_node.set(node(&vm, "kind:Music"));
    assert_eq!(
        vm.build_query(0, 200).kind,
        Some(ItemKind::Music),
        "un noeud type de l'arbre l'emporte sur la pastille"
    );
    assert!(run_with(&vm.set_kind_command, vm.kind_chips[0].clone()));
    assert_eq!(vm.kind_filter(), None);
    assert!(vm.is_detail_visible.get());
    assert!(run(&vm.toggle_detail_command));
    assert!(!vm.show_detail());
    assert!(!vm.has_target());
    assert_eq!(vm.insert_next_menu_label(), "", "sans cible, pas d'entree d'insertion dans le menu");
}

// ------------------------------------------------------------------ arbre : dossiers depliables, tri, categories vides

#[test]
fn sort_puts_numbers_first_then_names_then_what_a_mark_sets_aside() {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let mut names = [
        "Flux",
        "10 Archives",
        "2-2 Habillage club",
        "9 Emissions",
        ">Corbeille",
        "1-1 Musique club",
        "2 Habillage",
        "_Scripts",
        "1 Musique",
        "8 Bruitages",
        "Z Ajouts",
        "Emissions",
    ];
    names.sort_by(|a, b| category_order::compare(a, b));
    assert_eq!(
        names,
        [
            "1 Musique",
            "1-1 Musique club",
            "2 Habillage",
            "2-2 Habillage club",
            "8 Bruitages",
            "9 Emissions",
            "10 Archives",
            "Emissions",
            "Flux",
            "Z Ajouts",
            ">Corbeille",
            "_Scripts"
        ]
    );
    let compare = category_order::compare;
    assert_eq!(compare("arme", "Ambiance"), Greater, "casse ignoree : AM avant AR");
    assert_eq!(
        compare("explosion 2", "Explosion 10"),
        Less,
        "les nombres se comparent comme des nombres"
    );
    assert_ne!(compare("007 x", "7 x"), Equal, "zeros de tete : meme rang, departage stable");
    assert_eq!(compare("Émissions", "Fun"), Less, "accents ignores : É comme E");
    assert_eq!(compare("1 Musique", "1 Musique club"), Less, "le plus court d'abord");
    assert_ne!(compare("  Fun", "Fun"), Equal, "departage stable");
    assert_eq!(compare("  Eau", "Fun"), Less, "les espaces de tete ne comptent pas");
    assert_eq!(
        compare("_Depot 2", ">Depot 10"),
        Less,
        "mis a part : classes sans leur signe, nombres par valeur"
    );
    assert_eq!(
        compare("Zèbre", "_Avant"),
        Less,
        "un signe met a part, meme devant la derniere lettre"
    );
}

#[test]
fn filter_matches_every_word_of_the_path_without_case_nor_accents() {
    let key = category_order::fold("8 Bruitages › Éclats de voix");
    assert!(category_order::matches_filter(&key, "eclats"));
    assert!(
        category_order::matches_filter(&key, "BRUIT voix"),
        "les mots se cherchent dans tout le chemin"
    );
    assert!(!category_order::matches_filter(&key, "bruit orage"));
    assert!(category_order::matches_filter(&key, "   "));
}

#[test]
fn flatten_lifts_the_categories_wrapper_and_sorts_sibling_categories_naturally() {
    let cat = |id: i32, name: &str, parent: Option<i32>| {
        let parent = parent.map_or_else(|| "categories".to_owned(), |id| format!("cat:{id}"));
        MediaTreeNodeDto {
            category_id: Some(id),
            ..tree_node(&format!("cat:{id}"), Some(&parent), &format!("C{id} · {name}"), 1)
        }
    };
    let folder = |id: i32, name: &str| MediaTreeNodeDto {
        folder_id: Some(id),
        ..tree_node(&format!("fol:{id}"), Some("folders"), name, 1)
    };
    let dtos = [
        filter_node("all", None, "Tout", 10, "live"),
        tree_node("categories", None, "Catégories", 10),
        cat(1, "Flux", None),
        cat(2, "9 Emissions", None),
        cat(3, "10 Archives", None),
        cat(4, "1-1 Musique club", None),
        cat(5, "2 Habillage", None),
        cat(6, "1 Musique", None),
        cat(7, "_Scripts", None),
        cat(8, "8 Bruitages", None),
        cat(9, "explosion 10", Some(8)),
        cat(10, "arme", Some(8)),
        cat(11, "Ambiance", Some(8)),
        cat(12, "explosion 2", Some(8)),
        tree_node("folders", None, "Dossiers", 2),
        folder(1, "Dossier 10"),
        folder(2, "dossier 2"),
        tree_node("special", None, "États", 3),
        filter_node("expired", Some("special"), "Périmés (date de fin passée)", 3, "expired"),
    ];
    let flat = flatten(&dtos, &HashMap::new());
    let labels = |nodes: &[Rc<MediaNodeViewModel>]| nodes.iter().map(|n| n.display_label().to_owned()).collect::<Vec<_>>();
    assert_eq!(
        labels(&flat),
        [
            "Tout",
            "Catégories",
            "1 Musique",
            "1-1 Musique club",
            "2 Habillage",
            "8 Bruitages",
            "Ambiance",
            "arme",
            "explosion 2",
            "explosion 10",
            "9 Emissions",
            "10 Archives",
            "Flux",
            "_Scripts",
            "Dossiers",
            "dossier 2",
            "Dossier 10",
            "États",
            "Périmés (date de fin passée)"
        ]
    );
    let of = |key: &str| flat.iter().find(|n| n.key() == key).unwrap();
    assert_eq!(of("cat:6").level(), 0, "dossier de premier niveau : a la racine");
    assert_eq!(of("cat:6").parent(), None);
    assert_eq!(of("cat:10").level(), 1);
    assert_eq!(of("cat:10").parent().unwrap().key(), "cat:8");
    assert_eq!(labels(&of("cat:8").children()), ["Ambiance", "arme", "explosion 2", "explosion 10"]);
    assert_eq!(of("cat:10").indent(), 16.0);
    assert_eq!(of("expired").level(), 1, "les autres noeuds gardent leur niveau");
    assert!(of("categories").children().is_empty(), "l'enveloppe ne s'affiche pas");
}

#[track_caller]
fn toggle(vm: &MediaBrowserViewModel, key: &str) {
    assert!(run_with(&vm.toggle_expand_command, node(vm, key)));
}

#[test]
fn the_tree_starts_collapsed_on_the_top_level_hits_folders_and_folders_expand_and_collapse() {
    let Bench { vm, .. } = hits();
    let expanded = |key: &str| node(&vm, key).is_expanded.get();
    let selected = || vm.selected_node.get().unwrap().key().to_owned();
    assert_eq!(
        visible(&vm),
        ["all", "everything", "cat:10", "cat:31", "cat:20", "cat:40", "cat:30"],
        "les dossiers de premier niveau seulement, en tri naturel, les vides compris (montres attenues par defaut)"
    );
    vm.show_empty_categories.set(false); // la suite ne regarde que les dossiers pleins
    let folders: Vec<_> = vm.nodes.to_vec().into_iter().filter(|node| node.is_category()).collect();
    assert!(folders.iter().all(|node| !node.is_expanded.get()), "tout est replie au depart");
    assert!(node(&vm, "cat:10").is_expandable.get());
    assert!(!node(&vm, "cat:31").is_expandable.get(), "pas de sous-dossier : pas de chevron");
    assert_eq!(node(&vm, "cat:20").count.get(), 2, "un dossier compte ses sous-dossiers");
    assert_eq!(node(&vm, "cat:20").expand_label(), "Déplier 8 BRUITAGES");
    let changes = count_changes(&vm);

    toggle(&vm, "cat:20");
    assert!(expanded("cat:20"));
    assert_eq!(node(&vm, "cat:20").expand_label(), "Replier 8 BRUITAGES");
    assert_eq!(
        visible(&vm),
        ["all", "everything", "cat:10", "cat:31", "cat:20", "cat:22", "cat:21"],
        "les enfants directs, « Ambiance » avant « arme »"
    );
    toggle(&vm, "cat:22");
    assert_eq!(
        visible(&vm),
        ["all", "everything", "cat:10", "cat:31", "cat:20", "cat:22", "cat:23", "cat:21"]
    );
    assert_eq!(changes.get(), 2, "chaque depliage est memorise");

    toggle(&vm, "cat:20");
    assert_eq!(visible(&vm), ["all", "everything", "cat:10", "cat:31", "cat:20"]);
    assert!(expanded("cat:22"), "un sous-dossier garde son etat sous un parent replie");
    toggle(&vm, "cat:20");
    assert_in_order(&visible(&vm), &["cat:20", "cat:22", "cat:23", "cat:21"]);
    vm.set_expanded(&node(&vm, "cat:31"), true);
    assert!(!expanded("cat:31"), "une feuille ne se deplie pas");

    // Clavier : ← / → comme un arbre Windows
    select(&vm, "cat:23");
    assert_eq!(ids(&vm), [5]);
    assert!(!vm.tree_right(), "→ sur une feuille : la vue passe aux resultats");
    assert!(vm.tree_left());
    assert_eq!(selected(), "cat:22", "← sur une feuille : remonte au dossier parent");
    assert!(vm.tree_left());
    assert!(!expanded("cat:22"), "← sur un dossier deplie : le replie");
    assert!(vm.tree_right());
    assert!(expanded("cat:22"), "→ sur un dossier replie : le deplie");
    assert!(vm.tree_right());
    assert_eq!(selected(), "cat:23", "→ sur un dossier deplie : son premier enfant");
    vm.selected_node.set(node(&vm, "cat:10"));
    assert!(!vm.tree_left(), "dossier de premier niveau replie : rien au-dessus");

    // Replier le dossier du noeud courant ramene la selection sur lui ; la liste montre tout le dossier, sous-dossiers compris
    vm.selected_node.set(node(&vm, "cat:21"));
    vm.set_expanded(&node(&vm, "cat:20"), false);
    assert_eq!(selected(), "cat:20");
    rest(&vm);
    assert_eq!(vm.build_query(0, 200).category_id, Some(20));
    assert_eq!(sorted_ids(&vm), [4, 5]);
}

#[test]
fn categories_without_anything_on_air_are_shown_dimmed_by_default_can_be_hidden_and_stay_usable() {
    let Bench { vm, store, .. } = hits();
    assert!(node(&vm, "cat:30").is_empty_subtree());
    assert!(
        node(&vm, "cat:40").is_empty_subtree(),
        "son seul sous-dossier n'a qu'un fichier manquant"
    );
    assert!(!node(&vm, "cat:20").is_empty_subtree());
    assert!(
        vm.show_empty_categories.get(),
        "une station qui demarre a surtout des categories vides"
    );
    assert_eq!(
        visible(&vm),
        ["all", "everything", "cat:10", "cat:31", "cat:20", "cat:40", "cat:30"],
        "« 9 EMISSIONS SPECIALES » puis « Nouveautés », en tri naturel"
    );
    assert!(node(&vm, "cat:40").is_expandable.get(), "son sous-dossier vide se montre aussi");
    let changes = count_changes(&vm);

    vm.show_empty_categories.set(false);
    assert_eq!(changes.get(), 1, "la case est memorisee");
    let shown = visible(&vm);
    assert!(["cat:30", "cat:40", "cat:41"].iter().all(|key| !shown.iter().any(|k| k == key)));
    assert!(!node(&vm, "cat:40").is_expandable.get());

    // Le filtre rapide « Nouveautés » marche sans son noeud dans l'arbre
    let news = vm.quick_filter("new").unwrap();
    assert!(news.is_available.get());
    assert_eq!(news.count.get(), Some(0));
    toggle_filter(&vm, "new");
    assert_eq!(vm.build_query(0, 200).category_id, Some(30));
    assert_eq!(
        vm.target_category_name().as_deref(),
        Some("Nouveautés"),
        "les fichiers ajoutes sous ce filtre vont dans la categorie, meme masquee"
    );
    toggle_filter(&vm, "new");

    // Choisie par programme, une categorie vide masquee s'affiche (dossiers parents deplies) et reste la tant qu'elle est courante
    let revealed = reveals(&vm);
    vm.selected_node.set(node(&vm, "cat:41"));
    assert_in_order(&visible(&vm), &["cat:40", "cat:41"]);
    assert!(node(&vm, "cat:40").is_expanded.get());
    assert_eq!(revealed.borrow().as_deref(), Some("cat:41"));

    // Un fichier arrive dans une categorie vide : elle apparait au rafraichissement suivant ; la vide qui n'est plus courante s'en va
    vm.selected_node.set(node(&vm, "all"));
    store.items().push(item(8, "Clara Luciani", "Respire encore", 213, Some(30)));
    done!(vm.refresh_tree());
    let shown = visible(&vm);
    assert!(shown.iter().any(|key| key == "cat:30"));
    assert!(!shown.iter().any(|key| key == "cat:41" || key == "cat:40"));
    assert_eq!(news.count.get(), Some(1));
}

fn reveals(vm: &MediaBrowserViewModel) -> Rc<RefCell<Option<String>>> {
    let revealed: Rc<RefCell<Option<String>>> = Rc::default();
    let seen = revealed.clone();
    std::mem::forget(vm.node_reveal_requested.subscribe(move |node| {
        seen.replace(Some(node.key().to_owned()));
    }));
    revealed
}

#[test]
fn expanded_folders_survive_a_refresh_and_a_rebuild_of_the_tree_and_are_remembered() {
    let Bench { vm, store, .. } = hits();
    vm.set_expanded(&node(&vm, "cat:10"), true);
    select(&vm, "cat:12");
    done!(vm.refresh_tree());
    assert!(node(&vm, "cat:10").is_expanded.get());
    assert_in_order(&visible(&vm), &["cat:10", "cat:12", "cat:11"]);

    store
        .categories()
        .push(category(13, "RECURRENTS", "RECURRENTS", ItemKind::Music, None, Some(10)));
    store.items().push(item(9, "Stromae", "Alors on danse", 207, Some(13)));
    done!(vm.refresh_tree());
    assert!(node(&vm, "cat:10").is_expanded.get(), "les dossiers deplies sont retrouves par cle");
    assert_in_order(&visible(&vm), &["cat:10", "cat:12", "cat:11", "cat:13"]);
    let selected = vm.selected_node.get().unwrap();
    assert_eq!(selected.key(), "cat:12");
    assert!(vm.visible_nodes.to_vec().contains(&selected));

    // Preferences du poste : dossiers deplies et case des categories vides
    vm.show_empty_categories.set(false);
    let mut written = MediaBrowserPreferences::default();
    vm.write_settings(&mut written);
    assert_eq!(written.expanded_nodes(), ["cat:10"]);
    assert!(written.hide_empty_categories);
    let Bench { vm: other, .. } = hits();
    other.apply_settings(MediaBrowserPreferences {
        expanded_nodes: Some(vec!["cat:20".to_owned(), "cat:22".to_owned()]),
        ..Default::default()
    });
    assert_in_order(&visible(&other), &["cat:20", "cat:22", "cat:23", "cat:21"]);
    assert!(!node(&other, "cat:10").is_expanded.get());
    assert!(other.show_empty_categories.get(), "rien dans les preferences : montrees par defaut");
    other.apply_settings(MediaBrowserPreferences {
        hide_empty_categories: true,
        ..Default::default()
    });
    assert!(!other.show_empty_categories.get());
}

#[test]
fn selecting_a_node_hidden_in_a_collapsed_folder_expands_its_ancestors() {
    let Bench { vm, store, .. } = hits();
    let revealed = reveals(&vm);
    let changes = count_changes(&vm);
    assert!(!visible(&vm).iter().any(|key| key == "cat:23"));

    select(&vm, "cat:23");
    assert!(node(&vm, "cat:20").is_expanded.get());
    assert!(node(&vm, "cat:22").is_expanded.get());
    assert_in_order(&visible(&vm), &["cat:20", "cat:22", "cat:23", "cat:21"]);
    assert_eq!(
        revealed.take().as_deref(),
        Some("cat:23"),
        "la vue fait defiler l'arbre jusqu'a lui"
    );
    assert_eq!(changes.get(), 1, "les dossiers ouverts pour lui sont memorises");
    assert_eq!(store.queries().last().unwrap().category_id, Some(23));
    assert_eq!(titles(&vm), ["Stade plein"]);

    // Un dossier montre ses sous-dossiers : un ajout dans « arme » entre dans la liste de « 8 BRUITAGES »
    select(&vm, "cat:20");
    let detail = |id, category| MediaDetailDto {
        id,
        kind: ItemKind::Jingle,
        category_id: Some(category),
        is_enabled: true,
        duration_ms: 2000,
        cues: CuePointsDto::default(),
        ..MediaDetailDto::default()
    };
    assert!(vm.matches(&detail(50, 21)));
    assert!(!vm.matches(&detail(51, 11)));
    revealed.take();
    vm.selected_node.set(node(&vm, "everything"));
    assert_eq!(revealed.take(), None, "un noeud deja affiche ne fait rien defiler");
}

#[test]
fn a_closed_browser_frees_everything() {
    let Bench { vm, clock, .. } = demo();
    let gone = Rc::downgrade(&vm);
    drop(vm);
    crate::harness::settle();
    assert!(
        gone.upgrade().is_none(),
        "rien ne garde le navigateur : ni l'horloge, ni ses commandes"
    );
    advance(&clock, 3);
}
