//! Ecran Médiathèque : chargement, recherche, insertion au clavier, fiche, depot dans la playlist, ajout de fichiers, suppression definitive, volume.

use std::{cell::Cell, cell::RefCell, rc::Rc};

use radio_client_core::media_store::MediaStore;
use radio_client_presentation::{
    session::demo_media,
    view_models::{ItemStatus, MediaBrowserViewModel, MediaDetailSection, MediaRowViewModel},
};
use radio_contracts::{DateTime, ItemKind, MediaQueryDto, MediaUpdateRequest};

use crate::{
    harness::{settle, wait, wait_until},
    library::Library,
    support::*,
};

#[test]
fn library_loads_with_tree_quick_filters_and_states() {
    let l = Library::new();
    assert_eq!(l.post.shell.current_screen().unwrap().base().key, "mediatheque");
    assert!(
        l.browser.items.len() > 40,
        "la mediatheque de demonstration a une cinquantaine d'elements diffusables"
    );
    assert!(l.is_shown("Nouveautés"));
    assert!(
        l.is_shown("Émissions spéciales"),
        "les categories vides se montrent par defaut, attenuees"
    );
    assert_eq!(l.browser.quick_filter("missing").unwrap().count.get(), Some(1));
    l.browser.show_empty_categories.set(false);
    assert!(!l.is_shown("Émissions spéciales"), "la bascule masque les categories vides");
    l.browser.show_empty_categories.set(true);

    assert!(!l.lib.has_selection());
    l.browser.selected_item.set(l.row_of("Dua Lipa"));
    assert!(l.lib.has_selection());
}

/// « Des dossiers avec des éléments mais aucun résultat » : un dossier montre tout ce que son compteur annonce, quelle que soit la nature ou la période de
/// chaque élément, et la ligne dit pourquoi elle ne se programme pas ; un filtre qui vide la liste se nomme et se retire.
#[test]
fn a_folder_shows_what_its_counter_announces_whatever_the_kind_or_period_of_its_items() {
    let l = Library::new();
    const ADS: i32 = 7;
    let store = l.store.clone();
    let query = MediaQueryDto {
        category_id: Some(ADS),
        ..MediaQueryDto::default()
    };
    let ads = wait(async move { store.page(&query).await }).unwrap().items;
    assert_eq!(ads.len(), 3);
    let in_months = |months: i64| Some(DateTime::utc_now().add_ms(months * 30 * DAY_MS));
    for (ad, kind, start_date, end_date) in [
        (&ads[0], ItemKind::Other, None, None),
        (&ads[1], ItemKind::Ad, in_months(-3), in_months(-2)),
        (&ads[2], ItemKind::Ad, in_months(2), None),
    ] {
        let (store, id) = (l.store.clone(), ad.id);
        let request = MediaUpdateRequest {
            title: ad.title.clone(),
            artist: ad.artist.clone(),
            category_id: ad.category_id,
            is_enabled: true,
            daypart_hours_mask: 0xFF_FFFF,
            daypart_days_mask: 0x7F,
            kind,
            start_date,
            end_date,
            ..MediaUpdateRequest::default()
        };
        wait(async move { store.update(id, &request).await }).unwrap();
    }
    let browser = l.browser.clone();
    done!(browser.reload_silently());

    let ads = find(&l.browser.nodes, |node| node.dto().category_id == Some(ADS));
    l.select(&ads);
    assert_eq!(ads.count.get(), 3);
    assert_eq!(l.browser.items.len(), 3, "autant de lignes que le compteur");
    assert!(!l.lib.show_empty());
    let rows = l.browser.items.to_vec();
    assert_eq!(rows.iter().filter(|row| row.show_expired()).count(), 1);
    assert_eq!(rows.iter().filter(|row| row.show_upcoming()).count(), 1);
    l.browser.selected_item.set(find(&l.browser.items, |row| row.show_expired()));
    assert_eq!(l.lib.selected_state_text(), "PÉRIMÉ");

    let music = l.browser.kind_chips.iter().find(|chip| chip.kind == Some(ItemKind::Music));
    assert!(run_with(&l.browser.set_kind_command, music.unwrap().clone()));
    l.rest();
    assert!(l.browser.items.is_empty());
    assert!(l.lib.show_empty());
    assert!(l.lib.is_emptied_by_filter());
    assert_eq!(l.lib.empty_title(), "Rien avec ce filtre");
    assert!(l.lib.empty_message().contains("3 éléments") && l.lib.empty_message().contains("Musique"));

    assert!(run(&l.browser.clear_filters_command));
    l.rest();
    assert_eq!(l.browser.items.len(), 3);
    assert!(!l.lib.show_empty());
}

