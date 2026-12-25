//! Les routes de l'API (`Endpoints.Map` du C#), un module par domaine. Chaque route dit sa decision d'acces en se declarant.
//!
//! Une route de station lit d'abord ses parametres et son corps (400), puis la station (`station`, 404), puis, pour l'antenne, son moteur dans ce processus
//! (`hosted`, 404 `station_not_hosted`) : l'ordre des refus du C#. Ce qui ecrit va au bout meme si le poste raccroche (`run_to_end`).

mod air;
mod air_audit;
mod air_commands;
mod airchecks;
mod auth;
mod broadcast;
mod cartwall;
mod hosting;
mod log;
mod media;
mod programming;
mod public;
mod reports;
mod stations;
mod stereo_tool;
mod updates;
mod users;
mod voice;
mod ws;

use std::sync::Arc;

use axum::http::StatusCode;
use chrono::NaiveDate;
use radio_contracts::{ApiErrorDto, DateTime, api_error_codes, station_hosting_states as states, text};
use radio_server_data::{Station, params};

use crate::hosting::StationRuntime;
use crate::http::url::{date, optional};
use crate::http::{Ctx, Failure, Response, Routes, empty, error, json_reply};
use crate::security::permission_refusal;

pub use stations::{stations_for, stream_urls};
pub(crate) use updates::UpdatesFeed;

pub(crate) fn map(routes: &mut Routes) {
    public::map(routes);
    auth::map(routes);
    stations::map(routes);
    hosting::map(routes);
    air::map(routes);
    airchecks::map(routes);
    media::map(routes);
    cartwall::map(routes);
    log::map(routes);
    programming::map(routes);
    broadcast::map(routes);
    stereo_tool::map(routes);
    voice::map(routes);
    reports::map(routes);
    users::map(routes);
    ws::map(routes);
}

/// La station de l'adresse, telle qu'elle est ecrite dans la base ; 404 sinon. Le droit est deja verifie par la decision de la route.
async fn station(ctx: &Ctx) -> Result<Station, Failure> {
    let code = ctx.route_value("code");
    let found = ctx
        .context
        .db
        .context()
        .query::<Station>()
        .filter("`Code` = ?", params![code])
        .first()
        .await?;
    found.ok_or_else(|| error(StatusCode::NOT_FOUND, "station inconnue", Some(code)).into())
}

/// Le moteur de la station dans ce processus (ADR-0049) ; 404 `station_not_hosted` sinon, avec l'etat et la raison.
fn hosted(ctx: &Ctx, station: &Station) -> Result<Arc<StationRuntime>, Failure> {
    let code = ctx.route_value("code");
    match ctx.context.hosting.get(code) {
        Some(runtime) => Ok(runtime),
        None => Err(not_hosted(ctx, code, station.is_enabled).into()),
    }
}

fn not_hosted(ctx: &Ctx, code: &str, is_enabled: bool) -> Response {
    let hosting = &ctx.context.hosting;
    let detail = match hosting.single_station() {
        Some(single) => format!("ce processus tient {single}, pas {code}"),
        None => {
            let status = hosting.describe(code, is_enabled);
            format!("{code} : {}", state_text(&status.state, status.reason.as_deref()))
        }
    };
    json_reply(
        StatusCode::NOT_FOUND,
        &ApiErrorDto {
            error: "station non tenue par ce serveur".into(),
            detail: Some(detail),
            code: Some(api_error_codes::STATION_NOT_HOSTED.into()),
            ..Default::default()
        },
    )
}

/// Etat d'hebergement en clair, et sa raison : « en erreur — base injoignable ».
fn state_text(state: &str, reason: Option<&str>) -> String {
    let label = match state {
        states::ON_AIR => "à l'antenne",
        states::STARTING => "démarrage en cours",
        states::STOPPING => "arrêt en cours",
        states::PENDING => "en attente",
        states::ERROR => "en erreur",
        _ => "arrêtée",
    };
    match reason {
        None => label.to_owned(),
        Some(reason) => format!("{label} — {reason}"),
    }
}

/// Un droit que le gestionnaire verifie lui-meme sur sa station ; 403 sinon.
async fn need(ctx: &Ctx, permission: &str) -> Result<(), Failure> {
    let code = ctx.route_value("code");
    match ctx.access.is_allowed(ctx.user()?, permission, Some(code)).await? {
        true => Ok(()),
        false => Err(permission_refusal(permission, Some(code)).into()),
    }
}

fn bad_request() -> Failure {
    empty(StatusCode::BAD_REQUEST).into()
}

/// Parametre de l'adresse, facultatif ; 400 s'il est illisible.
fn number<T: std::str::FromStr>(ctx: &Ctx, name: &str) -> Result<Option<T>, Failure> {
    optional(ctx.query.first(name), |v| v.trim().parse().ok())
}

fn flag(ctx: &Ctx, name: &str) -> Result<Option<bool>, Failure> {
    optional(ctx.query.first(name), |v| match v.trim() {
        v if v.eq_ignore_ascii_case("true") => Some(true),
        v if v.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    })
}

fn optional_date(ctx: &Ctx, name: &str) -> Result<Option<DateTime>, Failure> {
    optional(ctx.query.first(name), date)
}

/// Instant obligatoire de l'adresse ; sans fuseau, il est en UTC.
fn instant(ctx: &Ctx, name: &str) -> Result<DateTime, Failure> {
    optional_date(ctx, name)?.ok_or_else(bad_request)
}

/// Heure de la route (`{hour}`).
fn hour(ctx: &Ctx) -> Result<DateTime, Failure> {
    date(ctx.route_value("hour")).ok_or_else(bad_request)
}

/// Numero de la route : la table des routes a deja verifie sa forme.
fn id<T: std::str::FromStr>(ctx: &Ctx, name: &str) -> Result<T, Failure> {
    ctx.route_value(name).parse().map_err(|_| bad_request())
}

fn day(value: &str) -> Option<NaiveDate> {
    let value = value.trim();
    ["%Y-%m-%d", "%m/%d/%Y"]
        .iter()
        .find_map(|format| NaiveDate::parse_from_str(value, format).ok())
}

/// `:u` du C# : « 2026-12-25 08:00:00Z ».
fn stamp(at: DateTime) -> String {
    at.naive().format("%Y-%m-%d %H:%M:%SZ").to_string()
}

/// Corps de texte, comme le lit un `StreamReader` : UTF-8, marque d'ordre des octets retiree.
async fn body_text(ctx: &mut Ctx) -> Result<String, Failure> {
    let bytes = ctx.bytes(crate::http::body::DEFAULT_LIMIT).await?;
    let content = String::from_utf8_lossy(&bytes);
    Ok(content.strip_prefix('\u{feff}').unwrap_or(&content).to_owned())
}

/// Valeur d'une enumeration dans l'adresse ; illisible : comme absente.
fn known<T>(value: Option<&str>, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
    value.map(str::trim).filter(|v| !text::is_blank(Some(v))).and_then(parse)
}
