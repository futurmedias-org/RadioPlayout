//! Piges : les heures enregistrees par le logger d'antenne. Liste, ecoute et telechargement avec plages HTTP, retention et qualite.

use std::sync::Arc;

use axum::http::StatusCode;
use chrono::{Days, NaiveDate};
use radio_contracts::{AircheckSettingsUpdateDto, DateTime, aircheck_conventions, perm};
use radio_server_data::Station;
use radio_server_encoders::AircheckCatalog;

use super::{day, flag, hosted, id, need, station};
use crate::admin_operations::{self, blocking};
use crate::hosting::StationRuntime;
use crate::http::body::DEFAULT_LIMIT;
use crate::http::files::{FileReply, Source, serve};
use crate::http::url::optional;
use crate::http::{Ctx, Failure, Reply, Response, Routes, error, ok};
use crate::security::RouteDecision;

pub(super) fn map(routes: &mut Routes) {
    let see = RouteDecision::OnStation(&[perm::PIGES_VOIR]);
    routes.get("/api/stations/{code}/airchecks", see, list);
    routes.get("/api/stations/{code}/airchecks/settings", see, async |ctx: Ctx| {
        let (_, runtime, catalog) = catalog(&ctx).await?;
        Ok(ok(&admin_operations::aircheck_settings(&runtime, &catalog, &ctx.settings).await?))
    });
    routes
        .put(
            "/api/stations/{code}/airchecks/settings",
            RouteDecision::OnStation(&[perm::PIGES_REGLER]),
            update_settings,
        )
        .run_to_end();
    routes.get(
        "/api/stations/{code}/airchecks/{date}/{hour:int}",
        RouteDecision::OnStation(&[perm::PIGES_ECOUTER, perm::PIGES_TELECHARGER]),
        read,
    );
}

async fn catalog(ctx: &Ctx) -> Result<(Station, Arc<StationRuntime>, Arc<AircheckCatalog>), Failure> {
    let st = station(ctx).await?;
    catalog_of(ctx, st)
}

fn catalog_of(ctx: &Ctx, st: Station) -> Result<(Station, Arc<StationRuntime>, Arc<AircheckCatalog>), Failure> {
    let runtime = hosted(ctx, &st)?;
    match runtime.airchecks.clone() {
        Some(catalog) => Ok((st, runtime, catalog)),
        None => Err(error(
            StatusCode::NOT_FOUND,
            "piges indisponibles",
            Some("aucun dossier de logger d'antenne n'est configuré sur ce serveur"),
        )
        .into()),
    }
}

async fn list(ctx: Ctx) -> Reply {
    let from = optional(ctx.query.first("from"), day)?;
    let to = optional(ctx.query.first("to"), day)?;
    let (_, _, catalog) = catalog(&ctx).await?;
    let to = to.unwrap_or_else(|| catalog.local_date(DateTime::utc_now()));
    let from = from
        .or_else(|| to.checked_sub_days(Days::new(aircheck_conventions::MAX_RETENTION_DAYS as u64)))
        .unwrap_or(to);
    if from > to {
        return Ok(error(StatusCode::BAD_REQUEST, "période invalide", Some("from doit précéder to")));
    }
    Ok(ok(&blocking(move || catalog.list(from, to)).await?.map_err(io)?))
}

fn io(error: std::io::Error) -> Failure {
    radio_server_core::CoreError::Io(error).into()
}

async fn update_settings(mut ctx: Ctx) -> Reply {
    let body: AircheckSettingsUpdateDto = ctx.json(DEFAULT_LIMIT).await?;
    let (st, runtime, catalog) = catalog(&ctx).await?;
    // bitrate_kbps absent : client anterieur, ou qualite laissee telle quelle.
    let (settings, changes) =
        admin_operations::update_aircheck_settings(&runtime, &catalog, &ctx.settings, body.retention_days, body.bitrate_kbps).await?;
    ctx.audit
        .log(
            ctx.user()?.user_name(),
            "airchecks.settings",
            Some(st.id),
            Some(&changes),
            ctx.remote(),
        )
        .await;
    Ok(ok(&settings))
}

