//! File d'envoi (ordre, deux a la fois, progression ecrite, annulation, erreur, doublon), categorie cible, arrivee de la ligne dans la liste, suppression
//! definitive (apercu du serveur, confirmation, refus), fiches hors diffusion (filtre, remise en diffusion), serveur ancien, etat grise sans droit, fiche.

use std::{cell::RefCell, path::PathBuf, rc::Rc, sync::Arc, sync::atomic::Ordering};

use radio_client_core::media_store::MediaStore;
use radio_client_presentation::{
    services::{ConfirmSeverity, StubDialogService, demo_media_store::DemoMediaStore},
    view_models::{MediaBrowserViewModel, MediaImportItem, MediaImportQueue, MediaImportState, media_browser_view_model::item_of},
};
use radio_contracts::{MediaDeleteRequest, MediaDetailDto};

use crate::{
    harness::{Scratch, settle, wait, wait_until},
    support::*,
    upload_store::{UploadStore, detail},
};

fn paths(names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(|name| PathBuf::from("/musique").join(name)).collect()
}

fn queue(store: &Arc<UploadStore>) -> Rc<MediaImportQueue> {
    MediaImportQueue::with_length(store.clone(), Arc::new(|_| 4_200_000))
}

/// Ajoute des fichiers a une file, dans Gold.
#[track_caller]
fn enqueue(queue: &Rc<MediaImportQueue>, files: &[&str]) -> usize {
    let files = paths(files);
    done!(queue.enqueue(files, Some(1), Some("Gold")))
}

fn states(queue: &MediaImportQueue) -> Vec<MediaImportState> {
    queue.items.with(|items| items.iter().map(|item| item.state.get()).collect())
}

fn at(queue: &MediaImportQueue, index: usize) -> Rc<MediaImportItem> {
    queue.items.get(index).unwrap()
}

/// Fait aboutir un envoi et attend que le poste l'ait vu.
#[track_caller]
fn finish(queue: &MediaImportQueue, store: &UploadStore, file: &str, warning: Option<&str>) {
    store.complete(file, warning);
    wait_until("la fin de l'envoi", || {
        find(&queue.items, |item| item.file_name == file).is_finished()
    });
    settle();
}

struct Bench {
    vm: Rc<MediaBrowserViewModel>,
    store: Arc<UploadStore>,
    dialogs: Rc<StubDialogService>,
}

fn bench_of(store: UploadStore) -> Bench {
    let (store, dialogs) = (Arc::new(store), Rc::new(StubDialogService::default()));
    let vm = browser(store.clone(), |options| {
        options.can_edit = true;
        options.dialogs = Some(dialogs.clone());
    });
    rest(&vm);
    Bench { vm, store, dialogs }
}

fn bench() -> Bench {
    bench_of(UploadStore::seeded())
}

/// Ajoute des fichiers dans la categorie courante, ou dans celle de ce noeud.
#[track_caller]
fn add(vm: &Rc<MediaBrowserViewModel>, files: &[&str], on: Option<&str>) -> usize {
    let (files, on) = (paths(files), on.map(|key| node(vm, key)));
    done!(vm.enqueue_files(files, on.as_deref()))
}

// ------------------------------------------------------------------ file d'envoi

#[test]
fn enqueue_keeps_audio_files_only_and_walks_folders() {
    let scratch = Scratch::new();
    let root = scratch.dir().to_owned();
    std::fs::create_dir(root.join("sous")).unwrap();
    for file in ["b.mp3", "a.txt", "c.WAV", "sous/d.flac", "sous/e.jpg"] {
        std::fs::write(root.join(file), "x").unwrap();
    }
    let files = MediaImportQueue::expand_audio_files(&[root.clone(), root.join("b.mp3")]);
    let names: Vec<_> = files.iter().map(|file| file.file_name().unwrap().to_str().unwrap()).collect();
    assert_eq!(names, ["b.mp3", "c.WAV", "d.flac"]);
    assert!(MediaImportQueue::is_audio_file("x.OPUS".as_ref()));
    assert!(!MediaImportQueue::is_audio_file("x.exe".as_ref()));

    let q = MediaImportQueue::new(Arc::new(UploadStore::empty()));
    assert!(!q.is_visible(), "bande cachee tant qu'il n'y a rien");
    let folder = vec![root.clone()];
    assert_eq!(done!(q.enqueue(folder, Some(1), Some("Gold"))), 3);
    assert!(q.is_visible());
    assert_eq!(q.items.len(), 3);
    assert_eq!(at(&q, 0).size_text, "1 o");
    let again = vec![root.join("b.mp3")];
    assert_eq!(done!(q.enqueue(again, Some(1), Some("Gold"))), 0, "deja en file : pas deux fois");
    let text = vec![root.join("a.txt")];
    assert_eq!(done!(q.enqueue(text, Some(1), Some("Gold"))), 0, "pas un fichier audio");
}

