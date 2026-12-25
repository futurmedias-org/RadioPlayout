//! Le poste d'antenne : ses fenetres, l'assemblage de ses services, l'audio du systeme et les mises a jour. Portage de `src/Client/Radio.Client.Desktop` (C#).
//!
//! Les vues sont les fichiers `.axaml` du poste C#, embarques tels quels (`build.rs`) et dessines par `radio-ui` ; les ViewModels sont dans
//! `radio-client-presentation`. Ici :
//!
//! - `composition` : [`AppHost`](composition::app_host::AppHost) assemble le poste, `StationLauncher` ouvre une antenne ;
//! - `platform` : ce qui vient du systeme ;
//! - `views` : le code des vues (`.axaml.cs`), et le clavier.
//!
//! Options de lancement : `--demo` ouvre la demonstration ; `--settings-dir <dossier>` (ou `RADIO_SETTINGS_DIR`) deplace les reglages ; `--theme-origine` remet le
//! thème d'origine. `RADIO_REDUCED_MOTION=1` coupe les animations.

#![recursion_limit = "512"]

pub mod application;
pub mod assets;
pub mod composition;
pub mod design;
pub mod log;
pub mod platform;
#[cfg(test)]
mod testing;
pub mod views;

/// Version du poste, donnee par l'usine (`RADIO_CLIENT_VERSION`).
pub const VERSION: &str = env!("RADIO_POST_VERSION");