/// Ecouter et telecharger sont deux droits (contrat 1.21) : `?ecoute=true` lit la pige sans en faire un fichier. Memes octets : le droit decide du geste offert et de
/// ce qui est journalise.
async fn read(ctx: Ctx) -> Reply {
    let date = day(ctx.route_value("date")).ok_or_else(super::bad_request)?;
    let hour: i32 = id(&ctx, "hour")?;
    let listening = flag(&ctx, "ecoute")? == Some(true);
    let st = station(&ctx).await?;
    need(&ctx, if listening { perm::PIGES_ECOUTER } else { perm::PIGES_TELECHARGER }).await?;
    let (st, runtime, catalog) = catalog_of(&ctx, st)?;
    let is_repeated = hour == aircheck_conventions::REPEATED_HOUR && catalog.repeated_hour(date).is_some();
    if !(0..=23).contains(&hour) && !is_repeated {
        return Ok(error(StatusCode::BAD_REQUEST, "heure invalide", Some("entre 0 et 23")));
    }
    let shown = date.format("%d/%m/%Y");
    let label = catalog.hour_label(date, hour);
    let path = catalog.path_for(date, hour);
    if catalog.is_current(&path) {
        let detail = format!("l'heure {label} du {shown} est encore à l'antenne : elle sera disponible à la prochaine heure ronde");
        return Ok(error(StatusCode::CONFLICT, "pige en cours d'enregistrement", Some(&detail)));
    }
    let name = catalog.download_name(date, hour);
    let mut file = FileReply {
        source: Source::Disk(path.clone()),
        length: 0,
        content_type: catalog.content_type(),
        // Ecoute : pas de nom de fichier, le navigateur ou le lecteur joue au lieu d'enregistrer.
        download_name: (!listening).then_some(name.as_str()),
        last_modified: None,
        etag: None,
    };
    if let Some(found) = tokio::fs::metadata(&path).await.ok().filter(|m| m.is_file()) {
        file.length = found.len();
        file.last_modified = found.modified().ok().map(|at| chrono::DateTime::<chrono::Utc>::from(at).into());
    } else {
        // Heure seulement sur le stockage S3 (ADR-0057) : le serveur relaie le flux, le poste ne parle jamais au bucket. Memes plages, meme nom, meme reponse.
        let archive = ctx.context.aircheck_archive.as_ref();
        let Some(archive) = archive.filter(|_| catalog.remote_only_size(date, hour).is_some()) else {
            return Ok(not_found(date, &label));
        };
        match archive.open_remote(runtime.station_code(), date, hour).await {
            Ok(Some(remote)) => {
                file.length = u64::try_from(remote.size_bytes).unwrap_or(0);
                file.last_modified = remote.last_write_utc;
                file.source = Source::Remote(remote);
            }
            Ok(None) => return Ok(not_found(date, &label)),
            Err(failure) => {
                let detail = format!("l'heure {label} du {shown} est sur le stockage S3, qui ne répond pas : {failure}");
                return Ok(error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "stockage des piges injoignable",
                    Some(&detail),
                ));
            }
        }
    }
    // Une reprise ou un lecteur qui se deplace enchainent des demandes partielles : seul le debut est audite.
    let first = ctx
        .header("range")
        .is_none_or(|r| r.get(..8).is_some_and(|start| start.eq_ignore_ascii_case("bytes=0-")));
    if first {
        let action = if listening { "airchecks.listen" } else { "airchecks.download" };
        let details = format!("{name} ({} Mo)", file.length / (1024 * 1024));
        ctx.audit
            .log(ctx.user()?.user_name(), action, Some(st.id), Some(&details), ctx.remote())
            .await;
    }
    serve(&ctx, file, false).await
}

fn not_found(date: NaiveDate, label: &str) -> Response {
    let detail = format!("aucun enregistrement pour le {} à {label}", date.format("%d/%m/%Y"));
    error(StatusCode::NOT_FOUND, "pige introuvable", Some(&detail))
}
