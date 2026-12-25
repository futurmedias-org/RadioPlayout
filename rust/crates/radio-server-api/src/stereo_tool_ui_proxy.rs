//! Porte de `StereoToolUiProxy.cs` : mandataire authentifie de l'interface web de Stereo Tool (ADR-0041).
//!
//! stereo_tool_cmd ouvre son interface (-w) sur toutes les interfaces reseau, sans mot de passe : son port doit rester ferme au reseau (pare-feu, NetworkPolicy du
//! chart Helm), et le poste y accede par l'API, sous `/api/stations/{code}/ui/stereotool/`, en HTTP et en WebSocket. Le chemin finit par « stereotool » : le script de
//! l'interface (index.html de stereo_tool_cmd 11.05) prend tout ce qui precede le premier « stereotool » de l'adresse, plus « stereotool/ », comme prefixe de ses
//! fichiers et de son WebSocket ; sous « …/stereotool/ui/ » il visait « …/stereotool/js/… » (404, interface figee sur « Connection Lost »).
//!
//! Le navigateur integre (WebView2) ne sait pas poser un jeton porteur : le poste demande un ticket a usage unique, ouvre l'URL avec `?ticket=`, et le mandataire
//! l'echange contre un cookie de session HttpOnly, limite au chemin de la station, puis redirige sans le ticket. Sessions en memoire (perdues au redemarrage : on
//! rouvre la fenetre), 8 h glissantes.
//!
//! Pages HTML : balise base, liens absolus du site (« /x ») reecrits sous le prefixe, et un petit script qui fait de meme pour WebSocket, fetch, XMLHttpRequest et
//! EventSource.

use std::collections::HashMap;
use std::error::Error;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes, HttpBody};
use axum::http::header::{
    ACCEPT_ENCODING, AUTHORIZATION, CACHE_CONTROL, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, EXPECT, HOST, LOCATION, ORIGIN,
    REFERER, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_PROTOCOL, SEC_WEBSOCKET_VERSION, SET_COOKIE, TE, TRAILER,
    TRANSFER_ENCODING, UPGRADE,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode};
use futures_util::{StreamExt, stream};
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;
use hyper::upgrade::OnUpgrade;
use hyper_util::rt::TokioIo;
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use radio_contracts::{DateTime, StereoToolUiTicketDto, perm, text};
use regex::{Captures, Regex};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, copy, split};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

use crate::http::body::DEFAULT_LIMIT;
use crate::http::url::escape;
use crate::http::{Ctx, Reply, Response, Services, empty, html_reply, redirect, set_static};
use crate::support::{Lock, html_encode, random, to_base64url};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// Un cote du WebSocket est ferme : ce que l'autre a pour relayer la fermeture.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// Au-dela, une page passe telle quelle.
const MAX_REWRITE_BYTES: usize = 4 * 1024 * 1024;
/// En-tetes d'une connexion, jamais relayes. Le corps a deja sa forme ici : `Expect` n'a plus d'objet.
const HOP_BY_HOP: [HeaderName; 10] = [
    CONNECTION,
    HeaderName::from_static("keep-alive"),
    HeaderName::from_static("proxy-connection"),
    HeaderName::from_static("proxy-authenticate"),
    HeaderName::from_static("proxy-authorization"),
    TE,
    TRAILER,
    TRANSFER_ENCODING,
    UPGRADE,
    EXPECT,
];
/// Cookies de ce serveur : session du mandataire, session de l'administration web. Ils ne vont jamais a Stereo Tool.
const OWN_COOKIES: &str = "radio_";

#[derive(Clone)]
struct Grant {
    user: String,
    user_id: i32,
    /// Code en majuscules.
    station: String,
    expires: Instant,
}

/// Tickets et sessions de l'interface.
#[derive(Default)]
pub struct StereoToolUiProxy {
    tickets: Lock<HashMap<String, Grant>>,
    sessions: Lock<HashMap<String, Grant>>,
    closing: CancellationToken,
}

/// Une panne de Stereo Tool, pour le journal.
type Broken = Box<dyn Error + Send + Sync>;

