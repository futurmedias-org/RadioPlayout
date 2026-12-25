//! Version, sante et sondes : ouvertes a tous.

use axum::http::StatusCode;
use radio_contracts::{DateTime, HealthStatus, HealthTlsDto, ServerHealthDto, ServerInfoDto, contract_version};
use radio_server_data::Station;

use crate::hosting::StationHosting;
use crate::http::{Ctx, Reply, Routes, json_reply, ok, text_reply};
use crate::security::RouteDecision;

pub(super) fn map(routes: &mut Routes) {
    routes.get(
        "/api/version",
        RouteDecision::Public("version du serveur, avant toute connexion"),
        version,
    );
    routes.get(
        "/api/health",
        RouteDecision::Public("santé publique, bloc TLS pour que le poste bascule en https"),
        health,
    );
    routes.get("/healthz/live", RouteDecision::Public("sonde du kubelet"), live);
    routes.get("/healthz/ready", RouteDecision::Public("sonde du kubelet"), ready);
}

async fn version(ctx: Ctx) -> Reply {
    let stations = ctx
        .context
        .db
        .context()
        .query::<Station>()
        .filter("`IsEnabled` = ?", radio_server_data::params![true])
        .order_by("`Id`")
        .columns::<String>("`Code`")
        .await?;
    Ok(ok(&ServerInfoDto {
        version: ctx.context.server_version.clone(),
        contract: contract_version::full(),
        started_utc: ctx.context.started_utc,
        stations,
    }))
}

async fn health(ctx: Ctx) -> Reply {
    let hosting = &*ctx.context.hosting;
    let (status, _) = hosted_health(hosting);
    let stations = hosting.runtimes();
    let single = stations.first().filter(|_| hosting.mode() == "single");
    let dto = ServerHealthDto {
        status: status.name().unwrap_or_default().to_owned(),
        uptime_seconds: (DateTime::utc_now() - ctx.context.started_utc).num_seconds() as i32,
        station: single.map(|s| s.station_code().to_owned()),
        air_state: single.map(|s| s.service.state().to_string()),
        // Port et empreinte annonces en clair (ADR-0039) pour que le poste bascule en https et verifie ce qu'on lui presente.
        tls: ctx.tls.as_ref().map(|tls| HealthTlsDto {
            port: tls.port().into(),
            fingerprint_sha256: tls.fingerprint.clone(),
            self_signed: tls.self_signed,
        }),
        hosting_mode: Some(hosting.mode().to_owned()),
        hosted_stations: Some(stations.iter().map(|s| s.station_code().to_owned()).collect()),
    };
    Ok(json_reply(status_code(status), &dto))
}

fn status_code(status: HealthStatus) -> StatusCode {
    match status {
        HealthStatus::Failed => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::OK,
    }
}

/// 503 seulement si la sante est en panne, comme le watchdog systemd ; une base injoignable ou un encodeur coupe ne relancent jamais le pod.
async fn live(ctx: Ctx) -> Reply {
    let (status, failures) = hosted_health(&*ctx.context.hosting);
    let text = match status {
        HealthStatus::Failed => format!("failed: {}", failures.join(" ; ")),
        _ => "ok".to_owned(),
    };
    Ok(text_reply(status_code(status), text))
}

/// 503 pendant l'arret, pour que le Service n'envoie plus de postes vers un processus qui s'en va.
async fn ready(ctx: Ctx) -> Reply {
    Ok(if ctx.context.is_stopping() {
        text_reply(StatusCode::SERVICE_UNAVAILABLE, "stopping")
    } else {
        text_reply(StatusCode::OK, "ok")
    })
}

/// Sante du processus : en mode une station, celle de la station ; avec plusieurs stations (ADR-0049), en panne seulement si toutes celles a l'antenne le sont,
/// degradee des qu'une ne va pas.
fn hosted_health(hosting: &dyn StationHosting) -> (HealthStatus, Vec<String>) {
    let single = hosting.mode() == "single";
    let mut statuses = Vec::new();
    let mut failures = Vec::new();
    for station in hosting.runtimes().into_iter().take(if single { 1 } else { usize::MAX }) {
        let Some(health) = &station.health else { continue };
        let report = health.evaluate();
        statuses.push(report.status);
        let failed = report.checks.iter().filter(|c| c.status == HealthStatus::Failed);
        failures.extend(failed.map(|c| match single {
            true => format!("{} : {}", c.name, c.message),
            false => format!("{} {} : {}", station.station_code(), c.name, c.message),
        }));
    }
    let status = if single {
        statuses.first().copied().unwrap_or(HealthStatus::Ok)
    } else if !statuses.is_empty() && statuses.iter().all(|s| *s == HealthStatus::Failed) {
        HealthStatus::Failed
    } else if statuses.iter().any(|s| *s != HealthStatus::Ok) {
        HealthStatus::Degraded
    } else {
        HealthStatus::Ok
    };
    (status, failures)
}