/// Ce que l'ecran a demande a la vue, dans l'ordre.
fn focus_requests(l: &Library) -> Rc<RefCell<Vec<&'static str>>> {
    let asked: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    for (event, name) in [
        (&l.lib.focus_search_requested, "recherche"),
        (&l.lib.focus_results_requested, "resultats"),
        (&l.lib.focus_tree_requested, "arbre"),
        (&l.lib.focus_move_picker_requested, "deplacer"),
        (&l.lib.focus_folder_name_requested, "dossier"),
        (&l.lib.focus_category_code_requested, "categorie"),
    ] {
        let seen = asked.clone();
        std::mem::forget(event.subscribe(move |()| seen.borrow_mut().push(name)));
    }
    asked
}

#[test]
fn search_then_enter_inserts_next_and_shift_enter_at_the_end() {
    let l = Library::new();
    let asked = focus_requests(&l);
    assert!(l.press("Ctrl+F"));
    assert_eq!(asked.take(), ["recherche"], "Ctrl+F donne le focus a la recherche");
    l.browser.search_text.set("Stromae");
    l.rest(); // temporisation de 200 ms sur l'horloge de l'interface
    let rows = l.browser.items.to_vec();
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .all(|row| row.artist().contains("Stromae") || row.title().contains("Stromae"))
    );

    // Entrée dans la recherche : le focus passe aux resultats ; Entrée sur la liste : en suivant.
    assert!(l.type_key("Return"));
    assert_eq!(asked.take(), ["resultats"]);
    let main = l.post.main();
    let before = main.playlist.len();
    let row = rows[0].clone();
    l.browser.selected_item.set(row.clone());
    assert!(l.press("Return"));
    wait_until("l'insertion", || main.playlist.len() == before + 1);
    let queued = |line: &Rc<radio_client_presentation::view_models::PlaylistItemViewModel>| {
        line.title == row.title() && line.status.get() == ItemStatus::Queued
    };
    assert!(main.playlist.to_vec().iter().any(queued));

    assert!(l.press("Shift+Return"));
    wait_until("l'insertion en fin", || main.playlist.len() == before + 2);
    assert_eq!(
        main.playlist.to_vec().last().unwrap().title,
        row.title(),
        "Maj+Entrée insere en fin"
    );

    // Espace ne joue rien dans une liste : l'antenne ne bouge pas.
    let current = main.current.get();
    assert!(l.press("Space"));
    assert_eq!(main.current.get(), current);
}

#[test]
fn f2_opens_the_sheet_and_escape_closes_it_with_confirmation_when_dirty() {
    let l = Library::new();
    l.browser.selected_item.set(l.row_of("Angèle"));
    assert!(l.press("F2"));
    assert!(l.lib.is_sheet_open());
    let sheet = l.sheet();
    assert_eq!(sheet.title.get(), "Bruxelles je t'aime");
    assert!(run_with(&l.lib.select_sheet_section_command, MediaDetailSection::Scheduling));
    assert_eq!(sheet.selected_section.get(), MediaDetailSection::Scheduling);

    sheet.comment.set("Version radio");
    assert!(sheet.is_dirty());
    assert!(l.press("Escape"));
    let dialog = l.dialog();
    assert_eq!(
        dialog.request.verb, "Fermer sans enregistrer",
        "fermer une fiche modifiee se confirme"
    );
    l.post.answer(false);
    settle();
    assert!(l.lib.is_sheet_open(), "Continuer l'édition garde la fiche");

    assert!(l.type_key("Ctrl+S"));
    wait_until("l'enregistrement", || !sheet.save_command.is_running());
    assert!(!sheet.is_dirty(), "Ctrl+S enregistre la fiche");
    assert!(l.press("Escape"));
    wait_until("la fermeture", || !l.lib.is_sheet_open());
}