impl StereoToolUiProxy {
    pub const TICKET_LIFETIME: Duration = Duration::from_secs(60);
    pub const SESSION_LIFETIME: Duration = Duration::from_secs(8 * 3600);

    pub fn prefix(code: &str) -> String {
        format!("/api/stations/{code}/ui/stereotool/")
    }

    pub fn cookie_name(code: &str) -> String {
        format!("radio_st_{}", text::upper(code))
    }

    /// Vrai pour un chemin du mandataire : exempte de l'en-tete de contrat (un navigateur ne l'envoie pas).
    pub fn is_proxy_path(path: &str) -> bool {
        let mut parts = path.split('/').filter(|p| !p.is_empty());
        parts.next() == Some("api")
            && parts.next() == Some("stations")
            && parts.next().is_some()
            && parts.next() == Some("ui")
            && parts.next() == Some("stereotool")
    }

    /// Ticket a usage unique pour ouvrir l'interface (l'appelant a deja verifie le droit sur la station).
    pub fn issue_ticket(&self, user: &str, station_code: &str, user_id: i32) -> StereoToolUiTicketDto {
        let now = Instant::now();
        for grants in [&self.tickets, &self.sessions] {
            grants.lock().retain(|_, grant| grant.expires >= now);
        }
        let ticket = token();
        let grant = Grant {
            user: user.to_owned(),
            user_id,
            station: text::upper(station_code),
            expires: now + Self::TICKET_LIFETIME,
        };
        self.tickets.lock().insert(ticket.clone(), grant);
        StereoToolUiTicketDto {
            url: format!("{}?ticket={ticket}", Self::prefix(station_code)),
            expires_utc: DateTime::utc_now() + chrono::TimeDelta::seconds(Self::TICKET_LIFETIME.as_secs() as i64),
        }
    }

    /// Ferme les WebSockets relayes, a l'arret du serveur.
    pub fn close(&self) {
        self.closing.cancel();
    }

    /// Une requete sous le prefixe : echange de ticket, controle du cookie, puis relais vers 127.0.0.1:`upstream_port`.
    pub(crate) async fn handle(mut ctx: Ctx, code: &str, station_id: i32, upstream_port: Option<i32>, state_text: &str) -> Reply {
        let services = ctx.services().clone();
        let proxy = &services.stereo_tool_ui;
        let station = text::upper(code);
        let now = Instant::now();
        if !ctx.https && !ctx.address.to_canonical().is_loopback() {
            return Ok(page(
                StatusCode::FORBIDDEN,
                "Connexion chiffrée requise",
                "L'interface de Stereo Tool ne s'ouvre que par la connexion chiffrée (https) de l'API.",
            ));
        }
        if ctx.query.first("ticket").is_some() {
            let grant = proxy.tickets.lock().remove(&ctx.query.joined("ticket"));
            let Some(grant) = grant.filter(|g| g.expires >= now && g.station == station) else {
                return Ok(page(
                    StatusCode::UNAUTHORIZED,
                    "Lien expiré",
                    "Ce lien d'ouverture de Stereo Tool a déjà servi ou a expiré : rouvrez la fenêtre Stereo Tool depuis le poste.",
                ));
            };
            return Ok(proxy.open_session(&ctx, code, station_id, grant).await);
        }
        let session = ctx.cookie(&Self::cookie_name(code)).unwrap_or_default();
        let grant = proxy.sessions.lock().get(&session).cloned();
        let Some(grant) = grant.filter(|g| g.expires >= now && g.station == station) else {
            return Ok(page(
                StatusCode::UNAUTHORIZED,
                "Session expirée",
                "La session de l'interface Stereo Tool a expiré : rouvrez la fenêtre Stereo Tool depuis le poste.",
            ));
        };
        let watch = Watch {
            services: services.clone(),
            session,
            user_id: grant.user_id,
            code: code.to_owned(),
        };
        // Droit relu a chaque requete (cache de quelques secondes) : une fenetre deja ouverte ne survit pas a son retrait (ADR-0059).
        if !watch.still_allowed().await? {
            watch.forget();
            return Ok(page(
                StatusCode::FORBIDDEN,
                "Accès retiré",
                "Votre compte n'a plus le droit de régler le traitement de cette station.",
            ));
        }
        if let Some(grant) = proxy.sessions.lock().get_mut(&watch.session) {
            grant.expires = now + Self::SESSION_LIFETIME;
        }
        let Some(port) = upstream_port.and_then(|p| u16::try_from(p).ok()) else {
            let text = format!(
                "L'interface web n'est pas disponible pour l'instant ({state_text}). Elle revient d'elle-même quand Stereo Tool tourne."
            );
            return Ok(page(StatusCode::SERVICE_UNAVAILABLE, "Stereo Tool ne tourne pas", &text));
        };
        let relayed = match is_web_socket(&ctx) {
            true => bridge(&mut ctx, port, watch).await,
            false => forward(&mut ctx, port, &Self::prefix(code)).await,
        };
        Ok(relayed.unwrap_or_else(|error| {
            tracing::warn!("Interface Stereo Tool : {error}");
            page(
                StatusCode::BAD_GATEWAY,
                "Stereo Tool ne répond pas",
                "L'interface web de Stereo Tool ne répond pas : réessayez dans quelques secondes.",
            )
        }))
    }

