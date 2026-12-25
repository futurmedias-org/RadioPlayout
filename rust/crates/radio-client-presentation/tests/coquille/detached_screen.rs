//! Detacher un ecran vers le second ecran : le meme ViewModel reste actif, la fenetre principale montre autre chose et reste maitresse.

use std::{cell::RefCell, rc::Rc};

use radio_client_core::{
    ClientConfig,
    client_config::{DetachedScreenConfig, WindowPlacementConfig},
};
use radio_client_presentation::shell::{DetachedScreenViewModel, NavigationItem, ScreenRef};
use radio_ui::model::ToValue;

use crate::{
    harness::DemoPost,
    support::{press, press_in, run, says},
};

fn nav(post: &DemoPost, key: &str) -> Rc<NavigationItem> {
    post.shell.item(key).unwrap()
}

fn screen(post: &DemoPost, key: &str) -> ScreenRef {
    nav(post, key).screen.clone().unwrap()
}

fn current(post: &DemoPost) -> &'static str {
    post.shell.current_screen().unwrap().base().key
}

fn detached(post: &DemoPost) -> Vec<&'static str> {
    post.shell
        .detached_screens
        .to_vec()
        .iter()
        .map(|screen| screen.base().key)
        .collect()
}

/// Le poste, cet ecran deja dans sa fenetre.
fn with_detached(key: &str) -> DemoPost {
    let post = DemoPost::new();
    post.shell.navigate(key);
    run(&post.shell.detach_current_command);
    post.tick(3);
    post
}

#[test]
fn the_current_screen_goes_to_its_own_window_and_the_main_window_shows_the_antenna() {
    let post = with_detached("mediatheque");
    assert_eq!(current(&post), "antenne");
    assert!(nav(&post, "antenne").is_selected.get());
    assert!(
        screen(&post, "mediatheque").base().is_active.get(),
        "l'ecran reste visible, dans sa fenetre"
    );
    assert!(nav(&post, "mediatheque").is_detached.get());
    assert_eq!(detached(&post), ["mediatheque"]);
    let window = DetachedScreenViewModel::new(post.shell.clone(), screen(&post, "mediatheque"));
    assert_eq!(window.window_title(), "Médiathèque · Radio Démo");
    assert!(window.is_not_antenne());
}

#[test]
fn when_the_antenna_itself_leaves_the_main_window_shows_the_library_and_keeps_the_on_air_reminder() {
    let post = with_detached("antenne");
    assert_eq!(current(&post), "mediatheque");
    assert!(screen(&post, "antenne").base().is_active.get());
    assert_eq!(detached(&post), ["antenne"]);
    assert!(post.shell.show_on_air_strip());
    assert!(!DetachedScreenViewModel::new(post.shell.clone(), screen(&post, "antenne")).is_not_antenne());
}

#[test]
fn going_to_a_detached_screen_brings_its_window_forward_and_leaves_the_main_window_alone() {
    let post = with_detached("mediatheque");
    let forward = Rc::new(RefCell::new(Vec::new()));
    let seen = forward.clone();
    let _following = post
        .shell
        .screen_focus_requested
        .subscribe(move |screen: &ScreenRef| seen.borrow_mut().push(screen.clone()));

    post.shell.navigate("mediatheque");

    assert_eq!(*forward.borrow(), [screen(&post, "mediatheque")]);
    assert_eq!(current(&post), "antenne");
    assert!(!nav(&post, "mediatheque").is_selected.get());
}

#[test]
fn closing_the_window_never_changes_what_the_main_window_shows() {
    let post = with_detached("mediatheque");
    let library = screen(&post, "mediatheque");

    post.shell.detached_window_closed(&library);

    assert!(detached(&post).is_empty());
    assert!(!nav(&post, "mediatheque").is_detached.get());
    assert_eq!(current(&post), "antenne", "fermer le second ecran ne remplace pas l'Antenne");
    assert!(!library.base().is_active.get(), "l'ecran est de nouveau cache");

    post.shell.navigate("mediatheque");
    assert_eq!(post.shell.current_screen(), Some(library));
}

#[test]
fn bringing_back_shows_the_screen_in_the_main_window_without_stopping_it() {
    let post = with_detached("mediatheque");
    let library = screen(&post, "mediatheque");

    assert!(post.shell.bring_back_command.execute(&library.to_value()));
    post.tick(3);

    assert!(detached(&post).is_empty());
    assert_eq!(post.shell.current_screen().as_ref(), Some(&library));
    assert!(library.base().is_active.get());
    assert!(!screen(&post, "antenne").base().is_active.get());
    assert!(nav(&post, "mediatheque").is_selected.get());
    assert!(!nav(&post, "mediatheque").is_detached.get());
}

#[test]
fn editors_stay_in_the_main_window_and_so_do_the_browser_links() {
    let post = DemoPost::new();
    for key in ["cue", "administration"] {
        assert!(!nav(&post, key).can_detach(), "{key}");
        assert!(!post.shell.detach(key), "{key}");
    }

    post.shell.navigate("cue");
    assert!(!post.shell.can_detach_current());
    run(&post.shell.detach_current_command);
    assert!(detached(&post).is_empty());
    says(&post, &["Les éditeurs restent dans la fenêtre principale"]);
}

#[test]
fn a_key_acts_on_the_screen_of_the_window_that_received_it() {
    let post = DemoPost::new();
    let main = post.main();
    press(&post, "Ctrl+D2");
    run(&post.shell.detach_current_command);
    post.shell.navigate("cartoucheur");
    let (on_air, next) = (main.current.get(), main.next.get());
    assert!(next.is_some());

    press(&post, "Space");
    assert_eq!(
        main.current.get(),
        on_air,
        "la fenetre principale montre le Cartoucheur : Espace ne joue rien"
    );
    press_in(&post, &screen(&post, "antenne"), "Space");
    assert_eq!(main.current.get(), next, "la fenetre detachee montre l'Antenne : PLAY NEXT");
    press(&post, "F12");
    assert_eq!(main.current.get(), None, "STOP vaut partout, y compris depuis le Cartoucheur");
}

#[test]
fn ctrl_k_in_a_detached_window_opens_the_palette_of_the_main_window() {
    let post = with_detached("piges");
    let palette = &post.shell.palette;
    palette.open();
    palette.query.set("détacher");
    assert!(
        palette
            .results
            .to_vec()
            .iter()
            .any(|c| c.title == "Détacher cet écran vers le second écran")
    );
}

#[test]
fn detached_screens_survive_a_round_trip_in_the_settings_file_and_old_files_have_none() {
    assert!(ClientConfig::parse("{}").unwrap().detached_screens.is_empty());
    let mut config = ClientConfig::default();
    config.detached_screens = vec![DetachedScreenConfig {
        key: "mediatheque".to_owned(),
        place: WindowPlacementConfig {
            x: 2000,
            y: 20,
            width: 1400.0,
            height: 860.0,
            maximized: true,
        },
    }];
    let back = ClientConfig::parse(&config.to_json().unwrap()).unwrap();
    assert_eq!(back.detached_screens, config.detached_screens);
}
