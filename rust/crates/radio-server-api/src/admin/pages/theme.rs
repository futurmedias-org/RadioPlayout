//! Choix du theme (POST, avec son jeton comme tout formulaire) : systeme, clair ou sombre, retenu par ce navigateur ([`AdminTheme`]). Ouvert sans session : la page
//! de connexion le propose.

use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::{AdminTheme, BASE_PATH};
use crate::http::{Ctx, Reply, redirect};

pub(super) static PAGE: Page = Page::new(
    "/admin/theme",
    PageDecision::Public("le thème de son propre navigateur, proposé aussi sur la page de connexion"),
    &[Handler::GET, Handler::POST],
)
.reading_session();

pub(super) async fn handle(ctx: Ctx) -> Reply {
    if ctx.handler != "post" {
        return Ok(redirect(BASE_PATH));
    }
    let input = ctx.input();
    AdminTheme::save(&ctx, input.text("mode").unwrap_or_default());
    Ok(redirect(AdminTheme::safe_return(input.text("rd"))))
}