#[test]
fn sizes_are_written_in_french() {
    for (bytes, expected) in [(812, "812 o"), (48_128, "47 Ko"), (4_404_019, "4,2 Mo"), (1_181_116_006, "1,1 Go")] {
        assert_eq!(MediaImportQueue::size_label(bytes), expected);
    }
}

#[test]
fn two_transfers_run_at_a_time_in_arrival_order() {
    let store = Arc::new(UploadStore::empty());
    let q = queue(&store);
    let done: Rc<RefCell<Vec<String>>> = Rc::default();
    let seen = done.clone();
    let _completed = q
        .completed
        .subscribe(move |(item, _)| seen.borrow_mut().push(item.file_name.clone()));
    assert_eq!(enqueue(&q, &["1.mp3", "2.mp3", "3.mp3", "4.mp3", "5.mp3"]), 5);
    store.wait_for(2);
    settle();
    let mut received = store.received();
    received.sort_unstable();
    assert_eq!(received, ["1.mp3", "2.mp3"]);
    assert_eq!(at(&q, 0).state.get(), MediaImportState::Uploading);
    assert_eq!(at(&q, 0).state_text(), "ENVOI 0 %");
    assert_eq!(at(&q, 2).state_text(), "EN ATTENTE");
    assert_eq!(q.summary_text(), "2 en cours · 3 en attente");
    assert_eq!(store.request(0).length, 4_200_000);
    assert!(store.request(0).keep_file_tags, "par defaut les tags du fichier font foi");

    finish(&q, &store, "2.mp3", None); // le second finit avant le premier
    assert_eq!(at(&q, 1).state.get(), MediaImportState::Added);
    assert_eq!(at(&q, 1).state_text(), "AJOUTÉ");
    store.wait_for(3);
    assert_eq!(store.received()[2], "3.mp3", "le troisieme part des qu'une place se libere");
    assert_eq!(q.active_count(), 2);
    finish(&q, &store, "1.mp3", None);
    finish(&q, &store, "3.mp3", None);
    store.wait_for(5);
    finish(&q, &store, "4.mp3", None);
    finish(&q, &store, "5.mp3", None);
    assert_eq!(states(&q), [MediaImportState::Added; 5]);
    assert_eq!(done.take(), ["2.mp3", "1.mp3", "3.mp3", "4.mp3", "5.mp3"]);
    assert_eq!(q.summary_text(), "5 ajoutés");
    assert_eq!(q.active_count(), 0);
}

#[test]
fn progress_is_written_as_a_percentage_then_analysis() {
    let store = Arc::new(UploadStore::empty());
    let q = queue(&store);
    enqueue(&q, &["a.mp3"]);
    store.wait_for(1);
    let item = at(&q, 0);
    store.report("a.mp3", 0.434);
    wait_until("l'avancement", || item.progress.get() > 0.0);
    assert_eq!(item.progress.get(), 0.434);
    assert_eq!(item.state_text(), "ENVOI 43 %");
    store.report("a.mp3", 1.0);
    wait_until("l'analyse", || item.state.get() == MediaImportState::Analyzing);
    assert_eq!(item.state_text(), "ANALYSE");
    finish(&q, &store, "a.mp3", Some("niveau très bas (-31 LUFS)"));
    assert_eq!(item.state_text(), "AJOUTÉ");
    assert!(item.message.get().contains("-31 LUFS"));
    assert_eq!(item.result_id.get(), Some(100));
    assert!(item.is_success());
}

