//! Page de refus (droit manquant, sur cette page ou sur cette station), rendue avec le statut 403 ; elle dit quel droit manque.

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::{perm, permission_catalog};

use crate::admin::frame::{Frame, Head, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::http::{Ctx, Reply};

pub(super) static PAGE: Page = Page::new("/admin/refus", PageDecision::SignedIn("dire quel droit manque"), &[Handler::GET]);

#[derive(Template)]
#[template(path = "admin/refus.html")]
struct View {
    p: Frame,
    /// Libelle du droit manquant, seulement s'il est du catalogue : le parametre vient de l'adresse.
    missing_label: Option<&'static str>,
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let missing = ctx.input().text("droit").and_then(permission_catalog::find);
    let view = View {
        p: Frame::new(&ctx, Head::new("Accès refusé", "")).await?,
        missing_label: missing.map(|p| p.label.as_str()),
    };
    show(StatusCode::FORBIDDEN, &view)
}
