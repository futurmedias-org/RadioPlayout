//! Apparence du poste : son theme, et les animations.

use radio_client_core::{SharedConfig, client_themes};
use radio_contracts::{theme_guard, theme_manifest};
use radio_ui::{
    ui::Ui,
    value::{Color, Value},
};

use crate::log::Log;

/// Lancer le poste sur le thème d'origine et l'y laisser : le recours si un theme genait au point de ne plus pouvoir changer de reglage.
pub const ORIGIN_ARGUMENT: &str = "--theme-origine";

/// Change la couleur des pinceaux deja dans les ressources : les vues les partagent, donc tout l'ecran suit. Les fenetres ouvertes sont a redessiner. Les
/// accents du theme Fluent, qui ne sont pas des pinceaux, se remplacent.
pub fn apply(ui: &Ui, palette: &client_themes::Palette) {
    let color_of = |key: &str| palette.get(key).and_then(|hex| Color::parse(hex).ok());
    for token in theme_manifest::brushes() {
        let brush = ui.find_resource(&token.key).and_then(|value| value.as_brush());
        if let Some((brush, color)) = brush.zip(color_of(&token.key)) {
            brush.set_color(color);
        }
    }
    for token in theme_manifest::fluent_accents() {
        if let Some(color) = color_of(&token.key) {
            ui.resources().set(token.key.as_str(), Value::Color(color));
        }
    }
}

/// Theme du poste avant la premiere fenetre. Un theme disparu ou illisible laisse celui d'origine : le poste demarre toujours.
pub fn apply_at_startup(ui: &Ui, config: &SharedConfig, args: &[String], log: &Log) {
    if args.iter().any(|arg| arg.eq_ignore_ascii_case(ORIGIN_ARGUMENT)) {
        config.update(|config| config.active_theme_id = None);
        if let Err(error) = config.save() {
            log.write(&format!("Thème d'origine demandé, réglages non écrits : {error}"));
        }
        return;
    }
    match config.read(client_themes::active) {
        Ok(Some(palette)) => apply(ui, &palette),
        Ok(None) => {}
        Err(problem) => log.write(&problem),
    }
}

/// Palette du thème d'origine.
pub fn origin_palette() -> client_themes::Palette {
    theme_guard::origin_palette()
}

/// Le systeme, ou l'essai en cours, demande de reduire les animations.
pub fn system_reduces_motion() -> bool {
    if let Ok(asked) = std::env::var("RADIO_REDUCED_MOTION") {
        return matches!(asked.as_str(), "1" | "true" | "oui");
    }
    animations_are_off()
}

#[cfg(windows)]
fn animations_are_off() -> bool {
    use windows::{
        Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW},
        core::BOOL,
    };
    let mut is_enabled = BOOL::from(true);
    // SAFETY: cette question ecrit un BOOL a l'adresse donnee.
    let asked = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut is_enabled).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    asked.is_ok() && !is_enabled.as_bool()
}

#[cfg(not(windows))]
fn animations_are_off() -> bool {
    false
}
