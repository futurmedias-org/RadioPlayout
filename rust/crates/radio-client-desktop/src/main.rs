// Pas de console derriere la fenetre du poste.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    radio_client_desktop::application::run(&std::env::args().skip(1).collect::<Vec<_>>())
}