#[test]
fn cancel_one_row_cancel_all_and_clear_finished() {
    let store = Arc::new(UploadStore::empty());
    let q = queue(&store);
    enqueue(&q, &["1.mp3", "2.mp3", "3.mp3", "4.mp3"]);
    store.wait_for(2);
    assert!(run_with(&q.cancel_command, at(&q, 2)));
    assert_eq!(at(&q, 2).state.get(), MediaImportState::Cancelled);
    assert_eq!(at(&q, 2).state_text(), "ANNULÉ");
    assert!(!at(&q, 2).can_cancel());
    settle();
    assert_eq!(store.received().len(), 2, "une ligne en attente annulee ne part jamais");

    let first = store.with_uploads(|uploads| {
        let upload = uploads.iter().find(|upload| upload.request.file_name == "1.mp3");
        upload.unwrap().is_interrupted.clone()
    });
    assert!(run_with(&q.cancel_command, at(&q, 0)));
    wait_until("l'interruption de l'envoi", || first.load(Ordering::SeqCst));
    wait_until("la ligne annulee", || at(&q, 0).state.get() == MediaImportState::Cancelled);
    store.wait_for(3);
    assert_eq!(store.received()[2], "4.mp3", "la place liberee va au suivant non annule");
    assert_eq!(q.summary_text(), "2 en cours · 2 annulés");

    assert!(run(&q.clear_finished_command));
    let names: Vec<_> = q.items.to_vec().iter().map(|item| item.file_name.clone()).collect();
    assert_eq!(names, ["2.mp3", "4.mp3"], "seules les lignes terminees s'effacent");

    assert!(run(&q.cancel_all_command));
    wait_until("tout est annule", || states(&q) == [MediaImportState::Cancelled; 2]);
    assert!(!can(&q.cancel_all_command));
    assert!(run(&q.clear_finished_command));
    assert!(q.items.is_empty());
    assert!(!q.is_visible(), "la bande disparait quand elle est vide");
}

#[test]
fn error_and_duplicate_are_written_and_the_queue_goes_on() {
    let store = Arc::new(UploadStore::seeded());
    let q = queue(&store);
    let results: Rc<RefCell<Vec<(String, bool)>>> = Rc::default();
    let seen = results.clone();
    let _completed = q
        .completed
        .subscribe(move |(item, result)| seen.borrow_mut().push((item.file_name.clone(), result.created)));
    enqueue(&q, &["1.mp3", "2.mp3", "3.mp3"]);
    store.wait_for(2);
    store.fail("1.mp3", "413 : fichier trop volumineux");
    store.complete_as_duplicate("2.mp3", 2);
    store.wait_for(3);
    wait_until("les deux reponses", || at(&q, 0).is_finished() && at(&q, 1).is_finished());
    assert_eq!(at(&q, 0).state.get(), MediaImportState::Error);
    assert_eq!(at(&q, 0).state_text(), "ERREUR");
    assert!(at(&q, 0).message.get().contains("trop volumineux"));
    assert_eq!(at(&q, 1).state.get(), MediaImportState::Duplicate);
    assert_eq!(at(&q, 1).state_text(), "DOUBLON");
    let message = at(&q, 1).message.get();
    assert!(message.contains("déjà dans la base") && message.contains("Stromae — Alors on danse"));
    assert_eq!(at(&q, 1).result_id.get(), Some(2));
    assert_eq!(
        results.take(),
        [("2.mp3".to_owned(), false)],
        "une erreur ne declenche pas de rafraichissement, un doublon si"
    );
    assert_eq!(q.summary_text(), "1 en cours · 1 doublon · 1 erreur");
}

#[test]
fn without_file_tags_title_and_artist_apply_to_a_single_held_file_only() {
    let store = Arc::new(UploadStore::empty());
    let q = queue(&store);
    q.keep_file_tags.set(false);
    enqueue(&q, &["inconnu.mp3"]);
    settle();
    assert!(
        store.received().is_empty(),
        "sans les tags du fichier, la ligne attend « Démarrer les envois »"
    );
    assert!(q.has_held());
    assert!(!q.needs_category());
    assert!(q.show_tag_fields());
    assert_eq!(q.summary_text(), "1 à démarrer");
    q.title.set("Villain");
    q.artist.set("Cecilia Pascal");
    assert!(run(&q.start_held_command));
    store.wait_for(1);
    let request = store.request(0);
    assert!(!request.keep_file_tags);
    assert_eq!(request.title.as_deref(), Some("Villain"));
    assert_eq!(request.artist.as_deref(), Some("Cecilia Pascal"));
    assert_eq!(q.title.get(), "", "les champs se vident pour le suivant");
    finish(&q, &store, "inconnu.mp3", None);

    enqueue(&q, &["x.mp3", "y.mp3"]);
    assert!(
        !q.show_tag_fields(),
        "deux fichiers : les memes titre / artiste n'auraient pas de sens"
    );
    assert!(run(&q.start_held_command));
    store.wait_for(3);
    for index in [1, 2] {
        let request = store.request(index);
        assert!(
            request.keep_file_tags && request.title.is_none(),
            "sans champ a appliquer, les tags du fichier restent la source"
        );
    }
}

