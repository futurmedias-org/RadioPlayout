//! Porte de `Oidc/OidcEndpoints.cs`.
//!
//! Code d'autorisation seulement, et la connexion n'aboutit que si la session de l'administration web est valide. Routes hors de `/api` (ni contrat, ni jeton des
//! postes), montees seulement s'il y a une declaration.
//!
//! Le cookie de session est SameSite=Strict : sur une navigation venue d'un autre site, il n'arrive pas. `authorize` sans cookie rend donc une page de relais, dont
//! le rafraichissement part du serveur lui-meme et porte le cookie s'il y en a un. `relais=1` marque ce second passage : sans cookie cette fois, il faut vraiment
//! se connecter. `relais=2` marque le retour de la page de connexion : un relais de plus, car Chromium applique le `form-action 'self'` de cette page a toute la
//! chaine de redirections de son formulaire. Chaque boucle passe par un formulaire a remplir : rien ne tourne tout seul.

use std::sync::Arc;

use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, PRAGMA, RETRY_AFTER, WWW_AUTHENTICATE};
use axum::http::{Method, StatusCode};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use percent_encoding::percent_decode_str;
use radio_contracts::{AccountAccess, DateTime, UserRole};
use radio_server_data::UserRow;
use serde_json::{Map, Value, json};

use super::oidc_options::OidcClient;
use super::oidc_provider::{OidcGrant, OidcProvider, OidcRedeem, display_name, local_part};
use crate::admin::{self, AdminAssets, AdminAuth, AdminTheme, stamp};
use crate::http::url::{Fields, escape};
use crate::http::{Ctx, Failure, Reply, Response, Routes, html_reply, json_reply, ok, redirect};
use crate::security::{LoginThrottle, RouteDecision, bearer_header};
use crate::support::{html_encode, unix_seconds};

pub const BASE_PATH: &str = "/oidc";
pub const AUTHORIZE_PATH: &str = "/oidc/authorize";
const TOKEN_PATH: &str = "/oidc/token";
const USER_INFO_PATH: &str = "/oidc/userinfo";
const JWKS_PATH: &str = "/oidc/jwks";
const DISCOVERY_PATH: &str = "/.well-known/openid-configuration";

const RELAY_PARAMETER: &str = "relais";
const AUDIT_CONNECTION: &str = "oidc.connexion";
const AUDIT_TOKEN: &str = "oidc.jeton";
const MAX_FORM_BYTES: usize = 16 * 1024;
const SUPPORTED_SCOPES: [&str; 3] = ["openid", "profile", "email"];

pub(crate) fn map(routes: &mut Routes, provider: &Arc<OidcProvider>) {
    let p = provider.clone();
    routes.get(
        AUTHORIZE_PATH,
        RouteDecision::Public("la session de l'administration et applications.<id> sont vérifiées ici, dans le gestionnaire"),
        move |ctx| {
            let p = p.clone();
            async move {
                Ok(authorize(&ctx, &p).await.unwrap_or_else(|failure| {
                    recover(failure, || {
                        page(
                            &ctx,
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "Connexion impossible",
                            "Le serveur n'a pas pu traiter cette demande. Réessayez dans un instant.",
                        )
                    })
                }))
            }
        },
    );
    let p = provider.clone();
    routes
        .post(
            TOKEN_PATH,
            RouteDecision::OwnCredential("secret de l'application et code d'autorisation ; droit relu à l'échange", &[]),
            move |ctx| {
                let p = p.clone();
                async move {
                    Ok(token(ctx, &p)
                        .await
                        .unwrap_or_else(|failure| recover(failure, || refused(StatusCode::INTERNAL_SERVER_ERROR, "server_error", None))))
                }
            },
        )
        .run_to_end();
    let p = provider.clone();
    routes.methods(
        &[Method::GET, Method::POST],
        USER_INFO_PATH,
        RouteDecision::OwnCredential("jeton d'accès de l'application ; droit relu à chaque appel", &[]),
        move |ctx| {
            let p = p.clone();
            async move { Ok(user_info(&ctx, &p).await.unwrap_or_else(|failure| recover(failure, unavailable))) }
        },
    );
    let p = provider.clone();
    routes.get(JWKS_PATH, RouteDecision::Public("clés publiques de signature"), move |ctx: Ctx| {
        let p = p.clone();
        async move {
            ctx.set_header(CACHE_CONTROL, "public, max-age=300");
            Ok(match p.signer.jwks().await {
                Ok(keys) => ok(&keys),
                Err(error) => recover(error.into(), unavailable),
            })
        }
    });
    let description = discovery(&provider.options.issuer);
    routes.get(
        DISCOVERY_PATH,
        RouteDecision::Public("description publique du fournisseur"),
        move |ctx: Ctx| {
            ctx.set_header(CACHE_CONTROL, "public, max-age=300");
            let reply = ok(&description);
            async move { Ok(reply) }
        },
    );
}

