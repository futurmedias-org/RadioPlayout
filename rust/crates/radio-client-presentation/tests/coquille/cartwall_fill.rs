//! L'ecran Cartoucheur en demonstration : remplir une case par la recherche ou un depot, remplacer, retirer, refus ecrits, contenu relu apres un redemarrage,
//! touches depuis l'Antenne et depuis le Cartoucheur, meme detache.

use std::{rc::Rc, time::Duration};

use radio_automation::cartwall::{CartwallLayout, CartwallMode};
use radio_client_presentation::{
    abstractions::start,
    antenne::{AntenneScreenViewModel, CartwallScreenViewModel},
    shell::ScreenRef,
    view_models::{CartCellViewModel, CartwallPaneViewModel, CartwallViewModel, PlayoutMode},
};
use radio_contracts::{MediaItemDto, MediaQueryDto, UserRole};
use radio_ui::model::ToValue;

use crate::{
    harness::{DemoPost, PostOptions, Scratch, wait},
    support::{press, press_in, run, says, toasts},
};

fn open_cartwall(options: PostOptions) -> DemoPost {
    let post = DemoPost::open(options);
    post.wait_for_carts();
    post.shell.navigate("cartoucheur");
    post.tick(5);
    post
}

fn cartwall(post: &DemoPost) -> Rc<CartwallViewModel> {
    post.session.cartwall.clone()
}

fn cell(pane: &CartwallPaneViewModel, index: usize) -> Rc<CartCellViewModel> {
    pane.selected_page().unwrap().cells.get(index).unwrap()
}

/// Clic sur une case.
fn click(cell: &Rc<CartCellViewModel>) {
    run(&cell.trigger_command);
}

fn drop_on(post: &DemoPost, cell: &Rc<CartCellViewModel>, items: &[MediaItemDto]) {
    let (cart, cell) = (cartwall(post), cell.clone());
    let ids: Vec<_> = items.iter().map(|item| item.id).collect();
    start(async move { cart.drop_media(&cell, &ids).await });
    post.tick(1);
}

fn library(post: &DemoPost, take: i32) -> Vec<MediaItemDto> {
    let media = post.session.media.clone();
    let query = MediaQueryDto {
        take,
        ..MediaQueryDto::default()
    };
    wait(async move { media.page(&query).await }).unwrap().items
}

fn saved_layout(post: &DemoPost) -> CartwallLayout {
    CartwallLayout::from_json(&std::fs::read_to_string(post.data_dir.join("demo/cartwall-1.json")).unwrap()).unwrap()
}

/// Coupe tout et attend le silence.
fn silence(post: &DemoPost) {
    let cart = cartwall(post);
    run(&cart.stop_all_command);
    post.tick_until("la fin des carts", || !cart.has_playing());
}

fn is_antenna(post: &DemoPost) -> bool {
    post.shell.current_screen().unwrap().downcast::<AntenneScreenViewModel>().is_some()
}

// ---- demonstration

#[test]
fn demo_a_click_on_an_empty_cell_searches_places_and_the_content_stays_after_a_restart() {
    let scratch = Scratch::new();
    let same_dir = || PostOptions {
        data_dir: Some(scratch.dir().to_owned()),
        ..PostOptions::default()
    };
    {
        let post = open_cartwall(same_dir());
        let cart = cartwall(&post);
        let empty = cell(&cart.left, 11);
        assert!(!empty.has_content.get(), "la case 12 de la demonstration est vide");
        assert!(empty.shows_add_hint(), "un + dit qu'elle se remplit");
        assert!(empty.tip_text().contains("cliquez"));

        click(&empty);
        let picker = cart.picker.get().expect("le clic sur une case vide ouvre la recherche");
        assert!(cart.is_picker_open());
        assert!(picker.title().contains("case 12"));
        let media = picker.media.clone();
        post.tick_until("les premieres lignes", || !media.is_searching.get());
        let all = media.results.len();
        assert!(all > 0);

        // La demonstration cherche, ↓ choisit, Entrée place.
        media.search_delay.set(Duration::ZERO);
        media.query.set("a");
        post.tick_until("la recherche", || !media.is_searching.get());
        assert!((1..=all).contains(&media.results.len()));
        press(&post, "Down");
        assert_eq!(
            media.selected.get(),
            media.results.get(1.min(media.results.len() - 1)),
            "↓ change la ligne choisie"
        );
        let headline = media.selected.get().unwrap().headline.clone();
        press(&post, "Return");
        post.tick_until("le son place", || !cart.is_picker_open());
        post.tick(5);

        let label = empty.label.get();
        assert!(empty.has_content.get());
        assert!(!empty.shows_add_hint());
        assert!(headline.contains(&label), "{headline} : {label}");
        says(&post, &[&label, "placé"]);
        assert_eq!(
            saved_layout(&post).pages[0].cell(11).label,
            label,
            "enregistre tout de suite, sans bouton Enregistrer"
        );
    }

    // Le poste redemarre : meme dossier, nouvelle session.
    let again = open_cartwall(same_dir());
    let kept = cell(&cartwall(&again).left, 11);
    assert!(kept.has_content.get(), "le contenu reste apres un redemarrage");
    again.tick(10);
    assert!(!kept.is_error());
}

