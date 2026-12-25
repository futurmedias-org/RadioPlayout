//! Interface du poste : lit les fichiers AXAML du client C#, avec la mise en page, les styles et le dessin d'Avalonia.
//!
//! Voir `ARCHITECTURE.md` : ce que la crate reprend d'Avalonia 11.3.22, et comment l'egalite au pixel pres est verifiee.

pub mod assets;
mod behaviour;
mod controls;
pub mod converters;
mod data_grid;
pub mod files;
pub mod input;
pub mod instruments;
mod layout;
pub mod loader;
mod math;
pub mod model;
mod reactive;
pub mod registry;
mod render;
pub mod style;
pub mod text;
mod theme;
pub mod tree;
pub mod ui;
pub mod value;
mod views;
#[cfg(feature = "window")]
pub mod window;
pub mod xaml;

pub use behaviour::{WindowRequest, attach_title_bar};
pub use views::media_columns;
