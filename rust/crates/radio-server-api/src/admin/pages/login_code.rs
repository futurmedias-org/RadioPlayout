//! Deuxieme etape de la connexion (ADR-0056) : le mot de passe a ete accepte, il reste le code a 6 chiffres de l'appli ou un code de secours. Sans le cookie de
//! cette etape, retour a la connexion ; aucune session avant le code accepte. Memes limitation et audit que le mot de passe, partages avec le poste.

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::totp_guide;

use super::login::{AUDIT_CLIENT, expired, next, sign_in, too_many_attempts};
use crate::admin::frame::{Bare, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::{AdminAuth, ui};
use crate::http::{Ctx, Reply, redirect};
use crate::security::{TotpOutcome, TotpStep};

pub(super) static PAGE: Page = Page::new(
    "/admin/login/code",
    PageDecision::Public("deuxième étape de la connexion : le jeton court fait foi"),
    &[Handler::GET, Handler::POST],
);

#[derive(Template)]
#[template(path = "admin/login_code.html")]
struct View {
    p: Bare,
    return_path: String,
    error: Option<String>,
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let challenge = ctx
        .cookie(AdminAuth::CHALLENGE_COOKIE)
        .and_then(|token| ctx.totp.read_challenge(&token, TotpStep::Verify));
    let user = match &challenge {
        Some(challenge) => ctx.totp.resolve(challenge).await?,
        None => None,
    };
    let Some(mut user) = user else { return Ok(expired(&ctx)) };
    if ctx.handler != "post" {
        return page(&ctx, StatusCode::OK, None).await;
    }
    let Some(code) = ctx.input().text("Code") else {
        return page(&ctx, StatusCode::OK, Some("Saisissez le code à 6 chiffres de votre appli.".into())).await;
    };
    let outcome = ctx.totp.verify(&user, code, Some(AUDIT_CLIENT), ctx.remote()).await?;
    let mut status = StatusCode::OK;
    let error = match outcome {
        TotpOutcome::Accepted { .. } | TotpOutcome::AcceptedRecovery { .. } => {
            AdminAuth::clear_challenge(&ctx);
            sign_in(&ctx, &mut user).await?;
            if let TotpOutcome::AcceptedRecovery { left } = outcome {
                // Lu par la mise en page au premier ecran apres la connexion.
                ctx.admin.flash.put(&ctx, &totp_guide::recovery_left(left), "warning").await?;
            }
            return Ok(redirect(&next(&ctx)));
        }
        TotpOutcome::Throttled { retry_after } => {
            status = StatusCode::TOO_MANY_REQUESTS;
            too_many_attempts(&ctx, retry_after)
        }
        TotpOutcome::Stale => return Ok(expired(&ctx)),
        TotpOutcome::Replayed => totp_guide::CODE_REPLAYED.into(),
        TotpOutcome::Unreadable => totp_guide::UNREADABLE.into(),
        TotpOutcome::Invalid => totp_guide::CODE_INVALID.into(),
    };
    page(&ctx, status, Some(error)).await
}

async fn page(ctx: &Ctx, status: StatusCode, error: Option<String>) -> Reply {
    let view = View {
        p: Bare::new(ctx).await?,
        return_path: ctx.input().string("rd").unwrap_or_default(),
        error,
    };
    show(status, &view)
}
