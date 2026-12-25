//! Client HTTP de l'API du serveur. Porte de `ApiClient.cs`.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, absolute};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use radio_audio::TimeSpan;
use radio_automation::{DateTimeSpans, Event};
use radio_contracts::json::{self, In, Wire};
use radio_contracts::{
    ApiErrorDto, DateTime, DateTimeKind, LoginRequest, LoginResponse, LogoutRequest, ServerHealthDto, ServerInfoDto, SessionResumeRequest,
    StationSummaryDto, TotpEnrollConfirmRequest, TotpEnrollConfirmResponse, TotpEnrollRequest, TotpEnrollmentDto, TotpSessionRequest,
    TotpVerifyRequest, UserDto, contract_version, session_contract,
};
use reqwest::Method;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, RANGE, USER_AGENT};
use serde::Serialize;
use tokio::time::timeout;
use url::Url;

use super::server_certificate_policy::ServerCertificatePolicy;
use super::transport::{self, HttpBody, HttpRequest, HttpResponse, HttpTransport, NetTransport, Upload, UploadSource};
use crate::client_json::MeResponse;
use crate::error::{ApiError, Error, Result};
use crate::files::{self, lock};
use crate::runtime::{Progress, blocking, report};

/// Après un échec réseau du renouvellement, les 401 suivants ne relancent pas de tentative pendant ce délai.
pub const RECOVERY_COOLDOWN: TimeSpan = TimeSpan::from_secs(30);
/// Borne d'un envoi multipart (voice track) : sans le délai de 15 s des appels ordinaires, mais pas sans limite.
pub const MULTIPART_LIMIT: Duration = Duration::from_secs(600);
/// Délai d'un appel ordinaire, réponse comprise.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
const LOGOUT_LIMIT: Duration = Duration::from_secs(5);

/// Jeton renouvelé : le neuf, et sa fin de validité.
#[derive(Clone, PartialEq, Eq)]
pub struct TokenRenewal {
    pub token: String,
    pub expires_utc: DateTime,
}

impl fmt::Debug for TokenRenewal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TokenRenewal(jusqu'au {})", self.expires_utc)
    }
}

/// Client de l'API : en-tête de contrat sur chaque appel, jeton porteur après connexion, JSON camelCase, erreurs typées. Une instance par serveur ; les magasins et la liaison de station
/// s'appuient dessus. En https, le certificat du serveur passe par la [`ServerCertificatePolicy`] du poste (TOFU, ADR-0039), que le WebSocket réutilise.
///
/// Jeton (ADR-0016) : l'expiration est conservée (réponse du serveur, ou champ exp du jeton repris), [`refresh`](Self::refresh) le renouvelle (POST /api/auth/refresh, contrat 1.3). Un appel
/// authentifié qui reçoit 401 tente UNE fois de renouveler puis rejoue la requête une seule fois ; si le renouvellement est refusé, la session est expirée :
/// [`session_expired`](Self::session_expired) est levé une fois et plus aucun appel authentifié ne part vers le serveur jusqu'à une nouvelle connexion ([`login`](Self::login)).
///
/// Lâcher le futur d'un appel l'annule.
pub struct ApiClient {
    base: Url,
    certificates: Option<Arc<ServerCertificatePolicy>>,
    transport: Arc<dyn HttpTransport>,
    timeout: Duration,
    refresh_gate: tokio::sync::Mutex<()>,
    session: Mutex<Session>,
    expired: AtomicBool,
    code_due: AtomicBool,
    last_recovery_failure: Mutex<Option<DateTime>>,
    token_renewed: Event<TokenRenewal>,
    session_expired: Event<()>,
    session_restored: Event<()>,
    code_due_raised: Event<()>,
    code_accepted: Event<()>,
}

#[derive(Default)]
struct Session {
    /// Jeton envoyé (celui d'une reprise en cours de vérification, puis celui de la session).
    bearer: Option<String>,
    token: Option<String>,
    expires_utc: Option<DateTime>,
    issued_utc: Option<DateTime>,
    user: Option<UserDto>,
    stations: Vec<StationSummaryDto>,
    server_contract: Option<String>,
    second_factor_due_utc: Option<DateTime>,
    second_factor_minutes: Option<i32>,
}

impl fmt::Debug for ApiClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ApiClient({})", self.base)
    }
}

/// Réglages d'un [`ApiClient`] ; les champs vides prennent la valeur du poste.
#[derive(Default)]
pub struct ApiClientOptions {
    pub timeout: Option<Duration>,
    /// Transport imposé (tests : serveur simulé) ; sinon le réseau, sous la politique de `certificates`.
    pub transport: Option<Arc<dyn HttpTransport>>,
    /// Politique de certificat du poste ; conservée pour le WebSocket.
    pub certificates: Option<Arc<ServerCertificatePolicy>>,
}

struct Call<'a> {
    method: Method,
    path: &'a str,
    body: Option<HttpBody>,
    /// Sans le délai des appels ordinaires : l'annulation vient de l'appelant.
    long: bool,
    /// Rend la main dès l'en-tête ; sinon le corps est lu en entier, dans le même délai.
    headers_only: bool,
    range_from: Option<u64>,
    /// Un flux qui ne revient pas à son début n'est pas rejoué.
    replayable: bool,
}

impl<'a> Call<'a> {
    fn new(method: Method, path: &'a str, body: Option<HttpBody>) -> Self {
        Call {
            method,
            path,
            body,
            long: false,
            headers_only: false,
            range_from: None,
            replayable: true,
        }
    }
}

