//! Tous les ecrans du rail, avec leurs onglets et leurs volets : chaque vue trouve son ViewModel, et le clavier est a sa place.

use radio_client_presentation::{
    help::HelpScreenViewModel,
    library::MediaLibraryScreenViewModel,
    programming::{ProgrammingScreenViewModel, ProgrammingTab},
    settings::PosteSettingsScreenViewModel,
};
use radio_ui::model::ToValue;

use crate::harness::Post;

#[test]
fn every_screen_opens_with_its_view_and_no_missing_binding() {
    let post = Post::demo();
    for (key, view) in [
        ("antenne", "AntenneScreenView"),
        ("cartoucheur", "CartwallScreenView"),
        ("programmation", "ProgrammingScreenView"),
        ("mediatheque", "MediaLibraryScreenView"),
        ("piges", "AircheckScreenView"),
        ("cue", "CueEditorScreenView"),
        ("mix", "MixEditorScreenView"),
        ("voicetrack", "VoiceTrackScreenView"),
        ("parametres", "SettingsScreenView"),
        ("aide", "HelpScreenView"),
    ] {
        post.shell().navigate(key);
        post.tick(30);
        assert!(post.window().shows(view), "{key}");
        post.assert_views_are_whole();
        // F1 : ses touches.
        post.window().key("F1");
        post.tick(3);
        post.assert_views_are_whole();
        post.window().key("Escape");
        post.tick(2);
    }
}

#[test]
fn every_programming_tab_opens_with_its_page() {
    let post = Post::demo();
    post.shell().navigate("programmation");
    post.tick(30);
    let screen = post.shell().screen::<ProgrammingScreenViewModel>("programmation").unwrap();
    for (tab, page) in [
        (ProgrammingTab::Log, "LogPage"),
        (ProgrammingTab::Grid, "GridPage"),
        (ProgrammingTab::Clocks, "ClocksPage"),
        (ProgrammingTab::Sequences, "SequencesPage"),
        (ProgrammingTab::Rules, "RulesPage"),
        (ProgrammingTab::Campaigns, "CampaignsPage"),
        (ProgrammingTab::VoiceTracks, "VoiceTrackPage"),
    ] {
        screen.selected_tab.set(tab);
        post.tick(30);
        assert!(post.window().shows(page), "{page}");
        post.assert_views_are_whole();
    }
}

#[test]
fn every_page_of_the_settings_opens() {
    let post = Post::demo();
    post.shell().navigate("parametres");
    post.tick(10);
    let screen = post.shell().screen::<PosteSettingsScreenViewModel>("parametres").unwrap();
    for page in &screen.pages {
        screen.select_page_command.execute(&page.to_value());
        post.tick(5);
        post.assert_views_are_whole();
    }
}

#[test]
fn the_sheet_of_a_media_opens_beside_the_library() {
    let post = Post::demo();
    post.shell().navigate("mediatheque");
    let library = post.shell().screen::<MediaLibraryScreenViewModel>("mediatheque").unwrap();
    let browser = library.browser.clone();
    post.wait("la médiathèque", |_| !browser.items.is_empty());
    post.tick(5);
    let row = browser.items.to_vec().remove(0);
    browser.open_row_detail_command.execute(&row.to_value());
    post.tick(30);
    assert!(post.window().shows("MediaSheetView"));
    post.assert_views_are_whole();
}

#[test]
fn the_help_shows_the_shortcuts() {
    let post = Post::demo();
    post.shell().navigate("aide");
    post.tick(5);
    assert!(post.shell().screen::<HelpScreenViewModel>("aide").is_some());
    let texts = post.window().texts();
    assert!(texts.iter().any(|text| text.contains("Ctrl")), "{texts:?}");
}
