//! Premiere connexion d'un compte sans appli reliee (ADR-0056) : les instructions pas a pas, le QR code, la cle, puis le premier code. L'enrolement n'est effectif
//! qu'a ce code ; la session s'ouvre alors, et les codes de secours s'affichent dans cette reponse-la, jamais gardes ni reaffiches. Recharger la page avant le
//! code garde le meme QR code (meme cookie d'etape).

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::{TotpEnrollmentDto, totp_guide};
use radio_server_data::UserRow;

use super::login::{AUDIT_CLIENT, expired, next, sign_in, too_many_attempts};
use crate::admin::frame::{Bare, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::{AdminAuth, ui};
use crate::error::ApiError;
use crate::http::{Ctx, Reply};
use crate::security::{TotpChallenge, TotpOutcome, TotpStep, totp};

pub(super) static PAGE: Page = Page::new(
    "/admin/login/enrolement",
    PageDecision::Public("deuxième étape de la connexion : le jeton court fait foi"),
    &[Handler::GET, Handler::POST],
);

#[derive(Template)]
#[template(path = "admin/login_enrol.html")]
struct View {
    p: Bare,
    return_path: String,
    next_url: String,
    enrollment: Option<TotpEnrollmentDto>,
    /// A l'enrolement confirme : la page les montre a la place des instructions.
    recovery_codes: Option<Vec<String>>,
    error: Option<String>,
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let challenge = ctx
        .cookie(AdminAuth::CHALLENGE_COOKIE)
        .and_then(|token| ctx.totp.read_challenge(&token, TotpStep::Enroll));
    let Some(challenge) = challenge else { return Ok(expired(&ctx)) };
    let Some(mut user) = ctx.totp.resolve(&challenge).await? else {
        return Ok(expired(&ctx));
    };
    if ctx.handler != "post" {
        return steps(&ctx, StatusCode::OK, &user, &challenge, None).await;
    }
    let Some(code) = ctx.input().text("Code") else {
        let error = "Saisissez le code à 6 chiffres de votre appli.".into();
        return steps(&ctx, StatusCode::OK, &user, &challenge, Some(error)).await;
    };
    let mut status = StatusCode::OK;
    let outcome = ctx
        .totp
        .confirm_enrollment(&user, &challenge, code, Some(AUDIT_CLIENT), ctx.remote())
        .await?;
    let error = match outcome {
        TotpOutcome::Accepted { recovery_codes } => {
            AdminAuth::clear_challenge(&ctx);
            sign_in(&ctx, &mut user).await?;
            return page(&ctx, status, None, Some(recovery_codes), None).await;
        }
        TotpOutcome::Throttled { retry_after } => {
            status = StatusCode::TOO_MANY_REQUESTS;
            too_many_attempts(&ctx, retry_after)
        }
        TotpOutcome::Stale => return Ok(expired(&ctx)),
        _ => totp_guide::ENROLL_INVALID.into(),
    };
    steps(&ctx, status, &user, &challenge, Some(error)).await
}

/// La cle et le QR code de cette etape ; sans cle de chiffrement, seulement le message : rien n'est ecrit, jamais en clair.
async fn steps(ctx: &Ctx, status: StatusCode, user: &UserRow, challenge: &TotpChallenge, error: Option<String>) -> Reply {
    match ctx.totp.begin_enrollment(user, challenge).await {
        Ok(None) => Ok(expired(ctx)),
        Ok(enrollment) => page(ctx, status, enrollment, None, error).await,
        Err(ApiError::TotpKeyUnavailable(_)) => page(ctx, status, None, None, Some(totp_guide::KEY_UNAVAILABLE.into())).await,
        Err(failure) => Err(failure.into()),
    }
}

async fn page(
    ctx: &Ctx,
    status: StatusCode,
    enrollment: Option<TotpEnrollmentDto>,
    recovery_codes: Option<Vec<String>>,
    error: Option<String>,
) -> Reply {
    let has_form = enrollment.is_some() || recovery_codes.is_some();
    let view = View {
        p: if has_form { Bare::new(ctx).await? } else { Bare::without_form(ctx) },
        return_path: ctx.input().string("rd").unwrap_or_default(),
        next_url: next(ctx),
        enrollment,
        recovery_codes,
        error,
    };
    show(status, &view)
}