impl ApiClient {
    pub fn new(base_address: Url, certificates: Option<Arc<ServerCertificatePolicy>>) -> Arc<Self> {
        Self::with(
            base_address,
            ApiClientOptions {
                certificates,
                ..ApiClientOptions::default()
            },
        )
    }

    pub fn with(base_address: Url, options: ApiClientOptions) -> Arc<Self> {
        let certificates = options.certificates;
        let transport = options
            .transport
            .unwrap_or_else(|| Arc::new(NetTransport::new(certificates.clone())));
        Arc::new(ApiClient {
            base: base_address,
            certificates,
            transport,
            timeout: options.timeout.unwrap_or(DEFAULT_TIMEOUT),
            refresh_gate: tokio::sync::Mutex::new(()),
            session: Mutex::default(),
            expired: AtomicBool::new(false),
            code_due: AtomicBool::new(false),
            last_recovery_failure: Mutex::default(),
            token_renewed: Event::new(),
            session_expired: Event::new(),
            session_restored: Event::new(),
            code_due_raised: Event::new(),
            code_accepted: Event::new(),
        })
    }

    pub fn base_address(&self) -> &Url {
        &self.base
    }

    /// Politique de certificat (`None` en http ou quand un transport a été imposé sans politique).
    pub fn certificates(&self) -> Option<&Arc<ServerCertificatePolicy>> {
        self.certificates.as_ref()
    }

    /// Vrai en https : liaison chiffrée (REST et WebSocket).
    pub fn is_encrypted(&self) -> bool {
        self.base.scheme() == "https"
    }

    pub fn token(&self) -> Option<String> {
        lock(&self.session).token.clone()
    }

    pub fn is_authenticated(&self) -> bool {
        lock(&self.session).token.is_some()
    }

    /// Fin de validité du jeton (UTC) : réponse du serveur à la connexion et au renouvellement, champ exp d'un jeton repris ; `None` si inconnue.
    pub fn expires_utc(&self) -> Option<DateTime> {
        lock(&self.session).expires_utc
    }

    /// Émission du jeton (UTC, champ iat) : avec [`expires_utc`](Self::expires_utc), donne la durée de vie qui cale le renouvellement ; `None` si inconnue.
    pub fn issued_utc(&self) -> Option<DateTime> {
        lock(&self.session).issued_utc
    }

    pub fn user(&self) -> Option<UserDto> {
        lock(&self.session).user.clone()
    }

    /// Le compte connecté a ce droit sur la station (le serveur le vérifie de toute façon : 403).
    pub(super) fn allows(&self, permission: &str, station: &str) -> bool {
        lock(&self.session)
            .user
            .as_ref()
            .is_some_and(|u| u.access().can(permission, Some(station)))
    }

    /// Stations données par la dernière connexion, le dernier renouvellement ou la dernière lecture.
    pub fn stations(&self) -> Vec<StationSummaryDto> {
        lock(&self.session).stations.clone()
    }

    /// Session expirée (jeton refusé, renouvellement impossible) : les appels authentifiés échouent sans partir, jusqu'à [`login`](Self::login).
    pub fn is_session_expired(&self) -> bool {
        self.expired.load(Ordering::SeqCst)
    }

    /// Jeton renouvelé (proactif ou après un 401). Levé hors de tout verrou, sur le thread de l'appel.
    pub fn token_renewed(&self) -> &Event<TokenRenewal> {
        &self.token_renewed
    }

    /// Session expirée : levé une seule fois (jusqu'à la connexion suivante), sur le thread de l'appel refusé. Les abonnés ne rappellent pas l'API de façon synchrone.
    pub fn session_expired(&self) -> &Event<()> {
        &self.session_expired
    }

    /// Nouvelle connexion réussie après une expiration (bouton « Se reconnecter ») : les boucles arrêtées peuvent repartir.
    pub fn session_restored(&self) -> &Event<()> {
        &self.session_restored
    }

    /// Contrat annoncé par le serveur à la dernière connexion ou au dernier renouvellement (« 1.23 ») ; `None` avant.
    pub fn server_contract(&self) -> Option<String> {
        lock(&self.session).server_contract.clone()
    }

    /// Mineur du contrat du serveur (23 pour « 1.23 ») ; 0 s'il est inconnu.
    pub fn server_contract_minor(&self) -> i32 {
        let session = lock(&self.session);
        let minor = session.server_contract.as_deref().and_then(|c| c.split('.').nth(1));
        minor
            .filter(|m| m.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|m| m.parse().ok())
            .unwrap_or(0)
    }

    /// Le serveur connaît les sessions des postes (contrat 1.23) : reprise sans mot de passe, déconnexion, code redemandé.
    pub fn server_has_sessions(&self) -> bool {
        self.server_contract_minor() >= session_contract::FIRST_CONTRACT_MINOR
    }

    /// Échéance du code du téléphone sur cette session (contrat 1.23, UTC) ; `None` : rien n'est redemandé (ou serveur plus ancien).
    pub fn second_factor_due_utc(&self) -> Option<DateTime> {
        lock(&self.session).second_factor_due_utc
    }

    /// Intervalle du code redemandé, en minutes, pour l'écran ; `None` si inconnu.
    pub fn second_factor_minutes(&self) -> Option<i32> {
        lock(&self.session).second_factor_minutes
    }

    /// Le serveur a refusé un geste parce que le code du téléphone est dû (403 totp_session_required), jusqu'au code.
    pub fn is_code_due(&self) -> bool {
        self.code_due.load(Ordering::SeqCst)
    }

    /// Le serveur vient de dire que le code est dû (premier refus 403 totp_session_required) : l'écran le demande. Levé une fois jusqu'au code.
    pub fn code_due(&self) -> &Event<()> {
        &self.code_due_raised
    }

