//! Serveurs simulés sans réseau : une réponse par requête, et la liste des requêtes reçues.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use radio_automation::{Clock, SystemClock};
use radio_client_core::api::api_client::{ApiClient, ApiClientOptions, token_times};
use radio_client_core::api::transport::{HttpRequest, HttpResponse, HttpTransport};
use radio_client_core::{Error, Result};
use radio_contracts::json::{self, Wire};
use radio_contracts::{
    AirLockDto, ApiErrorDto, DateTime, DateTimeKind, EncoderStatusDto, HeartbeatResponse, LoginRequest, LoginResponse, ServerInfoDto,
    StationStateDto, StationSummaryDto, UserDto, UserRole, contract_version,
};
use serde::Serialize;
use url::Url;

/// Ce que rend une route : une réponse, ou une panne (réseau coupé).
pub type Answer = Result<HttpResponse>;
type Route = dyn Fn(&str, &str, &str) -> Option<Answer> + Send + Sync;

#[derive(Debug, Clone)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub body: String,
}

/// Réponse par (méthode, chemin et requête, corps) ; sans réponse : 404 sans corps, comme une route inconnue d'un serveur antérieur.
pub struct FakeApi {
    pub requests: Mutex<Vec<Seen>>,
    route: Mutex<Arc<Route>>,
    /// Temps de réponse des routes dont le chemin contient ce texte.
    pub latency: Mutex<Option<(&'static str, Duration)>>,
}

pub fn ok<T: Wire + Serialize>(value: &T) -> Option<Answer> {
    with_status(200, value)
}

pub fn with_status<T: Wire + Serialize>(status: u16, value: &T) -> Option<Answer> {
    Some(Ok(HttpResponse::json(status, json::WEB.to_vec(value).unwrap())))
}

pub fn error(status: u16, error: &str, detail: &str) -> Option<Answer> {
    let refusal = ApiErrorDto {
        error: error.to_owned(),
        detail: Some(detail.to_owned()),
        ..ApiErrorDto::default()
    };
    with_status(status, &refusal)
}

pub fn bare(status: u16) -> Option<Answer> {
    Some(Ok(HttpResponse::new(status, Default::default(), "")))
}

pub fn cut() -> Option<Answer> {
    Some(Err(Error::Http("liaison coupée".to_owned())))
}

pub fn user(role: UserRole) -> UserDto {
    UserDto {
        id: 1,
        username: "julie".to_owned(),
        display_name: "Julie".to_owned(),
        role,
        is_enabled: true,
        ..UserDto::default()
    }
}

impl FakeApi {
    pub fn new(route: impl Fn(&str, &str, &str) -> Option<Answer> + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(FakeApi {
            requests: Mutex::default(),
            route: Mutex::new(Arc::new(route)),
            latency: Mutex::default(),
        })
    }

    /// Un serveur du contrat donné, avec une session ouverte par « julie », administratrice.
    pub async fn modern(
        contract: &'static str,
        more: impl Fn(&str, &str, &str) -> Option<Answer> + Send + Sync + 'static,
    ) -> (Arc<Self>, Arc<ApiClient>) {
        Self::with_timeout(contract, None, more).await
    }

    pub async fn with_timeout(
        contract: &'static str,
        timeout: Option<Duration>,
        more: impl Fn(&str, &str, &str) -> Option<Answer> + Send + Sync + 'static,
    ) -> (Arc<Self>, Arc<ApiClient>) {
        let server = Self::new(move |method, path, body| match path {
            "/api/auth/login" => ok(&LoginResponse {
                token: "a.b.c".to_owned(),
                expires_utc: DateTime::utc(2099, 1, 1, 0, 0, 0),
                user: user(UserRole::Admin),
                server_contract: contract.to_owned(),
                ..LoginResponse::default()
            }),
            _ => more(method, path, body),
        });
        let api = server.client(timeout);
        api.login("julie", "secret", None, false).await.unwrap();
        (server, api)
    }

    pub fn client(self: &Arc<Self>, timeout: Option<Duration>) -> Arc<ApiClient> {
        let options = ApiClientOptions {
            timeout,
            transport: Some(self.clone()),
            ..ApiClientOptions::default()
        };
        ApiClient::with(Url::parse("http://serveur.test/").unwrap(), options)
    }

    pub fn answer(&self, route: impl Fn(&str, &str, &str) -> Option<Answer> + Send + Sync + 'static) {
        *self.route.lock().unwrap() = Arc::new(route);
    }

