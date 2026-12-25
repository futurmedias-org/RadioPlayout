//! Interface du poste : lit les fichiers AXAML du client C#, avec la mise en page, les styles et le dessin d'Avalonia.
//!
//! Voir `ARCHITECTURE.md` : ce que la crate reprend d'Avalonia 11.3.22, et comment l'egalite au pixel pres est verifiee.

pub mod assets;
mod controls;
mod converters;
mod layout;
pub mod loader;
mod math;
pub mod registry;
mod render;
pub mod style;
pub mod text;
mod theme;
pub mod tree;
pub mod ui;
pub mod value;
mod views;
pub mod xaml;
