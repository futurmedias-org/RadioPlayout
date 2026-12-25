//! « Ajouter un élément… » depuis l'ecran Antenne (Inser, ↓ puis Entrée, clic, Échap), et les reperes d'une ligne sur son deck.

use std::rc::Rc;

use radio_audio::TimeSpan;
use radio_client_presentation::{
    antenne::PlaylistAddPickerViewModel,
    services::answered,
    view_models::{ItemType, PlaylistItemViewModel},
};
use radio_contracts::{CuePointsDto, ItemKind, MediaCueDto, MediaQueryDto};

use super::{
    harness::{DemoPost, seconds, wait, wait_until},
    support::{Line, RecordingAir, first_queued, index, line, press, run, run_with, toasts},
};

/// Ligne a venir, au milieu de la playlist : on insere apres elle.
fn queued_anchor(post: &DemoPost) -> Line {
    let lines = post.main().playlist.to_vec();
    lines.into_iter().filter(|p| p.is_queued() && !p.is_in_screen()).nth(1).unwrap()
}

/// La recherche ouverte, ses resultats arrives.
fn searched(post: &DemoPost) -> Rc<PlaylistAddPickerViewModel> {
    post.tick(3);
    let picker = post.shell.antenne.add_picker.get().expect("« Ajouter un élément… » ne s'ouvre pas");
    wait_until("la recherche", || !picker.media.is_searching.get());
    picker
}

fn wait_for_insertion(post: &DemoPost) {
    wait_until("l'insertion referme la recherche", || !post.shell.antenne.is_add_picker_open());
}

#[test]
fn insert_opens_the_search_down_then_enter_inserts_after_the_selected_line() {
    let post = DemoPost::new();
    let main = post.main();
    let anchor = queued_anchor(&post);
    main.selected_item.set(Some(anchor.clone()));
    post.tick(3);
    let count = main.playlist.len();

    press(&post, "Insert");
    let picker = searched(&post);
    assert_eq!(picker.anchor.as_ref(), Some(&anchor));
    assert!(picker.where_text().contains(&anchor.title), "la recherche dit ou l'element ira");
    assert!(picker.media.results.len() > 1);

    press(&post, "Down");
    let chosen = picker.media.selected.get().unwrap();
    assert!(
        Rc::ptr_eq(&chosen, &picker.media.results.get(1).unwrap()),
        "↓ choisit la ligne suivante"
    );

    press(&post, "Enter");
    wait_for_insertion(&post);
    assert_eq!(main.playlist.len(), count + 1);
    let inserted = main.playlist.get(index(&main, &anchor) + 1).unwrap();
    assert!(
        chosen.headline.contains(&inserted.title),
        "l'element choisi est insere juste apres la ligne choisie"
    );
    assert!(inserted.is_queued());
    assert!(inserted.media_item_id.is_some(), "l'element vient de la mediatheque");
    let said = toasts(&post);
    assert!(
        said.iter().any(|m| m.contains("ajouté après") && m.contains(&anchor.title)),
        "{said:?}"
    );
}

#[test]
fn escape_closes_the_search_without_adding_and_space_under_it_does_not_play_next() {
    let post = DemoPost::new();
    let main = post.main();
    main.selected_item.set(Some(queued_anchor(&post)));
    let count = main.playlist.len();
    press(&post, "Insert");
    let picker = searched(&post);

    // Hors du champ, Espace ne lance pas PLAY NEXT sous la recherche, Suppr ne retire pas la ligne.
    let next = main.next.get();
    press(&post, "Space");
    press(&post, "Delete");
    post.tick(3);
    assert!(
        post.dialogs.current.get().is_none(),
        "Suppr ne demande pas de retirer la ligne de la playlist sous la recherche"
    );
    assert!(main.next.get() == next);

    press(&post, "Escape");
    post.tick(2);
    assert!(post.shell.antenne.add_picker.get().is_none(), "Échap ferme la recherche");
    assert!(!post.shell.antenne.is_add_picker_open());
    assert_eq!(main.playlist.len(), count, "rien n'est ajoute");
    assert!(!picker.media.results.is_empty());
}

