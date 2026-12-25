//! Hebergement des stations (contrat 1.15, ADR-0049) : etat, creation, modification, nouvel essai, suppression.

use axum::http::StatusCode;
use radio_contracts::{StationCreateRequest, StationHostingDto, StationUpdateRequest, perm, station_hosting_states};
use radio_server_core::CoreError;
use radio_server_core::administration::{StationInfo, StationPatch};
use radio_server_data::DbError;

use super::{need, state_text};
use crate::admin_operations;
use crate::error::ApiError;
use crate::http::body::DEFAULT_LIMIT;
use crate::http::{Ctx, Failure, Reply, Routes, error, json_reply, ok};
use crate::security::RouteDecision;

pub(super) fn map(routes: &mut Routes) {
    routes.get("/api/hosting", RouteDecision::OnAnyStation(&[perm::STATIONS_VOIR]), list);
    routes
        .post("/api/stations", RouteDecision::OnServer(&[perm::STATIONS_CREER]), create)
        .run_to_end();
    routes
        .put(
            "/api/stations/{code}",
            RouteDecision::OnStation(&[perm::STATIONS_MODIFIER, perm::STATIONS_ACTIVER]),
            update,
        )
        .run_to_end();
    routes
        .post(
            "/api/stations/{code}/retry",
            RouteDecision::OnStation(&[perm::STATIONS_ACTIVER]),
            retry,
        )
        .run_to_end();
    routes
        .delete("/api/stations/{code}", RouteDecision::OnServer(&[perm::STATIONS_SUPPRIMER]), delete)
        .run_to_end();
}

async fn list(ctx: Ctx) -> Reply {
    let rights = ctx.access.for_principal(ctx.user()?).await?;
    let mut all = ctx.station_admin.list().await?;
    all.retain(|s| rights.can(perm::STATIONS_VOIR, Some(&s.code)));
    Ok(ok(&admin_operations::hosting(&ctx, all).await?))
}

async fn one(ctx: &Ctx, station: StationInfo) -> Result<StationHostingDto, Failure> {
    let hosting = admin_operations::hosting(ctx, vec![station]).await?;
    hosting
        .stations
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::invalid("station introuvable").into())
}

/// Le texte d'une operation refusee maintenant (409) ; le reste est une demande incorrecte ou une panne.
fn conflict(error: &ApiError) -> Option<String> {
    match error {
        ApiError::Core(CoreError::InvalidOperation(text) | CoreError::Db(DbError::InvalidOperation(text))) => Some(text.clone()),
        _ => None,
    }
}

async fn create(mut ctx: Ctx) -> Reply {
    let request: StationCreateRequest = ctx.json(DEFAULT_LIMIT).await?;
    let user = ctx.user()?.user_name();
    let created = ctx
        .station_admin
        .create(&request.code, request.name.as_deref(), request.time_zone.as_deref(), false)
        .await;
    let created = match created {
        Ok((created, _)) => created,
        Err(error) => {
            let details = format!("{} : {error}", request.code);
            ctx.audit.refused(user, "station.create", None, Some(&details), ctx.remote()).await;
            return Err(error.into());
        }
    };
    let details = format!("{} « {} » ({}) par l'API", created.code, created.name, created.time_zone);
    ctx.audit
        .log(user, "station.create", Some(created.id), Some(&details), ctx.remote())
        .await;
    // Plusieurs stations : la creation reveille le gestionnaire, la station demarre a chaud.
    ctx.context.hosting.refresh();
    Ok(json_reply(StatusCode::CREATED, &one(&ctx, created).await?))
}

/// La station de l'adresse vue de l'administration, active ou non ; 404 sinon.
async fn info(ctx: &Ctx) -> Result<StationInfo, Failure> {
    let code = ctx.route_value("code");
    let found = ctx.station_admin.get(code).await?;
    found.ok_or_else(|| error(StatusCode::NOT_FOUND, "station inconnue", Some(code)).into())
}

async fn update(mut ctx: Ctx) -> Reply {
    let request: StationUpdateRequest = ctx.json(DEFAULT_LIMIT).await?;
    // Renommer et arreter sont deux droits : chaque champ envoye demande le sien.
    if request.name.is_some() || request.time_zone.is_some() {
        need(&ctx, perm::STATIONS_MODIFIER).await?;
    }
    if request.is_enabled.is_some() {
        need(&ctx, perm::STATIONS_ACTIVER).await?;
    }
    let before = info(&ctx).await?;
    let patch = StationPatch {
        name: request.name.as_deref(),
        time_zone: request.time_zone.as_deref(),
        is_enabled: request.is_enabled,
    };
    let after = ctx.station_admin.patch(&before.code, &patch).await?;
    let details = format!(
        "{} : {} par l'API",
        after.code,
        admin_operations::station_changes_text(&before, &after)
    );
    ctx.audit
        .log(
            ctx.user()?.user_name(),
            "station.update",
            Some(after.id),
            Some(&details),
            ctx.remote(),
        )
        .await;
    ctx.context.hosting.refresh();
    Ok(ok(&one(&ctx, after).await?))
}

async fn retry(ctx: Ctx) -> Reply {
    let station = info(&ctx).await?;
    let user = ctx.user()?.user_name();
    let status = match ctx.context.hosting.retry(&station.code).await {
        Ok(status) => status,
        Err(failure) => {
            let Some(text) = conflict(&failure) else {
                return Err(failure.into());
            };
            ctx.audit
                .refused(user, "station.retry", Some(station.id), Some(&text), ctx.remote())
                .await;
            return Ok(error(StatusCode::CONFLICT, "nouvel essai refusé", Some(&text)));
        }
    };
    let details = format!("{} : {}", station.code, state_text(&status.state, status.reason.as_deref()));
    let started = status.state != station_hosting_states::ERROR;
    ctx.audit
        .write(user, "station.retry", Some(station.id), Some(&details), ctx.remote(), started)
        .await;
    Ok(ok(&one(&ctx, station).await?))
}

/// Confirmation obligatoire (`?confirm=CODE`, comme la saisie du code dans l'administration web) ; la station s'arrete d'abord.
async fn delete(ctx: Ctx) -> Reply {
    let station = info(&ctx).await?;
    if ctx.query.first("confirm").map(str::trim) != Some(&station.code) {
        let detail = format!(
            "ajoutez ?confirm={} (le code exact de la station) : la suppression efface toutes ses données en base",
            station.code
        );
        return Ok(error(StatusCode::BAD_REQUEST, "confirmation requise", Some(&detail)));
    }
    let user = ctx.user()?.user_name();
    let done = match ctx.context.hosting.suspend(&station.code).await {
        Err(failure) => Err(failure),
        Ok(suspension) => {
            let deleted = ctx.station_admin.delete(&station.code).await;
            suspension.release().await;
            deleted.map_err(ApiError::from)
        }
    };
    if let Err(failure) = done {
        let Some(text) = conflict(&failure) else {
            return Err(failure.into());
        };
        let details = format!("{} : {text}", station.code);
        ctx.audit
            .refused(user, "station.delete", Some(station.id), Some(&details), ctx.remote())
            .await;
        return Ok(error(StatusCode::CONFLICT, "suppression refusée", Some(&text)));
    }
    let details = format!(
        "{} « {} » ({} élément(s) en médiathèque) par l'API",
        station.code, station.name, station.media_count
    );
    ctx.audit.log(user, "station.delete", None, Some(&details), ctx.remote()).await;
    Ok(ok(&true))
}