// ------------------------------------------------------------------ navigateur : categorie cible, arrivee de la ligne

#[test]
fn category_comes_from_the_selected_node_or_is_chosen_in_the_strip() {
    let Bench { vm, store, .. } = bench();
    let imports = vm.imports.clone();
    assert!(vm.can_upload());
    select(&vm, "cat:1");
    assert_eq!(vm.target_category_id(), Some(1));
    assert_eq!(vm.target_category_name().as_deref(), Some("Gold"));
    assert_eq!(add(&vm, &["a.mp3"], None), 1);
    store.wait_for(1);
    assert_eq!(store.request(0).category_id, 1);
    assert!(vm.status.get().contains("1 fichier à ajouter dans Gold"));
    assert_eq!(at(&imports, 0).category_name.get(), "Gold");

    select(&vm, "kind:Music");
    assert_eq!(vm.target_category_id(), None, "un noeud de type n'est pas une categorie");
    assert_eq!(add(&vm, &["b.mp3"], None), 1);
    settle();
    assert_eq!(store.received().len(), 1, "sans categorie la ligne attend le choix");
    assert!(imports.needs_category());
    assert!(imports.has_held());
    assert!(at(&imports, 1).needs_category());
    assert!(vm.status.get().contains("choisissez la catégorie"));
    assert_eq!(imports.categories.len(), 3);
    assert!(!can(&imports.start_held_command), "pas encore de categorie choisie");
    imports.pending_category.set(find(&imports.categories, |c| c.code == "NOUVEAUTE"));
    assert!(run(&imports.start_held_command));
    store.wait_for(2);
    assert_eq!(store.request(1).category_id, 2);
    assert_eq!(at(&imports, 1).category_name.get(), "Nouveautés");
    assert!(!imports.needs_category());

    // Depot sur un noeud de l'arbre : la categorie de ce noeud, quelle que soit la selection courante
    assert_eq!(add(&vm, &["c.flac"], Some("cat:3")), 1);
    assert_eq!(at(&imports, 2).category_id.get(), Some(3));
    assert_eq!(at(&imports, 2).category_name.get(), "Identifiants");
    // Depot sur un noeud de type : a choisir
    assert_eq!(add(&vm, &["d.flac"], Some("kind:Id")), 1);
    assert!(at(&imports, 3).needs_category());
    // Filtre rapide Nouveautés actif : sa categorie
    vm.selected_node.set(node(&vm, "all"));
    toggle_filter(&vm, "new");
    assert_eq!(vm.target_category_id(), Some(2));
    assert_eq!(add(&vm, &["e.txt"], None), 0);
    assert!(vm.has_error.get());
    assert!(vm.status.get().contains("Aucun fichier audio"));
}

