//! Preuves de la coquille du poste : textes, touches, cartouches, console, navigation, barre de titre, ecrans detaches, volumes d'ecoute.

#[path = "../../../radio-client-core/tests/client_core/fake_api.rs"]
#[allow(dead_code)]
mod fake_api;
#[path = "../post/harness.rs"]
mod harness;

mod cartwall_fill;
mod cartwall_view_model;
mod console_fakes;
mod console_service;
mod detached_screen;
mod keyboard;
mod listen_volume;
mod mac_shortcut_labels;
mod main_window_placement;
mod shell;
mod shortcut_catalog;
mod sources;
mod support;
mod time_text;
mod title_bar;
mod waveform_sampler;
mod wording;
