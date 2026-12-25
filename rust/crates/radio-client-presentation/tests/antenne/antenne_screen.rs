//! Ecran Antenne : le deck a l'antenne et le suivant, les actions ecrites en toutes lettres, les en-tetes d'heure, une ligne glissee ; les touches des deux
//! cartwalls et la station d'une seule page.

use radio_automation::cartwall::CartwallLayout;
use radio_client_presentation::{
    shell::shortcut_map,
    shortcuts::shortcut_catalog,
    view_models::{CartCellViewModel, CartwallPaneViewModel},
};
use radio_ui::model::ToValue;

use super::{
    harness::{DemoPost, wait},
    support::{Line, can_with, index, line, press, run, run_with},
};

#[test]
fn the_playlist_takes_the_height_and_the_deck_on_air_stays_the_main_reference_without_cutting() {
    let post = DemoPost::new();
    post.tick(25);
    let antenne = &post.shell.antenne;
    assert!(antenne.has_hard_time.get(), "prochaine heure fixe");

    // Le deck a l'antenne a la place principale, avec son titre et son heure de fin.
    let on_air = antenne.on_air_deck.get().unwrap();
    assert!(antenne.primary_deck.get() == on_air);
    assert_eq!(on_air.title(), post.main().current.get().unwrap().title);
    assert!(
        on_air.end_time_text().starts_with("fin "),
        "heure de fin : {}",
        on_air.end_time_text()
    );
    assert!((0.0..=1.0).contains(&on_air.progress()) && on_air.progress() > 0.0);

    // L'autre deck : depart prevu, duree, intro.
    let next = antenne.next_deck.get().unwrap();
    assert!(antenne.secondary_deck.get() == next);
    assert_eq!(next.title(), post.main().next.get().unwrap().title);
    assert!(next.has_start_text() && next.has_intro_length());
    assert_eq!((next.time_text(), next.intro_length_text()), ("3:14".to_owned(), "0:15".to_owned()));
}

fn cell(pane: &CartwallPaneViewModel, index: usize) -> std::rc::Rc<CartCellViewModel> {
    pane.selected_page().unwrap().cells.get(index).unwrap()
}

/// Les touches ecrites sur les cases d'un cartwall.
fn keys(pane: &CartwallPaneViewModel) -> Vec<String> {
    let cells = pane.selected_page().unwrap().cells.to_vec();
    cells
        .iter()
        .filter(|cell| cell.has_key())
        .map(|cell| cell.key_label.get())
        .collect()
}

#[test]
fn function_keys_play_the_left_cartwall_and_shift_function_keys_the_right_one() {
    let post = DemoPost::new();
    post.shell.navigate("cartoucheur");
    post.wait_for_carts();
    let cart = &post.session.cartwall;
    run(&cart.set_mix_command);
    press(&post, "Shift+F1");
    press(&post, "F2");
    post.tick_until("Maj+F1 : premiere case du cartwall de droite", || cell(&cart.right, 0).is_playing());
    post.tick_until("F2 : deuxieme case du cartwall de gauche", || cell(&cart.left, 1).is_playing());
    assert!(!cell(&cart.left, 0).is_playing());
    assert!(!cell(&cart.right, 1).is_playing());

    // Les touches sont ecrites sur les cases ; F10 et F12 restent FADE et STOP, aucune case ne les porte.
    let (left, right) = (keys(&cart.left), keys(&cart.right));
    let on = |keys: &[String], key: &str| keys.iter().any(|k| k == key);
    assert!(on(&right, "Maj+F1") && on(&right, "Maj+F5"), "{right:?}");
    assert!(
        on(&left, "F1") && on(&left, "F9") && on(&left, "F11") && !on(&left, "F10") && !on(&left, "F12"),
        "{left:?}"
    );
    let palette = post.shell.palette.all();
    assert!(
        palette
            .iter()
            .any(|c| c.title == "Déclencher le cart 1 à droite" && c.gesture == "Maj+F1")
    );
    run(&cart.stop_all_command);
    run(&cart.set_solo_command);
}