    /// Code accepté (contrat 1.23) : l'échéance repart, les gestes reviennent.
    pub fn code_accepted(&self) -> &Event<()> {
        &self.code_accepted
    }

    // ------------------------------------------------------------------ connexion

    /// `remember` : « Rester connecté » (contrat 1.23), la réponse porte un jeton de renouvellement ; un serveur plus ancien ignore la demande.
    pub async fn login(&self, username: &str, password: &str, client_name: Option<&str>, remember: bool) -> Result<LoginResponse> {
        let request = LoginRequest {
            username: username.to_owned(),
            password: password.to_owned(),
            client_name: client_name.map(str::to_owned),
            remember: remember.then_some(true),
        };
        let response: LoginResponse = self.post("/api/auth/login", &request).await?;
        self.adopt_login(&response);
        Ok(response)
    }

    /// Deuxième étape de la connexion (contrat 1.20, ADR-0056 du serveur) : code à 6 chiffres ou code de secours ; la session s'ouvre comme par [`login`](Self::login).
    pub async fn verify_totp(&self, challenge: &str, code: &str, client_name: Option<&str>, remember: bool) -> Result<LoginResponse> {
        let request = TotpVerifyRequest {
            challenge: challenge.to_owned(),
            code: code.to_owned(),
            client_name: client_name.map(str::to_owned),
            remember: remember.then_some(true),
        };
        let response: LoginResponse = self.post("/api/auth/totp/verify", &request).await?;
        self.adopt_login(&response);
        Ok(response)
    }

    /// Reprise d'une session « Rester connecté » au démarrage (contrat 1.23, POST /api/auth/resume) : le jeton de renouvellement gardé par le poste, et le code du téléphone quand le serveur
    /// l'a demandé ([`ApiError::is_code_due`]). Jamais de mot de passe. Session terminée : [`ApiError::is_session_ended`].
    pub async fn resume_session(&self, renewal_token: &str, client_name: Option<&str>, code: Option<&str>) -> Result<LoginResponse> {
        let request = SessionResumeRequest {
            renewal_token: renewal_token.to_owned(),
            client_name: client_name.map(str::to_owned),
            code: code.map(str::trim).filter(|c| !c.is_empty()).map(str::to_owned),
        };
        let response: LoginResponse = self.post("/api/auth/resume", &request).await?;
        self.adopt_login(&response);
        Ok(response)
    }

    /// Code du téléphone redemandé sur la session ouverte (contrat 1.23, POST /api/auth/totp/session) : 6 chiffres ou code de secours. Jeton neuf et nouvelle échéance ; les gestes reviennent
    /// ([`code_accepted`](Self::code_accepted)). Le jeton neuf suit le même chemin qu'un renouvellement ([`token_renewed`](Self::token_renewed)).
    pub async fn confirm_session_code(&self, code: &str) -> Result<LoginResponse> {
        let request = TotpSessionRequest {
            code: code.trim().to_owned(),
        };
        let response: LoginResponse = self.post("/api/auth/totp/session", &request).await?;
        self.adopt(&response);
        self.code_due.store(false, Ordering::SeqCst);
        self.code_accepted.raise(&());
        self.raise_renewed(&response);
        Ok(response)
    }

    /// « Se déconnecter » (contrat 1.23, POST /api/auth/logout) : le serveur termine la session de ce jeton, et celle de `renewal_token` s'il est donné. Au mieux : un serveur plus ancien,
    /// injoignable ou lent n'empêche pas le poste d'oublier sa session (faux rendu). Ce client ne sert plus ensuite.
    pub async fn logout(&self, renewal_token: Option<&str>) -> bool {
        if !self.server_has_sessions() && renewal_token.is_none() {
            return false;
        }
        let Ok(body) = json_body(&LogoutRequest {
            renewal_token: renewal_token.map(str::to_owned),
        }) else {
            return false;
        };
        let call = Call::new(Method::POST, "/api/auth/logout", Some(body));
        let bearer = lock(&self.session).bearer.clone();
        matches!(timeout(LOGOUT_LIMIT, self.exchange(&call, bearer.as_deref())).await, Ok(Ok(r)) if r.is_success())
    }

    /// Première connexion d'un compte sans appli reliée (contrat 1.20) : la clé et le QR code à montrer ; aucune session pour l'instant.
    pub async fn begin_totp_enrollment(&self, challenge: &str) -> Result<TotpEnrollmentDto> {
        let request = TotpEnrollRequest {
            challenge: challenge.to_owned(),
        };
        self.post("/api/auth/totp/enroll", &request).await
    }

    /// Premier code de l'appli (contrat 1.20) : l'enrôlement devient effectif, la session s'ouvre, et les codes de secours arrivent, cette seule fois.
    pub async fn confirm_totp_enrollment(
        &self,
        challenge: &str,
        code: &str,
        client_name: Option<&str>,
        remember: bool,
    ) -> Result<TotpEnrollConfirmResponse> {
        let request = TotpEnrollConfirmRequest {
            challenge: challenge.to_owned(),
            code: code.to_owned(),
            client_name: client_name.map(str::to_owned),
            remember: remember.then_some(true),
        };
        let response: TotpEnrollConfirmResponse = self.post("/api/auth/totp/enroll/confirm", &request).await?;
        self.adopt_login(&response.login);
        Ok(response)
    }

