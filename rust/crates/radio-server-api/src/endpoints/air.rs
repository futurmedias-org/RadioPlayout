//! Antenne d'une station tenue par ce processus : etat, bail, commandes, sante.
//!
//! Un poste qui tient l'antenne n'est jamais coupe par un changement de droits (ADR-0059) : sans le droit, seul le detenteur du bail en cours passe, verifie par son
//! jeton, sur la base. Le battement note aussi qui tient l'antenne : ses lectures restent ouvertes.

use axum::http::StatusCode;
use radio_contracts::{
    AirCommandDto, AsRunDto, DateTime, EncoderStatusDto, HealthReportDto, HeartbeatRequest, IncidentDto, LevelsDto, SilenceStateDto,
    TriggerKind, json, perm,
};
use radio_server_core::CoreError;
use serde::Serialize;
use uuid::Uuid;

use super::{air_audit, air_commands, hosted, station};
use crate::http::body::DEFAULT_LIMIT;
use crate::http::{Ctx, Reply, Routes, empty, error, ok};
use crate::security::{RouteDecision, permission_refusal};

pub(super) fn map(routes: &mut Routes) {
    let see = RouteDecision::OnStation(&[perm::ANTENNE_VOIR]);
    let studio = RouteDecision::OnStation(&[perm::ANTENNE_STUDIO]);
    routes.get("/api/stations/{code}/state", see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(ok(&hosted(&ctx, &st)?.service.get_state()))
    });
    routes
        .post(
            "/api/stations/{code}/heartbeat",
            RouteDecision::InHandler(
                "antenne.studio, ou le bail d'antenne du poste : un poste à l'antenne n'est jamais coupé",
                &[perm::ANTENNE_STUDIO],
            ),
            heartbeat,
        )
        .run_to_end();
    routes
        .post(
            "/api/stations/{code}/control/request",
            RouteDecision::OnStation(&[perm::ANTENNE_STUDIO, perm::ANTENNE_FORCER]),
            request_control,
        )
        .run_to_end();
    routes
        .post(
            "/api/stations/{code}/control/release",
            RouteDecision::InHandler(
                "antenne.studio, ou le bail d'antenne du poste : rendre l'antenne reste toujours possible",
                &[perm::ANTENNE_STUDIO],
            ),
            release_control,
        )
        .run_to_end();
    routes
        .post("/api/stations/{code}/asrun", studio, async |mut ctx: Ctx| {
            let items: Vec<AsRunDto> = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            Ok(ok(&hosted(&ctx, &st)?.service.accept_as_run(&items).await?))
        })
        .run_to_end();
    routes
        .post("/api/stations/{code}/incidents", studio, async |mut ctx: Ctx| {
            let incident: IncidentDto = ctx.json(DEFAULT_LIMIT).await?;
            let st = station(&ctx).await?;
            let source = format!("client:{}", ctx.user()?.user_name());
            hosted(&ctx, &st)?.service.raise_incident(IncidentDto { source, ..incident });
            Ok(empty(StatusCode::NO_CONTENT))
        })
        .run_to_end();
    routes
        .post(
            "/api/stations/{code}/air/commands",
            RouteDecision::InHandler(
                "le droit dépend de la commande : Perm.ForAirCommand",
                &[perm::ANTENNE_PILOTER, perm::ANTENNE_PLAYLIST, perm::ANTENNE_HEURES],
            ),
            command,
        )
        .run_to_end();
    routes
        .post(
            "/api/stations/{code}/triggers/{kind}/{key}",
            RouteDecision::OnStation(&[perm::ANTENNE_DECLENCHER]),
            trigger,
        )
        .run_to_end();
    routes.get("/api/stations/{code}/health", see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        let runtime = hosted(&ctx, &st)?;
        let report = runtime.health.as_ref().map(|health| health.evaluate());
        Ok(ok(&report.unwrap_or_else(|| HealthReportDto {
            at_utc: DateTime::utc_now(),
            ..Default::default()
        })))
    });
    routes.get("/api/stations/{code}/encoders/status", see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        let runtime = hosted(&ctx, &st)?;
        let statuses: Vec<EncoderStatusDto> = runtime.encoders.as_ref().map(|e| e.statuses()).unwrap_or_default();
        Ok(ok(&statuses))
    });
    routes.get("/api/stations/{code}/silence", see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        let runtime = hosted(&ctx, &st)?;
        let state = runtime.silence.as_ref().map(|d| SilenceStateDto {
            is_silent: d.is_silent(),
            silent_since_utc: d.silent_since().map(|at| DateTime::from(chrono::DateTime::<chrono::Utc>::from(at))),
            level_dbfs: LevelsDto::clamp(d.level_dbfs()),
            threshold_dbfs: d.threshold_dbfs(),
            trigger_seconds: d.trigger().total_seconds() as i32,
            episodes: d.episodes(),
        });
        Ok(optional(state.as_ref()))
    });
    routes.get("/api/stations/{code}/logger", see, async |ctx: Ctx| {
        let st = station(&ctx).await?;
        Ok(optional(hosted(&ctx, &st)?.audio_logger_status().as_ref()))
    });
}

