//! Connexion a l'administration web : memes comptes que le poste, meme limitation des tentatives que `/api/auth/login`, meme audit (action « login », detail
//! « administration web »).

use askama::Template;
use axum::http::StatusCode;
use axum::http::header::RETRY_AFTER;
use radio_contracts::{text, totp_guide};
use radio_server_data::UserRow;

use crate::admin::frame::{Bare, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::{AdminAuth, safe_return, ui};
use crate::error::Result;
use crate::http::url::escape;
use crate::http::{Ctx, Reply, redirect};
use crate::security::{FAILURE_DELAY, LoginThrottle, TotpService, TotpStep, UserService};

pub(super) static PAGE: Page = Page::new(
    "/admin/login",
    PageDecision::Public("connexion par mot de passe"),
    &[Handler::GET, Handler::POST],
);

pub(super) const AUDIT_CLIENT: &str = "administration web";

#[derive(Template)]
#[template(path = "admin/login.html")]
struct View {
    p: Bare,
    username: String,
    return_path: String,
    error: Option<String>,
    notice: Option<&'static str>,
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    if ctx.handler == "post" {
        return post(ctx).await;
    }
    if ctx.admin.authenticate(&ctx).await.is_some() {
        return Ok(redirect(&next(&ctx)));
    }
    let asked = |name| ctx.input().flag(name);
    let notice = if asked("sortie") {
        Some("Vous êtes déconnecté.")
    } else if asked("expire") {
        Some(totp_guide::CHALLENGE_EXPIRED)
    } else {
        None
    };
    page(&ctx, StatusCode::OK, None, notice).await
}

async fn page(ctx: &Ctx, status: StatusCode, error: Option<String>, notice: Option<&'static str>) -> Reply {
    let input = ctx.input();
    let view = View {
        p: Bare::new(ctx).await?,
        username: input.string("Username").unwrap_or_default(),
        return_path: input.string("rd").unwrap_or_default(),
        error,
        notice,
    };
    show(status, &view)
}

async fn post(ctx: Ctx) -> Reply {
    let input = ctx.input();
    let remote = ctx.remote();
    let refused = |error: &str| page(&ctx, StatusCode::OK, Some(error.to_owned()), None);
    let name = input.text("Username").unwrap_or_default().trim();
    let (false, Some(password)) = (name.is_empty(), input.text("Password")) else {
        return refused("Indiquez votre identifiant et votre mot de passe.").await;
    };
    if text::len(name) > 64 || text::len(password) > UserService::MAX_PASSWORD_LENGTH {
        return refused("Identifiants refusés.").await;
    }
    let turn = ctx.throttle.turn(remote).await;
    if let Some(wait) = ctx.throttle.retry_after(remote, name) {
        drop(turn);
        let details = format!("{AUDIT_CLIENT} : refusé, trop de tentatives");
        ctx.audit.refused(name, "login", None, Some(&details), remote).await;
        let error = too_many_attempts(&ctx, wait);
        return page(&ctx, StatusCode::TOO_MANY_REQUESTS, Some(error), None).await;
    }
    let Some(mut user) = ctx.users.check_password(name, password).await? else {
        ctx.throttle.failure(remote, name);
        drop(turn);
        ctx.audit.refused(name, "login", None, Some(AUDIT_CLIENT), remote).await;
        // Freine la force brute, comme /api/auth/login.
        tokio::time::sleep(FAILURE_DELAY).await;
        return refused("Identifiants refusés.").await;
    };
    drop(turn);
    // Second facteur (ADR-0056) : ni session, ni remise a zero des echecs avant le code ; seulement le jeton court de cette etape.
    let step = ctx.totp.next_step(&user).await?;
    let (path, lifetime) = match step {
        TotpStep::None => {
            ctx.throttle.success(remote, name);
            sign_in(&ctx, &mut user).await?;
            return Ok(redirect(&next(&ctx)));
        }
        TotpStep::Verify => ("/admin/login/code", TotpService::VERIFY_LIFETIME),
        TotpStep::Enroll => ("/admin/login/enrolement", TotpService::ENROLL_LIFETIME),
    };
    AdminAuth::set_challenge(&ctx, &ctx.totp.issue_challenge(&user, step)?, lifetime);
    Ok(redirect(&match input.text("rd") {
        None => path.to_owned(),
        Some(rd) => format!("{path}?rd={}", escape(rd)),
    }))
}

/// Ouvre la session et note la connexion : dernier geste d'une connexion, avec ou sans code.
pub(super) async fn sign_in(ctx: &Ctx, user: &mut UserRow) -> Result<()> {
    ctx.users.touch_login(user).await?;
    ctx.admin.sign_in(ctx, user).await?;
    ctx.audit.log(&user.username, "login", None, Some(AUDIT_CLIENT), ctx.remote()).await;
    Ok(())
}

/// Page a rouvrir ensuite : un chemin local seulement, jamais un autre site.
pub(super) fn next(ctx: &Ctx) -> String {
    safe_return(ctx.input().text("rd"), ctx.host_name())
}

/// Texte d'un blocage ; pose `Retry-After`.
pub(super) fn too_many_attempts(ctx: &Ctx, wait: chrono::TimeDelta) -> String {
    ctx.set_header(RETRY_AFTER, &LoginThrottle::seconds(wait).to_string());
    format!(
        "Trop d'échecs de connexion depuis cette adresse : réessayez dans {}.",
        LoginThrottle::describe(wait)
    )
}

/// L'etape a expire : retour au mot de passe.
pub(super) fn expired(ctx: &Ctx) -> crate::http::Response {
    AdminAuth::clear_challenge(ctx);
    let rd = ctx.input().text("rd").map(|rd| format!("&rd={}", escape(rd))).unwrap_or_default();
    redirect(&format!("/admin/login?expire=true{rd}"))
}
