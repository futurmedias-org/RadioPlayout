//! Traitement Stereo Tool integre (ADR-0041) : etat, bypass, presets, licence, et le mandataire de son interface web.
//!
//! La cle de licence ne s'ecrit que dans un sens : ni dans une reponse, ni dans l'audit, ni dans le journal (seulement sa fin).

use std::sync::Arc;

use axum::http::StatusCode;
use axum::http::header::{ACCEPT_RANGES, CONTENT_LENGTH, RANGE};
use futures_util::TryStreamExt;
use radio_contracts::{ProcessingState, StereoToolBypassRequest, StereoToolLicenceRequest, StereoToolStatusDto, perm};
use radio_server_core::CoreError;
use radio_server_core::encoders::{StereoToolService, StereoToolStore, safe_name};
use radio_server_data::Station;
use tokio_util::io::StreamReader;

use super::media::refused;
use super::{bad_request, hosted, number, station};
use crate::admin_operations::{bypass_audit_text, licence_audit_text, sts_audit_text};
use crate::http::body::DEFAULT_LIMIT;
use crate::http::files::{FileReply, Source, serve};
use crate::http::{Ctx, Failure, Reply, Response, Routes, empty, error, ok};
use crate::security::RouteDecision;
use crate::stereo_tool_ui_proxy::StereoToolUiProxy;

pub(super) fn map(routes: &mut Routes) {
    let set_up = RouteDecision::OnStation(&[perm::TRAITEMENT_REGLER]);
    let licence = RouteDecision::OnStation(&[perm::TRAITEMENT_LICENCE]);
    routes.get(
        "/api/stations/{code}/stereotool",
        RouteDecision::OnStation(&[perm::TRAITEMENT_VOIR]),
        async |ctx: Ctx| {
            let st = station(&ctx).await?;
            let runtime = hosted(&ctx, &st)?;
            Ok(ok(&runtime.stereo_tool.as_ref().map_or_else(no_stereo_tool, |t| t.status())))
        },
    );
    routes
        .post(
            "/api/stations/{code}/stereotool/bypass",
            RouteDecision::OnStation(&[perm::TRAITEMENT_BYPASS]),
            async |mut ctx: Ctx| {
                let req: StereoToolBypassRequest = ctx.json(DEFAULT_LIMIT).await?;
                let (st, tool) = tool(&ctx).await?;
                tool.set_bypass(req.bypass).await?;
                log(&ctx, "stereotool.bypass", &st, bypass_audit_text(req.bypass), true).await?;
                Ok(ok(&tool.status()))
            },
        )
        .run_to_end();
    routes.get("/api/stations/{code}/stereotool/sts", set_up, download);
    routes.get("/api/stations/{code}/stereotool/sts/history", set_up, async |ctx: Ctx| {
        let (_, tool) = tool(&ctx).await?;
        Ok(ok(&on_disk(&tool, |store| store.history()).await?))
    });
    routes.post("/api/stations/{code}/stereotool/sts", set_up, upload).run_to_end();
    routes
        .post("/api/stations/{code}/stereotool/sts/activate", set_up, async |ctx: Ctx| {
            let file = ctx.query.first("file").ok_or_else(bad_request)?;
            let (st, tool) = tool(&ctx).await?;
            let done = tool.activate_sts(file).await;
            if done.is_ok() || refused(&done) {
                log(&ctx, "stereotool.sts.activate", &st, file, done.is_ok()).await?;
            }
            Ok(ok(&done?))
        })
        .run_to_end();
    routes
        .put("/api/stations/{code}/stereotool/licence", licence, set_licence)
        .run_to_end();
    routes
        .delete("/api/stations/{code}/stereotool/licence", licence, async |ctx: Ctx| {
            let (st, tool) = tool(&ctx).await?;
            let removed = tool.clear_licence().await?;
            let done = if removed { "licence retirée" } else { "aucune licence à retirer" };
            log(&ctx, "stereotool.licence", &st, done, true).await?;
            Ok(ok(&tool.status()))
        })
        .run_to_end();
    routes.post("/api/stations/{code}/stereotool/ui-ticket", set_up, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        let runtime = hosted(&ctx, &st)?;
        if runtime.stereo_tool.is_none() && runtime.stereo_tool_ui_port.is_none() {
            return Ok(no_processing());
        }
        let user = ctx.user()?;
        Ok(ok(&ctx.stereo_tool_ui.issue_ticket(user.user_name(), &st.code, user.user_id())))
    });
    // Hors des routes a jeton (le navigateur integre n'en a pas) : ticket, puis cookie.
    routes.any(
        "/api/stations/{code}/ui/stereotool/{**path}",
        RouteDecision::OwnCredential(
            "ticket à usage unique puis cookie de session propre à ce mandataire, droit relu à chaque requête",
            &[perm::TRAITEMENT_REGLER],
        ),
        web_ui,
    );
}

fn no_stereo_tool() -> StereoToolStatusDto {
    StereoToolStatusDto {
        state: ProcessingState::Off,
        state_label: "DÉSACTIVÉ".into(),
        detail: "Traitement intégré indisponible sur ce serveur (encodeurs désactivés).".into(),
        licence_text: StereoToolStore::licence_text(false, None),
        ..Default::default()
    }
}

