//! Deconnexion (POST seulement, avec son jeton) : la session est fermee, l'action est notee.

use super::login::AUDIT_CLIENT;
use crate::admin::BASE_PATH;
use crate::admin::frame::audit;
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::http::{Ctx, Reply, redirect};

pub(super) static PAGE: Page = Page::new(
    "/admin/logout",
    PageDecision::SignedIn("fermer sa propre session"),
    &[Handler::GET, Handler::POST],
);

pub(super) async fn handle(ctx: Ctx) -> Reply {
    if ctx.handler != "post" {
        return Ok(redirect(BASE_PATH));
    }
    audit(&ctx, "logout", None, AUDIT_CLIENT).await;
    ctx.admin.sign_out(&ctx);
    Ok(redirect("/admin/login?sortie=true"))
}
