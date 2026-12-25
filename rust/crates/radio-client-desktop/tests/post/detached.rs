//! Ecrans detaches : ouverture, retour, clavier, fermeture du poste (`DetachedScreenTests`).

use std::rc::Rc;

use radio_client_core::client_config::{DetachedScreenConfig, WindowPlacementConfig};
use radio_client_presentation::{
    services::{ConfirmRequest, DialogService},
    shell::{Severity, ToastShow},
    view_models::PlayoutMode,
};
use radio_ui::value::enums::WindowState;

use crate::harness::{HeadlessWindow, Post, Scratch, screen};

fn detached(key: &str) -> (Post, Rc<HeadlessWindow>) {
    let post = Post::demo();
    post.shell().navigate(key);
    post.tick(2);
    post.shell().detach_current();
    post.tick(3);
    let window = post.detached().into_iter().next().expect("la fenêtre détachée est ouverte");
    (post, window)
}

fn current(post: &Post) -> &'static str {
    post.shell().current_screen().unwrap().base().key
}

#[test]
fn the_current_screen_goes_to_its_own_window_and_the_main_window_shows_the_antenna() {
    let (post, window) = detached("cartoucheur");
    assert_eq!(current(&post), "antenne");
    assert!(window.shows("CartwallScreenView"));
    assert!(
        !post.window().shows("CartwallScreenView"),
        "une seule vue, dans la fenêtre détachée"
    );
    assert!(post.window().shows("AntenneScreenView"));
    post.assert_views_are_whole();
}

#[test]
fn closing_the_window_never_changes_what_the_main_window_shows() {
    let (post, window) = detached("cartoucheur");
    window.ask_to_close();
    post.tick(3);
    assert!(post.detached().is_empty());
    assert!(post.shell().detached_screens.to_vec().is_empty());
    assert_eq!(current(&post), "antenne", "fermer le second écran ne remplace pas l'Antenne");

    post.shell().navigate("cartoucheur");
    post.tick(3);
    assert!(post.window().shows("CartwallScreenView"));
}

#[test]
fn bringing_back_shows_the_screen_in_the_main_window() {
    let (post, window) = detached("cartoucheur");
    assert!(window.is_active());
    window.click(window.named("BringBackButton"));
    post.tick(3);
    assert!(!window.is_open());
    assert_eq!(current(&post), "cartoucheur");
    assert!(post.window().is_active(), "le clavier repart dans la fenêtre principale");
}

#[test]
fn editors_stay_in_the_main_window() {
    let post = Post::demo();
    post.shell().navigate("cue");
    post.tick(2);
    post.shell().detach_current();
    post.tick(2);
    assert!(post.detached().is_empty());
    assert!(
        post.toasts()
            .iter()
            .any(|text| text == "Les éditeurs restent dans la fenêtre principale")
    );
}

#[test]
fn a_key_acts_on_the_screen_of_the_window_that_received_it() {
    let post = Post::demo();
    post.window().key("Ctrl+D2"); // ASSIST : le transport repond
    post.tick(1);
    assert_eq!(post.main().mode.get(), PlayoutMode::Assist);
    post.shell().detach_current();
    post.shell().navigate("programmation");
    post.tick(3);
    let window = post.detached().remove(0);
    let (on_air, next) = (post.main().current.get(), post.main().next.get());
    assert!(next.is_some());

    post.window().take_keyboard();
    post.tick(2);
    post.window().key("Space");
    post.tick(1);
    assert_eq!(
        post.main().current.get(),
        on_air,
        "la fenêtre principale ne montre pas l'Antenne : Espace ne joue rien"
    );

    window.take_keyboard();
    post.tick(2);
    window.key("Space");
    post.tick(1);
    assert_eq!(post.main().current.get(), next, "la fenêtre détachée montre l'Antenne : PLAY NEXT");

    post.window().take_keyboard();
    post.window().key("F12");
    post.tick(1);
    assert_eq!(post.main().current.get(), None, "STOP vaut partout");
}

#[test]
fn going_to_a_detached_screen_gives_it_the_keyboard_and_coming_back_returns_it() {
    let (post, window) = detached("cartoucheur");
    post.window().take_keyboard();
    post.shell().navigate("cartoucheur");
    post.tick(2);
    assert!(window.is_active());
    assert_eq!(current(&post), "antenne");
    post.shell().navigate("antenne");
    post.tick(2);
    assert!(post.window().is_active(), "un écran de la fenêtre principale y ramène le clavier");
}

#[test]
fn ctrl_k_in_a_detached_window_opens_the_palette_of_the_main_window_with_the_keyboard() {
    let (post, window) = detached("cartoucheur");
    window.key("Ctrl+K");
    post.tick(3);
    assert!(post.shell().palette.is_open.get());
    assert!(post.window().is_active());
    assert_eq!(post.window().focused_name().as_deref(), Some("PaletteSearch"));
}