fn no_processing() -> Response {
    error(
        StatusCode::CONFLICT,
        "traitement intégré indisponible",
        Some("ce serveur tourne sans encodeurs (--no-encoders) : rien à traiter"),
    )
}

/// La station et son traitement ; 409 quand ce serveur tourne sans encodeurs.
async fn tool(ctx: &Ctx) -> Result<(Station, Arc<StereoToolService>), Failure> {
    let st = station(ctx).await?;
    let runtime = hosted(ctx, &st)?;
    let tool = runtime.stereo_tool.clone().ok_or_else(no_processing)?;
    Ok((st, tool))
}

async fn log(ctx: &Ctx, action: &str, st: &Station, details: &str, success: bool) -> Result<(), Failure> {
    let user = ctx.user()?.user_name();
    ctx.audit
        .write(user, action, Some(st.id), Some(details), ctx.remote(), success)
        .await;
    Ok(())
}

/// Lecture des presets gardes, hors des fils du serveur.
async fn on_disk<T: Send + 'static>(
    tool: &Arc<StereoToolService>,
    read: impl FnOnce(&StereoToolStore) -> T + Send + 'static,
) -> Result<T, Failure> {
    let tool = Arc::clone(tool);
    let read = tokio::task::spawn_blocking(move || read(tool.store())).await;
    Ok(read.map_err(|e| CoreError::Io(std::io::Error::other(e)))?)
}

async fn download(mut ctx: Ctx) -> Reply {
    let (st, tool) = tool(&ctx).await?;
    let found = on_disk(&tool, |store| {
        let sts = store.active()?;
        let path = store.sts_directory().join(&sts.file_name);
        let file = std::fs::metadata(&path).ok().filter(|f| f.is_file())?;
        Some((sts, path, file))
    });
    let Some((sts, path, file)) = found.await? else {
        return Ok(error(
            StatusCode::NOT_FOUND,
            "aucun preset",
            Some("aucun fichier STS n'a encore été envoyé au serveur"),
        ));
    };
    let details = format!("{} ({} octets)", sts.name, sts.size_bytes);
    log(&ctx, "stereotool.sts.download", &st, &details, true).await?;
    let written = file.modified().map(|at| chrono::DateTime::<chrono::Utc>::from(at).into()).ok();
    // Un petit fichier, toujours envoye en entier.
    ctx.parts.headers.remove(RANGE);
    let reply = FileReply {
        source: Source::Disk(path),
        length: file.len(),
        content_type: "application/octet-stream",
        download_name: Some(&sts.name),
        last_modified: written,
        etag: None,
    };
    let mut response = serve(&ctx, reply, false).await?;
    response.headers_mut().remove(ACCEPT_RANGES);
    Ok(response)
}

async fn upload(mut ctx: Ctx) -> Reply {
    let length: Option<i64> = number(&ctx, "length")?;
    let (st, tool) = tool(&ctx).await?;
    let name = safe_name(ctx.query.first("fileName"));
    let length = length.or_else(|| ctx.header(CONTENT_LENGTH.as_str())?.parse().ok());
    let body = StreamReader::new(ctx.take_body().into_data_stream().map_err(std::io::Error::other));
    let user = ctx.user()?.user_name();
    match tool.upload_sts(body, &name, length, Some(user)).await {
        Ok(result) => {
            log(&ctx, "stereotool.sts.upload", &st, &sts_audit_text(&result), true).await?;
            Ok(ok(&result))
        }
        Err(CoreError::Argument(reason)) => {
            log(&ctx, "stereotool.sts.upload", &st, &format!("{name} : {reason}"), false).await?;
            Ok(error(StatusCode::BAD_REQUEST, "preset refusé", Some(&reason)))
        }
        Err(other) => Err(other.into()),
    }
}

async fn set_licence(mut ctx: Ctx) -> Reply {
    let req: StereoToolLicenceRequest = ctx.json(DEFAULT_LIMIT).await?;
    let (st, tool) = tool(&ctx).await?;
    if let Some(invalid) = StereoToolStore::licence_error(Some(&req.key)) {
        log(&ctx, "stereotool.licence", &st, "clé refusée (forme)", false).await?;
        return Ok(error(StatusCode::BAD_REQUEST, "clé refusée", Some(invalid)));
    }
    tool.set_licence(&req.key).await?;
    log(&ctx, "stereotool.licence", &st, &licence_audit_text(&req.key), true).await?;
    Ok(ok(&tool.status()))
}

/// Le droit est relu a chaque requete : la fenetre deja ouverte se ferme quand il est retire.
async fn web_ui(ctx: Ctx) -> Reply {
    let code = ctx.route_value("code").to_owned();
    let Some(runtime) = ctx.context.hosting.get(&code) else {
        return Ok(empty(StatusCode::NOT_FOUND));
    };
    let state = match &runtime.stereo_tool {
        Some(tool) => format!("traitement : {}", tool.status().state_label),
        None => "traitement intégré indisponible".to_owned(),
    };
    StereoToolUiProxy::handle(ctx, &code, runtime.station_id(), runtime.ui_port(), &state).await
}
