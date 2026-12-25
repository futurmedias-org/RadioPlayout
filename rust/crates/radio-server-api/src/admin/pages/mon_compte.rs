//! « Mon compte » (tout compte) : ses droits, son mot de passe (l'actuel est redemande) et ses codes de secours. Changer le mot de passe ferme les autres sessions
//! ouvertes du compte et garde celle-ci ; les jetons des postes restent valables jusqu'a leur fin.

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::{UserDto, access_summary, perm, totp_guide};
use radio_server_core::administration::StationAdminService;

use super::{AccessSummaryView, is_refusal};
use crate::admin::frame::{Frame, Head, audit, done, refused, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::http::{Ctx, Reply, empty};
use crate::security::totp::recovery_codes;
use crate::security::{LoginThrottle, TotpAccountState, TotpOutcome};

pub(super) static PAGE: Page = Page::new(
    "/admin/mon-compte",
    PageDecision::SignedIn("son propre compte"),
    &[Handler::GET, Handler::POST, Handler::post("recovery")],
);

const CHANGE_NOTE: &str = "Si un droit vient d'être modifié, il s'applique à vos sessions ouvertes en moins d'une minute.";

#[derive(Template)]
#[template(path = "admin/mon_compte.html")]
struct View {
    p: Frame,
    account: Option<UserDto>,
    stations: String,
    summary: AccessSummaryView,
    /// Double authentification, quand le serveur l'exige et que l'appli est reliee.
    totp: Option<TotpAccountState>,
    /// Nouveaux codes de secours : affiches dans cette reponse-la seulement, jamais gardes.
    new_recovery_codes: Option<Vec<String>>,
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    match ctx.handler {
        "post" => change_password(ctx).await,
        "recovery" => recovery(ctx).await,
        _ => page(&ctx, None, None).await,
    }
}

async fn page(ctx: &Ctx, error: Option<String>, new_recovery_codes: Option<Vec<String>>) -> Reply {
    let stations = StationAdminService::new(&ctx.context.db).list().await?;
    let codes: Vec<_> = stations.into_iter().map(|s| s.code).collect();
    let (mut account, mut totp) = (None, None);
    if let Some(row) = ctx.users.get(ctx.user()?.user_id()).await? {
        account = Some(ctx.users.dto(&row).await?);
        totp = ctx.users.totp_states().await?.remove(&row.id);
    }
    let view = View {
        p: Frame::new(ctx, Head::new("Mon compte", "compte").error(error)).await?,
        account,
        stations: access_summary::stations_text(&ctx.rights, &codes),
        summary: AccessSummaryView::new("Ce que vous pouvez faire", &ctx.rights, &codes, None, Some(CHANGE_NOTE)),
        totp: totp.filter(|t| ctx.totp.required() && t.confirmed),
        new_recovery_codes,
    };
    show(StatusCode::OK, &view)
}

/// Nouveaux codes de secours, sur presentation d'un code frais de l'appli : les anciens ne valent plus. Pas de redirection : les codes s'affichent une seule fois.
async fn recovery(ctx: Ctx) -> Reply {
    let Some(row) = ctx.users.get(ctx.user()?.user_id()).await? else {
        return Ok(empty(StatusCode::FORBIDDEN));
    };
    let Some(code) = ctx.input().text("TotpCode") else {
        return page(&ctx, Some("Saisissez le code à 6 chiffres de votre appli.".into()), None).await;
    };
    let error = match ctx.totp.regenerate_recovery_codes(&row, code, ctx.remote()).await? {
        TotpOutcome::Accepted { recovery_codes } => return page(&ctx, None, Some(recovery_codes)).await,
        TotpOutcome::Throttled { retry_after } => format!(
            "Trop d'échecs depuis cette adresse : réessayez dans {}.",
            LoginThrottle::describe(retry_after)
        ),
        TotpOutcome::Replayed => totp_guide::CODE_REPLAYED.into(),
        TotpOutcome::Unreadable => totp_guide::UNREADABLE.into(),
        _ => "Ce code n'est pas le bon. Recopiez celui affiché en ce moment par votre appli.".into(),
    };
    page(&ctx, Some(error), None).await
}

async fn change_password(ctx: Ctx) -> Reply {
    let input = ctx.input();
    let new = input.text("NewPassword");
    if new != input.text("Confirm") {
        return page(&ctx, Some("Les deux saisies du nouveau mot de passe diffèrent.".into()), None).await;
    }
    let id = ctx.user()?.user_id();
    let changed = ctx
        .users
        .change_password(id, input.text("Current").unwrap_or_default(), new.unwrap_or_default())
        .await;
    if let Err(failure) = changed {
        if !is_refusal(&failure) {
            return Err(failure.into());
        }
        let error = failure.to_string();
        refused(&ctx, "password.change", None, &error).await;
        return page(&ctx, Some(error), None).await;
    }
    audit(&ctx, "password.change", None, "mot de passe changé (administration web)").await;
    // Nouvelle empreinte : cette session est reemise, les autres sessions du compte ne passent plus la validation.
    if let Some(row) = ctx.users.get(id).await? {
        ctx.admin.sign_in(&ctx, &row).await?;
    }
    done(
        &ctx,
        "Mot de passe changé. Les autres sessions de ce compte dans l'administration web sont fermées.",
        ctx.path_and_query(),
    )
    .await
}