#[test]
fn a_click_on_a_result_inserts_it_and_without_selection_the_plus_button_adds_at_the_end() {
    let post = DemoPost::new();
    let main = post.main();
    main.selected_item.set(None);
    post.tick(2);
    let count = main.playlist.len();

    assert!(run(&main.open_add_item_command), "le bouton « + » de la barre ouvre la recherche");
    let picker = searched(&post);
    assert!(picker.anchor.is_none());
    assert!(picker.where_text().contains("fin de playlist"));

    let row = picker.media.results.get(2).unwrap();
    assert!(run_with(&picker.pick_command, row.clone()));
    wait_for_insertion(&post);
    assert_eq!(main.playlist.len(), count + 1);
    let last = main.playlist.get(count).unwrap();
    assert!(
        row.headline.contains(&last.title),
        "sans ligne choisie, l'element va en fin de playlist"
    );
}

#[test]
fn adding_after_a_screen_line_goes_after_the_whole_screen_and_after_a_played_line_as_next() {
    let post = DemoPost::new();
    let main = post.main();
    let spot = line(&main, |p| p.is_queued() && p.is_in_screen());
    let start = index(&main, &spot);
    let screen = main
        .playlist
        .to_vec()
        .into_iter()
        .skip(start)
        .take_while(|p| p.screen.get() == spot.screen.get());
    let end = start + screen.count();
    assert_eq!(
        main.insert_index_after(Some(&spot)),
        end as i32,
        "un ecran pub ne se coupe jamais : l'element va apres l'ecran entier"
    );

    let played = line(&main, |p| p.is_played());
    let first = index(&main, &first_queued(&main)) as i32;
    assert_eq!(
        main.insert_index_after(Some(&played)),
        first,
        "apres une ligne deja passee : en suivant, pas en fin de playlist"
    );
    let zero = TimeSpan::ZERO;
    let gone = PlaylistItemViewModel::new(987_654, ItemType::Music, "", "Partie", seconds(180), zero, zero, "");
    assert_eq!(
        main.insert_index_after(Some(&gone)),
        first,
        "une ligne qui a quitte la playlist : en suivant"
    );
    assert_eq!(main.insert_index_after(None), main.playlist.len() as i32);

    main.selected_item.set(Some(spot.clone()));
    post.tick(2);
    press(&post, "Insert");
    let place = searched(&post).where_text();
    assert!(
        place.contains("après l'écran") && place.contains(&spot.screen.get().unwrap()),
        "{place}"
    );
    let count = main.playlist.len();
    press(&post, "Enter");
    wait_for_insertion(&post);
    assert_eq!(main.playlist.len(), count + 1);
    assert!(
        !main.playlist.get(end).unwrap().is_in_screen(),
        "l'element insere est hors de l'ecran, juste apres lui"
    );
    assert_eq!(main.playlist.get(end - 1).unwrap().screen.get(), spot.screen.get());
}

/// Une ligne issue de la mediatheque, inseree apres une ligne a venir, et la fiche de son element ; l'antenne passe ensuite par un controleur qui note.
fn library_line(post: &DemoPost) -> (Line, MediaCueDto, Rc<RecordingAir>) {
    let main = post.main();
    let (store, cues) = (post.session.media.clone(), post.session.media_cues());
    let query = MediaQueryDto {
        kind: Some(ItemKind::Music),
        take: 5,
        ..MediaQueryDto::default()
    };
    let page = wait(async move { store.page(&query).await }).unwrap();
    let id = page.items.iter().find(|item| !item.is_missing).unwrap().id;
    let anchor = queued_anchor(post);
    let (on, after) = (main.clone(), anchor.clone());
    wait(async move { on.insert_media_after(id, Some(&after)).await }).unwrap();
    let line = main.playlist.get(index(&main, &anchor) + 1).unwrap();
    assert_eq!(line.media_item_id, Some(id));
    let card = wait(async move { cues.get(id).await }).unwrap().unwrap();
    let air = Rc::new(RecordingAir::default());
    main.set_air(Some(air.clone()));
    main.selected_item.set(Some(line.clone()));
    post.tick(3);
    (line, card, air)
}

/// Le poste lit cette fiche pour toute ligne.
fn read_card(post: &DemoPost, card: MediaCueDto) {
    post.main()
        .set_cue_loader(Some(Rc::new(move |_: &Line| answered(Ok(Some(card.clone()))))));
}