/// `Results.Ok(null)` : 200, sans corps.
fn optional<T: Serialize>(value: Option<&T>) -> crate::http::Response {
    match value {
        Some(value) => ok(value),
        None => empty(StatusCode::OK),
    }
}

async fn heartbeat(mut ctx: Ctx) -> Reply {
    let request: HeartbeatRequest = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let code = ctx.route_value("code");
    let user = ctx.user()?;
    let here = ctx.context.hosting.get(code);
    if !ctx.access.is_allowed(user, perm::ANTENNE_STUDIO, Some(code)).await? {
        let lease = request.lock_token.filter(|_| request.holds_air);
        let holder = match (&here, lease) {
            (Some(here), Some(lease)) => here.service.locks().is_held_by(st.id, &request.client_id, lease).await?,
            _ => false,
        };
        if !holder {
            return Ok(permission_refusal(perm::ANTENNE_STUDIO, Some(code)));
        }
    }
    let answer = hosted(&ctx, &st)?.service.heartbeat(&request).await?;
    if answer.lease_renewed {
        ctx.access.holders.note(code, user.user_name());
    }
    Ok(ok(&answer))
}

radio_contracts::record! {
    pub struct ControlRequest {
        pub client_id: String,
        pub client_name: String,
        pub force: bool,
    }
}

radio_contracts::record! {
    pub struct ControlRelease {
        pub client_id: String,
        pub token: Uuid,
    }
}

async fn request_control(mut ctx: Ctx) -> Reply {
    let request: ControlRequest = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let code = ctx.route_value("code");
    let user = ctx.user()?;
    let rights = ctx.access.for_principal(user).await?;
    if request.force && !rights.can(perm::ANTENNE_FORCER, Some(code)) {
        ctx.audit
            .refused(
                user.user_name(),
                "control.force",
                Some(st.id),
                Some(&request.client_name),
                ctx.remote(),
            )
            .await;
        return Ok(permission_refusal(perm::ANTENNE_FORCER, Some(code)));
    }
    if !request.force && !rights.can(perm::ANTENNE_STUDIO, Some(code)) {
        return Ok(permission_refusal(perm::ANTENNE_STUDIO, Some(code)));
    }
    let runtime = hosted(&ctx, &st)?;
    let result = runtime
        .service
        .request_client_control(&request.client_id, &request.client_name, request.force)
        .await?;
    if result.granted {
        ctx.access.holders.note(code, user.user_name());
    }
    let outcome = match result.granted {
        true => "accordé".to_owned(),
        false => format!("refusé : {}", result.message.as_deref().unwrap_or_default()),
    };
    let action = if request.force { "control.force" } else { "control.request" };
    let details = format!("{} ({}) : {outcome}", request.client_name, request.client_id);
    ctx.audit
        .write(user.user_name(), action, Some(st.id), Some(&details), ctx.remote(), result.granted)
        .await;
    Ok(ok(&result))
}

/// Rendre l'antenne reste toujours possible a qui la tient, droit retire ou non.
async fn release_control(mut ctx: Ctx) -> Reply {
    let request: ControlRelease = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let code = ctx.route_value("code");
    let user = ctx.user()?;
    if !ctx.access.is_allowed(user, perm::ANTENNE_STUDIO, Some(code)).await? {
        let holder = match ctx.context.hosting.get(code) {
            Some(here) => here.service.locks().is_held_by(st.id, &request.client_id, request.token).await?,
            None => false,
        };
        if !holder {
            return Ok(permission_refusal(perm::ANTENNE_STUDIO, Some(code)));
        }
    }
    let runtime = hosted(&ctx, &st)?;
    let released = runtime.service.release_client_control(&request.client_id, request.token).await?;
    if released {
        ctx.access.holders.forget(code);
    }
    ctx.audit
        .write(
            user.user_name(),
            "control.release",
            Some(st.id),
            Some(&request.client_id),
            ctx.remote(),
            released,
        )
        .await;
    Ok(ok(&released))
}