#[test]
fn a_finished_upload_enters_the_list_in_sort_order_is_selected_and_the_tree_counts_follow() {
    let Bench { vm, store, .. } = bench();
    let finish = |file: &str, warning| finish(&vm.imports, &store, file, warning);
    select(&vm, "cat:1");
    assert_eq!(artists(&vm), ["Angèle", "Stromae"]);
    let revealed: Rc<RefCell<Option<i64>>> = Rc::default();
    let seen = revealed.clone();
    let _reveal = vm.reveal_requested.subscribe(move |row| {
        seen.replace(Some(row.id()));
    });
    let (trees, total) = (store.tree_calls(), vm.total.get());
    let selected = || vm.selected_item.get().unwrap();
    add(&vm, &["Clara Luciani - Respire encore.mp3", "Aaron - Blue.mp3"], None);
    store.wait_for(2);
    finish("Clara Luciani - Respire encore.mp3", None);
    assert_eq!(
        artists(&vm),
        ["Angèle", "Clara Luciani", "Stromae"],
        "la ligne prend sa place dans le tri, sans relire la page"
    );
    assert_eq!(vm.total.get(), total + 1);
    assert_eq!(selected().artist(), "Clara Luciani");
    assert_eq!(revealed.take(), Some(selected().id()));
    assert_eq!(selected().category_color().as_deref(), Some("#D97706"));
    assert!(vm.status.get().contains("« Clara Luciani — Respire encore » ajouté dans Gold"));
    assert_eq!(store.tree_calls(), trees, "tant qu'un envoi est en cours l'arbre n'est pas relu");

    finish("Aaron - Blue.mp3", Some("fichier très court"));
    assert_eq!(artists(&vm), ["Aaron", "Angèle", "Clara Luciani", "Stromae"]);
    assert_eq!(selected().artist(), "Aaron");
    assert!(vm.status.get().contains("attention : fichier très court"));
    wait_until("les compteurs de l'arbre", || node(&vm, "cat:1").count.get() == 4);
    assert_eq!(store.tree_calls(), trees + 1, "file vide : l'arbre est relu une fois");
    assert_eq!(node(&vm, "all").count.get(), 6);
    assert_eq!(
        vm.selected_node.get().unwrap().key(),
        "cat:1",
        "la selection de l'arbre n'a pas bouge"
    );

    // Hors du filtre affiche : pas de ligne, le statut le dit
    select(&vm, "kind:Id");
    let rows = vm.items.len();
    add(&vm, &["Nouveau - Titre.mp3"], Some("cat:2"));
    store.wait_for(3);
    finish("Nouveau - Titre.mp3", None);
    assert_eq!(vm.items.len(), rows);
    let status = vm.status.get();
    assert!(status.contains("ajouté dans Nouveautés") && status.contains("hors du filtre affiché"));

    // Doublon : la ligne existante devient courante
    select(&vm, "all");
    add(&vm, &["Stromae - Alors on danse.mp3"], Some("cat:1"));
    store.wait_for(4);
    store.complete_as_duplicate("Stromae - Alors on danse.mp3", 2);
    wait_until("le doublon", || vm.status.get().contains("était déjà dans Gold"));
    assert_eq!(selected().id(), 2);
    let disabled = MediaDetailDto {
        is_enabled: false,
        ..detail(9, "X", "Y", Some((1, "Gold")))
    };
    assert!(!vm.matches(&disabled), "une fiche hors diffusion n'entre pas dans la vue courante");
}

// ------------------------------------------------------------------ suppression definitive (contrat 1.24) et fiches hors diffusion

fn requests(store: &UploadStore) -> Vec<MediaDeleteRequest> {
    store.delete_requests.lock().unwrap().clone()
}

fn done_on(ids: &std::sync::Mutex<Vec<i64>>) -> Vec<i64> {
    ids.lock().unwrap().clone()
}

#[test]
fn delete_asks_the_server_first_confirms_in_red_with_its_words_and_removes_the_rows_for_good() {
    let Bench { vm, store, dialogs } = bench();
    assert_eq!(vm.items.len(), 4, "l'element 5 est hors diffusion : absent de « Tout »");
    assert!(!can(&vm.delete_command), "rien de selectionne");
    assert_eq!(vm.delete_label(), "Supprimer…");
    let rows = [row(&vm, 1), row(&vm, 3)];
    vm.selected_item.set(rows[0].clone());
    vm.set_selected_rows(&rows);

    dialogs.answer.set(false);
    assert!(run(&vm.delete_command));
    let asked: Vec<_> = requests(&store).iter().map(|request| request.confirmed).collect();
    assert_eq!(asked, [false], "d'abord l'apercu du serveur, rien n'est ecrit");
    assert_eq!(*dialogs.asked.borrow(), ["Supprimer ces 2 éléments ?"]);
    {
        let confirmations = dialogs.confirmations.borrow();
        assert_eq!(confirmations[0].verb, "Supprimer définitivement");
        assert_eq!(
            confirmations[0].severity,
            ConfirmSeverity::Destructive,
            "rien ne pourra etre annule : verbe en rouge"
        );
        assert!(confirmations[0].detail.contains("rien ne pourra être annulé"));
        assert!(confirmations[0].detail.contains("2 lignes des heures à venir"));
    }
    assert!(done_on(&store.deleted).is_empty(), "refuse : rien ne bouge");
    assert_eq!(vm.items.len(), 4);

    dialogs.answer.set(true);
    let trees = store.tree_calls();
    assert!(run(&vm.delete_command));
    let last = requests(&store).pop().unwrap();
    assert!(last.confirmed);
    assert_eq!(last.ids, [1, 3]);
    assert_eq!(done_on(&store.deleted), [1, 3]);
    assert_eq!(ids(&vm), [4, 2]);
    assert_eq!(vm.total.get(), 2);
    assert_eq!(
        vm.selected_item.get().unwrap().id(),
        4,
        "la ligne voisine (meme rang) devient courante pour enchainer au clavier"
    );
    assert_eq!(vm.status.get(), "2 éléments supprimés · heures à venir : 1 remplacée, 1 retirée");
    assert!(!vm.has_error.get());
    assert_eq!(store.tree_calls(), trees + 1);
    assert_eq!(node(&vm, "all").count.get(), 2);
    assert!(!can(&vm.undo_last_command), "une suppression ne se defait pas : plus de corbeille");
    assert_eq!(vm.undo_label(), "Annuler");
}