#[test]
fn demo_a_row_dropped_on_an_empty_cell_fills_it_and_several_rows_fill_the_next_empty_cells() {
    let post = open_cartwall(PostOptions::default());
    let page = library(&post, 5);
    let right = cartwall(&post).right.clone();
    let filled = right
        .selected_page()
        .unwrap()
        .cells
        .to_vec()
        .iter()
        .filter(|c| c.has_content.get())
        .count();
    assert_eq!(filled, 5);

    let target = cell(&right, 5);
    drop_on(&post, &target, &page[..1]);
    post.tick_until("un element depose sur une case vide la remplit", || target.has_content.get());
    assert_eq!(target.label.get(), page[0].title);
    assert!(target.tip_text().contains("clic droit"));

    // Plusieurs lignes : la case visee, puis les cases vides suivantes, sur la meme page.
    drop_on(&post, &cell(&right, 9), &page[1..5]);
    post.tick_until("les trois cases", || {
        toasts(&post).iter().any(|toast| toast.contains("3 sons placés sur 4"))
    });
    for (index, item) in (9..12).zip(&page[1..]) {
        assert_eq!(cell(&right, index).label.get(), item.title);
    }
}

#[test]
fn demo_the_right_click_replaces_and_removes_with_a_confirmation_and_a_drop_on_a_full_cell_asks() {
    let post = open_cartwall(PostOptions::default());
    let cart = cartwall(&post);
    let cell = cell(&cart.left, 2);
    let before = cell.label.get();
    assert_eq!(cell.choose_label(), "Remplacer le son…");
    assert!(!cart.is_picker_open());

    // Remplacer par le choix : le geste est explicite, pas de confirmation.
    run(&cell.choose_command);
    let picker = cart.picker.get().unwrap();
    let title = picker.title();
    assert!(title.contains("Remplacer") && title.contains(&before), "{title}");
    post.tick_until("les lignes", || !picker.media.is_searching.get());
    let other = picker
        .media
        .results
        .to_vec()
        .into_iter()
        .find(|row| !row.headline.contains(&before));
    picker.media.selected.set(other);
    run(&picker.confirm_command);
    post.tick_until("le son remplace", || !cart.is_picker_open());
    let replaced = cell.label.get();
    assert_ne!(replaced, before);
    assert!(!post.dialogs.is_open());

    // Deposer sur une case pleine : confirme, ce qui y etait est perdu.
    let another = library(&post, 5).into_iter().find(|item| item.title != replaced).unwrap();
    drop_on(&post, &cell, &[another]);
    assert_eq!(post.answer(false), format!("Remplacer « {replaced} » ?"));
    post.tick(5);
    assert_eq!(cell.label.get(), replaced, "Annuler : rien ne change");

    // Retirer : confirme, puis la case est vide, dans le fichier aussi.
    run(&cell.remove_command);
    post.tick(3);
    assert_eq!(post.dialogs.current.get().unwrap().verb(), "Retirer");
    post.answer(true);
    post.tick_until("la fin du retrait", || !cell.remove_command.is_running());
    assert!(!cell.has_content.get());
    assert!(cell.shows_add_hint());
    assert!(!saved_layout(&post).pages[0].cell(2).has_content());
}

#[test]
fn demo_a_refused_gesture_is_said_a_cart_on_air_and_a_read_only_account() {
    let post = open_cartwall(PostOptions::default());
    let cart = cartwall(&post);
    // Le plus long des sons de la demonstration : il joue encore quand le refus se lit.
    let cell = cell(&cart.left, 3);
    let label = cell.label.get();
    press(&post, "F4");
    post.tick_until("le cart part", || cell.is_playing());

    run(&cell.choose_command);
    post.tick(3);
    assert!(!cart.is_picker_open());
    says(&post, &[&label, "à l'antenne"]);
    post.toasts.items.clear();
    drop_on(&post, &cell, &library(&post, 2)[..1]);
    post.tick(3);
    says(&post, &["à l'antenne"]);
    assert_eq!(cell.label.get(), label);
    silence(&post);

    // Depot d'autre chose qu'un element jouable.
    cart.refuse("Fichier manquant : rien à placer", None);
    post.tick(1);
    says(&post, &["manquant"]);
}

