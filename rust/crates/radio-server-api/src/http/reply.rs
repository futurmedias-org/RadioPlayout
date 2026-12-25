//! Reponses : JSON du contrat, textes courts, et le passage d'une erreur du metier a son code HTTP.

use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, LOCATION};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use radio_contracts::{ApiErrorDto, json};
use radio_server_core::CoreError;
use radio_server_data::DbError;
use serde::Serialize;

use crate::error::ApiError;

pub type Response = axum::http::Response<Body>;

/// Ce que rend un gestionnaire. `?` y convertit les erreurs du metier (voir [`Failure`]).
pub type Reply = Result<Response, Failure>;

/// Ce qui arrete un gestionnaire : une reponse toute faite, ou une erreur du metier que [`error_response`] traduit.
pub enum Failure {
    Reply(Box<Response>),
    Error(ApiError),
}

impl<E: Into<ApiError>> From<E> for Failure {
    fn from(error: E) -> Self {
        Failure::Error(error.into())
    }
}

impl From<Response> for Failure {
    fn from(response: Response) -> Self {
        Failure::Reply(Box::new(response))
    }
}

/// Reponse JSON (`Results.Json`), avec les options du serveur C#.
pub fn json_reply<T: Serialize + ?Sized>(status: StatusCode, value: &T) -> Response {
    match json::HTTP.to_vec(value) {
        Ok(body) => with_type(status, "application/json; charset=utf-8", body),
        Err(error) => {
            tracing::error!("Reponse impossible a ecrire en JSON : {error}");
            empty(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// `Results.Ok`.
pub fn ok<T: Serialize + ?Sized>(value: &T) -> Response {
    json_reply(StatusCode::OK, value)
}

/// `Results.Text`.
pub fn text_reply(status: StatusCode, text: impl Into<Body>) -> Response {
    with_type(status, "text/plain; charset=utf-8", text)
}

pub fn html_reply(status: StatusCode, html: String) -> Response {
    with_type(status, "text/html; charset=utf-8", html)
}

pub fn with_type(status: StatusCode, content_type: &'static str, body: impl Into<Body>) -> Response {
    let mut response = Response::new(body.into());
    *response.status_mut() = status;
    set_static(&mut response, CONTENT_TYPE, content_type);
    response
}

/// Pose un en-tete constant.
pub fn set_static(response: &mut Response, name: HeaderName, value: &'static str) {
    response.headers_mut().insert(name, HeaderValue::from_static(value));
}

/// Un code, sans corps.
pub fn empty(status: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}

/// 302. `location` est une adresse deja ecrite en ASCII ; une adresse impossible a ecrire dans un en-tete donne une panne, jamais un en-tete coupe.
pub fn redirect(location: &str) -> Response {
    match HeaderValue::from_str(location) {
        Ok(location) => {
            let mut response = empty(StatusCode::FOUND);
            response.headers_mut().insert(LOCATION, location);
            response
        }
        Err(_) => empty(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// Erreur lisible par un poste et par un humain.
pub fn error(status: StatusCode, error: &str, detail: Option<&str>) -> Response {
    json_reply(
        status,
        &ApiErrorDto {
            error: error.into(),
            detail: detail.map(str::to_owned),
            ..Default::default()
        },
    )
}

/// Traduction d'une erreur du metier (`Try` du C#) : demande incorrecte 400, inconnu 404, impossible maintenant 409, sans droit 403. Une panne (base, disque)
/// va au journal et donne une 500 sans texte : son detail ne regarde pas le client.
pub fn error_response(failure: &ApiError) -> Response {
    use StatusCode as S;
    let detail = failure.to_string();
    let detail = Some(detail.as_str());
    match failure {
        ApiError::Core(CoreError::Argument(_)) => error(S::BAD_REQUEST, "requête invalide", detail),
        ApiError::Core(CoreError::Format(_)) => error(S::BAD_REQUEST, "format invalide", detail),
        ApiError::Core(CoreError::InvalidOperation(_)) => error(S::CONFLICT, "opération refusée", detail),
        ApiError::Core(CoreError::NotFound(_)) => error(S::NOT_FOUND, "introuvable", detail),
        ApiError::Core(CoreError::Db(DbError::InvalidOperation(_) | DbError::ReadOnly(_))) => {
            error(S::CONFLICT, "opération refusée", detail)
        }
        ApiError::Core(CoreError::Io(_) | CoreError::Db(_)) => {
            tracing::error!("Requete en echec : {failure}");
            empty(S::INTERNAL_SERVER_ERROR)
        }
        ApiError::Permission(permission) => crate::security::permission_refusal(permission, None),
        ApiError::Escalation(_) => error(S::FORBIDDEN, "droit refusé", detail),
        ApiError::Refused { title, .. } => error(S::BAD_REQUEST, title, detail),
        ApiError::TotpKeyUnavailable(_) => json_reply(
            S::SERVICE_UNAVAILABLE,
            &ApiErrorDto {
                error: "enrôlement impossible".into(),
                detail: Some(radio_contracts::totp_guide::KEY_UNAVAILABLE.into()),
                code: Some(radio_contracts::api_error_codes::TOTP_KEY_UNAVAILABLE.into()),
                ..Default::default()
            },
        ),
    }
}
