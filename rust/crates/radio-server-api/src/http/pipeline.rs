//! Le passage de chaque requete, dans l'ordre du C# : port de l'export Prometheus, port des sondes, mandataires de confiance, compression, contrat, en-tetes de l'administration web,
//! authentification, droits, gestionnaire.

use std::sync::Arc;

use axum::body::Body;
use axum::http::header::{ACCEPT_ENCODING, HOST, SET_COOKIE};
use axum::http::{HeaderMap, Request, StatusCode, Version};
use radio_contracts::{ApiErrorDto, contract_version, text};
use tokio::task::AbortHandle;

use super::Services;
use super::compression::compress;
use super::context::{Ctx, Origin};
use super::forwarded::TrustedProxies;
use super::listener::ListenerKind;
use super::reply::{Failure, Reply, Response, empty, error, error_response, json_reply};
use super::routing::{Found, Routes};
use super::url::{decode_path, is_host, starts_with_segments};
use crate::metrics::MetricsExporter;
use crate::security::{RouteDecision, authorize, bearer};
use crate::stereo_tool_ui_proxy::StereoToolUiProxy;
use crate::{admin, oidc};

pub struct Pipeline {
    pub services: Arc<Services>,
    pub routes: Routes,
    pub trusted: Option<TrustedProxies>,
    pub metrics: Option<Arc<MetricsExporter>>,
}

/// Arrete un gestionnaire dont la demande est abandonnee.
struct StopOnDrop(Option<AbortHandle>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = &self.0 {
            handle.abort();
        }
    }
}

impl Pipeline {
    pub async fn handle(&self, request: Request<Body>, mut origin: Origin, kind: ListenerKind) -> Response {
        let (parts, body) = request.into_parts();
        if (parts.version == Version::HTTP_11 && parts.headers.get_all(HOST).iter().count() != 1)
            || !parts.headers.get_all(HOST).iter().all(|host| is_host(host.as_bytes()))
            || !parts.uri.authority().is_none_or(|host| is_host(host.as_str().as_bytes()))
        {
            return empty(StatusCode::BAD_REQUEST);
        }
        let Some(path) = decode_path(parts.uri.path()) else {
            return empty(StatusCode::BAD_REQUEST);
        };
        // L'export Prometheus ne passe par rien d'autre, et n'existe que sur son port.
        if kind == ListenerKind::Metrics {
            return match &self.metrics {
                Some(metrics) => metrics.serve(&parts.method, &path).await,
                None => empty(StatusCode::NOT_FOUND),
            };
        }
        // « OPTIONS * » n'a pas de chemin.
        if !path.starts_with('/') || (kind == ListenerKind::Probes && !starts_with_segments(&path, "/healthz")) {
            return empty(StatusCode::NOT_FOUND);
        }
        if let Some(trusted) = &self.trusted {
            let seen = trusted.apply(&parts.headers, origin.address, origin.https);
            if seen.0 != origin.address {
                origin.scope = 0;
            }
            (origin.address, origin.https) = seen;
        }
        // Un jeton ne voyage jamais dans une reponse compressee (BREACH).
        let secret = starts_with_segments(&path, "/api/auth") || starts_with_segments(&path, oidc::BASE_PATH);
        let accepted = parts.headers.get(ACCEPT_ENCODING).filter(|_| !secret).cloned();
        let ctx = Ctx::new(self.services.clone(), parts, body, path, origin);
        compress(accepted.as_ref(), self.answer(ctx).await).await
    }

