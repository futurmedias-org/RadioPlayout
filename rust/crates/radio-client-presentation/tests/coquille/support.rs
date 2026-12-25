//! Gestes communs : une action, une touche, les bandeaux.

use std::time::Duration;

use radio_client_presentation::{
    shell::{ScreenRef, shortcut_map},
    shortcuts::shortcut_catalog,
};
use radio_ui::{
    model::{Command, Dispatcher},
    value::Value,
};

use crate::harness::DemoPost;

/// Fait l'action, comme le bouton : rien si elle est grisee.
pub fn run(command: &Command) -> bool {
    let done = command.execute(&Value::Null);
    Dispatcher::advance(Duration::ZERO);
    done
}

pub fn can(command: &Command) -> bool {
    command.can_execute(&Value::Null)
}

/// Une touche dans la fenetre principale.
pub fn press(post: &DemoPost, gesture: &str) -> bool {
    press_in(post, &post.shell.current_screen().unwrap(), gesture)
}

/// Une touche dans la fenetre qui montre cet ecran : l'ecran d'abord, puis les raccourcis qui valent sur lui. Faux si rien ne l'a prise.
pub fn press_in(post: &DemoPost, screen: &ScreenRef, gesture: &str) -> bool {
    let chord = shortcut_catalog::parse_keys(gesture).unwrap();
    let is_taken = screen.handle_key(&chord, false) || {
        let shortcuts = post.shell.shortcuts();
        shortcut_map::find(&shortcuts, &chord).is_some_and(|binding| {
            let is_cart = binding.section == shortcut_map::SECTION_CARTS;
            let is_active = binding.is_global || screen.antenna_keys_active() || (is_cart && screen.cart_keys_active());
            is_active && (binding.execute() || post.main().explain_refused(&binding.command))
        })
    };
    post.tick(1);
    is_taken
}

pub fn toasts(post: &DemoPost) -> Vec<String> {
    post.toasts.items.to_vec().iter().map(|toast| toast.message.clone()).collect()
}

#[track_caller]
pub fn says(post: &DemoPost, words: &[&str]) {
    let shown = toasts(post);
    assert!(
        shown.iter().any(|toast| words.iter().all(|word| toast.contains(word))),
        "aucun bandeau ne dit {words:?} : {shown:?}"
    );
}
