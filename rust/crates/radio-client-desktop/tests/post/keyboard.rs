//! Clavier global : memes gestes que le poste C#, verrou AUTO, palette, touches laissees aux champs.

use radio_client_desktop::views::shell::key_router::route;
use radio_client_presentation::{
    shell::Severity,
    view_models::{PlayoutMode, transport_lock},
};
use radio_ui::input::{Key, Modifiers};

use crate::harness::Post;

#[test]
fn space_in_auto_starts_nothing_and_says_why() {
    let post = Post::demo();
    let main = post.main();
    assert_eq!(main.mode.get(), PlayoutMode::Auto);
    let on_air = main.current.get();
    let decks: Vec<_> = main.decks.iter().map(|deck| deck.state.get()).collect();
    post.window().key("Space");
    post.window().key("F12");
    post.tick(1);
    assert!(main.current.get() == on_air, "en AUTO, Espace et F12 ne coupent pas l'antenne");
    assert_eq!(main.decks.iter().map(|deck| deck.state.get()).collect::<Vec<_>>(), decks);
    let toasts = post.host.toasts.items().to_vec();
    let said = toasts
        .iter()
        .filter(|toast| toast.message == transport_lock::hint() && toast.severity == Severity::Warning);
    assert_eq!(said.count(), 1, "la touche dit pourquoi elle ne fait rien");
}

#[test]
fn ctrl_2_then_space_plays_next_and_f12_stops() {
    let post = Post::demo();
    let main = post.main();
    let next = main.next.get();
    assert!(next.is_some());
    post.window().key("Ctrl+D2");
    post.tick(1);
    assert_eq!(main.mode.get(), PlayoutMode::Assist);
    post.window().key("Space");
    post.tick(1);
    assert!(main.current.get() == next, "PLAY NEXT : le suivant part");
    post.window().key("F12");
    post.tick(1);
    assert!(main.current.get().is_none(), "STOP : plus rien a l'antenne");
}

#[test]
fn the_palette_lists_the_actions_and_keeps_what_is_typed() {
    let post = Post::demo();
    let shell = post.shell();
    post.window().key("Ctrl+K");
    post.tick(1);
    assert!(shell.palette.is_open.get());
    let all = shell.palette.all();
    for (title, gesture) in [
        ("PLAY NEXT", "Espace"),
        ("FADE", "F10"),
        ("Mode ASSIST", "Ctrl+2"),
        ("Aller à : Médiathèque", "Ctrl+M"),
    ] {
        assert!(
            all.iter().any(|command| command.title == title && command.gesture == gesture),
            "{title}"
        );
    }
    let play = all.iter().find(|command| command.title == "PLAY NEXT").unwrap();
    assert_eq!(play.locked_reason(), Some(transport_lock::hint()));
    // L'espace va a la recherche, sans lancer PLAY NEXT.
    let current = post.main().current.get();
    post.window().write("media");
    post.window().key("Space");
    post.tick(1);
    assert!(post.main().current.get() == current);
    assert_eq!(shell.palette.query.get(), "media");
    assert!(
        shell
            .palette
            .results
            .to_vec()
            .iter()
            .any(|command| command.title == "Aller à : Médiathèque")
    );
    post.window().key("Enter");
    post.tick(1);
    assert!(!shell.palette.is_open.get());
    assert_eq!(shell.current_screen().unwrap().base().key, "mediatheque");
    post.window().key("Ctrl+K");
    post.window().key("Escape");
    post.tick(1);
    assert!(!shell.palette.is_open.get(), "Échap ferme la palette");
}

#[test]
fn a_field_keeps_plain_keys_but_not_function_keys() {
    let post = Post::demo();
    let shell = post.shell();
    post.main()
        .set_mode_command
        .execute(&radio_ui::model::ToValue::to_value(&PlayoutMode::Live));
    post.tick(1);
    assert!(!route(&shell, Key::Space, Modifiers::NONE, true, None));
    assert!(!route(&shell, Key::Delete, Modifiers::NONE, true, None));
    assert!(route(&shell, Key::F10, Modifiers::NONE, true, None));
}

#[test]
fn auto_locks_the_transport_buttons_and_assist_gives_them_back() {
    let post = Post::demo();
    let main = post.main();
    let is_enabled = || {
        let window = post.window();
        let play = window.named("PlayNextButton");
        window.is_enabled(play) && main.play_next_command.can_execute(&radio_ui::value::Value::Null)
    };
    assert!(!is_enabled(), "AUTO verrouille PLAY NEXT");
    assert!(main.show_transport_lock_hint());
    post.window().key("Ctrl+D2");
    post.tick(1);
    assert!(is_enabled(), "ASSIST rend le transport");
    assert!(!main.show_transport_lock_hint());
}
