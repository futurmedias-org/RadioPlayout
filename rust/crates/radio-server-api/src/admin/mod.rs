//! Administration web (ADR-0044), sous `/admin` : pages rendues par le serveur, sans script.
//!
//! - [`page_access`] : ce qui ouvre chaque page et chacun de ses formulaires. Le jeton du formulaire, les droits et la station se verifient la, avant la page.
//! - `pages` : une page par module, avec son modele dans `templates/admin`. Tout texte y est echappe ; le HTML ecrit en Rust vient de `ui` seulement.
//! - `frame` : le pont, le menu et les messages autour d'une page ; `station_choice` et `station_signals` : la station dont elle parle, et l'etat de toutes.

mod admin_assets;
mod admin_auth;
mod admin_theme;
mod admin_web;
mod antiforgery;
mod flash;
mod forms;
mod frame;
pub mod page_access;
mod pages;
pub mod permission_form;
mod scan_jobs;
mod station_choice;
mod station_signals;
mod ui;

pub use admin_assets::AdminAssets;
pub use admin_auth::{AdminAuth, safe_return, stamp};
pub use admin_theme::AdminTheme;
pub use admin_web::{AUTH_CHECK_PATH, AdminWeb, BASE_PATH, CONTENT_SECURITY_POLICY, is_secure_enough};
pub use antiforgery::Antiforgery;
pub use flash::{Flash, FlashCookie};
pub use forms::{Form, Input, Upload};
pub use page_access::PageDecision;
pub use scan_jobs::{BeforeScan, ScanJobStatus, ScanJobs};
pub use station_choice::StationChoice;

pub(crate) use admin_web::{headers_and_transport, seal};
pub(crate) use antiforgery::IssuedToken;
