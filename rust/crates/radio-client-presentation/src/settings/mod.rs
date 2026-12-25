//! Paramètres de ce poste : l'ecran, l'application des reglages au poste en marche, le theme sur mesure.

mod poste_settings_applier;
mod poste_settings_screen_view_model;
mod theme_designer_view_model;

pub use poste_settings_applier::{NoAudioDevices, PosteAudioOutputs, PosteSettingsApplier, SettingsApplier};
pub use poste_settings_screen_view_model::{
    PosteSettingsOptions, PosteSettingsPage, PosteSettingsPageItem, PosteSettingsScreenViewModel, ShortcutLine, gesture_of, reserved,
};
pub use theme_designer_view_model::{ApplyTheme, ThemeDesignerViewModel, ThemePresetItem};