    pub fn seen(&self, method: &str, contains: &str) -> Vec<Seen> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .filter(|r| r.method == method && r.path.contains(contains))
            .cloned()
            .collect()
    }

    pub fn asked(&self, contains: &str) -> bool {
        self.requests.lock().unwrap().iter().any(|r| r.path.contains(contains))
    }

    pub fn last(&self) -> Seen {
        self.requests.lock().unwrap().last().unwrap().clone()
    }
}

fn path_and_query(url: &Url) -> String {
    match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    }
}

async fn body_text(request: &HttpRequest) -> String {
    match &request.body {
        Some(body) => String::from_utf8_lossy(&body.read().await.unwrap()).into_owned(),
        None => String::new(),
    }
}

#[async_trait]
impl HttpTransport for FakeApi {
    async fn send(&self, request: HttpRequest) -> Answer {
        let path = path_and_query(&request.url);
        let body = body_text(&request).await;
        let method = request.method.to_string();
        self.requests.lock().unwrap().push(Seen {
            method: method.clone(),
            path: path.clone(),
            body: body.clone(),
        });
        let wait = self.latency.lock().unwrap().filter(|(route, _)| path.contains(route));
        if let Some((_, wait)) = wait {
            tokio::time::sleep(wait).await;
        }
        let route = self.route.lock().unwrap().clone();
        route(&method, &path, &body).unwrap_or_else(|| bare(404).unwrap())
    }
}