/// Les gestes toujours traces. PLAY NEXT et FADE acceptes ne le sont pas : trop frequents en ASSIST.
const AUDITED: &[&str] = &[
    "SetMode",
    "Remove",
    "Move",
    "Insert",
    "Stop",
    "StopEntry",
    "FadeEntry",
    "Resume",
    "PlayNow",
    "Recycle",
    "Pause",
    "Unpause",
    "ClearPlayed",
    "ClearPending",
    "LoadNextHour",
    "LoadHour",
    "RemoveHour",
    "SetOverlay",
    "ClearOverlay",
];

async fn command(mut ctx: Ctx) -> Reply {
    let mut cmd: AirCommandDto = ctx.json(DEFAULT_LIMIT).await?;
    let st = station(&ctx).await?;
    let code = ctx.route_value("code");
    let user = ctx.user()?;
    let action = format!("air.{}", cmd.kind);
    // Chaque commande a son droit : une commande refusee n'arrete rien, l'antenne continue.
    let needed = perm::for_air_command(&cmd.kind);
    if !ctx.access.for_principal(user).await?.can(needed, Some(code)) {
        let details = json::DEFAULT.to_string(&cmd).unwrap_or_default();
        ctx.audit
            .refused(user.user_name(), &action, Some(st.id), Some(&details), ctx.remote())
            .await;
        return Ok(permission_refusal(needed, Some(code)));
    }
    let runtime = hosted(&ctx, &st)?;
    if cmd.kind == "SetOverlay" {
        // Le fichier joue est celui de la voix en mediatheque de ce serveur, jamais un chemin envoye par le poste.
        let resolved = match &cmd.overlay {
            None => Err("voix manquante".to_owned()),
            Some(overlay) => match ctx.voice_tracks.resolve_overlay(st.id, overlay).await {
                Ok(overlay) => Ok(overlay),
                Err(CoreError::Argument(text)) => Err(text),
                Err(error) => return Err(error.into()),
            },
        };
        match resolved {
            Ok(overlay) => cmd.overlay = Some(overlay),
            Err(refusal) => return Ok(ok(&air_commands::answer(&runtime, Err(refusal)))),
        }
    }
    // Edition de la playlist : les lignes sont lues avant le geste, l'audit les nomme.
    let playlist = runtime.service.store().playlist();
    let before = air_audit::is_edit(&cmd.kind).then(|| playlist.snapshot());
    let result = air_commands::apply(&runtime, &cmd).await?;
    let kind = cmd.kind.as_str();
    let next_or_skip = matches!(kind, "MakeNext" | "SkipNext");
    let audited = AUDITED.contains(&kind)
        || (!result.accepted && (radio_automation::auto_transport_lock::is_transport(Some(kind)) || next_or_skip))
        // « Jouer ensuite » recale au bord d'un ecran.
        || (kind == "MakeNext" && result.message.is_some());
    if audited {
        let details = match &before {
            Some(before) => air_audit::describe(&cmd, before, &playlist.snapshot(), &result),
            None => json::DEFAULT.to_string(&cmd).unwrap_or_default(),
        };
        ctx.audit
            .write(
                user.user_name(),
                &action,
                Some(st.id),
                Some(&details),
                ctx.remote(),
                result.accepted,
            )
            .await;
    }
    Ok(ok(&result))
}

#[derive(Serialize)]
struct Triggered {
    lists: usize,
    executed: i32,
    errors: Vec<String>,
}

async fn trigger(ctx: Ctx) -> Reply {
    let st = station(&ctx).await?;
    let runtime = hosted(&ctx, &st)?;
    let kind = TriggerKind::parse(ctx.route_value("kind").trim())
        .filter(|k| matches!(k, TriggerKind::Rest | TriggerKind::Button | TriggerKind::Hotkey | TriggerKind::Gpio));
    let Some(kind) = kind else {
        return Ok(error(
            StatusCode::BAD_REQUEST,
            "déclencheur invalide",
            Some("Rest, Button, Hotkey ou Gpio"),
        ));
    };
    let Some(actions) = &runtime.actions else {
        return Ok(error(StatusCode::CONFLICT, "moteur d'actions inactif", None));
    };
    let key = ctx.route_value("key");
    let results = actions.trigger(kind, key).await;
    let details = format!("{key} -> {} liste(s)", results.len());
    ctx.audit
        .log(
            ctx.user()?.user_name(),
            &format!("trigger.{kind}"),
            Some(st.id),
            Some(&details),
            ctx.remote(),
        )
        .await;
    Ok(ok(&Triggered {
        lists: results.len(),
        executed: results.iter().map(|r| r.executed).sum(),
        errors: results.into_iter().flat_map(|r| r.errors).collect(),
    }))
}