#[test]
fn delete_refused_by_the_server_says_why_and_only_the_deletable_rows_go() {
    let Bench { vm, store, dialogs } = bench();
    let reason = "est à l'antenne : attendez la fin de sa diffusion".to_owned();
    store.refusals.lock().unwrap().insert(2, reason);
    vm.selected_item.set(row(&vm, 2));
    assert!(run(&vm.delete_command));
    assert!(
        dialogs.asked.borrow().is_empty(),
        "rien de supprimable : pas de question, la raison"
    );
    assert!(vm.has_error.get());
    assert!(vm.status.get().contains("« Stromae — Alors on danse » est à l'antenne"));
    assert!(requests(&store).iter().all(|request| !request.confirmed));

    vm.set_selected_rows(&[row(&vm, 2), row(&vm, 3)]);
    assert!(run(&vm.delete_command));
    assert_eq!(
        *dialogs.asked.borrow(),
        ["Supprimer « Zaho de Sagazan — La symphonie des éclairs » ?"]
    );
    assert!(
        dialogs.confirmations.borrow()[0]
            .detail
            .contains("Non supprimé : « Stromae — Alors on danse » est à l'antenne")
    );
    assert_eq!(requests(&store).pop().unwrap().ids, [3]);
    assert_eq!(done_on(&store.deleted), [3]);
    assert!(ids(&vm).contains(&2) && !ids(&vm).contains(&3));
    assert!(vm.status.get().contains("supprimé") && vm.status.get().contains("est à l'antenne"));
}

#[test]
fn hors_diffusion_filter_shows_only_while_old_trashed_items_remain_and_offers_restore_and_delete() {
    let Bench { vm, store, dialogs } = bench();
    assert!(
        vm.quick_filters.iter().all(|filter| filter.label != "Corbeille"),
        "plus de corbeille"
    );
    let filter = vm.quick_filter("trash").unwrap().clone();
    assert_eq!(filter.label, "Hors diffusion");
    assert_eq!(filter.count.get(), Some(1), "une fiche mise a la corbeille avant le contrat 1.24");
    assert!(filter.is_available.get());
    assert!(!vm.is_disabled_view());
    toggle_filter(&vm, "trash");
    assert!(vm.is_disabled_view());
    assert_eq!(store.queries().last().unwrap().filter.as_deref(), Some("trash"));
    assert_eq!(ids(&vm), [5]);
    let disabled = row(&vm, 5);
    assert!(disabled.is_disabled());
    assert!(disabled.status_hint.starts_with("Hors diffusion"));
    vm.selected_item.set(disabled);
    assert!(can(&vm.restore_command));
    assert!(can(&vm.delete_command), "une ancienne fiche a la corbeille se supprime pour de bon");
    assert!(!can(&vm.move_to_command), "une fiche hors diffusion ne se range pas");
    let with_target = browser(store.clone(), |options| {
        options.can_edit = true;
        options.target = Some(Rc::new(RecordingTarget::default()));
    });
    toggle_filter(&with_target, "trash");
    with_target.selected_item.set(row(&with_target, 5));
    assert!(
        !can(&with_target.insert_next_command),
        "une fiche hors diffusion ne se programme pas"
    );

    assert!(run(&vm.delete_command));
    assert_eq!(*dialogs.asked.borrow(), ["Supprimer « Vianney — D'or et d'étain » ?"]);
    assert_eq!(done_on(&store.deleted), [5]);
    assert!(vm.items.is_empty());
    assert_eq!(filter.count.get(), Some(0));
    assert!(filter.is_available.get(), "choisie, la pastille reste pour qu'on puisse la quitter");
    toggle_filter(&vm, "trash");
    assert!(!filter.is_available.get(), "plus rien hors diffusion : la pastille disparait");
    assert!(!vm.is_disabled_view());
    assert!(vm.items.to_vec().iter().all(|row| !row.is_disabled()));
}