fn discovery(issuer: &str) -> Value {
    let at = |path: &str| format!("{issuer}{path}");
    json!({
        "issuer": issuer,
        "authorization_endpoint": at(AUTHORIZE_PATH),
        "token_endpoint": at(TOKEN_PATH),
        "userinfo_endpoint": at(USER_INFO_PATH),
        "jwks_uri": at(JWKS_PATH),
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256"],
        "scopes_supported": SUPPORTED_SCOPES,
        "token_endpoint_auth_methods_supported": ["client_secret_basic", "client_secret_post"],
        "claims_supported": ["iss", "sub", "aud", "exp", "iat", "auth_time", "nonce", "azp", "name", "preferred_username", "email"],
        "code_challenge_methods_supported": ["S256"],
        "request_parameter_supported": false,
        "request_uri_parameter_supported": false,
    })
}

/// Une panne de ce module reste une reponse d'erreur et une ligne au journal, sans le contenu de la requete.
fn recover(failure: Failure, page: impl FnOnce() -> Response) -> Response {
    match failure {
        Failure::Reply(reply) => *reply,
        Failure::Error(error) => {
            tracing::error!("OIDC : erreur : {error}");
            page()
        }
    }
}

fn unavailable() -> Response {
    refused(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable", None)
}

// ---------------------------------------------------------------- authorize

async fn authorize(ctx: &Ctx, provider: &OidcProvider) -> Reply {
    let q = &ctx.query;
    // D'abord l'application et son adresse de retour : tant qu'elles ne sont pas sures, on ne renvoie personne nulle part.
    let client = provider.find(q.first("client_id"));
    let Some(client) = client.filter(|c| q.first("redirect_uri") == Some(&c.redirect_uri)) else {
        let details = match client {
            None => "refusée : application inconnue".to_owned(),
            Some(client) => format!("{} : refusée, adresse de retour non déclarée", client.id),
        };
        ctx.audit.refused("?", AUDIT_CONNECTION, None, Some(&details), ctx.remote()).await;
        return Ok(page(
            ctx,
            StatusCode::BAD_REQUEST,
            "Demande refusée",
            "Cette application n'est pas déclarée sur ce serveur, ou l'adresse de retour demandée n'est pas la sienne.",
        ));
    };

    let state = ("state", q.first("state"));
    let deny = |error: &str, description: &str| {
        Ok(redirect(&with_query(
            &client.redirect_uri,
            &[("error", Some(error)), ("error_description", Some(description)), state],
        )))
    };
    if q.iter().any(|(name, _)| q.all(name).count() > 1) {
        return deny("invalid_request", "paramètre répété");
    }
    if q.first("request").is_some() {
        return deny("request_not_supported", "paramètre request non pris en charge");
    }
    if q.first("request_uri").is_some() {
        return deny("request_uri_not_supported", "paramètre request_uri non pris en charge");
    }
    if q.first("response_type") != Some("code") {
        return deny("unsupported_response_type", "seul le code d'autorisation est pris en charge");
    }
    if q.first("response_mode").is_some_and(|mode| mode != "query") {
        return deny("invalid_request", "response_mode non pris en charge");
    }
    let words = |name: &str| -> Vec<&str> { q.first(name).unwrap_or_default().split(' ').collect() };
    let asked = words("scope");
    if !asked.contains(&"openid") {
        return deny("invalid_scope", "le scope openid est obligatoire");
    }
    let challenge = q.first("code_challenge");
    if challenge.is_some_and(|c| !(43..=128).contains(&c.len()) || q.first("code_challenge_method") != Some("S256")) {
        return deny("invalid_request", "PKCE : seule la méthode S256 est prise en charge");
    }
    let prompt = words("prompt");

    let relay = q.first(RELAY_PARAMETER).unwrap_or_default();
    let Some(principal) = ctx.admin.authenticate(ctx).await else {
        // Sans cookie au premier passage : il est peut-etre retenu par SameSite. Le rafraichissement de la page de relais part d'ici et le porte s'il existe.
        if relay.is_empty() {
            return Ok(relay_page(ctx, client, "1"));
        }
        if prompt.contains(&"none") {
            return deny("login_required", "aucune session ouverte");
        }
        return Ok(redirect(&format!("/admin/login?rd={}", escape(&authorize_address(q, "2")))));
    };
    // Retour du formulaire de connexion : une page de plus avant de quitter le serveur (form-action, voir l'en-tete du fichier).
    if relay == "2" {
        return Ok(relay_page(ctx, client, "1"));
    }

    let account = ctx.users.get(principal.user_id()).await?;
    let rights = ctx.access.fresh(&principal).await?;
    let name = principal.user_name();
    if !client.is_open_to(&rights, account.map_or(UserRole::Observer, |a| a.role)) {
        let details = format!("{} : refusée, droit {} manquant", client.id, client.permission());
        ctx.audit.refused(name, AUDIT_CONNECTION, None, Some(&details), ctx.remote()).await;
        return deny("access_denied", "ce compte n'a pas accès à cette application");
    }
    let now = provider.utc_now();
    let auth_time = principal.claim(AdminAuth::AUTH_TIME_CLAIM).and_then(DateTime::parse).unwrap_or(now);
    let too_old = q.first("max_age").is_some_and(|max_age| {
        let seconds = Some(max_age)
            .filter(|m| m.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|m| m.parse::<i32>().ok());
        seconds.is_none_or(|seconds| now - auth_time > chrono::TimeDelta::seconds(seconds.into()))
    });
    // La session existe mais l'application en demande une neuve : ce fournisseur ne sait pas la refaire sans fermer celle de l'administration.
    if too_old || prompt.contains(&"login") {
        return deny("login_required", "une nouvelle connexion est demandée");
    }

    let grant = OidcGrant {
        client_id: client.id.clone(),
        redirect_uri: client.redirect_uri.clone(),
        user_id: principal.user_id(),
        stamp: principal.claim(AdminAuth::STAMP_CLAIM).unwrap_or_default().to_owned(),
        scopes: SUPPORTED_SCOPES.into_iter().filter(|s| asked.contains(s)).collect(),
        nonce: q.first("nonce").map(str::to_owned),
        code_challenge: challenge.map(str::to_owned),
        auth_time_utc: auth_time,
    };
    let Some(code) = provider.issue_code(grant) else {
        return deny("temporarily_unavailable", "serveur saturé, réessayez dans un instant");
    };
    let details = format!("{} : accordée", client.id);
    ctx.audit.log(name, AUDIT_CONNECTION, None, Some(&details), ctx.remote()).await;
    Ok(redirect(&with_query(&client.redirect_uri, &[("code", Some(&code)), state])))
}

/// Adresse d'authorize avec les memes parametres, reecrits par nos soins, et le marqueur du passage suivant.
fn authorize_address(q: &Fields, relay: &str) -> String {
    let mut text = format!("{AUTHORIZE_PATH}?");
    for (name, value) in q.iter().filter(|(name, _)| *name != RELAY_PARAMETER) {
        text.push_str(&format!("{}={}&", escape(name), escape(value)));
    }
    text + RELAY_PARAMETER + "=" + relay
}

fn relay_page(ctx: &Ctx, client: &OidcClient, relay: &str) -> Response {
    let next = html_encode(&authorize_address(&ctx.query, relay));
    html(
        ctx,
        StatusCode::OK,
        "Connexion",
        &format!("<meta http-equiv=\"refresh\" content=\"0;url={next}\">"),
        &format!(
            "<h1>Connexion à {}</h1><p>Vérification de votre session sur ce serveur…</p><p><a class=\"btn btn-primary\" href=\"{next}\">Continuer</a></p>",
            html_encode(client.display_label())
        ),
    )
}

fn page(ctx: &Ctx, status: StatusCode, title: &str, message: &str) -> Response {
    let body = format!(
        "<h1>{}</h1><p>{}</p><p><a class=\"btn btn-primary\" href=\"{}\">Revenir à l'administration</a></p>",
        html_encode(title),
        html_encode(message),
        admin::BASE_PATH
    );
    html(ctx, status, title, "", &body)
}

fn html(ctx: &Ctx, status: StatusCode, title: &str, head: &str, body: &str) -> Response {
    html_reply(
        status,
        format!(
            "<!doctype html><html lang=\"fr\"{}><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
             <meta name=\"robots\" content=\"noindex, nofollow\">{head}<title>{} · Radio Playout</title><link rel=\"stylesheet\" href=\"{}\"></head>\
             <body class=\"bare\"><main class=\"bare-card\">{body}</main></body></html>",
            AdminTheme::html_attribute(ctx),
            html_encode(title),
            AdminAssets::url("admin.css")
        ),
    )
}

// ---------------------------------------------------------------- token

async fn token(mut ctx: Ctx, provider: &OidcProvider) -> Reply {
    no_store(&ctx);
    let invalid = |description: &str| Ok(refused(StatusCode::BAD_REQUEST, "invalid_request", Some(description)));
    if !backchannel_allowed(&ctx, provider) {
        return invalid("connexion chiffrée requise");
    }
    let form = match ctx.form(MAX_FORM_BYTES).await {
        Ok(Some(form)) => form,
        Ok(None) => return invalid("formulaire attendu"),
        Err(_) => return invalid("formulaire illisible"),
    };
    let single = |name: &str| form.first(name).filter(|_| form.all(name).count() == 1);

    let basic = read_basic(&ctx);
    if basic.is_some() && form.first("client_secret").is_some() {
        return invalid("un seul moyen d'authentifier l'application");
    }
    let (client_id, secret) = match &basic {
        Some(Some((id, secret))) => (Some(id.as_str()), Some(secret.as_str())),
        Some(None) => (None, None),
        None => (single("client_id"), single("client_secret")),
    };
    let client = provider.find(client_id);
    let who = client.map_or("?", |c| c.id.as_str());
    let remote = ctx.remote();
    let refuse = async |user: &str, details: &str| ctx.audit.refused(user, AUDIT_TOKEN, None, Some(details), remote).await;

    // Au-dela du seuil, refus sans regarder le secret.
    let turn = provider.throttle.turn(remote).await;
    if let Some(wait) = provider.throttle.retry_after(remote, who) {
        refuse(who, "refusé : trop de tentatives").await;
        ctx.set_header(RETRY_AFTER, &LoginThrottle::seconds(wait).to_string());
        return Ok(refused(
            StatusCode::TOO_MANY_REQUESTS,
            "invalid_request",
            Some("trop de tentatives"),
        ));
    }
    let secret_matches = provider.secret_matches(client, secret).await;
    let Some(client) = client.filter(|_| secret_matches) else {
        provider.throttle.failure(remote, who);
        let details = match client {
            None => "refusé : application inconnue",
            Some(_) => "refusé : mauvais secret",
        };
        refuse(who, details).await;
        if basic.is_some() {
            ctx.set_header(WWW_AUTHENTICATE, "Basic realm=\"oidc\"");
        }
        return Ok(refused(StatusCode::UNAUTHORIZED, "invalid_client", None));
    };
    drop(turn);
    if single("grant_type") != Some("authorization_code") {
        return Ok(refused(StatusCode::BAD_REQUEST, "unsupported_grant_type", None));
    }

    let code = single("code");
    let grant = match provider.redeem(code, &client.id, single("redirect_uri"), single("code_verifier")) {
        Ok(grant) => grant,
        Err(outcome) => {
            provider.throttle.failure(remote, who);
            refuse(who, &format!("refusé : {}", describe(outcome))).await;
            return Ok(refused(StatusCode::BAD_REQUEST, "invalid_grant", None));
        }
    };

    // Le compte est relu : desactive, supprime, mot de passe change ou droit retire depuis la delivrance du code, plus rien.
    let user = ctx.users.get(grant.user_id).await?;
    let rights = ctx.users.access_of(grant.user_id).await?;
    let user = match user {
        Some(user) if still_allowed(&user, &rights, &grant, client) => user,
        user => {
            let name = user.map_or_else(|| "?".to_owned(), |u| u.username);
            refuse(&name, &format!("{} : refusé, compte modifié depuis l'accord", client.id)).await;
            return Ok(refused(StatusCode::BAD_REQUEST, "invalid_grant", None));
        }
    };

    let now = provider.utc_now();
    let lifetime = provider.options.access_token_lifetime;
    let mut claims = claims_of(&user, &grant.scopes, provider);
    claims.insert("iss".into(), json!(provider.options.issuer));
    claims.insert("aud".into(), json!(client.id));
    claims.insert("azp".into(), json!(client.id));
    claims.insert("iat".into(), json!(unix_seconds(now)));
    claims.insert("exp".into(), json!(unix_seconds(now + lifetime)));
    claims.insert("auth_time".into(), json!(unix_seconds(grant.auth_time_utc)));
    if let Some(nonce) = &grant.nonce {
        claims.insert("nonce".into(), json!(nonce));
    }
    let id_token = provider.signer.sign(&claims).await?;

    provider.throttle.success(remote, who);
    let scope = grant.scopes.join(" ");
    Ok(ok(&json!({
        "access_token": provider.issue_access_token(code.unwrap_or_default(), grant),
        "token_type": "Bearer",
        "expires_in": lifetime.num_seconds(),
        "id_token": id_token,
        "scope": scope,
    })))
}

// ---------------------------------------------------------------- userinfo

async fn user_info(ctx: &Ctx, provider: &OidcProvider) -> Reply {
    no_store(ctx);
    if !backchannel_allowed(ctx, provider) {
        return Ok(refused(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            Some("connexion chiffrée requise"),
        ));
    }
    let token = bearer_header(ctx).unwrap_or_default();
    let known = provider
        .find_access_token(token)
        .and_then(|grant| Some((provider.find(Some(&grant.client_id))?, grant)));
    let Some((client, grant)) = known else {
        return Ok(invalid_token(ctx));
    };
    let rights = ctx.users.access_of(grant.user_id).await?;
    match ctx.users.get(grant.user_id).await? {
        Some(user) if still_allowed(&user, &rights, &grant, client) => Ok(ok(&claims_of(&user, &grant.scopes, provider))),
        _ => {
            provider.revoke_access_token(token);
            Ok(invalid_token(ctx))
        }
    }
}

fn invalid_token(ctx: &Ctx) -> Response {
    ctx.set_header(WWW_AUTHENTICATE, "Bearer error=\"invalid_token\"");
    refused(StatusCode::UNAUTHORIZED, "invalid_token", None)
}

// ---------------------------------------------------------------- petits morceaux

fn still_allowed(user: &UserRow, rights: &AccountAccess, grant: &OidcGrant, client: &OidcClient) -> bool {
    user.is_enabled && stamp(user) == grant.stamp && client.is_open_to(rights, user.role)
}

/// L'identite que voit une application. `sub` : le numero du compte, jamais reattribue. L'adresse de courriel est synthetique, stable, sans valeur de messagerie :
/// `email_verified` n'est donc jamais affirme.
fn claims_of(user: &UserRow, scopes: &[&str], provider: &OidcProvider) -> Map<String, Value> {
    let mut claims = Map::new();
    claims.insert("sub".into(), json!(user.id.to_string()));
    if scopes.contains(&"profile") {
        claims.insert("name".into(), json!(display_name(user)));
        claims.insert("preferred_username".into(), json!(user.username));
    }
    if scopes.contains(&"email") {
        let address = format!("{}@{}", local_part(&user.username, user.id), provider.options.email_domain);
        claims.insert("email".into(), json!(address));
    }
    claims
}

fn describe(outcome: OidcRedeem) -> &'static str {
    match outcome {
        OidcRedeem::Expired => "code expiré",
        OidcRedeem::Replayed => "code déjà utilisé, jeton retiré",
        OidcRedeem::WrongClient => "code d'une autre application",
        OidcRedeem::WrongRedirect => "adresse de retour différente",
        OidcRedeem::BadVerifier => "preuve PKCE fausse",
        OidcRedeem::Unknown => "code inconnu",
    }
}