    async fn answer(&self, mut ctx: Ctx) -> Response {
        // Flux de mise a jour du poste : avant le contrat et l'authentification (Setup.exe et Update.exe n'envoient ni l'un ni l'autre).
        if let Some(reply) = match &ctx.updates {
            Some(updates) => updates.serve(&ctx).await,
            None => None,
        } {
            return reply;
        }
        if let Some(refusal) = check_contract(&ctx) {
            return refusal;
        }
        let out = ctx.out.clone();
        // Et la page ou le navigateur porte sa session vers une application declaree.
        let page = ctx.under(admin::BASE_PATH) || (ctx.oidc.is_some() && ctx.under(oidc::AUTHORIZE_PATH));
        let refusal = page.then(|| admin::headers_and_transport(&ctx)).flatten();
        let asset = ctx.under(admin::AdminAssets::REQUEST_PATH);
        let mut response = match refusal {
            Some(refusal) => refusal,
            None => {
                ctx.principal = bearer(&ctx);
                self.route(ctx).await.unwrap_or_else(|failure| match failure {
                    Failure::Reply(reply) => *reply,
                    Failure::Error(error) => error_response(&error),
                })
            }
        };
        merge(response.headers_mut(), std::mem::take(&mut *out.lock()));
        if page && !asset {
            admin::seal(response.headers_mut());
        }
        response
    }

    async fn route(&self, mut ctx: Ctx) -> Reply {
        let route = match self.routes.find(ctx.method(), &ctx.path) {
            Found::Route(route, values) => {
                ctx.route = values;
                route
            }
            Found::Nothing => return Ok(empty(StatusCode::NOT_FOUND)),
            Found::WrongMethod => return Ok(no_decision()),
        };
        match &route.decision {
            RouteDecision::Page(page) => admin::page_access::authorize(&mut ctx, page).await?,
            decision => authorize(&ctx, decision).await?,
        }
        // Dans sa propre tache : une panique y reste, et la demande abandonnee par son client l'arrete, sauf si elle doit aller au bout.
        let work = tokio::spawn((route.handler)(ctx));
        let _stop = StopOnDrop((!route.run_to_end).then(|| work.abort_handle()));
        work.await.unwrap_or_else(|failure| {
            tracing::error!("{} : gestionnaire interrompu ({failure})", route.template);
            Ok(empty(StatusCode::INTERNAL_SERVER_ERROR))
        })
    }
}

/// Reponse a une adresse connue demandee autrement (methode, type de corps) : dans le C#, la barriere la voit comme une route sans decision.
pub(super) fn no_decision() -> Response {
    error(
        StatusCode::FORBIDDEN,
        "accès refusé",
        Some("cette route n'a pas de décision d'accès"),
    )
}

/// Les en-tetes poses en chemin ; ceux de la reponse elle-meme l'emportent.
fn merge(headers: &mut HeaderMap, out: HeaderMap) {
    let mut name = None;
    for (next, value) in out {
        name = next.or(name);
        let Some(name) = &name else { continue };
        if name == SET_COOKIE {
            headers.append(name, value);
        } else if !headers.contains_key(name) {
            headers.insert(name, value);
        }
    }
}

/// Un poste qui n'annonce pas le bon contrat majeur est refuse avant toute logique : 426 avec le contrat du serveur. Exemptes : la sante et la version, lues avant
/// de se connecter, l'authentification externe d'un ingress et l'interface de Stereo Tool, dont le navigateur n'envoie pas cet en-tete.
fn check_contract(ctx: &Ctx) -> Option<Response> {
    let open = ["/api/health", "/api/version", admin::AUTH_CHECK_PATH];
    let guarded =
        (ctx.under("/api") && !open.iter().any(|path| ctx.under(path)) && !StereoToolUiProxy::is_proxy_path(&ctx.path)) || ctx.under("/ws");
    if !guarded {
        return None;
    }
    let full = contract_version::full();
    let refusal = |status, error: &str, detail: String| {
        let dto = ApiErrorDto {
            error: error.into(),
            detail: Some(detail),
            server_contract: Some(full.clone()),
            ..Default::default()
        };
        Some(json_reply(status, &dto))
    };
    let announced = ctx.announced_contract().unwrap_or_default();
    if announced.is_empty() {
        let detail = format!("envoyez l'en-tête X-Radio-Contract: {full}");
        return refusal(StatusCode::BAD_REQUEST, "contrat requis", detail);
    }
    let major = announced.split('.').next().and_then(text::parse_int);
    if major != Some(contract_version::MAJOR) {
        let detail = format!("ce serveur parle le contrat {full}, le client annonce {announced} : mettez à jour le client");
        return refusal(StatusCode::UPGRADE_REQUIRED, "version de client incompatible", detail);
    }
    None
}