#[test]
fn a_dialog_shows_in_both_windows_and_the_keyboard_follows_the_operator() {
    let (post, window) = detached("cartoucheur");
    let answer = post
        .host
        .dialogs
        .confirm(ConfirmRequest::destructive("Retirer cette ligne ?", "", "Retirer"));
    post.tick(3);
    for shown in [&window, &post.window()] {
        assert!(shown.tree.borrow().is_effectively_visible(shown.named("SafeButton")));
        assert_eq!(shown.focused_name().as_deref(), Some("SafeButton"), "le choix sûr a le clavier");
    }
    // Un clic sous le voile ne garde pas le clavier quand on revient dans la fenetre.
    post.window().tree.borrow_mut().clear_focus();
    post.window().take_keyboard();
    post.tick(2);
    assert_eq!(post.window().focused_name().as_deref(), Some("SafeButton"));

    window.click(window.named("DangerButton"));
    post.tick(3);
    assert!(!post.host.dialogs.is_open());
    drop(answer);
}

#[test]
fn toasts_show_in_the_detached_window_and_wait_under_the_mouse() {
    let (post, window) = detached("cartoucheur");
    post.host.toasts.show("Ajouté à la playlist", Severity::Info, None);
    post.tick(3);
    assert!(window.texts().iter().any(|text| text == "Ajouté à la playlist"));
    let toast = post
        .host
        .toasts
        .items()
        .to_vec()
        .into_iter()
        .find(|toast| toast.message == "Ajouté à la playlist")
        .unwrap();
    let layer = window.view("ToastLayer").unwrap();
    let at = window.at(layer, 0.4, 0.98);
    window.move_mouse(at);
    post.tick(1);
    assert!(toast.is_held.get());
    window.move_mouse(radio_ui::value::Point::new(500.0, 300.0));
    post.tick(1);
    assert!(!toast.is_held.get());
}

#[test]
fn closing_the_post_closes_the_detached_windows_and_keeps_them_for_the_next_session() {
    let scratch = Rc::new(Scratch::new());
    let screens = || vec![screen(0, 1920, 1040), screen(1920, 2560, 1400)];
    {
        let post = Post::demo_in(scratch.clone(), screens());
        post.shell().navigate("cartoucheur");
        post.shell().detach_current();
        post.tick(3);
        let window = post.detached().remove(0);
        assert_eq!(window.state(), WindowState::Maximized, "elle prend l'autre écran");
        assert!(window.place().x >= 1920);
        post.window().ask_to_close();
        post.tick(3);
        assert!(!window.is_open(), "le poste ne reste pas ouvert derrière une fenêtre détachée");
    }
    let kept = scratch.read();
    assert_eq!(
        kept.detached_screens.iter().map(|kept| kept.key.as_str()).collect::<Vec<_>>(),
        ["cartoucheur"]
    );
    assert!(kept.main_window.is_some());

    let post = Post::demo_in(scratch, screens());
    post.tick(3);
    let window = post.detached().remove(0);
    assert!(window.shows("CartwallScreenView"));
    assert!(!window.is_active(), "au démarrage, le clavier reste à la fenêtre principale");
    assert_eq!(current(&post), "antenne");
}

#[test]
fn a_kept_window_on_an_unplugged_screen_stays_on_the_rail() {
    let scratch = Rc::new(Scratch::new());
    scratch.write(|config| {
        config.detached_screens = vec![DetachedScreenConfig {
            key: "cartoucheur".to_owned(),
            place: WindowPlacementConfig {
                x: 90_000,
                y: 0,
                width: 1400.0,
                height: 860.0,
                maximized: true,
            },
        }];
    });
    let post = Post::demo_in(scratch, vec![screen(0, 1920, 1040)]);
    assert!(post.detached().is_empty());
    assert!(post.shell().detached_screens.to_vec().is_empty());
}

#[test]
fn with_a_single_screen_the_window_opens_normally_and_says_so() {
    let (post, window) = detached("cartoucheur");
    assert_eq!(window.state(), WindowState::Normal);
    assert!(post.toasts().iter().any(|text| text == "Un seul écran branché"));
}

#[test]
fn a_later_save_keeps_the_places_written_at_closing() {
    let scratch = Rc::new(Scratch::new());
    let post = Post::demo_in(scratch.clone(), vec![screen(0, 1920, 1040)]);
    post.shell().navigate("cartoucheur");
    post.shell().detach_current();
    post.tick(3);
    // Se deconnecter garde les ecrans detaches ; un reglage enregistre ensuite ne les efface pas.
    let root = post.host.root.clone();
    radio_client_presentation::abstractions::start(async move { root.logout().await });
    post.wait("l'écran de connexion", |post| post.host.root.shell().is_none());
    post.host.config.update(|config| config.reduce_motion = true);
    post.host.config.save().unwrap();
    let kept = scratch.read();
    assert_eq!(kept.detached_screens.len(), 1);
}