    /// Une connexion aboutie : jeton neuf ; une session expirée repart ([`session_restored`](Self::session_restored)).
    fn adopt_login(&self, response: &LoginResponse) {
        self.adopt(response);
        self.code_due.store(false, Ordering::SeqCst);
        if self.expired.swap(false, Ordering::SeqCst) {
            *lock(&self.last_recovery_failure) = None;
            self.session_restored.raise(&());
        }
    }

    /// Reprend une session avec un jeton conservé (vérifié auprès du serveur) ; l'expiration est lue dans le jeton (champ exp, sans vérifier la signature). Faux : jeton refusé.
    pub async fn resume(&self, token: &str) -> Result<bool> {
        // Jusqu'à la réponse, ce jeton remplace celui de la session ; refusé, en échec ou abandonné, il s'efface.
        let mut attempt = BearerAttempt::begin(self, token);
        let me: MeResponse = match self.get("/api/auth/me").await {
            Ok(me) => me,
            Err(Error::Api(e)) if e.is_unauthorized() => return Ok(false),
            Err(e) => return Err(e),
        };
        let (issued, expires) = token_times::read(Some(token));
        let mut session = lock(&self.session);
        session.token = Some(token.to_owned());
        session.bearer = session.token.clone();
        session.issued_utc = issued;
        session.expires_utc = expires;
        session.user = Some(me.user);
        session.stations = me.stations;
        drop(session);
        attempt.accepted = true;
        self.expired.store(false, Ordering::SeqCst);
        Ok(true)
    }

    /// Client neuf repris sur le jeton de la session que tient `live` (changer d'antenne) : même jeton, donc même session sur le serveur. [`resume`](Self::resume) ne lit que le compte
    /// (GET /api/auth/me) ; ce que le serveur a dit de cette session (contrat 1.23, échéance et intervalle du code du téléphone, code déjà attendu) vient du client qui l'a ouverte. Sans
    /// cela, le poste se croyait face à un serveur sans sessions : jamais de volet du code et, passé l'échéance, plus aucun geste. Le renouvellement suivant ou le code accepté les
    /// remplacent par ce que dit le serveur. Autre compte : rien n'est repris.
    pub fn continue_session_of(&self, live: &ApiClient) {
        if std::ptr::eq(self, live) {
            return;
        }
        let (user, contract, due, minutes) = {
            let live = lock(&live.session);
            (
                live.user.as_ref().map(|u| u.id),
                live.server_contract.clone(),
                live.second_factor_due_utc,
                live.second_factor_minutes,
            )
        };
        let mut session = lock(&self.session);
        if session.user.as_ref().map(|u| u.id) != user {
            return;
        }
        session.server_contract = session.server_contract.take().or(contract);
        session.second_factor_due_utc = session.second_factor_due_utc.or(due);
        session.second_factor_minutes = session.second_factor_minutes.or(minutes);
        if live.is_code_due() {
            self.code_due.store(true, Ordering::SeqCst);
        }
    }

    // ------------------------------------------------------------------ renouvellement

    /// Renouvelle le jeton courant (POST /api/auth/refresh, contrat 1.3) : jeton, expiration, utilisateur, stations et en-têtes suivent, puis [`token_renewed`](Self::token_renewed).
    /// 401 (jeton expiré, compte désactivé ou supprimé) : la session est expirée ([`session_expired`](Self::session_expired)) et l'erreur le dit. 404 / 405 (serveur sans l'endpoint) et
    /// erreurs réseau : erreur rendue telle quelle, la session continue jusqu'à la fin de validité du jeton.
    pub async fn refresh(&self) -> Result<LoginResponse> {
        if self.is_session_expired() {
            return Err(session_expired_error());
        }
        let (response, expired_now) = {
            let _gate = self.refresh_gate.lock().await;
            self.refresh_core(false).await
        };
        if expired_now {
            self.session_expired.raise(&());
        }
        let response = response?;
        self.raise_renewed(&response);
        Ok(response)
    }

    /// Après un 401 reçu avec `rejected_token` alors que le poste se croyait authentifié : vrai si la requête peut être rejouée avec un jeton neuf. Un jeton déjà remplacé par un autre appel
    /// suffit ; sinon UNE tentative de renouvellement (sérialisée avec les autres). Un refus du renouvellement (4xx : 401, ou 404 / 405 d'un serveur sans l'endpoint) expire la session
    /// ([`session_expired`](Self::session_expired), une fois) ; un échec réseau ou 5xx la laisse en l'état mais bloque les tentatives pendant [`RECOVERY_COOLDOWN`].
    pub async fn try_recover(&self, rejected_token: &str) -> bool {
        if self.is_session_expired() || !self.is_authenticated() {
            return false;
        }
        let (response, expired_now) = {
            let _gate = self.refresh_gate.lock().await;
            if self.is_session_expired() {
                return false;
            }
            if self.token().is_some_and(|t| t != rejected_token) {
                return true;
            }
            if lock(&self.last_recovery_failure).is_some_and(|at| DateTime::utc_now().since(at) < RECOVERY_COOLDOWN) {
                return false;
            }
            let outcome = self.refresh_core(true).await;
            match &outcome.0 {
                Ok(_) => {}
                // Refus : la session est expirée, `refresh_core` l'a noté.
                Err(Error::Api(e)) if (400..500).contains(&e.status) => {}
                Err(_) => *lock(&self.last_recovery_failure) = Some(DateTime::utc_now()),
            }
            outcome
        };
        if expired_now {
            self.session_expired.raise(&());
        }
        match response {
            Ok(renewed) => {
                self.raise_renewed(&renewed);
                true
            }
            Err(_) => false,
        }
    }

