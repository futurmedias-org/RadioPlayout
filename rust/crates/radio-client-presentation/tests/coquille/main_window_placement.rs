//! Place de la fenetre principale : ce que le fichier des reglages en garde.

use radio_client_core::{ClientConfig, client_config::WindowPlacementConfig};

#[test]
fn the_place_survives_a_round_trip_in_the_settings_file_and_old_files_have_none() {
    assert_eq!(ClientConfig::parse("{}").unwrap().main_window, None);
    let mut config = ClientConfig::default();
    config.main_window = Some(WindowPlacementConfig {
        x: -8,
        y: 12,
        width: 1500.0,
        height: 850.0,
        maximized: true,
    });
    let back = ClientConfig::parse(&config.to_json().unwrap()).unwrap();
    assert_eq!(back.main_window, config.main_window);
}