/// Le secret de l'application et le jeton ne voyagent en clair que si l'exploitant l'a voulu ; la boucle locale est toujours admise.
fn backchannel_allowed(ctx: &Ctx, provider: &OidcProvider) -> bool {
    provider.options.plain_backchannel || admin::is_secure_enough(ctx)
}

/// En-tete « Authorization: Basic » : `None` sans lui, `Some(None)` s'il est illisible, sinon l'application et son secret.
fn read_basic(ctx: &Ctx) -> Option<Option<(String, String)>> {
    let value = ctx.header(AUTHORIZATION.as_str())?;
    let (scheme, encoded) = value.split_at_checked(6)?;
    if !scheme.eq_ignore_ascii_case("Basic ") {
        return None;
    }
    // RFC 6749, 2.3.1 : les deux parties sont encodees en application/x-www-form-urlencoded.
    let decode = |part: &str| percent_decode_str(&part.replace('+', " ")).decode_utf8_lossy().into_owned();
    Some(STANDARD.decode(encoded.trim()).ok().and_then(|bytes| {
        let pair = String::from_utf8_lossy(&bytes);
        let (id, secret) = pair.split_once(':')?;
        Some((decode(id), decode(secret)))
    }))
}

fn no_store(ctx: &Ctx) {
    ctx.set_header(CACHE_CONTROL, "no-store");
    ctx.set_header(PRAGMA, "no-cache");
}

fn refused(status: StatusCode, error: &str, description: Option<&str>) -> Response {
    let mut body = Map::new();
    body.insert("error".into(), json!(error));
    if let Some(description) = description {
        body.insert("error_description".into(), json!(description));
    }
    json_reply(status, &body)
}

fn with_query(address: &str, parameters: &[(&str, Option<&str>)]) -> String {
    let mut text = address.to_owned();
    let mut separator = if address.contains('?') { '&' } else { '?' };
    for (name, value) in parameters {
        if let Some(value) = value {
            text.push_str(&format!("{separator}{name}={}", escape(value)));
            separator = '&';
        }
    }
    text
}