    /// Appel du renouvellement lui-même, sous `refresh_gate`, jamais rejoué. Un 401 expire la session ; avec `any_refusal_expires` (après un 401 sur un appel), tout refus 4xx aussi (404 /
    /// 405 : serveur sans l'endpoint). Rend aussi « la session vient d'expirer », à annoncer une fois le verrou rendu.
    async fn refresh_core(&self, any_refusal_expires: bool) -> (Result<LoginResponse>, bool) {
        let Some(token) = self.token() else {
            return (Err(Error::InvalidOperation("Aucune session à renouveler".to_owned())), false);
        };
        let mut response = match self
            .exchange(&Call::new(Method::POST, "/api/auth/refresh", None), Some(&token))
            .await
        {
            Ok(response) => response,
            Err(e) => return (Err(e), false),
        };
        if !response.is_success() {
            let expires = response.status == 401 || (any_refusal_expires && (400..500).contains(&response.status));
            let expired_now = expires && !self.expired.swap(true, Ordering::SeqCst);
            return (Err(self.error(&mut response).await), expired_now);
        }
        let renewed = async {
            let bytes = response.bytes().await?;
            json::from_slice::<Option<LoginResponse>>(without_mark(&bytes))?
                .ok_or_else(|| ApiError::new(response.status, None, "réponse de renouvellement vide").into())
        };
        let renewed = renewed.await;
        if let Ok(renewed) = &renewed {
            self.adopt(renewed);
        }
        (renewed, false)
    }

    /// Réponse de connexion ou de renouvellement : jeton, compte, stations, et ce que dit le serveur de sa session (contrat, échéance du code). Le jeton neuf sert aux requêtes suivantes,
    /// WebSocket compris.
    fn adopt(&self, response: &LoginResponse) {
        let (issued, _) = token_times::read(Some(&response.token));
        let mut session = lock(&self.session);
        session.server_contract = Some(response.server_contract.clone());
        session.second_factor_due_utc = response.second_factor_due_utc.map(as_utc);
        session.second_factor_minutes = response.second_factor_minutes;
        session.issued_utc = Some(issued.unwrap_or_else(DateTime::utc_now));
        session.expires_utc = Some(as_utc(response.expires_utc));
        session.user = Some(response.user.clone());
        session.stations = response.stations.clone();
        session.token = Some(response.token.clone());
        session.bearer = Some(response.token.clone());
    }

    fn raise_renewed(&self, response: &LoginResponse) {
        self.token_renewed.raise(&TokenRenewal {
            token: response.token.clone(),
            expires_utc: as_utc(response.expires_utc),
        });
    }

    // ------------------------------------------------------------------ appels

    pub async fn version(&self) -> Result<ServerInfoDto> {
        self.get("/api/version").await
    }

    /// Stations autorisées et actives (GET /api/stations), avec leur hébergement depuis le contrat 1.15 (état, raison, flux) ; [`stations`](Self::stations) suit. Une station désactivée n'y
    /// est pas.
    pub async fn fetch_stations(&self) -> Result<Vec<StationSummaryDto>> {
        let list: Vec<StationSummaryDto> = self.get("/api/stations").await?;
        lock(&self.session).stations = list.clone();
        Ok(list)
    }

    /// Santé publique du serveur, sans contrat ni jeton ; lue aussi quand le serveur répond 503 (antenne en panne), car le bloc `tls` qui permet la bascule vers https y est quand même
    /// (ADR-0039).
    pub async fn health(&self) -> Result<ServerHealthDto> {
        let mut response = self.send(Call::new(Method::GET, "/api/health", None)).await?;
        if !matches!(response.status, 200 | 503) {
            return Err(self.error(&mut response).await);
        }
        let bytes = response.bytes().await?;
        json::from_slice::<Option<ServerHealthDto>>(without_mark(&bytes))?
            .ok_or_else(|| ApiError::new(response.status, None, "réponse de santé vide").into())
    }

    pub async fn get<T: Wire>(&self, path: &str) -> Result<T> {
        self.call(Call::new(Method::GET, path, None)).await
    }

    pub async fn get_string(&self, path: &str) -> Result<String> {
        let mut response = self.success(Call::new(Method::GET, path, None)).await?;
        let bytes = response.bytes().await?;
        Ok(response_text(&response.headers, &bytes))
    }

    /// Petite ressource binaire lue en mémoire (extrait de 30 s, pochette : quelques Mo au plus, bornés par le serveur), avec son type annoncé ; même jeton, même relance après un 401 que les
    /// autres appels.
    pub async fn get_bytes(&self, path: &str) -> Result<(Vec<u8>, Option<String>)> {
        let mut response = self.success(Call::new(Method::GET, path, None)).await?;
        let bytes = response.bytes().await?;
        Ok((bytes, media_type(&response.headers).map(str::to_owned)))
    }

    pub async fn post<T: Wire>(&self, path: &str, body: &(impl Serialize + ?Sized)) -> Result<T> {
        let call = Call::new(Method::POST, path, Some(json_body(body)?));
        self.call(call).await
    }

    /// POST d'une opération longue côté serveur (application d'un plan de station suivie de la régénération des heures à venir, contrat 1.12 : une trentaine de secondes sur une grande
    /// médiathèque) : sans le délai de 15 s des appels ordinaires, borné par `limit` ([`Error::Timeout`] au-delà).
    pub async fn post_long<T: Wire>(&self, path: &str, body: &(impl Serialize + ?Sized), limit: Duration) -> Result<T> {
        let call = Call {
            long: true,
            ..Call::new(Method::POST, path, Some(json_body(body)?))
        };
        timeout(limit, self.call(call)).await.unwrap_or_else(|_| Err(Error::timeout()))
    }