#[test]
fn rows_dropped_on_the_upcoming_playlist_land_at_the_position() {
    let l = Library::new();
    let main = l.post.main();
    assert!(run(&l.lib.show_playlist_command));
    l.post.tick(30);
    assert!(l.lib.is_playlist_pane());
    // Une ligne hors d'un ecran publicitaire : les gardes n'y deplacent rien.
    let target = find(&l.lib.upcoming, |line| line.status.get() == ItemStatus::Queued);
    let index = main.playlist.index_of(&target).unwrap();
    let rows = l.first_rows(2);
    let lib = l.lib.clone();
    let (dropped, before) = (rows.clone(), target.clone());
    assert_eq!(wait(async move { lib.drop_at(&dropped, Some(&before)).await }), 2);
    let titles: Vec<_> = main.playlist.to_vec()[index..index + 2]
        .iter()
        .map(|line| line.title.clone())
        .collect();
    assert_eq!(
        titles,
        [rows[0].title(), rows[1].title()],
        "la premiere ligne deposee prend la place visee"
    );

    toggle_filter(&l.browser, "missing");
    let missing = l.browser.items.get(0).unwrap();
    assert!(missing.is_missing());
    let lib = l.lib.clone();
    assert_eq!(
        wait(async move { lib.drop_at(&[missing], None).await }),
        0,
        "un fichier manquant ne se programme pas"
    );

    assert!(run(&l.lib.show_detail_command));
    assert!(!l.lib.show_playlist_pane());
    l.lib.is_dragging_rows.set(true);
    assert!(l.lib.show_playlist_pane(), "le volet montre les cibles pendant un glisser");
    l.lib.is_dragging_rows.set(false);
    assert!(l.lib.show_detail_pane());
}

#[test]
fn added_files_appear_in_the_imports_band_and_land_in_the_category() {
    let l = Library::new();
    l.select_named("Nouveautés");
    let folder = l.post.data_dir.join("a-envoyer");
    let sounds = demo_media::synthesize(&folder).unwrap();
    let files = ["Ada - Un.wav", "Bob - Deux.wav"].map(|name| folder.join(name));
    for (sound, file) in sounds.iter().zip(&files) {
        std::fs::rename(sound, file).unwrap();
    }
    l.post.files.files.replace(Some(files.to_vec()));
    let before = l.browser.items.len();
    assert!(l.press("Ctrl+Shift+A"));
    assert_eq!(l.post.files.asked.get(), 1, "Ctrl+Maj+A ouvre le selecteur de fichiers");
    wait_until("la bande AJOUTS", || l.lib.has_imports());
    let imports = l.browser.imports.items.to_vec();
    assert_eq!(imports.len(), 2);
    assert!(imports.iter().all(|import| import.category_name.get() == "Nouveautés"));
    l.post
        .tick_until("la fin des envois", || imports.iter().all(|import| import.is_finished()));
    assert!(imports.iter().all(|import| import.is_success()));
    assert_eq!(l.browser.items.len(), before + 2, "les deux lignes entrent dans la liste");
}

#[test]
fn returning_lands_on_the_same_category_search_and_row() {
    let l = Library::new();
    let asked = focus_requests(&l);
    let gold = l.node("Gold");
    l.select(&gold);
    l.browser.search_text.set("a");
    l.rest();
    let row = l.browser.items.get(0).unwrap();
    assert!(l.type_key("Down"));
    assert_eq!(asked.take(), ["resultats"], "↓ passe aux resultats");
    l.browser.selected_item.set(row.clone());

    l.post.shell.navigate("antenne");
    l.post.tick(3);
    assert!(!radio_client_presentation::shell::Screen::base(&*l.lib).is_active.get());
    l.post.shell.navigate("mediatheque");
    l.rest();
    assert_eq!(l.browser.selected_node.get(), Some(gold), "la categorie choisie est gardee");
    assert_eq!(l.browser.search_text.get(), "a", "la recherche est gardee");
    assert_eq!(l.browser.selected_item.get(), Some(row), "la ligne choisie est gardee");
}

