//! Comptes et journal d'audit.
//!
//! L'acteur est transmis pour la garde (on n'accorde que ce qu'on detient) et les regles « jamais son propre compte » ; un refus est audite comme tel. Le mot de
//! passe n'apparait jamais dans l'audit ni dans le journal : seul le fait qu'il change est note.

use chrono::TimeDelta;
use radio_contracts::{DateTime, UserUpsertRequest, perm, text};
use radio_server_core::CoreError;
use radio_server_data::DbError;

use crate::error::ApiError;
use crate::http::body::DEFAULT_LIMIT;
use crate::http::url::{date, optional};
use crate::http::{Ctx, Reply, Response, Routes, error_response, ok};
use crate::security::{AuditFilter, RouteDecision, refusal};

pub(super) fn map(routes: &mut Routes) {
    routes.get("/api/users", RouteDecision::OnServer(&[perm::COMPTES_VOIR]), async |ctx: Ctx| {
        Ok(ok(&ctx.users.list().await?))
    });
    routes
        .put(
            "/api/users",
            RouteDecision::OnServer(&[
                perm::COMPTES_CREER,
                perm::COMPTES_MODIFIER,
                perm::COMPTES_DROITS,
                perm::COMPTES_SECURITE,
            ]),
            change,
        )
        .run_to_end();
    routes
        .delete("/api/users/{name}", RouteDecision::OnServer(&[perm::COMPTES_SUPPRIMER]), delete)
        .run_to_end();
    routes.get("/api/audit", RouteDecision::OnServer(&[perm::SERVEUR_JOURNAL]), audit);
}

/// Un refus du metier (400, 403, 409), a noter dans l'audit ; une panne, non.
fn is_refusal(failure: &ApiError) -> bool {
    match failure {
        ApiError::Core(CoreError::Db(error)) => matches!(error, DbError::InvalidOperation(_) | DbError::ReadOnly(_)),
        ApiError::Core(CoreError::Io(_)) => false,
        _ => true,
    }
}

/// Reponse d'un refus ; un droit manquant dit aussi si seul le code du telephone manque.
async fn refused(ctx: &Ctx, failure: &ApiError) -> Response {
    match failure {
        ApiError::Permission(permission) => refusal(ctx, permission, None).await,
        failure => error_response(failure),
    }
}

async fn change(mut ctx: Ctx) -> Reply {
    let request: UserUpsertRequest = ctx.json(DEFAULT_LIMIT).await?;
    let actor = ctx.user()?.user_name();
    match ctx.users.change(&request, Some(actor)).await {
        Ok(change) => {
            ctx.audit.log(actor, "user.upsert", None, Some(&change.summary), ctx.remote()).await;
            Ok(ok(&change.user))
        }
        Err(failure) if is_refusal(&failure) => {
            let details = format!("{} : {failure}", audit_text(&request));
            ctx.audit.refused(actor, "user.upsert", None, Some(&details), ctx.remote()).await;
            Ok(refused(&ctx, &failure).await)
        }
        Err(failure) => Err(failure.into()),
    }
}

/// Ce que demandait un changement refuse.
fn audit_text(request: &UserUpsertRequest) -> String {
    let mut text = format!("{} {}", request.username, if request.is_enabled { "actif" } else { "désactivé" });
    if request.is_super_admin == Some(true) {
        text += " · super administrateur";
    }
    if let Some(rules) = &request.rules {
        text += &format!(" · {} règle(s)", rules.len());
    }
    if request.password.as_deref().is_some_and(|p| !p.is_empty()) {
        text += " · mot de passe modifié";
    }
    text
}

async fn delete(ctx: Ctx) -> Reply {
    let name = ctx.route_value("name");
    let actor = ctx.user()?.user_name();
    match ctx.users.delete(name, Some(actor)).await {
        Ok(deleted) => {
            ctx.audit.log(actor, "user.delete", None, Some(name), ctx.remote()).await;
            Ok(ok(&deleted))
        }
        Err(failure) if is_refusal(&failure) => {
            let details = match &failure {
                ApiError::Permission(_) | ApiError::Escalation(_) => format!("{name} : {failure}"),
                _ => name.to_owned(),
            };
            ctx.audit.refused(actor, "user.delete", None, Some(&details), ctx.remote()).await;
            Ok(refused(&ctx, &failure).await)
        }
        Err(failure) => Err(failure.into()),
    }
}

async fn audit(ctx: Ctx) -> Reply {
    let q = &ctx.query;
    let from = optional(q.first("from"), date)?;
    let to = optional(q.first("to"), date)?;
    let take = optional(q.first("take"), text::parse_int)?;
    let now = DateTime::utc_now();
    let filter = AuditFilter {
        user: q.first("user"),
        ..Default::default()
    };
    let rows = ctx
        .audit
        .query(
            from.unwrap_or(now - TimeDelta::days(7)),
            to.unwrap_or(now + TimeDelta::days(1)),
            &filter,
            take.unwrap_or(500),
        )
        .await?;
    Ok(ok(&rows))
}