    /// POST dont la réponse ne se lit pas.
    pub async fn post_only(&self, path: &str, body: &(impl Serialize + ?Sized)) -> Result<()> {
        let call = Call::new(Method::POST, path, Some(json_body(body)?));
        self.success(call).await.map(drop)
    }

    pub async fn put<T: Wire>(&self, path: &str, body: &(impl Serialize + ?Sized)) -> Result<T> {
        let call = Call::new(Method::PUT, path, Some(json_body(body)?));
        self.call(call).await
    }

    /// PUT dont la réponse ne se lit pas.
    pub async fn put_only(&self, path: &str, body: &(impl Serialize + ?Sized)) -> Result<()> {
        let call = Call::new(Method::PUT, path, Some(json_body(body)?));
        self.success(call).await.map(drop)
    }

    pub async fn put_raw(&self, path: &str, content: &str, media_type: &str) -> Result<()> {
        self.success(Call::new(Method::PUT, path, Some(HttpBody::text(content, media_type))))
            .await
            .map(drop)
    }

    pub async fn post_raw<T: Wire>(&self, path: &str, content: &str, media_type: &str) -> Result<T> {
        self.call(Call::new(Method::POST, path, Some(HttpBody::text(content, media_type))))
            .await
    }

    pub async fn delete<T: Wire>(&self, path: &str) -> Result<T> {
        self.call(Call::new(Method::DELETE, path, None)).await
    }

    /// Envoi multipart (voice track : fiche JSON et WAV). Sans le délai de 15 s des appels ordinaires : un WAV de quelques minutes sur une liaison lente le dépasse, et un dépôt que le serveur
    /// enregistre juste après le délai était dit en échec, puis redéposé en double. Borné par [`MULTIPART_LIMIT`].
    pub async fn post_multipart<T: Wire>(&self, path: &str, meta_json: &str, file_name: &str, file: impl Into<UploadSource>) -> Result<T> {
        let source = Upload::new(file.into())?;
        let call = Call {
            long: true,
            replayable: source.replayable(),
            ..Call::new(Method::POST, path, Some(HttpBody::multipart(meta_json, file_name, source)?))
        };
        timeout(MULTIPART_LIMIT, self.call(call))
            .await
            .unwrap_or_else(|_| Err(Error::timeout()))
    }

    /// Envoie un flux brut en corps de requête sans délai global, avec la part envoyée (0..1) rapportée à mesure ; `length` = taille annoncée (`Content-Length`). Utilisé pour l'ajout de
    /// fichiers à la médiathèque (ADR-0035).
    pub async fn post_stream<T: Wire>(
        &self,
        path: &str,
        body: impl Into<UploadSource>,
        length: u64,
        progress: Option<&Progress<f64>>,
        media_type: &str,
    ) -> Result<T> {
        let source = Upload::new(body.into())?;
        let call = Call {
            long: true,
            replayable: source.replayable(),
            ..Call::new(
                Method::POST,
                path,
                Some(HttpBody::upload(source, length, progress.cloned(), media_type)),
            )
        };
        self.call(call).await
    }

    /// Télécharge une ressource vers un fichier local sans délai global, avec la part reçue (0..1) rapportée à mesure, et reprise d'un téléchargement interrompu : un « .part » déjà présent
    /// est complété par une requête de plage (Range) quand le serveur répond 206, sinon repris du début. Écriture atomique : le fichier final n'apparaît qu'entier.
    pub async fn download_file(&self, path: &str, local_path: &Path, progress: Option<&Progress<f64>>) -> Result<()> {
        let local_path = absolute(local_path)?;
        let part = files::with_suffix(&local_path, ".part");
        let (dir, found) = (local_path.clone(), part.clone());
        let mut existing = blocking(move || {
            files::create_parent(&dir)?;
            io::Result::Ok(fs::metadata(found).map_or(0, |m| m.len()))
        })
        .await?;
        let mut response = loop {
            let call = Call {
                long: true,
                headers_only: true,
                range_from: (existing > 0).then_some(existing),
                ..Call::new(Method::GET, path, None)
            };
            let mut response = self.send(call).await?;
            if response.status == 416 && existing > 0 {
                // Le « .part » dépasse le fichier du serveur (fichier remplacé) : on repart de zéro.
                existing = 0;
                continue;
            }
            if !response.is_success() {
                return Err(self.error(&mut response).await);
            }
            break response;
        };
        let resume = response.status == 206 && existing > 0;
        let mut done = if resume { existing } else { 0 };
        let total = response.content_length().map(|len| done + len).filter(|total| *total > 0);
        let share = |done: u64| total.map_or(0.0, |total| (done as f64 / total as f64).min(1.0));
        report(progress, share(done));
        let target = part.clone();
        let mut file = blocking(move || {
            let mut options = fs::OpenOptions::new();
            options.create(true);
            if resume {
                options.append(true)
            } else {
                options.write(true).truncate(true)
            };
            options.open(target)
        })
        .await?;
        while let Some(chunk) = response.next_chunk().await? {
            done += chunk.len() as u64;
            file = blocking(move || file.write_all(&chunk).map(|()| file)).await?;
            if total.is_some() {
                report(progress, share(done));
            }
        }
        blocking(move || {
            drop(file);
            fs::rename(part, local_path)
        })
        .await?;
        report(progress, 1.0);
        Ok(())
    }

