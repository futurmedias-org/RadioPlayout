//! Identite d'une requete (`ClaimsPrincipal` et `PrincipalExtensions` du C#).

use radio_contracts::text;

/// Noms des revendications, tels que les ecrivent les cookies d'ASP.NET Core.
pub mod claim_types {
    pub const NAME_IDENTIFIER: &str = "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/nameidentifier";
    pub const NAME: &str = "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/name";
    pub const ROLE: &str = "http://schemas.microsoft.com/ws/2008/06/identity/claims/role";
    pub const DISPLAY: &str = "display";
}

/// Ce qui a etabli l'identite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthScheme {
    /// Jeton porteur d'un poste.
    Bearer,
    /// Cookie de session de l'administration web.
    RadioAdmin,
}

/// Une identite verifiee. Ses droits n'y sont jamais lus : ils viennent d'[`AccessService`](super::AccessService), pour qu'un droit retire s'applique a une
/// session ouverte (ADR-0059).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    pub scheme: AuthScheme,
    /// Revendications, dans l'ordre : le cookie les reecrit telles quelles.
    pub claims: Vec<(String, String)>,
}

impl Principal {
    pub fn new(scheme: AuthScheme, claims: impl IntoIterator<Item = (&'static str, String)>) -> Self {
        Self {
            scheme,
            claims: claims.into_iter().map(|(name, value)| (name.to_owned(), value)).collect(),
        }
    }

    /// `FindFirstValue`.
    pub fn claim(&self, name: &str) -> Option<&str> {
        self.claims
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn user_name(&self) -> &str {
        self.claim(claim_types::NAME).unwrap_or("?")
    }

    pub fn display_name(&self) -> &str {
        self.claim(claim_types::DISPLAY)
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| self.user_name())
    }

    /// Numero du compte ; 0 s'il est illisible, aucun compte ne le porte.
    pub fn user_id(&self) -> i32 {
        self.claim(claim_types::NAME_IDENTIFIER).and_then(text::parse_int).unwrap_or(0)
    }
}
