//! Compression des reponses texte, pour les postes qui l'acceptent ; jamais l'audio (deja compresse, et les requetes Range doivent rester exactes) ni les pages.

use std::convert::Infallible;
use std::future::{Ready, ready};
use std::task::{Context, Poll};

use axum::body::Body;
use axum::http::header::{ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_RANGE, CONTENT_TYPE, VARY};
use axum::http::{Extensions, HeaderMap, HeaderValue, Request, StatusCode, Version};
use tower_http::compression::{Compression, CompressionLevel};
use tower_service::Service;

use super::reply::Response;

const TYPES: [&str; 7] = [
    "application/json",
    "application/problem+json",
    "text/plain",
    "text/csv",
    "application/xml",
    "text/css",
    "font/ttf",
];

/// Une reponse deja faite.
struct Done(Option<Response>);

impl Service<Request<()>> for Done {
    type Response = Response;
    type Error = Infallible;
    type Future = Ready<Result<Response, Infallible>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, _: Request<()>) -> Self::Future {
        ready(Ok(self.0.take().expect("une seule demande")))
    }
}

fn is_text(_: StatusCode, _: Version, headers: &HeaderMap, _: &Extensions) -> bool {
    let value = |name| headers.get(name).and_then(|v: &HeaderValue| v.to_str().ok()).unwrap_or_default();
    let kind = value(CONTENT_TYPE).split(';').next().unwrap_or_default().trim();
    TYPES.iter().any(|t| t.eq_ignore_ascii_case(kind))
        && !headers.contains_key(CONTENT_RANGE)
        && !value(CACHE_CONTROL).contains("no-transform")
}

/// `accepted` : l'en-tete Accept-Encoding de la requete ; sans lui, la reponse part telle quelle.
pub(super) async fn compress(accepted: Option<&HeaderValue>, response: Response) -> Response {
    let Some(accepted) = accepted.filter(|a| !a.is_empty()) else {
        return response;
    };
    let mut request = Request::new(());
    request.headers_mut().insert(ACCEPT_ENCODING, accepted.clone());
    let mut service = Compression::new(Done(Some(response)))
        .quality(CompressionLevel::Fastest)
        .compress_when(is_text);
    match service.call(request).await {
        Ok(mut response) => {
            if let Some(vary) = response.headers_mut().get_mut(VARY) {
                *vary = HeaderValue::from_static("Accept-Encoding");
            }
            response.map(Body::new)
        }
        Err(never) => match never {},
    }
}