#[test]
fn restoring_an_old_trashed_item_puts_it_back_in_rotation() {
    let Bench { vm, store, .. } = bench();
    toggle_filter(&vm, "trash");
    vm.selected_item.set(row(&vm, 5));
    assert!(run(&vm.restore_command));
    assert_eq!(done_on(&store.restored), [5]);
    assert!(vm.items.is_empty());
    assert_eq!(vm.status.get(), "« Vianney — D'or et d'étain » remis en diffusion");
    assert_eq!(vm.quick_filter("trash").unwrap().count.get(), Some(0));
    toggle_filter(&vm, "trash");
    assert_eq!(vm.items.len(), 5, "de retour dans « Tout »");

    // Remise en diffusion depuis la fiche : rien a retirer de « Tout », la ligne est relue.
    done!(vm.on_item_enabled_elsewhere(2, true));
    assert!(ids(&vm).contains(&2));
    // Suppression depuis la fiche : la ligne sort.
    store.items().shift_remove(&2);
    done!(vm.on_item_deleted_elsewhere(2));
    assert!(!ids(&vm).contains(&2));
}

#[test]
fn against_a_server_older_than_1_24_delete_only_puts_items_out_of_rotation_and_says_so() {
    let Bench { vm, store, dialogs } = bench_of(UploadStore::seeded().with(|store| store.deletes_for_good = false));
    assert_eq!(vm.delete_label(), "Mettre hors diffusion…");
    assert!(vm.delete_tooltip().contains("ne supprime pas encore"));
    vm.selected_item.set(row(&vm, 1));
    assert!(run(&vm.delete_command));
    assert_eq!(
        *dialogs.asked.borrow(),
        ["Mettre « Angèle — Bruxelles je t'aime » hors diffusion ?"]
    );
    {
        let confirmations = dialogs.confirmations.borrow();
        assert_eq!(confirmations[0].severity, ConfirmSeverity::Normal, "reversible : rien n'est perdu");
        assert!(confirmations[0].detail.contains("son fichier est gardé"));
    }
    assert!(
        requests(&store).is_empty(),
        "jamais la route 1.24 face a un serveur qui ne la connait pas"
    );
    assert_eq!(done_on(&store.disabled), [1]);
    assert!(vm.status.get().contains("mis hors diffusion (fichier gardé)"));
    assert_eq!(vm.quick_filter("trash").unwrap().count.get(), Some(2));

    toggle_filter(&vm, "trash");
    vm.selected_item.set(vm.items.get(0));
    assert!(!can(&vm.delete_command), "deja hors diffusion, et ce serveur ne supprime pas");
    assert!(can(&vm.restore_command));
}

#[test]
fn everything_is_greyed_with_a_reason_when_the_store_cannot_receive_files() {
    let closed = || UploadStore::seeded().with(|store| store.can_upload = false);
    let store = Arc::new(closed());
    let observer = browser(store.clone(), |_| {});
    rest(&observer);
    assert!(!observer.can_upload());
    observer.selected_item.set(observer.items.get(0));
    assert!(!can(&observer.delete_command));
    let reason = observer.upload_disabled_reason();
    assert!(reason.contains("ajouter des sons") && !reason.contains("programmateur"));
    assert_eq!(observer.add_files_tooltip(), reason);
    let tooltip = observer.delete_tooltip();
    assert!(tooltip.contains("droit de supprimer") && !tooltip.contains("programmateur"));
    assert_eq!(add(&observer, &["a.mp3"], None), 0, "un depot est refuse aussi");
    assert!(observer.has_error.get());
    assert!(store.received().is_empty());

    let Bench { vm: demo, .. } = bench_of(closed());
    assert!(demo.upload_disabled_reason().contains("démonstration"));

    let Bench { vm: programmer, .. } = bench();
    assert!(programmer.add_files_tooltip().contains("Ctrl+Maj+A"));
}