    /// Télécharge un fichier de la médiathèque vers un chemin local (écriture atomique). Le délai ordinaire ne couvre que l'en-tête de la réponse.
    pub async fn download_media(&self, media_item_id: i64, local_path: &Path) -> Result<()> {
        let path = format!("/api/media/{media_item_id}/file");
        let call = Call {
            headers_only: true,
            ..Call::new(Method::GET, &path, None)
        };
        let mut response = self.success(call).await?;
        let local_path = absolute(local_path)?;
        let part = files::with_suffix(&local_path, ".part");
        let (dir, target) = (local_path.clone(), part.clone());
        let mut file = blocking(move || {
            files::create_parent(&dir)?;
            fs::File::create(target)
        })
        .await?;
        while let Some(chunk) = response.next_chunk().await? {
            file = blocking(move || file.write_all(&chunk).map(|()| file)).await?;
        }
        blocking(move || {
            drop(file);
            fs::rename(part, local_path)
        })
        .await?;
        Ok(())
    }

    // ------------------------------------------------------------------ envoi commun : jeton, 401, rejeu unique

    async fn call<T: Wire>(&self, call: Call<'_>) -> Result<T> {
        let mut response = self.success(call).await?;
        if response.status == 204 {
            return Ok(T::absent());
        }
        let bytes = response.bytes().await?;
        Ok(json::from_slice::<In<T>>(without_mark(&bytes))?.0)
    }

    async fn success(&self, call: Call<'_>) -> Result<HttpResponse> {
        let mut response = self.send(call).await?;
        if response.is_success() {
            Ok(response)
        } else {
            Err(self.error(&mut response).await)
        }
    }

    /// Toutes les requêtes passent ici. Session expirée : un appel authentifié échoue sans partir (aucune requête refusée de plus côté serveur). 401 sur un appel authentifié alors que le
    /// poste se croyait connecté : [`try_recover`](Self::try_recover) puis, s'il a abouti, un seul rejeu (corps rouvert ; un flux non rembobinable n'est pas rejoué). Jamais de boucle ; les
    /// routes /api/auth/* ne sont jamais rejouées.
    async fn send(&self, call: Call<'_>) -> Result<HttpResponse> {
        let session = needs_session(call.path);
        if session && self.is_session_expired() {
            return Err(session_expired_error());
        }
        let sent = self.bearer_for(call.path);
        let response = self.exchange(&call, sent.as_deref()).await?;
        let Some(sent) = sent.filter(|_| response.status == 401 && session && self.is_authenticated()) else {
            return Ok(response);
        };
        if !self.try_recover(&sent).await || !call.replayable {
            return Ok(response);
        }
        drop(response);
        self.exchange(&call, self.bearer_for(call.path).as_deref()).await
    }

    /// Un aller-retour, dans le délai ordinaire sauf transfert long.
    async fn exchange(&self, call: &Call<'_>, bearer: Option<&str>) -> Result<HttpResponse> {
        let mut headers = HeaderMap::new();
        headers.insert(
            "X-Radio-Contract",
            HeaderValue::try_from(contract_version::full()).expect("chiffres et point"),
        );
        headers.insert(USER_AGENT, HeaderValue::from_static("RadioPlayout/1.0"));
        if let Some(bearer) = bearer {
            let mut value = HeaderValue::from_str(&format!("Bearer {bearer}"))
                .map_err(|_| Error::InvalidArgument("The format of the bearer token is invalid.".to_owned()))?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }
        if let Some(from) = call.range_from {
            headers.insert(
                RANGE,
                HeaderValue::try_from(format!("bytes={from}-")).expect("chiffres et signes ASCII"),
            );
        }
        let request = HttpRequest {
            method: call.method.clone(),
            url: transport::join(&self.base, call.path)?,
            headers,
            body: call.body.clone(),
        };
        let exchange = async {
            let mut response = self.transport.send(request).await?;
            if !call.headers_only {
                let body = response
                    .bytes()
                    .await
                    .map_err(|_| Error::Http("Error while copying content to a stream.".to_owned()))?;
                response = HttpResponse::new(response.status, response.headers, body);
            }
            Ok(response)
        };
        if call.long {
            return exchange.await;
        }
        timeout(self.timeout, exchange).await.unwrap_or_else(|_| {
            Err(Error::Timeout(format!(
                "The request was canceled due to the configured HttpClient.Timeout of {} seconds elapsing.",
                self.timeout.as_secs_f64()
            )))
        })
    }

    /// Jeton à poser : aucun sur la connexion, sa deuxième étape et la reprise sans mot de passe (elles en produisent un) ; le code redemandé sur une session ouverte (contrat 1.23) se donne,
    /// lui, avec le jeton de cette session.
    fn bearer_for(&self, path: &str) -> Option<String> {
        let opens_session = ["/api/auth/login", "/api/auth/totp/", "/api/auth/resume"]
            .iter()
            .any(|p| starts_with(path, p));
        if opens_session && !starts_with(path, "/api/auth/totp/session") {
            return None;
        }
        lock(&self.session).bearer.clone()
    }

    async fn error(&self, response: &mut HttpResponse) -> Error {
        let raw = response
            .bytes()
            .await
            .map(|b| response_text(&response.headers, &b))
            .unwrap_or_default();
        let error = raw
            .trim_start()
            .starts_with('{')
            .then(|| json::from_str::<ApiErrorDto>(&raw).ok())
            .flatten();
        let error = ApiError {
            is_session_expired: response.status == 401 && self.is_session_expired(),
            ..ApiError::new(response.status, error, raw)
        };
        // Le serveur attend le code du téléphone (contrat 1.23) : l'écran le demande, une fois jusqu'au code ; rien n'a été changé.
        if error.is_code_due() && self.is_authenticated() && !self.code_due.swap(true, Ordering::SeqCst) {
            self.code_due_raised.raise(&());
        }
        error.into()
    }