/// Jetons au format JWT compact : charge utile lisible (iat, exp), signature factice (le poste ne la vérifie jamais).
pub fn jwt(issued: DateTime, expires: DateTime, serial: u32) -> String {
    let b64 = |json: &str| URL_SAFE_NO_PAD.encode(json);
    let seconds = |date: DateTime| date.naive().and_utc().timestamp();
    let payload = format!(
        r#"{{"sub":"1","name":"julie","iat":{},"exp":{},"n":{serial}}}"#,
        seconds(issued),
        seconds(expires)
    );
    format!("{}.{}.c2lnbmF0dXJl", b64(r#"{"alg":"HS256","typ":"JWT"}"#), b64(&payload))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged {
    pub request: String,
    pub bearer: Option<String>,
    /// 0 : panne réseau.
    pub status: u16,
}

/// Serveur d'API simulé pour le renouvellement du jeton : connexion (mot de passe « secret »), POST /api/auth/refresh, et juste ce qu'il faut de station pour faire tourner la session. Pannes
/// pilotables : tout refuser, statut ou coupure du renouvellement, route toujours refusée.
pub struct TokenServer {
    serial: AtomicU32,
    pub log: Mutex<Vec<Logged>>,
    pub valid: Mutex<HashSet<String>>,
    clock: Arc<dyn Clock>,
    pub faults: Mutex<Faults>,
}

#[derive(Clone)]
pub struct Faults {
    pub role: UserRole,
    pub stations: Vec<&'static str>,
    /// Tout appel authentifié (renouvellement compris) est refusé en 401.
    pub reject_all: bool,
    pub refresh_status: Option<u16>,
    /// Réseau coupé pendant le renouvellement.
    pub refresh_cut: bool,
    /// Route toujours refusée en 401, quel que soit le jeton.
    pub always_refused: Option<&'static str>,
    /// Jeton refusé partout sauf sur /api/auth (expiré en vol).
    pub refused_token: Option<String>,
}

impl TokenServer {
    pub fn new() -> Arc<Self> {
        Self::with_clock(Arc::new(SystemClock))
    }

    pub fn with_clock(clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(TokenServer {
            serial: AtomicU32::new(0),
            log: Mutex::default(),
            valid: Mutex::default(),
            clock,
            faults: Mutex::new(Faults {
                role: UserRole::Host,
                stations: vec!["RADIO1"],
                reject_all: false,
                refresh_status: None,
                refresh_cut: false,
                always_refused: None,
                refused_token: None,
            }),
        })
    }

    pub fn client(self: &Arc<Self>) -> Arc<ApiClient> {
        let options = ApiClientOptions {
            transport: Some(self.clone()),
            ..ApiClientOptions::default()
        };
        ApiClient::with(Url::parse("http://serveur:8080").unwrap(), options)
    }

    pub fn set(&self, change: impl FnOnce(&mut Faults)) {
        change(&mut self.faults.lock().unwrap());
    }

    pub fn accept(&self, token: &str) {
        self.valid.lock().unwrap().insert(token.to_owned());
    }

    pub fn count(&self, ends_with: &str) -> usize {
        self.log.lock().unwrap().iter().filter(|l| l.request.ends_with(ends_with)).count()
    }

    pub fn sent(&self) -> usize {
        self.log.lock().unwrap().len()
    }

    pub fn requests(&self) -> Vec<String> {
        self.log.lock().unwrap().iter().map(|l| l.request.clone()).collect()
    }

    fn issue(&self) -> String {
        const SECOND: i64 = 10_000_000;
        let now = self.clock.utc_now().ticks();
        let now = now - now % SECOND;
        let at = |ticks| DateTime::from_ticks(ticks, DateTimeKind::Utc);
        let token = jwt(
            at(now),
            at(now + 12 * 3600 * SECOND),
            self.serial.fetch_add(1, Ordering::SeqCst) + 1,
        );
        self.accept(&token);
        token
    }

    fn login(&self, faults: &Faults) -> LoginResponse {
        let token = self.issue();
        LoginResponse {
            expires_utc: token_times::read(Some(&token)).1.unwrap(),
            token,
            user: user(faults.role),
            stations: stations(faults),
            server_contract: contract_version::full(),
            ..LoginResponse::default()
        }
    }

    fn route(&self, path: &str, bearer: Option<&str>, body: &str) -> Option<Answer> {
        let faults = self.faults.lock().unwrap().clone();
        let refused = || error(401, "non authentifié", "jeton absent, invalide ou expiré");
        let known = bearer.is_some_and(|b| !faults.reject_all && self.valid.lock().unwrap().contains(b));
        match path {
            "/api/version" => {
                return ok(&ServerInfoDto {
                    contract: contract_version::full(),
                    ..ServerInfoDto::default()
                });
            }
            "/api/auth/login" => {
                let request: LoginRequest = json::WEB.from_str(body).unwrap();
                return if request.password == "secret" {
                    ok(&self.login(&faults))
                } else {
                    error(401, "identifiants refusés", "")
                };
            }
            "/api/auth/refresh" => {
                return match faults.refresh_status {
                    _ if faults.refresh_cut => cut(),
                    Some(status) => error(status, "refus simulé", ""),
                    None if !known => refused(),
                    None => ok(&self.login(&faults)),
                };
            }
            _ => {}
        }
        if !known || faults.always_refused == Some(path) || (faults.refused_token.is_some() && faults.refused_token.as_deref() == bearer) {
            return refused();
        }
        match path {
            "/api/auth/me" => {
                let me = format!(
                    r#"{{"user":{},"stations":{}}}"#,
                    json::WEB.to_string(&user(faults.role)).unwrap(),
                    json::WEB.to_string(&stations(&faults)).unwrap()
                );
                Some(Ok(HttpResponse::json(200, me)))
            }
            "/api/stations" => ok(&stations(&faults)),
            "/api/files/pige" => Some(Ok(HttpResponse::new(200, Default::default(), vec![1, 2, 3, 4]))),
            p if p.ends_with("/state") => ok(&StationStateDto {
                station_id: 1,
                station_code: "RADIO1".to_owned(),
                lock: AirLockDto::free(1),
                ..StationStateDto::default()
            }),
            p if p.ends_with("/heartbeat") => ok(&HeartbeatResponse {
                accepted: true,
                lock: AirLockDto::free(1),
                ..HeartbeatResponse::default()
            }),
            p if p.ends_with("/encoders/status") => ok(&Vec::<EncoderStatusDto>::new()),
            p if p.ends_with("/upload") => Some(Ok(HttpResponse::json(200, body.len().to_string()))),
            _ => error(404, "inconnu", path),
        }
    }
}

fn stations(faults: &Faults) -> Vec<StationSummaryDto> {
    let one = |(id, code): (i32, &&str)| StationSummaryDto {
        id,
        code: (*code).to_owned(),
        name: format!("Ma Radio {code}"),
        time_zone: "Europe/Paris".to_owned(),
        is_enabled: true,
        ..StationSummaryDto::default()
    };
    (1..).zip(&faults.stations).map(one).collect()
}

#[async_trait]
impl HttpTransport for TokenServer {
    async fn send(&self, request: HttpRequest) -> Answer {
        let body = body_text(&request).await;
        let bearer = request
            .headers
            .get("Authorization")
            .map(|v| v.to_str().unwrap().trim_start_matches("Bearer ").to_owned());
        tokio::task::yield_now().await;
        let answer = self.route(request.url.path(), bearer.as_deref(), &body).unwrap();
        self.log.lock().unwrap().push(Logged {
            request: format!("{} {}", request.method, request.url.path()),
            bearer,
            status: answer.as_ref().map_or(0, |r| r.status),
        });
        answer
    }
}
