//! Piges, parametres, aide et editeurs de son. Un module par fichier de tests du C#, sous les memes noms.

#![recursion_limit = "512"]

mod aircheck_screen;
mod aircheck_view_model;
#[allow(dead_code)]
#[path = "../antenne/support.rs"]
mod antenne;
#[path = "../coquille/console_fakes.rs"]
mod console_fakes;
mod console_settings;
mod cue_editor_view_model;
mod cue_fakes;
mod cue_marker_remove;
mod cue_mix_screens;
#[path = "../post/harness.rs"]
mod harness;
mod help;
mod mix_editor_view_model;
mod settings;
mod settings_screen;
mod support;
mod voice_fakes;
mod voice_openings;
mod voice_over_view_model;
mod voice_screen;
mod voice_track_view_model;
