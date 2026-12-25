//! Les memes gestes donnent le meme ecran que dans le client C# : mise en page, etats, fenetres surgies et pixels a chaque etape.
//!
//! Chaque `tests/input/<nom>.axaml` a ses gestes dans `<nom>.input` ; `reference-ui --input` les a joues dans Avalonia et a ecrit les references.

mod common;

use common::{Tolerance, drag_scene, grid_scene, player::Player};
use radio_ui::registry::properties as p;

fn play(name: &str) {
    play_with(name, Tolerance::default());
}

fn play_with(name: &str, tolerance: Tolerance) {
    let folder = std::env::var("RADIO_UI_INPUT").map_or_else(|_| common::root().join("tests/input"), Into::into);
    let ui = common::application_with("Input", "tests/input");
    let mut tree = common::open(&ui, &format!("avares://Input/{name}.axaml"));
    drag_scene::attach(&mut tree);
    let journal = grid_scene::attach(&mut tree);
    let window = tree.root().unwrap();
    if tree.bool(window, p::WINDOW_EXTENDS_CLIENT_AREA) {
        tree.set_managed_title_bar(Some(tree.double(window, p::WINDOW_TITLE_BAR_HEIGHT)));
    }
    if let Some(bar) = tree.find_name(window, "DragZone") {
        radio_ui::attach_title_bar(&mut tree, bar);
    }
    let mut player = Player::new(tree, &folder, name).allowing(tolerance).writing(journal);
    player.run();
    assert!(player.failures.is_empty(), "\n{}", player.failures);
}

#[test]
fn buttons_checks_and_switches() {
    play("buttons");
}

#[test]
fn title_bar_drawn_by_avalonia() {
    play("chrome");
}

#[test]
fn focus_ring_and_tab_order() {
    play("focus");
}

#[test]
fn lists_with_one_or_several_selected_items() {
    play("list");
}

#[test]
fn sliders_and_scroll_bars() {
    play("range");
}

#[test]
fn combo_boxes() {
    play("combo");
}

#[test]
fn context_menus_and_flyouts() {
    play("menus");
}

#[test]
fn tool_tips() {
    play("tips");
}

#[test]
fn tabs_and_expander() {
    play("tabs");
}

#[test]
fn text_boxes() {
    play("text");
}

#[test]
fn number_fields() {
    play("number");
}

#[test]
fn date_fields_and_calendar() {
    play("date");
}

#[test]
fn drag_and_drop() {
    play("drag");
}

#[test]
fn grid_of_data() {
    play("grid");
}

#[test]
fn grid_wider_than_its_place() {
    play("wide");
}

#[test]
fn cue_editor() {
    play("cue");
}

#[test]
fn mix_editor() {
    play("mix");
}

#[test]
fn voice_track_between_two_elements() {
    play("voicetrack");
}

#[test]
fn voice_over_an_element() {
    play("voiceover");
}

#[test]
fn clock_wheel_qr_code_meters_and_recording_time_line() {
    // Quelques chiffres de la police a chasse fixe : la FreeType du systeme n'est pas celle de SkiaSharp.
    play_with("dials", Tolerance { pixels: 56, delta: 3 });
}

#[test]
fn texts_shrunk_to_their_place() {
    play("fit");
}
