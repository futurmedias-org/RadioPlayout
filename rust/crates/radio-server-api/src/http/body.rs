//! Lecture d'un corps de requete, bornee en taille et en duree.

use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, StatusCode};
use http_body_util::BodyExt;
use serde::de::DeserializeOwned;

use super::reply::{Response, empty};
use radio_contracts::json;

/// Ce qu'un corps en memoire peut peser, sauf mention contraire.
pub const DEFAULT_LIMIT: usize = 30_000_000;
/// Connexion, codes, sessions : quelques centaines d'octets en vrai. Ces routes sont ouvertes a tous.
pub const AUTH_LIMIT: usize = 64 * 1024;

/// Un corps doit arriver a 240 octets par seconde au moins, passe un delai de grace (les seuils de Kestrel) : un client qui l'envoie au compte-gouttes ne garde
/// pas une requete ouverte.
const GRACE: Duration = Duration::from_secs(5);
const MIN_BYTES_PER_SECOND: u64 = 240;

/// Lit tout le corps. Erreurs : 413 au-dela de `limit`, 408 pour un envoi trop lent, 400 pour un envoi interrompu.
pub async fn read(headers: &HeaderMap, mut body: Body, limit: usize) -> Result<Bytes, Response> {
    let announced = headers.get(CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    if announced.is_some_and(|n| n > limit as u64) {
        return Err(empty(StatusCode::PAYLOAD_TOO_LARGE));
    }
    let started = Instant::now();
    let mut content = Vec::new();
    loop {
        let earned = Duration::from_secs(content.len() as u64 / MIN_BYTES_PER_SECOND);
        let left = (GRACE + earned).saturating_sub(started.elapsed());
        let Ok(frame) = tokio::time::timeout(left, body.frame()).await else {
            return Err(empty(StatusCode::REQUEST_TIMEOUT));
        };
        match frame {
            None => return Ok(content.into()),
            Some(Err(_)) => return Err(empty(StatusCode::BAD_REQUEST)),
            Some(Ok(frame)) => {
                let Ok(data) = frame.into_data() else { continue };
                if content.len() + data.len() > limit {
                    return Err(empty(StatusCode::PAYLOAD_TOO_LARGE));
                }
                content.extend_from_slice(&data);
            }
        }
    }
}

/// `HasJsonContentType` : application/json ou application/…+json.
fn is_json(headers: &HeaderMap) -> bool {
    let Some(value) = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let (kind, parameters) = value.split_once(';').unwrap_or((value, ""));
    let kind = kind.trim().to_ascii_lowercase();
    let json = kind == "application/json" || (kind.starts_with("application/") && kind.ends_with("+json"));
    // Le corps est lu en UTF-8 : un autre jeu de caracteres annonce serait mal lu.
    let charset = parameters.split(';').find_map(|p| {
        let (name, value) = p.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| value.trim().trim_matches('"').to_ascii_lowercase())
    });
    json && charset.is_none_or(|c| c == "utf-8" || c == "utf8")
}

/// Corps JSON facultatif : `None` sans corps, ou s'il vaut `null`. Erreurs : 403 pour un autre type, 415 sans type, 400 pour un JSON illisible.
pub async fn read_json<T: DeserializeOwned>(headers: &HeaderMap, body: Body, limit: usize) -> Result<Option<T>, Response> {
    // Un autre type : le C# ne trouve alors aucune route, et sa barriere refuse.
    if headers.contains_key(CONTENT_TYPE) && !is_json(headers) {
        return Err(super::pipeline::no_decision());
    }
    let content = read(headers, body, limit).await?;
    if content.is_empty() {
        return Ok(None);
    }
    if !is_json(headers) {
        return Err(empty(StatusCode::UNSUPPORTED_MEDIA_TYPE));
    }
    json::WEB.from_slice::<Option<T>>(&content).map_err(|error| {
        // La position seulement : le corps peut porter un mot de passe.
        tracing::debug!("Corps JSON illisible, ligne {} colonne {}", error.line(), error.column());
        empty(StatusCode::BAD_REQUEST)
    })
}