#[test]
fn choosing_in_one_cartwall_the_page_of_the_other_swaps_them_on_screen() {
    let post = DemoPost::new();
    post.shell.navigate("cartoucheur");
    post.tick(10);
    let cart = &post.session.cartwall;
    let (first, second) = (cart.pages.get(0).unwrap(), cart.pages.get(1).unwrap());
    assert_eq!(
        (cart.left.selected_page(), cart.right.selected_page()),
        (Some(first.clone()), Some(second.clone()))
    );

    cart.right.set_selected_page(Some(first.clone()));
    post.tick(3);
    assert_eq!(cart.right.selected_page(), Some(first));
    assert_eq!(cart.left.selected_page(), Some(second), "la page de droite passe a gauche");
    assert!(
        keys(&cart.left).contains(&"F1".to_owned()),
        "les touches suivent les cartwalls, pas les pages"
    );
    assert!(keys(&cart.right).contains(&"Maj+F1".to_owned()));
}

#[test]
fn a_station_with_a_single_page_shows_it_over_both_cartwall_places() {
    let post = DemoPost::new();
    let path = post.data_dir.join("demo").join("cartwall-1.json");
    let mut layout = CartwallLayout::from_json(&std::fs::read_to_string(&path).unwrap()).unwrap();
    layout.pages.remove(1);
    std::fs::write(&path, layout.to_json()).unwrap();
    post.shell.navigate("cartoucheur");
    wait(post.session.cartwall.clone().load()).unwrap();
    post.tick(10);

    let cart = &post.session.cartwall;
    assert!(!cart.has_two_panes(), "la page prend la place des deux cartwalls");
    assert!(cart.left.is_shown() && !cart.right.is_shown());
    let shortcuts = post.shell.shortcuts();
    let label = |gesture: &str| {
        &shortcut_map::find(&shortcuts, &shortcut_catalog::parse_keys(gesture).unwrap())
            .unwrap()
            .label
    };
    assert_eq!(
        label("Shift+F1"),
        "Cart 13",
        "une seule page : Maj+F1 a Maj+F12 jouent ses cases 13 a 24"
    );
    assert_eq!(label("F1"), "Cart 1");
}

#[test]
fn written_actions_load_the_next_hour_and_clear_what_was_played_and_the_bar_keeps_what_acts_on_the_line() {
    let post = DemoPost::new();
    post.tick(25);
    let main = post.main();
    let lines = main.playlist.to_vec();
    let upcoming = lines.iter().filter(|p| !p.is_played()).count();
    assert!(upcoming < lines.len(), "la demo a deja joue des elements");
    assert!(run(&main.clear_played_command));
    post.tick(2);
    let lines = main.playlist.to_vec();
    assert!(!lines.iter().any(|p| p.is_played()), "l'historique affiche part");
    assert_eq!(lines.len(), upcoming, "la ligne a l'antenne et ce qui est a venir restent");

    assert!(run(&main.load_next_hour_command));
    post.tick(2);
    let said = main.last_info.get();
    assert_eq!(
        said, "Sans serveur relié, il n'y a pas de programmation à charger",
        "le poste dit ce qu'il a fait, ou pourquoi il ne peut pas"
    );
}

#[test]
fn the_hours_action_empties_what_is_upcoming_and_loads_a_chosen_hour_from_one_menu() {
    let post = DemoPost::new();
    post.tick(25);
    let main = post.main();
    // « Vider la playlist… » en tete, puis le menu dit qu'il n'y a pas de programmation sans serveur.
    assert!(run(&main.refresh_hour_choices_command));
    let choices = main.hour_choices.to_vec();
    assert!(choices[0].load.to_value() == main.clear_pending_command.to_value());
    let headers: Vec<_> = choices.iter().map(|choice| choice.header()).collect();
    let removes = |header: &String| header.starts_with("Retirer ") && header.contains("de la playlist");
    assert!(
        headers.iter().any(removes),
        "les heures présentes se retirent aussi d'ici : {headers:?}"
    );
    assert!(headers.last().unwrap().contains("Sans serveur"), "{headers:?}");
}