    /// Adresse du WebSocket d'une station (ws:// ou wss://), jeton courant en paramètre : une reconnexion après renouvellement prend le jeton neuf. Ne va pas dans un journal.
    pub fn web_socket_url(&self, station_code: &str) -> Result<Url> {
        let mut url = self.base.clone();
        let scheme = if self.is_encrypted() { "wss" } else { "ws" };
        url.set_scheme(scheme)
            .map_err(|()| Error::InvalidOperation("adresse du serveur illisible".to_owned()))?;
        url.set_path(&format!("/ws/stations/{}", files::escape_path(station_code)));
        let token = files::escape_data(&self.token().unwrap_or_default());
        url.set_query(Some(&format!("access_token={token}&contract={}", contract_version::full())));
        Ok(url)
    }
}

/// Reprise d'un jeton en cours de vérification : non accepté, le jeton de la session revient, même si l'appel est abandonné.
struct BearerAttempt<'a> {
    client: &'a ApiClient,
    accepted: bool,
}

impl<'a> BearerAttempt<'a> {
    fn begin(client: &'a ApiClient, token: &str) -> Self {
        lock(&client.session).bearer = Some(token.to_owned());
        BearerAttempt { client, accepted: false }
    }
}

impl Drop for BearerAttempt<'_> {
    fn drop(&mut self) {
        if !self.accepted {
            let mut session = lock(&self.client.session);
            session.bearer = session.token.clone();
        }
    }
}

fn json_body(body: &(impl Serialize + ?Sized)) -> Result<HttpBody> {
    Ok(HttpBody::json(json::to_vec(body)?))
}

fn starts_with(path: &str, prefix: &str) -> bool {
    let path = path.trim_start_matches('/');
    path.get(..prefix.len() - 1)
        .is_some_and(|start| start.eq_ignore_ascii_case(&prefix[1..]))
}

/// Appel qui dépend de la session : tout sauf l'authentification, la santé, la version et le flux de mise à jour.
fn needs_session(path: &str) -> bool {
    !["/api/auth/", "/api/health", "/api/version", "/updates/"]
        .iter()
        .any(|p| starts_with(path, p))
}

pub(super) fn session_expired_error() -> Error {
    let error = ApiErrorDto {
        error: "session expirée".to_owned(),
        detail: Some("reconnectez-vous pour reprendre la télécommande".to_owned()),
        ..ApiErrorDto::default()
    };
    ApiError {
        is_session_expired: true,
        ..ApiError::new(401, Some(error), "")
    }
    .into()
}

fn as_utc(date: DateTime) -> DateTime {
    date.with_kind(DateTimeKind::Utc)
}

/// Le JSON sans la marque UTF-8 qu'un mandataire peut ajouter.
fn without_mark(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)
}

fn media_type(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(CONTENT_TYPE)?.to_str().ok()?;
    value.split(';').next().map(str::trim).filter(|t| t.contains('/'))
}

/// `ReadAsStringAsync` : l'encodage annoncé, sinon UTF-8.
fn response_text(headers: &HeaderMap, bytes: &[u8]) -> String {
    let charset = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).and_then(|v| {
        v.split(';').skip(1).find_map(|p| {
            let (name, value) = p.split_once('=')?;
            name.trim()
                .eq_ignore_ascii_case("charset")
                .then(|| value.trim().trim_matches('"').to_ascii_lowercase())
        })
    });
    match charset.as_deref() {
        Some("iso-8859-1" | "latin1") => bytes.iter().map(|b| char::from(*b)).collect(),
        _ => String::from_utf8_lossy(without_mark(bytes)).into_owned(),
    }
}

/// Dates d'un jeton JWT compact lues sans vérifier la signature (champs iat et exp de la charge utile base64url) : elles servent à planifier le renouvellement d'un jeton repris, jamais à lui
/// faire confiance (c'est le serveur qui juge).
pub mod token_times {
    use super::*;

    const STANDARD: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::RequireCanonical)
            .with_decode_allow_trailing_bits(true),
    );

    /// (émission, expiration), en UTC.
    pub fn read(token: Option<&str>) -> (Option<DateTime>, Option<DateTime>) {
        dates(token).unwrap_or_default()
    }

    fn dates(token: Option<&str>) -> Option<(Option<DateTime>, Option<DateTime>)> {
        let parts: Vec<&str> = token?.split('.').collect();
        let [_, payload, _] = parts.as_slice() else { return None };
        let mut payload = payload.replace('-', "+").replace('_', "/");
        payload.retain(|c| !matches!(c, ' ' | '\t' | '\r' | '\n'));
        match payload.len() % 4 {
            2 => payload.push_str("=="),
            3 => payload.push('='),
            _ => {}
        }
        let payload: serde_json::Value = serde_json::from_slice(&STANDARD.decode(payload).ok()?).ok()?;
        let payload = payload.as_object()?;
        // Un instant hors du calendrier de .NET fait échouer la lecture entière.
        let seconds = |name: &str| match payload.get(name).and_then(serde_json::Value::as_i64) {
            None => Some(None),
            Some(s) => utc_from_unix(s).map(Some),
        };
        Some((seconds("iat")?, seconds("exp")?))
    }

    fn utc_from_unix(seconds: i64) -> Option<DateTime> {
        const EPOCH_SECONDS: i64 = 62_135_596_800;
        const LAST: i64 = 253_402_300_799;
        (-EPOCH_SECONDS..=LAST)
            .contains(&seconds)
            .then(|| DateTime::from_ticks((seconds + EPOCH_SECONDS) * 10_000_000, DateTimeKind::Utc))
    }
}
