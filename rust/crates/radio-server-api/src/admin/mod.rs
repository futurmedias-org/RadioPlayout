//! Administration web (ADR-0044), sous `/admin` : ce que ses pages partagent. Les pages elles-memes viendront s'y ajouter.

mod admin_assets;
mod admin_auth;
mod admin_theme;
mod admin_web;
pub mod page_access;
pub mod permission_form;

pub use admin_assets::AdminAssets;
pub use admin_auth::{AdminAuth, safe_return, stamp};
pub use admin_theme::AdminTheme;
pub use admin_web::{AUTH_CHECK_PATH, AdminWeb, BASE_PATH, CONTENT_SECURITY_POLICY, is_secure_enough};
pub use page_access::PageDecision;

pub(crate) use admin_web::{headers_and_transport, seal};