#[test]
fn each_hour_has_a_compact_header_and_removing_it_takes_only_its_upcoming_lines_after_confirmation() {
    let post = DemoPost::new();
    post.tick(25);
    let main = post.main();
    let headers = || -> Vec<Line> { main.playlist.to_vec().into_iter().filter(|p| p.has_hour_header()).collect() };
    let [first, second] = <[Line; 2]>::try_from(headers()).expect("un en-tête par heure de log : la démo en a deux");
    assert!(first.hour_header_text.get().unwrap().ends_with("À VENIR"));
    let of_hour = |line: &Line| -> Vec<Line> {
        let lines = main.playlist.to_vec();
        lines
            .into_iter()
            .filter(|p| p.log_hour_utc.get() == line.log_hour_utc.get())
            .collect()
    };
    let (this_hour, next_hour) = (of_hour(&first), of_hour(&second));
    assert_eq!(
        this_hour.len() + next_hour.len(),
        main.playlist.len(),
        "la démo a deux heures de log"
    );
    let kept = |lines: &[Line]| lines.iter().filter(|line| main.playlist.index_of(line).is_some()).count();
    let remove = |line: &Line, confirm| {
        assert!(run_with(&main.remove_hour_command, line.clone()));
        let asked = post.answer(confirm);
        post.tick(2);
        asked
    };

    // Annule : rien ne bouge. Accepte : seules les lignes a venir de l'heure partent.
    assert!(remove(&second, false).starts_with("Retirer l'heure "));
    assert_eq!(kept(&next_hour), next_hour.len());
    remove(&second, true);
    assert_eq!(kept(&next_hour), 0, "toute l'heure quitte la playlist");
    assert_eq!(kept(&this_hour), this_hour.len(), "l'autre heure ne bouge pas");
    assert!(main.last_info.get().contains("retirée de la playlist"));
    assert_eq!(headers().len(), 1);

    // L'heure en cours : la ligne a l'antenne et l'historique restent, l'en-tete ne propose plus de la retirer.
    remove(&first, true);
    let lines = main.playlist.to_vec();
    assert!(lines.iter().any(|p| p.is_playing()), "l'élément à l'antenne va au bout");
    assert!(lines.iter().any(|p| p.is_played()), "l'historique reste");
    assert!(!lines.iter().any(|p| p.is_queued()));
    assert!(!first.can_remove_hour.get());
    assert!(!can_with(&main.remove_hour_command, first));
}

#[test]
fn a_line_still_to_come_is_dragged_with_the_mouse_to_its_new_place_and_the_bar_drops_the_up_and_down_buttons() {
    let post = DemoPost::new();
    post.tick(25);
    let main = post.main();
    let movable: Vec<_> = main.playlist.to_vec().into_iter().filter(|p| main.can_move_item(p)).collect();
    assert!(movable.len() > 3);
    let (item, target) = (&movable[0], &movable[3]);
    let onto = index(&main, target);

    // Lachee sur le haut d'une ligne : elle prend sa place.
    main.selected_item.set(Some(item.clone()));
    let to = main.drop_index_for(item, onto as i32);
    assert_eq!(to, onto as i32 - 1);
    main.move_item(item, to);
    post.tick(5);
    assert_eq!(index(&main, item), onto - 1);
    assert_eq!(main.selected_item.get().as_ref(), Some(item), "la ligne deplacee reste choisie");

    // Une ligne deja passee ou a l'antenne n'est pas une cible : rien ne bouge.
    let fixed = line(&main, |p| !main.can_move_item(p));
    assert_eq!(main.drop_index_for(item, index(&main, &fixed) as i32), -1);
}
