//! Porte de `Admin/PageAccess.cs` : le passage de chaque page et de chaque formulaire par les droits (ADR-0059), avant son gestionnaire.

use radio_contracts::AccountAccess;

use super::BASE_PATH;
use crate::http::url::escape;
use crate::http::{Ctx, Failure, Response, redirect};

/// Decision d'acces d'une page. Une page de station verifie ensuite le droit sur sa station.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageDecision {
    /// Un de ces droits, au moins sur une station (`[Need]`).
    Need(&'static [&'static str]),
    /// Tout compte connecte : la page ne parle que de lui (`[SignedInPage]`).
    SignedIn(&'static str),
    /// Sans session : les etapes de la connexion (`[PublicPage]`).
    Public(&'static str),
}

impl PageDecision {
    pub fn permissions(&self) -> &'static [&'static str] {
        match self {
            Self::Need(permissions) => permissions,
            _ => &[],
        }
    }

    pub fn allows(&self, access: &AccountAccess) -> bool {
        match self {
            Self::Need(permissions) => permissions.iter().any(|p| access.can_anywhere(p)),
            Self::SignedIn(_) | Self::Public(_) => true,
        }
    }
}

/// Refus : la page qui dit quel droit manque.
pub fn refuse(permissions: &[&str]) -> Response {
    let query = permissions.first().map(|p| format!("?droit={}", escape(p))).unwrap_or_default();
    redirect(&format!("{BASE_PATH}/refus{query}"))
}

/// Un formulaire qui demande un autre droit que sa page (`[Need]` sur un gestionnaire).
pub fn require(ctx: &Ctx, permissions: &'static [&'static str]) -> Result<(), Failure> {
    if PageDecision::Need(permissions).allows(&ctx.rights) {
        Ok(())
    } else {
        Err(refuse(permissions).into())
    }
}

/// Lit la session par le cookie et les droits en base (`ctx.principal`, `ctx.rights`), puis applique la decision. `Err` : la redirection a rendre.
pub(crate) async fn authorize(ctx: &mut Ctx, decision: &PageDecision) -> Result<(), Failure> {
    // Un jeton de poste n'ouvre jamais une page.
    ctx.principal = ctx.admin.authenticate(ctx).await;
    let Some(user) = &ctx.principal else {
        return match decision {
            PageDecision::Public(_) => Ok(()),
            // Adresse relative : jamais un hote reconstruit depuis la requete, qui peut differer derriere un mandataire.
            _ => Err(redirect(&format!("{BASE_PATH}/login?rd={}", escape(ctx.path_and_query()))).into()),
        };
    };
    ctx.rights = ctx.access.fresh(user).await?;
    if decision.allows(&ctx.rights) {
        Ok(())
    } else {
        Err(refuse(decision.permissions()).into())
    }
}
