//! Clavier de l'antenne : memes gestes et memes commandes que le catalogue, verrou AUTO, palette, touches de cartoucheur.

use std::{collections::HashSet, rc::Rc};

use radio_client_presentation::{
    shell::{PaletteCommand, Severity, ShortcutBinding, shortcut_map},
    shortcuts::shortcut_catalog::{canonical, parse_keys},
    view_models::{PlayoutMode, transport_lock},
};
use radio_ui::model::{Command, ToValue};

use crate::{
    harness::DemoPost,
    support::{can, press},
};

#[track_caller]
fn binding(post: &DemoPost, gesture: &str) -> ShortcutBinding {
    let shortcuts = post.shell.shortcuts();
    shortcut_map::find(&shortcuts, &parse_keys(gesture).unwrap())
        .unwrap_or_else(|| panic!("aucun raccourci pour {gesture}"))
        .clone()
}

#[test]
fn catalog_gestures_map_to_the_same_commands_as_the_wpf_client() {
    let post = DemoPost::new();
    let m = post.main();
    let is = |gesture: &str, command: &Command| assert_eq!(binding(&post, gesture).command.to_value(), command.to_value(), "{gesture}");
    is("Space", &m.play_next_key_command);
    is("F10", &m.fade_key_command);
    is("F12", &m.stop_key_command);
    is("Ctrl+Return", &m.play_selected_now_key_command);
    is("Ctrl+D2", &m.set_mode_command);
    assert_eq!(binding(&post, "Ctrl+D2").parameter, PlayoutMode::Assist.to_value());
    is("Ctrl+P", &m.pfl_selected_command);
    is("Delete", &m.remove_selected_command);
    // Deux cartoucheurs a l'ecran : F joue celui de gauche, Maj+F celui de droite (touche 1 a 24).
    is("F1", &m.trigger_cart_key_command);
    assert_eq!(binding(&post, "F1").label, "Cart 1 à gauche");
    assert_eq!(binding(&post, "Shift+F1").label, "Cart 1 à droite");
    for (gesture, key) in [("F1", "1"), ("F11", "11"), ("Shift+F1", "13"), ("Shift+F12", "24")] {
        assert_eq!(binding(&post, gesture).parameter, key.to_value(), "{gesture}");
    }
    let shortcuts = post.shell.shortcuts();
    assert!(
        !shortcuts.iter().any(|b| b.gesture == "Ctrl+K"),
        "Ctrl+K ouvre la palette (un seul theme)"
    );
    let written: HashSet<_> = shortcuts.iter().map(|b| canonical(&b.gesture)).collect();
    assert_eq!(written.len(), shortcuts.len(), "un geste ne sert qu'une fois");
}

#[test]
fn space_in_auto_starts_nothing_and_says_why() {
    let post = DemoPost::new();
    let main = post.main();
    assert_eq!(main.mode.get(), PlayoutMode::Auto);
    let on_air = main.current.get();
    let states = || main.decks.iter().map(|d| d.state.get()).collect::<Vec<_>>();
    let before = states();

    press(&post, "Space");
    press(&post, "F12");
    post.tick(1);

    assert_eq!(main.current.get(), on_air, "en AUTO, Espace et F12 ne coupent pas l'antenne");
    assert_eq!(states(), before);
    let why = post
        .toasts
        .items
        .to_vec()
        .into_iter()
        .filter(|t| t.message == transport_lock::hint() && t.severity == Severity::Warning);
    assert_eq!(why.count(), 1, "la touche dit pourquoi elle ne fait rien");
}

#[test]
fn ctrl_2_then_space_plays_next_and_f12_stops() {
    let post = DemoPost::new();
    let main = post.main();
    let next = main.next.get();
    assert!(next.is_some());

    press(&post, "Ctrl+D2");
    assert_eq!(main.mode.get(), PlayoutMode::Assist);
    press(&post, "Space");
    assert_eq!(main.current.get(), next, "PLAY NEXT : le suivant part");
    press(&post, "F12");
    assert_eq!(main.current.get(), None, "STOP : plus rien a l'antenne");
}

#[test]
fn ctrl_k_opens_the_palette_which_lists_actions_with_their_shortcut() {
    let post = DemoPost::new();
    let palette = &post.shell.palette;
    palette.open();
    assert!(palette.is_open.get());
    let all = palette.all();
    let has = |title: &str, gesture: &str| assert!(all.iter().any(|c| c.title == title && c.gesture == gesture), "{title} : {gesture}");
    has("PLAY NEXT", "Espace");
    has("FADE", "F10");
    has("Mode ASSIST", "Ctrl+2");
    has("Aller à : Médiathèque", "Ctrl+M");
    let titled = |list: &[Rc<PaletteCommand>], title: &str| list.iter().filter(|c| c.title == title).cloned().collect::<Vec<_>>();
    let play_next = titled(&all, "PLAY NEXT");
    assert_eq!(play_next.len(), 1);
    assert_eq!(
        play_next[0].locked_reason(),
        Some(transport_lock::hint()),
        "en AUTO la palette ecrit le verrou"
    );

    palette.query.set("media ");
    assert!(!titled(&palette.results.to_vec(), "Aller à : Médiathèque").is_empty());
    palette.execute_selected();
    post.tick(1);
    assert!(!palette.is_open.get());
    assert_eq!(
        post.shell.current_screen().unwrap().base().key,
        "mediatheque",
        "Entrée lance l'action choisie"
    );

    palette.open();
    palette.close();
    assert!(!palette.is_open.get(), "Échap ferme la palette");
}

#[test]
fn auto_lock_disables_the_transport_buttons_and_assist_enables_them() {
    let post = DemoPost::new();
    let main = post.main();
    assert!(!can(&main.play_next_command), "AUTO verrouille PLAY NEXT");
    assert!(main.show_transport_lock_hint());
    for deck in &main.decks {
        assert!(!can(&deck.fade_command));
    }

    main.set_mode_command.execute(&PlayoutMode::Assist.to_value());
    post.tick(1);
    assert!(can(&main.play_next_command), "ASSIST rend le transport");
    assert!(!main.show_transport_lock_hint());
}
