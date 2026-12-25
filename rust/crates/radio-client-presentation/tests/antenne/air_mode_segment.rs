//! Le bouton du mode en cours : un seul des trois est choisi. Ses couleurs et sa place se jugent sur la fenetre.

use radio_client_presentation::view_models::PlayoutMode;

use super::{harness::DemoPost, support::run_with};

#[test]
fn the_current_mode_is_a_solid_block_readable_on_every_theme() {
    let post = DemoPost::new();
    let main = post.main();
    let modes = [
        (PlayoutMode::Auto, "AUTO", [true, false, false]),
        (PlayoutMode::Assist, "ASSIST", [false, true, false]),
        (PlayoutMode::Live, "LIVE", [false, false, true]),
    ];
    for (mode, label, selected) in modes {
        run_with(&main.set_mode_command, mode);
        post.tick(4);
        assert_eq!(main.mode.get(), mode);
        assert_eq!([main.is_auto(), main.is_assist(), main.is_live()], selected, "{label}");
        assert_eq!(main.mode_label(), label);
    }
}