#[test]
fn ctrl_e_asks_for_the_cue_editor_on_the_media() {
    let l = Library::new();
    let opened = Rc::new(Cell::new(0));
    let seen = opened.clone();
    let _keep = l.lib.cue_editor_requested.subscribe(move |id| seen.set(*id));
    let row = l.row_of("Daft Punk");
    l.browser.selected_item.set(row.clone());
    assert!(l.press("Ctrl+E"));
    assert_eq!(opened.take(), row.id(), "le media, pas une ligne de playlist");
    let sheet = l.open_sheet(row.id());
    assert!(run(&sheet.open_cue_editor_command));
    assert_eq!(opened.take(), row.id(), "la fiche ouvre le meme editeur");
}

// ------------------------------------------------------------------ suppression definitive

#[test]
fn delete_asks_in_red_with_the_server_words_and_the_row_is_gone_for_good() {
    let l = Library::new();
    assert!(
        !l.browser.quick_filter("trash").unwrap().is_available.get(),
        "aucune fiche hors diffusion : pas de pastille"
    );
    let row = l.row_of("Dua Lipa");
    l.browser.selected_item.set(row.clone());
    assert!(l.press("Delete"));
    let dialog = l.dialog();
    assert_eq!(dialog.request.question, "Supprimer « Dua Lipa — Houdini » ?");
    assert_eq!(dialog.request.verb, "Supprimer définitivement");
    assert!(
        dialog.is_destructive(),
        "rien ne pourra etre annule : verbe en rouge, focus sur « Annuler »"
    );
    assert_eq!(dialog.request.safe_choice, "Annuler");
    assert!(
        dialog
            .request
            .detail
            .contains("la fiche et son fichier audio disparaissent du serveur, rien ne pourra être annulé")
    );
    l.post.answer(true);
    wait_until("la suppression", || !l.browser.delete_command.is_running());
    l.rest();
    assert!(!l.has_row(row.id()));
    assert_eq!(l.status(), "« Dua Lipa — Houdini » supprimé");
    assert!(l.detail(row.id()).is_none(), "fiche supprimee pour de bon");

    // Ctrl+Z ne ramene rien : une suppression ne se defait pas.
    assert!(l.press("Ctrl+Z"));
    assert!(!l.has_row(row.id()));

    // Un element que le serveur refuse : la raison, sans question.
    let on_air = l.row_of("The Weeknd");
    l.store.configure(|options| {
        let reason = "est à l'antenne : attendez la fin de sa diffusion".to_owned();
        options.delete_refusals.insert(on_air.id(), reason);
    });
    l.browser.selected_item.set(on_air.clone());
    assert!(l.press("Delete"));
    wait_until("le refus", || !l.browser.delete_command.is_running());
    assert!(!l.is_asking());
    assert!(l.browser.has_error.get());
    assert!(l.status().contains("« The Weeknd — Blinding Lights » est à l'antenne"));
    assert!(l.has_row(on_air.id()));
}

#[test]
fn old_trashed_items_show_under_hors_diffusion_until_they_are_restored_or_deleted() {
    let l = Library::new();
    // Deux fiches mises a la corbeille avant le contrat 1.24 : la migration n'y touche pas, elles sont hors diffusion.
    let old = [l.row_of("Stromae"), l.row_of("Daft Punk")];
    for row in &old {
        let (store, id) = (l.store.clone(), row.id());
        assert!(wait(async move { store.disable(id).await }).unwrap());
    }
    let browser = l.browser.clone();
    done!(browser.reload_silently());
    let chip = l.browser.quick_filter("trash").unwrap().clone();
    assert_eq!(chip.label, "Hors diffusion");
    assert!(chip.is_available.get(), "il en reste : la pastille se montre");
    assert_eq!(chip.count.get(), Some(2));

    toggle_filter(&l.browser, "trash");
    assert!(l.browser.is_disabled_view());
    let rows = l.browser.items.to_vec();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row: &Rc<MediaRowViewModel>| row.is_disabled()));
    l.browser.selected_item.set(l.row_of("Stromae"));
    assert_eq!(l.lib.selected_state_text(), "HORS DIFFUSION");

    assert!(run(&l.browser.restore_command));
    assert_eq!(l.status(), "« Stromae — Alors on danse » remis en diffusion");
    assert!(l.detail(old[0].id()).unwrap().is_enabled);
    assert_eq!(l.browser.items.len(), 1);

    l.browser.selected_item.set(l.browser.items.get(0));
    let question = l.run_answering(&l.browser.delete_command, true);
    assert_eq!(question, "Supprimer « Daft Punk — Get Lucky » ?");
    assert!(l.browser.items.is_empty());
    assert!(l.lib.show_empty());
    assert_eq!(l.lib.empty_title(), "Plus aucune fiche hors diffusion");
    assert_eq!(chip.count.get(), Some(0));

    toggle_filter(&l.browser, "trash");
    assert!(!chip.is_available.get(), "plus rien hors diffusion : la pastille disparait");
    let shown = artists(&l.browser);
    assert!(shown.iter().any(|artist| artist == "Stromae") && !shown.iter().any(|artist| artist == "Daft Punk"));
}

