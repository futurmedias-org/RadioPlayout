//! Gestes communs.

use std::{rc::Rc, time::Duration};

use radio_client_presentation::{
    shell::{ScreenModules, shortcut_map},
    shortcuts::shortcut_catalog,
};
use radio_ui::{
    model::{Command, Dispatcher, ToValue},
    value::Value,
};

use crate::harness::{DemoPost, PostOptions, wait_until};

/// Tous les ecrans de ces tests.
pub fn screens() -> ScreenModules {
    use radio_client_presentation::{
        airchecks::AircheckScreenViewModel,
        editors::{CueEditorScreenViewModel, MixEditorScreenViewModel, VoiceTrackScreenViewModel},
        help::HelpScreenViewModel,
        library::MediaLibraryScreenViewModel,
        programming::ProgrammingScreenViewModel,
        services::MediaBrowserSettings,
        settings::{PosteSettingsOptions, PosteSettingsScreenViewModel},
    };

    ScreenModules::default()
        .with("piges", AircheckScreenViewModel::new)
        .with("aide", HelpScreenViewModel::new)
        .with("cue", CueEditorScreenViewModel::new)
        .with("mix", MixEditorScreenViewModel::new)
        .with("voicetrack", VoiceTrackScreenViewModel::new)
        .with("programmation", ProgrammingScreenViewModel::new)
        .with("mediatheque", |site| {
            let settings = MediaBrowserSettings::load(site.data_dir.join("media-browser.json"));
            MediaLibraryScreenViewModel::new(site, Rc::new(settings))
        })
        .with("parametres", |site| {
            PosteSettingsScreenViewModel::new(site, PosteSettingsOptions::default())
        })
}

pub fn post() -> DemoPost {
    DemoPost::open(PostOptions {
        screens: screens(),
        ..PostOptions::default()
    })
}

/// Fait l'action, comme le bouton : rien si elle est grisee.
pub fn run(command: &Command) -> bool {
    let done = command.execute(&Value::Null);
    Dispatcher::advance(Duration::ZERO);
    done
}

pub fn run_with(command: &Command, parameter: impl ToValue) -> bool {
    let done = command.execute(&parameter.to_value());
    Dispatcher::advance(Duration::ZERO);
    done
}

/// Fait l'action et attend qu'elle soit finie.
#[track_caller]
pub fn finish(command: &Command) {
    assert!(command.execute(&Value::Null), "action grisee");
    wait_until("la fin de l'action", || !command.is_running());
}

pub fn can(command: &Command) -> bool {
    command.can_execute(&Value::Null)
}

/// Une touche dans la fenetre principale, hors d'un champ : l'aide, l'ecran, puis les raccourcis qui valent sur lui. Faux si rien ne l'a prise.
pub fn press(post: &DemoPost, gesture: &str) -> bool {
    let screen = post.shell.current_screen().unwrap();
    let chord = shortcut_catalog::parse_keys(gesture).unwrap();
    let is_help = shortcut_catalog::same_gesture(gesture, "Ctrl+F1");
    if is_help {
        post.shell.open_help();
    }
    let is_taken = is_help || screen.handle_key(&chord, false) || {
        let shortcuts = post.shell.shortcuts();
        shortcut_map::find(&shortcuts, &chord).is_some_and(|binding| {
            let is_cart = binding.section == shortcut_map::SECTION_CARTS;
            let is_active = binding.is_global || screen.antenna_keys_active() || (is_cart && screen.cart_keys_active());
            is_active && (binding.execute() || post.main().explain_refused(&binding.command))
        })
    };
    post.tick(2);
    is_taken
}

/// Demande la fermeture du poste et choisit de continuer ; rend la question posee.
pub fn closing_is_refused(post: &DemoPost) -> String {
    let closing = post.shell.confirm_close();
    let answer = Rc::new(std::cell::Cell::new(None));
    let given = answer.clone();
    radio_client_presentation::abstractions::start(async move { given.set(Some(closing.await)) });
    wait_until("la question", || post.dialogs.current.get().is_some());
    let question = post.answer(false);
    wait_until("la reponse", || answer.get().is_some());
    assert_eq!(answer.get(), Some(false));
    question
}
