//! Connexion des applications declarees par la session de l'administration web (OpenID Connect, ADR-0058).

mod oidc_endpoints;
mod oidc_options;
mod oidc_provider;

pub(crate) use oidc_endpoints::map;
pub use oidc_endpoints::{AUTHORIZE_PATH, BASE_PATH};
pub use oidc_options::{OidcClient, OidcMenuEntry, OidcOptions};
pub use oidc_provider::{OidcGrant, OidcProvider, OidcRedeem, OidcSigner, local_part};