#[test]
fn the_sheet_deletes_for_good_and_closes() {
    let l = Library::new();
    let row = l.row_of("Angèle");
    let sheet = l.open_sheet(row.id());
    assert_eq!(sheet.delete_label(), "Supprimer…");
    assert!(!sheet.show_restore(), "fiche diffusable");
    let question = l.run_answering(&sheet.delete_item_command, true);
    assert_eq!(question, "Supprimer « Angèle — Bruxelles je t'aime » ?");
    wait_until("la fermeture de la fiche", || !l.lib.is_sheet_open());
    wait_until("le retrait de la ligne", || !l.has_row(row.id()));
}

// ------------------------------------------------------------------ fuites

/// Fermer un poste qui a tout ouvert dans la mediatheque libere tout.
#[test]
fn closing_a_post_frees_the_library_and_everything_it_opened() {
    let l = Library::new();
    let row = l.first_rows(1).remove(0);
    let sheet = l.open_sheet(row.id());
    l.browser.selected_item.set(row.clone());
    l.close_sheet();
    assert!(run(&l.browser.move_to_command));
    let picker = l.lib.move_picker.get().unwrap();
    assert!(run(&picker.cancel_command));
    let gone = (
        Rc::downgrade(&l.lib),
        Rc::downgrade(&l.browser),
        Rc::downgrade(&sheet),
        Rc::downgrade(&picker),
        Rc::downgrade(&l.browser.imports),
        Rc::downgrade(&row),
        Rc::downgrade(&l.browser.nodes.get(0).unwrap()),
    );
    drop((row, sheet, picker));
    assert!(gone.2.upgrade().is_none(), "la fiche fermee est liberee");
    assert!(gone.3.upgrade().is_none(), "le choix ferme est libere");
    let clock = l.post.clock.clone();
    drop(l);
    settle();
    assert!(gone.0.upgrade().is_none(), "l'ecran");
    assert!(gone.1.upgrade().is_none(), "le navigateur");
    assert!(gone.4.upgrade().is_none(), "la file d'envoi");
    assert!(gone.5.upgrade().is_none(), "une ligne");
    assert!(gone.6.upgrade().is_none(), "un noeud");
    drop(clock);
}

/// Ouvrir et fermer la fiche, le choix d'une destination ou relire la liste ne laisse rien derriere soi.
#[test]
fn a_long_session_keeps_nothing_of_the_closed_sheets_nor_of_the_replaced_rows() {
    let l = Library::new();
    let old = Rc::downgrade(&l.first_rows(1)[0]);
    let mut sheets = Vec::new();
    for row in l.first_rows(5) {
        let sheet = l.open_sheet(row.id());
        sheets.push(Rc::downgrade(&sheet));
        drop(sheet);
        assert!(l.close_sheet());
    }
    settle();
    assert!(sheets.iter().all(|sheet| sheet.upgrade().is_none()));
    let browser: Rc<MediaBrowserViewModel> = l.browser.clone();
    done!(browser.search());
    l.rest();
    assert!(old.upgrade().is_none(), "la ligne remplacee est liberee");
}
