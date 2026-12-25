//! La moitie « Aide » de `SettingsAndHelpTests.cs`, sans la fenetre.

use std::rc::Rc;

use radio_client_presentation::{
    help::{HelpScreenViewModel, HelpSection, licenses, licenses_folder_for},
    services::{client_version, wording},
    shortcuts::{ShortcutScope, shortcut_catalog},
};
use radio_contracts::contract_version;

use crate::{
    harness::Scratch,
    support::{post, press, run, run_with},
};

fn section(help: &HelpScreenViewModel, wanted: impl Fn(&HelpSection) -> bool) -> Rc<HelpSection> {
    help.sections().into_iter().find(|section| wanted(section)).unwrap()
}

#[test]
fn help_lists_each_screen_and_searches_every_screen() {
    let post = post();
    post.shell.navigate("piges");
    press(&post, "Ctrl+F1");
    assert_eq!(post.shell.current_screen().unwrap().base().key, "aide");
    let help: Rc<HelpScreenViewModel> = post.shell.screen("aide").unwrap();
    assert_eq!(help.selected.get().key, "piges");
    let actions: Vec<String> = help
        .selected
        .get()
        .rows
        .iter()
        .filter(|row| row.is_key())
        .map(|row| row.action.to_string())
        .collect();
    let wanted: Vec<_> = shortcut_catalog::uses_in(ShortcutScope::AircheckScreen)
        .iter()
        .map(|key| key.action.to_string())
        .collect();
    assert_eq!(actions, wanted);
    let titles: Vec<&str> = help.sections().iter().map(|section| section.title).collect();
    for title in [
        "Antenne",
        "Programmation",
        "Médiathèque",
        "Cue · Mix · Voice track",
        "Piges",
        "Paramètres",
        "Sens des touches",
        "À propos",
    ] {
        assert!(titles.contains(&title), "{title} manque : {titles:?}");
    }

    run_with(&help.select_command, section(&help, |section| section.key == "antenne"));
    let rows = help.selected.get().rows.clone();
    let palette = shortcut_catalog::display("Ctrl+K");
    assert!(
        rows.iter()
            .any(|row| *row.gesture == *palette && row.action.starts_with("Palette de commandes"))
    );
    assert!(rows.iter().any(|row| &*row.gesture == "F1 à F9, F11"));

    help.query.set("telecharger");
    assert!(help.is_searching());
    assert!(
        help.results().iter().any(|group| group.title == "Piges"),
        "accents et casse ignores"
    );
    let count: u32 = help.result_text().strip_suffix(" touches").unwrap().parse().unwrap();
    assert!(count > 1);
    help.query.set("zzzz introuvable");
    assert!(help.has_no_result());
    press(&post, "Escape");
    assert_eq!(help.query.get(), "", "Échap efface d'abord la recherche");
    press(&post, "Escape");
    assert_eq!(post.shell.current_screen().unwrap().base().key, "piges");

    run_with(&help.select_command, section(&help, HelpSection::is_about));
    assert!(help.is_about_shown());
    assert_eq!(help.app_version(), client_version::current());
    assert!(help.contract_text().ends_with(&contract_version::full()));
    assert_eq!(help.server_text.get(), "Démonstration : aucun serveur relié.");
    let license = |name: &str| licenses().into_iter().find(|license| license.name == name).unwrap();
    for name in ["Avalonia", "JetBrains Mono", "FFmpeg"] {
        license(name);
    }
    assert_eq!(license("Lucide").license, "ISC");
    assert_eq!(license("Inter").license, "SIL OFL 1.1");
    run(&help.open_licenses_folder_command);
    assert_eq!(*post.folders.0.borrow(), [help.licenses_folder()]);
    assert_eq!(help.about_status.get(), "");
}

#[test]
fn ctrl_f1_opens_the_keys_of_the_current_screen_and_the_section_keys_step() {
    let post = post();
    let help: Rc<HelpScreenViewModel> = post.shell.screen("aide").unwrap();
    for (screen, wanted) in [("programmation", "programmation"), ("mix", "editeurs"), ("antenne", "antenne")] {
        post.shell.navigate(screen);
        press(&post, "Ctrl+F1");
        assert_eq!(help.selected.get().key, wanted, "depuis {screen}");
        press(&post, "Escape");
        assert_eq!(post.shell.current_screen().unwrap().base().key, screen);
    }
    post.shell.navigate("aide");
    press(&post, "Ctrl+PageUp");
    assert!(help.is_about_shown(), "la derniere section suit la premiere");
    press(&post, "Ctrl+PageDown");
    assert_eq!(help.selected.get().key, "antenne");
    assert!(help.selected.get().is_selected.get());
}

#[test]
fn licenses_are_next_to_the_executable_except_in_a_signed_macos_bundle_where_they_live_in_resources() {
    let scratch = Scratch::new();
    let bundle = scratch.dir().join("Radio Playout.app").join("Contents");
    let program = bundle.join("MacOS");
    std::fs::create_dir_all(&program).unwrap();
    let program = program.to_string_lossy();
    assert_eq!(licenses_folder_for(&program), program, "sans Resources/Licences");
    let folder = bundle.join("Resources").join("Licences");
    std::fs::create_dir_all(&folder).unwrap();
    let with_separator = format!("{program}{}", std::path::MAIN_SEPARATOR);
    assert_eq!(licenses_folder_for(&with_separator), folder.to_string_lossy());
}

#[test]
fn the_catalog_stays_without_contradiction_and_every_new_screen_has_its_keys() {
    assert!(shortcut_catalog::contradictions().is_empty());
    for scope in [ShortcutScope::AircheckScreen, ShortcutScope::PosteSettings, ShortcutScope::Help] {
        let uses = shortcut_catalog::uses_in(scope);
        assert!(!uses.is_empty());
        for key in uses {
            assert!(shortcut_catalog::parse_keys(key.gesture).is_some(), "{scope:?} : {}", key.gesture);
            assert!(wording::find_banned(key.action).is_empty(), "{scope:?} : {}", key.action);
        }
    }
    // Les pas des fleches des piges suivent la regle commune (Maj ×10, Ctrl ÷10).
    let action = |gesture: &str| {
        let uses = shortcut_catalog::uses_in(ShortcutScope::AircheckScreen);
        uses.iter().find(|key| *key.gesture == *gesture).unwrap().action.to_string()
    };
    assert!(action("Shift+Left").contains("5 min"));
    assert!(action("Ctrl+Left").contains("3 s"));
    assert!(shortcut_catalog::meaning_of("Space").unwrap().meaning.contains("piges"));
}
