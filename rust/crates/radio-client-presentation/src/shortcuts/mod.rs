//! Raccourcis du poste : catalogue, ecriture des gestes, inventaire des touches.

pub mod shortcut_catalog;
mod tables;

pub use shortcut_catalog::{KeyChord, KeyMeaning, KeyModifiers, KeyUse, ShortcutDefinition, ShortcutPlatform, ShortcutScope};