    async fn open_session(&self, ctx: &Ctx, code: &str, station_id: i32, grant: Grant) -> Response {
        let session = token();
        let who = grant.user.clone();
        let grant = Grant {
            expires: Instant::now() + Self::SESSION_LIFETIME,
            ..grant
        };
        self.sessions.lock().insert(session.clone(), grant);
        ctx.audit
            .log(
                &who,
                "stereotool.ui",
                Some(station_id),
                Some("ouverture de l'interface web de Stereo Tool"),
                ctx.remote(),
            )
            .await;
        // Le ticket disparait de l'adresse, le reste demeure.
        let mut names: Vec<&str> = Vec::new();
        for (name, _) in ctx.query.iter() {
            if !text::eq_ignore_case(name, "ticket") && !names.iter().any(|n| text::eq_ignore_case(n, name)) {
                names.push(name);
            }
        }
        let rest: Vec<_> = names
            .iter()
            .map(|name| format!("{}={}", escape(name), escape(&ctx.query.joined(name))))
            .collect();
        let query = if rest.is_empty() {
            String::new()
        } else {
            format!("?{}", rest.join("&"))
        };
        let mut response = redirect(&format!("{}{query}", encode_path(&ctx.path)));
        set_static(&mut response, CACHE_CONTROL, "no-store");
        let secure = if ctx.https { "; secure" } else { "" };
        let prefix = Self::prefix(code);
        let cookie = format!(
            "{}={session}; path={}{secure}; samesite=strict; httponly",
            Self::cookie_name(code),
            encode_path(prefix.trim_end_matches('/'))
        );
        if let Ok(cookie) = HeaderValue::from_str(&cookie) {
            response.headers_mut().append(SET_COOKIE, cookie);
        }
        response
    }
}

fn token() -> String {
    to_base64url(random::<32>())
}

/// Une session ouverte et le droit qui la porte.
struct Watch {
    services: Arc<Services>,
    session: String,
    user_id: i32,
    code: String,
}

impl Watch {
    async fn still_allowed(&self) -> crate::error::Result<bool> {
        let rights = self.services.access.for_user(self.user_id).await?;
        Ok(rights.can(perm::TRAITEMENT_REGLER, Some(&self.code)))
    }

    fn forget(&self) {
        self.services.stereo_tool_ui.sessions.lock().remove(&self.session);
    }

    /// Rend la main quand le droit est retire ; une base muette ne coupe rien.
    async fn withdrawn(&self) {
        loop {
            tokio::time::sleep(self.services.access_sweep).await;
            if matches!(self.still_allowed().await, Ok(false)) {
                self.forget();
                return;
            }
        }
    }
}

// ------------------------------------------------------------------ relais HTTP

