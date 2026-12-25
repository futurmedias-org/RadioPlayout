//! Porte de `Admin/AdminWeb.cs` : en-tetes de securite, transport chiffre, fichiers statiques et authentification externe d'un ingress.

use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY as CSP, HeaderName, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use radio_contracts::perm;

use super::{AdminAssets, AdminTheme, pages};
use crate::http::{Ctx, Response, Routes, empty, html_reply};
use crate::security::RouteDecision;
use crate::support::html_encode;

pub const BASE_PATH: &str = "/admin";
pub const AUTH_CHECK_PATH: &str = "/api/admin/auth-check";

/// Rien d'autre que la feuille de style et les polices du serveur ; ni script, ni cadre, ni formulaire ailleurs.
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; style-src 'self'; font-src 'self'; img-src 'self' data:; media-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'";

/// Une requete chiffree, ou venue de la boucle locale (essais sur le serveur lui-meme).
pub fn is_secure_enough(ctx: &Ctx) -> bool {
    ctx.https || ctx.address.to_canonical().is_loopback()
}

/// Pour tout `/admin` : en-tetes de securite, et transport chiffre exige : un mot de passe ne traverse jamais le reseau en clair. `Some` : la page qui l'explique.
pub(crate) fn headers_and_transport(ctx: &Ctx) -> Option<Response> {
    for (name, value) in [
        (CSP, CONTENT_SECURITY_POLICY),
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (X_FRAME_OPTIONS, "DENY"),
        (REFERRER_POLICY, "no-referrer"),
        (HeaderName::from_static("cross-origin-opener-policy"), "same-origin"),
        (HeaderName::from_static("cross-origin-resource-policy"), "same-origin"),
        (
            HeaderName::from_static("permissions-policy"),
            "camera=(), microphone=(), geolocation=(), interest-cohort=()",
        ),
    ] {
        ctx.set_header(name, value);
    }
    if ctx.under(AdminAssets::REQUEST_PATH) || is_secure_enough(ctx) {
        return None;
    }
    let https = ctx
        .tls
        .as_ref()
        .map(|tls| format!("https://{}:{}{BASE_PATH}/", ctx.host_name(), tls.port()));
    Some(insecure_page(https.as_deref(), &AdminTheme::html_attribute(ctx)))
}

/// Une page ne se met jamais en cache, sauf mention contraire.
pub(crate) fn seal(headers: &mut HeaderMap) {
    if !headers.contains_key(CACHE_CONTROL) {
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
}

fn insecure_page(https: Option<&str>, theme: &str) -> Response {
    let link = match https.map(html_encode) {
        None => "<p>Ce serveur n'écoute pas en HTTPS : passez par l'ingress (ou le mandataire) qui chiffre la connexion, et déclarez-le dans <code>RADIO_TRUSTED_PROXIES</code>.</p>".to_owned(),
        Some(url) => format!("<p><a href=\"{url}\">{url}</a></p><p>Derrière un ingress qui chiffre la connexion, déclarez-le dans <code>RADIO_TRUSTED_PROXIES</code>.</p>"),
    };
    let style = AdminAssets::url("admin.css");
    html_reply(
        StatusCode::FORBIDDEN,
        format!(
            "<!doctype html><html lang=\"fr\"{theme}><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
             <title>Connexion chiffrée requise</title><link rel=\"stylesheet\" href=\"{style}\"></head><body class=\"bare\"><main class=\"bare-card\">\
             <h1>Connexion chiffrée requise</h1><p>L'administration du serveur ne s'ouvre que par une connexion chiffrée (HTTPS) : un mot de passe ne doit \
             jamais traverser le réseau en clair.</p>{link}</main></body></html>"
        ),
    )
}

pub struct AdminWeb;

impl AdminWeb {
    pub(crate) fn map(routes: &mut Routes) {
        pages::map(routes);
        routes.get(
            "/admin/assets/{name}",
            RouteDecision::Public("feuille de style et polices, pour la page de connexion aussi"),
            async |ctx| Ok(AdminAssets::serve(&ctx)),
        );
        // Authentification externe d'un ingress : 200 pour une session valide qui a le droit traitement.regler, 401 sinon. Sans en-tete de contrat (un ingress
        // ne l'envoie pas), sans corps, jamais mis en cache ; le cookie de session est le seul moyen accepte.
        routes.methods(
            &[Method::GET, Method::HEAD],
            AUTH_CHECK_PATH,
            RouteDecision::OwnCredential(
                "cookie de session lu ici : traitement.regler sur la station tenue, ou partout avec plusieurs stations",
                &[perm::TRAITEMENT_REGLER],
            ),
            async |ctx: Ctx| {
                ctx.set_header(CACHE_CONTROL, "no-store");
                let allowed = match ctx.admin.authenticate(&ctx).await {
                    None => false,
                    Some(user) => {
                        let access = ctx.access.for_principal(&user).await?;
                        // Plusieurs stations (ADR-0049) : cette interface n'est celle d'aucune en particulier, seul qui a ce droit partout y entre.
                        match ctx.context.hosting.single_station() {
                            Some(code) => access.can(perm::TRAITEMENT_REGLER, Some(&code)),
                            None => access.can_everywhere(perm::TRAITEMENT_REGLER),
                        }
                    }
                };
                Ok(empty(if allowed { StatusCode::OK } else { StatusCode::UNAUTHORIZED }))
            },
        );
    }
}