#[test]
fn the_deck_shows_the_markers_the_line_plays_not_those_of_the_library() {
    let post = DemoPost::new();
    let main = post.main();
    let (line, card, air) = library_line(&post);
    let cue_out = card.effective.cue_out_ms.unwrap_or(card.duration_ms);
    let library = CuePointsDto {
        outro_start_ms: Some(cue_out - 9000),
        segue_ms: Some(cue_out - 4000),
        ..card.effective.clone()
    };
    // Ligne generee avant l'analyse.
    line.cues.replace(Some(CuePointsDto {
        outro_start_ms: None,
        segue_ms: None,
        ..library.clone()
    }));
    let effective = library.clone();
    read_card(&post, MediaCueDto { effective, ..card });
    let deck = &main.decks[0];
    deck.item.set(Some(line.clone()));
    wait_until("les reperes du deck", || deck.cue_out_ms.get() > 0);
    post.tick(3);
    assert_eq!(
        deck.segue_ms.get(),
        None,
        "la ligne n'a pas d'enchaînement, le moteur ira jusqu'à la fin"
    );

    // Retouche de la ligne seule : le deck suit.
    let (on, id, cues) = (main.clone(), line.id, library.clone());
    assert_eq!(wait(async move { on.apply_line_cues(id, cues, "Repères").await }), None);
    wait_until("le deck relit les reperes de sa ligne", || deck.segue_ms.get().is_some());
    assert_eq!(deck.segue_ms.get(), library.segue_ms);
    assert_eq!(line.cues.borrow().as_ref().unwrap().segue_ms, library.segue_ms);
    assert_eq!(air.calls(), [format!("SetCues:{id}:{}", cue_out - 4000)]);
    assert_eq!(main.last_info.get(), "Repères appliqués à la playlist");
}

#[test]
fn the_deck_keeps_the_extra_intro_points_of_the_library_and_rereads_a_line_changed_elsewhere() {
    // Les lignes du serveur n'ont jamais Intro 2 ni Intro 3 : le deck les prend de la fiche.
    let post = DemoPost::new();
    let main = post.main();
    let (line, card, _) = library_line(&post);
    let (cue_in, cue_out) = (card.effective.cue_in_ms, card.effective.cue_out_ms.unwrap_or(card.duration_ms));
    let library = CuePointsDto {
        intro_end_ms: Some(cue_in + 8000),
        intro2_ms: Some(cue_in + 12_000),
        intro3_ms: Some(cue_in + 16_000),
        segue_ms: Some(cue_out - 4000),
        ..card.effective.clone()
    };
    let of_line = CuePointsDto {
        cue_in_ms: library.cue_in_ms,
        cue_out_ms: library.cue_out_ms,
        intro_end_ms: library.intro_end_ms,
        outro_start_ms: library.outro_start_ms,
        segue_ms: Some(cue_out - 6000),
        fade_in_ms: library.fade_in_ms,
        fade_out_ms: library.fade_out_ms,
        gain_db: library.gain_db,
        ..CuePointsDto::default()
    };
    read_card(
        &post,
        MediaCueDto {
            effective: library,
            ..card
        },
    );
    line.cues.replace(Some(of_line.clone()));

    let deck = &main.decks[0];
    deck.item.set(Some(line.clone()));
    wait_until("les reperes du deck", || !deck.intro_points_ms().is_empty());
    assert_eq!(
        deck.intro_points_ms(),
        [8000, 12_000, 16_000],
        "INTRO 2 et INTRO 3 viennent de la fiche"
    );
    assert_eq!(
        deck.segue_ms.get(),
        Some(cue_out - 6000),
        "l'enchainement est celui que la ligne joue"
    );

    // Retouche venue d'ailleurs (autre poste, voix posee) : le deck la relit sans attendre l'element suivant.
    line.cues.replace(Some(CuePointsDto {
        segue_ms: None,
        intro_end_ms: None,
        ..of_line
    }));
    main.on_line_cues_changed(&line);
    wait_until("le deck relit les reperes de sa ligne", || deck.segue_ms.get().is_none());
    assert!(
        deck.intro_points_ms().is_empty(),
        "une ligne sans fin d'intro n'a pas de points de parole"
    );
}