/// Chemin decode, ecrit pour une adresse. Un « %XX » deja present reste : seul « %2F » arrive code jusqu'ici.
fn encode_path(path: &str) -> String {
    const SET: &AsciiSet = &CONTROLS
        .add(b' ')
        .add(b'"')
        .add(b'#')
        .add(b'<')
        .add(b'>')
        .add(b'?')
        .add(b'\\')
        .add(b'^')
        .add(b'`')
        .add(b'{')
        .add(b'|')
        .add(b'}');
    let mut out = String::with_capacity(path.len());
    for (i, part) in path.split('%').enumerate() {
        if i > 0 {
            let coded = part.len() >= 2 && part.bytes().take(2).all(|b| b.is_ascii_hexdigit());
            out.push_str(if coded { "%" } else { "%25" });
        }
        out.extend(utf8_percent_encode(part, SET));
    }
    out
}

/// Adresse chez Stereo Tool : ce qui suit le prefixe, et les parametres tels quels.
fn upstream_target(ctx: &Ctx) -> String {
    const MARK: &str = "/ui/stereotool";
    let tail = ctx.path.find(MARK).map_or("/", |at| &ctx.path[at + MARK.len()..]);
    let tail = if tail.is_empty() { "/" } else { tail };
    let query = ctx.parts.uri.query().map(|q| format!("?{q}")).unwrap_or_default();
    format!("{}{query}", encode_path(tail))
}

/// Une connexion neuve vers Stereo Tool ; elle vit le temps de l'echange.
async fn send(port: u16, request: Request<Body>) -> Result<hyper::Response<Incoming>, Broken> {
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(("127.0.0.1", port)))
        .await
        .map_err(|_| "connexion trop longue")??;
    _ = stream.set_nodelay(true);
    let (mut sender, connection) = hyper::client::conn::http1::Builder::new()
        .title_case_headers(true)
        .allow_obsolete_multiline_headers_in_responses(true)
        .allow_spaces_after_header_name_in_responses(true)
        .ignore_invalid_headers_in_responses(true)
        .handshake(TokioIo::new(stream))
        .await?;
    tokio::spawn(async move {
        if let Err(error) = connection.with_upgrades().await {
            tracing::debug!("Interface Stereo Tool : {error}");
        }
    });
    Ok(sender.send_request(request).await?)
}