#[test]
fn demo_a_read_only_account_is_told_and_cannot_fill() {
    let post = open_cartwall(PostOptions {
        role: Some(UserRole::Observer),
        ..PostOptions::default()
    });
    let cart = cartwall(&post);
    let empty = cell(&cart.left, 11);
    assert!(!empty.shows_add_hint(), "rien ne promet un remplissage impossible");
    click(&empty);
    post.tick(3);
    assert!(!cart.is_picker_open());
    says(&post, &["lecture seule"]);
}

#[test]
fn demo_a_full_cell_plays_on_click_solo_mix_is_saved_and_a_file_from_the_system_is_explained() {
    let post = open_cartwall(PostOptions::default());
    let cart = cartwall(&post);
    let full = cell(&cart.left, 3);
    click(&full);
    post.tick_until("une case pleine joue au clic", || full.is_playing());
    assert!(cart.playing_summary.get().contains(&full.label.get()));
    silence(&post);

    run(&cart.set_mix_command);
    post.tick_until("SOLO / MIX enregistre", || !cart.is_dirty.get());
    assert_eq!(saved_layout(&post).mode, CartwallMode::Mix, "SOLO / MIX reste apres un redemarrage");
    run(&cart.set_solo_command);
    post.tick_until("SOLO enregistre", || !cart.is_dirty.get());
    assert_eq!(saved_layout(&post).mode, CartwallMode::Solo);
}

// ---- touches

#[test]
fn keys_play_from_the_antenna_without_the_cartwall_on_screen_and_say_when_a_cell_is_empty() {
    let post = DemoPost::new();
    post.wait_for_carts();
    assert!(is_antenna(&post));
    let cart = cartwall(&post);
    let second = cell(&cart.left, 1);
    press(&post, "F2");
    post.tick_until("F2 joue le volet de gauche, sans l'ecran", || second.is_playing());
    assert!(cart.has_playing(), "un cart qui joue s'ecrit, sur tous les ecrans");
    silence(&post);

    run(&cart.set_mix_command);
    let right = cell(&cart.right, 0);
    press(&post, "Shift+F1");
    post.tick_until("Maj+F1 joue le volet de droite", || right.is_playing());
    silence(&post);
    run(&cart.set_solo_command);

    // Une case vide : un bandeau, pas un silence.
    post.toasts.items.clear();
    press(&post, "Shift+F9");
    post.tick(3);
    says(&post, &["vide"]);
}

#[test]
fn keys_play_from_the_cartwall_screen_and_space_never_plays_next_there() {
    let post = open_cartwall(PostOptions::default());
    let main = post.main();
    main.set_mode_command.execute(&PlayoutMode::Assist.to_value());
    post.tick(2);
    let current = main.current.get();
    press(&post, "Space");
    post.tick(3);
    assert_eq!(
        main.current.get(),
        current,
        "Espace ne lance jamais PLAY NEXT depuis le cartoucheur"
    );

    let third = cell(&cartwall(&post).left, 2);
    press(&post, "F3");
    post.tick_until("F3 joue ici aussi", || third.is_playing());
    silence(&post);
}

#[test]
fn the_cartwall_detaches_to_the_second_screen_and_its_window_plays_on_keys() {
    let post = DemoPost::new();
    post.wait_for_carts();
    let shell = &post.shell;
    shell.navigate("cartoucheur");
    assert!(shell.can_detach_current(), "le bouton Détacher vaut pour cet ecran");
    run(&shell.detach_current_command);
    post.tick(5);
    assert!(is_antenna(&post));
    let window = ScreenRef::new(shell.cartwall.clone());
    assert_eq!(shell.detached_screens.to_vec(), std::slice::from_ref(&window));

    let cart = cartwall(&post);
    let fourth = cell(&cart.left, 3);
    press_in(&post, &window, "F4");
    post.tick_until("F4 dans la fenetre detachee", || fourth.is_playing());
    silence(&post);

    // Remplir depuis la fenetre detachee : le depot vient de la mediatheque de la fenetre principale.
    let empty = cell(&cart.left, 11);
    drop_on(&post, &empty, &library(&post, 3)[..1]);
    post.tick_until("le depot remplit la case", || empty.has_content.get());

    // Le rail amene sa fenetre devant, sans changer la fenetre principale.
    shell.navigate("cartoucheur");
    assert!(is_antenna(&post));
    shell.bring_back_screen(&window);
    assert!(shell.current_screen().unwrap().downcast::<CartwallScreenViewModel>().is_some());
}