// ------------------------------------------------------------------ fiche

fn stored(store: &Arc<DemoMediaStore>, id: i64) -> Option<MediaDetailDto> {
    let store = store.clone();
    wait(async move { store.detail(id).await }).unwrap()
}

#[test]
fn detail_sheet_deletes_for_good_after_a_red_confirmation_and_restores_a_disabled_item() {
    let store = Arc::new(DemoMediaStore::new(&[], None));
    let dialogs = Rc::new(StubDialogService::default());
    dialogs.answer.set(false);
    let vm = sheet(store.clone(), 2, true, Some(&dialogs));
    let deleted: Rc<RefCell<Vec<i64>>> = Rc::default();
    let seen = deleted.clone();
    let _deleted = vm.deleted.subscribe(move |id| seen.borrow_mut().push(*id));
    assert!(vm.can_delete());
    assert!(!can(&vm.delete_item_command), "pas encore chargee");
    done!(vm.load());
    assert_eq!(vm.delete_label(), "Supprimer…", "casse de phrase");
    assert!(!vm.show_restore(), "diffusable : rien a remettre");
    assert!(run(&vm.delete_item_command));
    {
        let confirmations = dialogs.confirmations.borrow();
        assert_eq!(confirmations.len(), 1);
        assert_eq!(confirmations[0].question, "Supprimer « The Weeknd — Blinding Lights » ?");
        assert_eq!(confirmations[0].verb, "Supprimer définitivement");
        assert_eq!(confirmations[0].severity, ConfirmSeverity::Destructive);
    }
    assert!(stored(&store, 2).is_some(), "refuse : rien n'est supprime");
    dialogs.answer.set(true);
    assert!(run(&vm.delete_item_command));
    assert!(stored(&store, 2).is_none());
    assert!(vm.is_deleted.get());
    assert!(!can(&vm.save_command), "la fiche n'existe plus");
    assert_eq!(deleted.take(), [2]);
    assert!(vm.status.get().contains("supprimé"));

    // Une fiche hors diffusion (ancienne corbeille) : remise en diffusion d'un clic, sans passer par ENREGISTRER.
    let disable = |id| {
        let store = store.clone();
        wait(async move { store.disable(id).await }).unwrap()
    };
    assert!(disable(3));
    let old = sheet(store.clone(), 3, true, None);
    let enabled: Rc<RefCell<Vec<(i64, bool)>>> = Rc::default();
    let seen = enabled.clone();
    let _enabled = old.enabled_changed.subscribe(move |change| seen.borrow_mut().push(*change));
    done!(old.load());
    assert!(old.is_disabled());
    assert!(old.show_restore());
    assert!(run(&old.restore_item_command));
    assert!(old.is_enabled.get());
    assert!(stored(&store, 3).unwrap().is_enabled);
    assert_eq!(enabled.take(), [(3, true)]);

    // Face a un serveur de moins de 1.24 : « Mettre hors diffusion… », reversible.
    store.configure(|options| options.deletes_for_good = false);
    let legacy = sheet(store.clone(), 4, true, Some(&Rc::new(StubDialogService::default())));
    done!(legacy.load());
    assert_eq!(legacy.delete_label(), "Mettre hors diffusion…");
    assert!(run(&legacy.delete_item_command));
    assert!(!stored(&store, 4).unwrap().is_enabled, "fiche gardee, hors diffusion");
    assert!(!legacy.show_delete(), "deja hors diffusion : ce serveur ne sait rien faire de plus");

    assert!(!sheet(store, 1, false, None).can_delete());
}

#[test]
fn a_row_built_from_a_sheet_keeps_its_identity() {
    let sheet = detail(7, "Artiste", "Titre", Some((1, "Gold")));
    let item = item_of(&sheet);
    assert_eq!((item.id, item.category_id, item.duration_ms), (7, Some(1), 180_000));
}