fn upstream_origin(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

fn request_headers(ctx: &Ctx, port: u16, prefix: &str) -> HeaderMap {
    let mut out = HeaderMap::new();
    for (name, value) in &ctx.parts.headers {
        let own = [HOST, COOKIE, AUTHORIZATION, ACCEPT_ENCODING, REFERER, ORIGIN].contains(name) || name.as_str().starts_with("x-radio");
        if !own && !HOP_BY_HOP.contains(name) {
            out.append(name, value.clone());
        }
    }
    let mut set = |name, value: &str| {
        if let Ok(value) = HeaderValue::from_str(value) {
            out.insert(name, value);
        }
    };
    set(HOST, &format!("127.0.0.1:{port}"));
    // Referer et Origin ramenes a l'adresse de Stereo Tool : avec un Referer « …/ui/stereotool/… » (celui du navigateur), Stereo Tool sert sa page d'accueil a la
    // place du fichier demande ; ses scripts recevaient du HTML et l'interface restait figee sur ses gabarits.
    if let Some(referer) = ctx.header(REFERER.as_str()).and_then(|r| upstream_referer(r, port, prefix)) {
        set(REFERER, &referer);
    }
    if ctx.parts.headers.contains_key(ORIGIN) {
        set(ORIGIN, &upstream_origin(port));
    }
    // Les cookies de l'interface elle-meme passent ; ceux de ce serveur, jamais.
    let cookies: Vec<_> = ctx
        .parts
        .headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .map(str::trim)
        .filter(|c| c.contains('=') && !c.get(..OWN_COOKIES.len()).is_some_and(|n| n.eq_ignore_ascii_case(OWN_COOKIES)))
        .collect();
    if !cookies.is_empty() {
        set(COOKIE, &cookies.join("; "));
    }
    out
}

async fn forward(ctx: &mut Ctx, port: u16, prefix: &str) -> Result<Response, Broken> {
    let mut headers = request_headers(ctx, port, prefix);
    let body = ctx.take_body();
    let body = if body.is_end_stream() {
        headers.remove(CONTENT_LENGTH);
        if [Method::POST, Method::PUT, Method::PATCH].contains(ctx.method()) {
            headers.insert(CONTENT_LENGTH, 0.into());
        }
        Body::empty()
    } else {
        Body::new(Limited::new(body, DEFAULT_LIMIT))
    };
    let mut request = Request::builder().method(ctx.method()).uri(upstream_target(ctx)).body(body)?;
    *request.headers_mut() = headers;
    let (head, body) = send(port, request).await?.into_parts();

    let mut response = empty(head.status);
    let out = response.headers_mut();
    for (name, value) in &head.headers {
        if HOP_BY_HOP.contains(name) || *name == CONTENT_LENGTH {
            continue;
        }
        let rewritten = match (name, value.to_str()) {
            (&LOCATION, Ok(location)) => HeaderValue::from_str(&rewrite_location(location, port, prefix))?,
            (&SET_COOKIE, Ok(cookie)) => HeaderValue::from_str(&rewrite_cookie(cookie, prefix))?,
            _ => value.clone(),
        };
        out.append(name, rewritten);
    }
    if ctx.method() == Method::HEAD || [StatusCode::NO_CONTENT, StatusCode::NOT_MODIFIED].contains(&head.status) {
        return Ok(response);
    }
    let length = head.headers.get(CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
    let kind = head.headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let html = kind.split(';').next().is_some_and(|k| k.trim().eq_ignore_ascii_case("text/html"));
    if !html || length.is_some_and(|n| n > MAX_REWRITE_BYTES as u64) {
        if let Some(length) = length {
            response.headers_mut().insert(CONTENT_LENGTH, length.into());
        }
        *response.body_mut() = Body::new(body);
        return Ok(response);
    }
    let (start, rest) = read_page(body).await?;
    if let Some(rest) = rest {
        let start = stream::iter([Ok(Bytes::from(start))]);
        *response.body_mut() = Body::from_stream(start.chain(rest.into_data_stream()));
        return Ok(response);
    }
    let page = rewrite_html(&decode_text(&start, kind), prefix, port);
    set_static(&mut response, CONTENT_TYPE, "text/html; charset=utf-8");
    response.headers_mut().insert(CONTENT_LENGTH, page.len().into());
    *response.body_mut() = page.into();
    Ok(response)
}

/// Lit une page ; trop longue, rend ce qui est lu et la suite.
async fn read_page(mut body: Incoming) -> Result<(Vec<u8>, Option<Incoming>), Broken> {
    let mut page = Vec::new();
    while let Some(frame) = body.frame().await {
        if let Ok(data) = frame?.into_data() {
            page.extend_from_slice(&data);
        }
        if page.len() > MAX_REWRITE_BYTES {
            return Ok((page, Some(body)));
        }
    }
    Ok((page, None))
}

fn decode_text(bytes: &[u8], content_type: &str) -> String {
    let kind = content_type.to_ascii_lowercase();
    if ["iso-8859-1", "latin1"].iter().any(|c| kind.contains(c)) {
        return bytes.iter().copied().map(char::from).collect();
    }
    let text = String::from_utf8_lossy(bytes);
    text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned()
}

/// Referer du navigateur sous le prefixe (« https://serveur/api/stations/X/ui/stereotool/js/a.js ») ramene a l'adresse de Stereo Tool
/// (« http://127.0.0.1:port/js/a.js ») ; hors du prefixe ou illisible : `None`, l'en-tete n'est pas transmis.
pub fn upstream_referer(referer: &str, port: u16, prefix: &str) -> Option<String> {
    let address = url::Url::parse(referer).ok()?;
    let (path, prefix) = (address.path(), encode_path(prefix));
    let origin = upstream_origin(port);
    if path.eq_ignore_ascii_case(prefix.trim_end_matches('/')) {
        return Some(format!("{origin}/"));
    }
    let start = path.get(..prefix.len()).filter(|start| start.eq_ignore_ascii_case(&prefix))?;
    let query = address.query().map(|q| format!("?{q}")).unwrap_or_default();
    Some(format!("{origin}/{}{query}", &path[start.len()..]))
}

fn rewrite_location(location: &str, port: u16, prefix: &str) -> String {
    for origin in [format!("http://127.0.0.1:{port}/"), format!("http://localhost:{port}/")] {
        if location
            .get(..origin.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(&origin))
        {
            return format!("{prefix}{}", &location[origin.len()..]);
        }
    }
    match location.strip_prefix('/') {
        Some(rest) if !rest.starts_with('/') && !location.starts_with(prefix) => format!("{prefix}{rest}"),
        _ => location.to_owned(),
    }
}

/// Un cookie de l'interface pose a la racine reste sous le prefixe.
fn rewrite_cookie(cookie: &str, prefix: &str) -> String {
    static ROOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)path=/(;|$)").expect("expression constante"));
    let path = prefix.trim_end_matches('/');
    ROOT.replace_all(cookie, |m: &Captures<'_>| format!("path={path}{}", &m[1]))
        .into_owned()
}

/// Balise base, liens absolus du site sous le prefixe, script de reecriture des URL construites en JavaScript.
pub fn rewrite_html(html: &str, prefix: &str, port: u16) -> String {
    static LOCAL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)https?://(?:127\.0\.0\.1|localhost):(\d+)/").expect("expression constante"));
    static LINK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)(\s(?:src|href|action|data-src)\s*=\s*["'])/"#).expect("expression constante"));
    static HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<head(?:\s[^>]*)?>").expect("expression constante"));
    let port = port.to_string();
    let html = LOCAL.replace_all(html, |m: &Captures<'_>| if m[1] == port { prefix } else { &m[0] }.to_owned());
    let html = LINK.replace_all(&html, |m: &Captures<'_>| {
        let start = m.get_match().end() - 1;
        let link = &html[start..];
        // « //autre.site/ » n'est pas de ce site ; un lien deja sous le prefixe y reste.
        if link.starts_with("//") || link.starts_with(prefix) {
            m[0].to_owned()
        } else {
            format!("{}{prefix}", &m[1])
        }
    });
    let inject = format!("<base href=\"{prefix}\"><script>{}</script>", SHIM.replace("__PREFIX__", prefix));
    let at = HEAD.find(&html).map_or(0, |head| head.end());
    format!("{}{inject}{}", &html[..at], &html[at..])
}

/// Reecrit, cote navigateur, les URL du site construites en JavaScript (WebSocket, fetch, XMLHttpRequest, EventSource).
const SHIM: &str = concat!(
    "(function(){var P='__PREFIX__';function fix(u){try{if(typeof u!=='string'){if(u&&u.url)return u;return u;}",
    "var a=new URL(u,location.href);var same=a.hostname===location.hostname||a.hostname==='127.0.0.1'||a.hostname==='localhost';",
    "if(!same)return u;if(a.pathname.indexOf(P)!==0)a.pathname=P+a.pathname.replace(/^\\//,'');a.host=location.host;",
    "if(location.protocol==='https:'){if(a.protocol==='ws:')a.protocol='wss:';if(a.protocol==='http:')a.protocol='https:';}return a.toString();}catch(e){return u;}}",
    "var W=window.WebSocket;if(W){var N=function(u,p){return p===undefined?new W(fix(u)):new W(fix(u),p);};N.prototype=W.prototype;",
    "N.CONNECTING=0;N.OPEN=1;N.CLOSING=2;N.CLOSED=3;window.WebSocket=N;}",
    "var F=window.fetch;if(F){window.fetch=function(i,o){return F.call(this,typeof i==='string'?fix(i):i,o);};}",
    "var X=XMLHttpRequest.prototype.open;XMLHttpRequest.prototype.open=function(m,u){arguments[1]=fix(u);return X.apply(this,arguments);};",
    "var E=window.EventSource;if(E){window.EventSource=function(u,o){return new E(fix(u),o);};}})();"
);

fn page(status: StatusCode, title: &str, text: &str) -> Response {
    let (title, text) = (html_encode(title), html_encode(text));
    let html = format!(
        "<!doctype html><html lang=\"fr\"><head><meta charset=\"utf-8\"><title>{title}</title><style>body{{font-family:Segoe UI,sans-serif;background:#1b1d21;\
         color:#e8e8e8;padding:48px}}h1{{font-size:22px}}p{{font-size:15px;max-width:640px}}</style></head><body><h1>{title}</h1><p>{text}</p></body></html>"
    );
    let mut response = html_reply(status, html);
    set_static(&mut response, CACHE_CONTROL, "no-store");
    response
}

// ------------------------------------------------------------------ relais WebSocket

fn is_web_socket(ctx: &Ctx) -> bool {
    let has = |name: HeaderName, word: &str| {
        let values = ctx.parts.headers.get_all(name);
        let mut words = values.iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(','));
        words.any(|w| w.trim().eq_ignore_ascii_case(word))
    };
    ctx.method() == Method::GET
        && has(UPGRADE, "websocket")
        && has(CONNECTION, "upgrade")
        && has(SEC_WEBSOCKET_VERSION, "13")
        && ctx.parts.headers.contains_key(SEC_WEBSOCKET_KEY)
        && ctx.parts.extensions.get::<OnUpgrade>().is_some()
}

/// Ouvre le WebSocket chez Stereo Tool avec la poignee de main du navigateur, puis relaie les octets dans les deux sens : rien ne s'accumule ici.
async fn bridge(ctx: &mut Ctx, port: u16, watch: Watch) -> Result<Response, Broken> {
    let mut request = Request::builder().uri(upstream_target(ctx)).body(Body::empty())?;
    let headers = request.headers_mut();
    headers.insert(HOST, HeaderValue::from_str(&format!("127.0.0.1:{port}"))?);
    headers.insert(ORIGIN, HeaderValue::from_str(&upstream_origin(port))?);
    headers.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
    headers.insert(UPGRADE, HeaderValue::from_static("websocket"));
    for name in [SEC_WEBSOCKET_VERSION, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_PROTOCOL] {
        for value in ctx.parts.headers.get_all(&name) {
            headers.append(&name, value.clone());
        }
    }
    let mut answer = send(port, request).await?;
    if answer.status() != StatusCode::SWITCHING_PROTOCOLS {
        return Err(format!("WebSocket refuse ({})", answer.status()).into());
    }
    let down = ctx.parts.extensions.remove::<OnUpgrade>().ok_or("connexion sans WebSocket")?;
    let up = hyper::upgrade::on(&mut answer);
    let mut response = empty(StatusCode::SWITCHING_PROTOCOLS);
    set_static(&mut response, CONNECTION, "Upgrade");
    set_static(&mut response, UPGRADE, "websocket");
    for name in [SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_PROTOCOL] {
        if let Some(value) = answer.headers().get(&name) {
            response.headers_mut().insert(name, value.clone());
        }
    }
    let closing = watch.services.stereo_tool_ui.closing.clone();
    tokio::spawn(async move {
        let relay = async {
            if let (Ok(down), Ok(up)) = tokio::join!(down, up) {
                relay(TokioIo::new(down), TokioIo::new(up)).await;
            }
        };
        tokio::select! {
            () = relay => {}
            () = watch.withdrawn() => {}
            () = closing.cancelled() => {}
        }
    });
    Ok(response)
}

async fn relay(down: impl AsyncRead + AsyncWrite, up: impl AsyncRead + AsyncWrite) {
    let ((mut from_down, mut to_down), (mut from_up, mut to_up)) = (split(down), split(up));
    let sent = async {
        _ = copy(&mut from_down, &mut to_up).await;
        _ = to_up.shutdown().await;
    };
    let received = async {
        _ = copy(&mut from_up, &mut to_down).await;
        _ = to_down.shutdown().await;
    };
    let (mut sent, mut received) = (std::pin::pin!(sent), std::pin::pin!(received));
    // Un cote ferme : l'autre relaie la fermeture (poignee de main complete), puis la connexion est coupee.
    tokio::select! {
        () = &mut sent => { _ = tokio::time::timeout(CLOSE_TIMEOUT, received).await; }
        () = &mut received => { _ = tokio::time::timeout(CLOSE_TIMEOUT, sent).await; }
    }
}
