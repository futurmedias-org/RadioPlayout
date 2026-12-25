//! Porte de `ApiServer.cs` et de `ApiOptions`, `ApiContext` (`StationRuntime.cs`) : demarrage, services partages, arret.

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::TimeDelta;
use radio_contracts::{DateTime, contract_version};
use radio_server_core::CoreError;
use radio_server_core::encoders::HouseIcecastOptions;
use radio_server_core::security::ServerSecretBox;
use radio_server_data::{RadioDb, iam_accounts};

use crate::admin::{AdminAuth, AdminWeb};
use crate::endpoints;
use crate::error::{ApiError, Result};
use crate::hosting::{SingleStationHosting, StationHosting};
use crate::http::{Listener, ListenerKind, Listeners, Pipeline, Routes, TrustedProxies};
use crate::oidc::{self, OidcOptions, OidcProvider};
use crate::security::{
    AccessService, AuditService, LoginThrottle, LoginThrottleOptions, SessionService, TlsMaterial, TokenService, TotpService, UserService,
};
use crate::support::{Clock, system_clock};

/// Configuration de l'API.
#[derive(Clone)]
pub struct ApiOptions {
    pub bind_address: IpAddr,
    /// Port HTTP en clair ; 0 = attribue par le systeme.
    pub port: u16,
    pub jwt_secret: Option<String>,
    pub token_lifetime: Option<TimeDelta>,
    /// « off », « auto » (certificat auto-signe dans `tls_directory`, defaut de « radio-server run ») ou le chemin d'un certificat fourni (voir
    /// [`TlsMaterial::resolve`]).
    pub tls: String,
    /// Port HTTPS ; 0 = attribue par le systeme.
    pub tls_port: u16,
    pub tls_key: Option<PathBuf>,
    pub tls_pfx_password: Option<String>,
    pub tls_directory: Option<PathBuf>,
    /// Exposition du HTTP en clair : « public » (adresse de liaison), « local » (127.0.0.1 seulement) ou « off ».
    pub http: String,
    /// Port des sondes (ADR-0042) : HTTP en clair qui ne sert que `/healthz/*` ; 0 = pas d'ecouteur dedie.
    pub probe_port: u16,
    /// Mandataires de confiance (ADR-0042), dont les en-tetes X-Forwarded-For et X-Forwarded-Proto sont crus : « 10.42.0.0/16,127.0.0.1 ».
    pub trusted_proxies: Option<String>,
    /// Seuils de la limitation des tentatives de connexion, poste et administration web (ADR-0044).
    pub login_throttle: LoginThrottleOptions,
    /// Connexion des applications declarees ; `None` = aucune route.
    pub oidc: Option<OidcOptions>,
    /// Double authentification exigee aux connexions par mot de passe (ADR-0056). Faux par defaut ici ; « radio-server run » l'active sauf RADIO_TOTP=off.
    pub totp: bool,
    /// Code du telephone redemande sur une session ouverte, a cet intervalle (contrat 1.23) ; `None` : jamais. Sans effet quand `totp` est eteint.
    pub totp_reverify: Option<TimeDelta>,
    /// Duree d'une session « Rester connecté » sans reprise (contrat 1.23) ; `None` : refuse sur ce serveur (RADIO_SESSION_REMEMBER=off).
    pub session_remember: Option<TimeDelta>,
    /// Duree de vie des droits lus d'un compte ; `None` : [`AccessService::DEFAULT_TTL`].
    pub access_cache_ttl: Option<TimeDelta>,
    /// Horloge de la double authentification, des sessions et de l'administration web, pour les tests ; `None` = celle du systeme.
    pub clock: Option<Clock>,
}

impl Default for ApiOptions {
    fn default() -> Self {
        Self {
            bind_address: Ipv4Addr::UNSPECIFIED.into(),
            port: 8080,
            jwt_secret: None,
            token_lifetime: None,
            tls: "off".into(),
            tls_port: 8443,
            tls_key: None,
            tls_pfx_password: None,
            tls_directory: None,
            http: "public".into(),
            probe_port: 0,
            trusted_proxies: None,
            login_throttle: LoginThrottleOptions::default(),
            oidc: None,
            totp: false,
            totp_reverify: None,
            session_remember: Some(SessionService::DEFAULT_REMEMBER),
            access_cache_ttl: None,
            clock: None,
        }
    }
}

/// Ce dont l'API a besoin pour repondre, fourni par le programme : base, stations a l'antenne ici, secrets. Les routes a venir y ajouteront leurs services.
pub struct ApiContext {
    pub db: RadioDb,
    /// Stations dont ce processus fait tourner l'antenne (ADR-0049).
    pub hosting: Arc<dyn StationHosting>,
    /// Icecast maison (RADIO_ICECAST_*) : adresse publique du flux des stations.
    pub icecast: Option<HouseIcecastOptions>,
    pub server_version: String,
    /// Chiffrement des secrets en base (ADR-0057) ; `None` : aucune cle.
    pub secrets: Option<Arc<ServerSecretBox>>,
    pub started_utc: DateTime,
    stopping: AtomicBool,
}

impl ApiContext {
    /// Donnees seules : aucune station a l'antenne, aucun secret.
    pub fn new(db: &RadioDb, server_version: &str) -> Self {
        Self {
            db: db.clone(),
            hosting: Arc::new(SingleStationHosting::new(None)),
            icecast: None,
            server_version: server_version.to_owned(),
            secrets: None,
            started_utc: DateTime::utc_now(),
            stopping: AtomicBool::new(false),
        }
    }

    pub fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }
}

/// Les services partages par les routes ; un gestionnaire les lit sur son [`Ctx`](crate::http::Ctx).
pub struct Services {
    pub context: ApiContext,
    pub tokens: TokenService,
    pub users: Arc<UserService>,
    pub access: Arc<AccessService>,
    pub audit: AuditService,
    pub throttle: Arc<LoginThrottle>,
    pub totp: TotpService,
    pub sessions: Arc<SessionService>,
    pub admin: AdminAuth,
    pub oidc: Option<Arc<OidcProvider>>,
    pub tls: Option<TlsMaterial>,
}

/// Serveur HTTP de l'API.
pub struct ApiServer {
    pipeline: Arc<Pipeline>,
    listeners: Listeners,
    /// Adresse en clair si le HTTP est expose, sinon l'adresse https ; 0.0.0.0 rendu comme localhost.
    pub base_address: String,
    /// Adresse https quand TLS est actif.
    pub https_address: Option<String>,
}

impl ApiServer {
    pub async fn start(options: ApiOptions, context: ApiContext) -> Result<Self> {
        Self::start_with(options, context, |_| {}).await
    }

    /// `more` : des routes en plus, avant l'ouverture des ecouteurs.
    pub async fn start_with(options: ApiOptions, context: ApiContext, more: impl FnOnce(&mut Routes)) -> Result<Self> {
        let http = options.http.trim().to_ascii_lowercase();
        if !["public", "local", "off"].contains(&http.as_str()) {
            return Err(ApiError::argument(format!(
                "RADIO_API_HTTP : valeur inconnue « {} » (public, local ou off)",
                options.http
            )));
        }
        let tls = TlsMaterial::resolve(
            &options.tls,
            options.tls_key.as_deref(),
            options.tls_pfx_password.as_deref(),
            options.tls_directory.as_deref(),
        )?;
        if http == "off" && tls.is_none() {
            return Err(ApiError::invalid(
                "API : HTTP desactive (RADIO_API_HTTP=off) et TLS desactive (RADIO_API_TLS=off) : rien a ecouter ; utilisez --no-api pour eteindre l'API",
            ));
        }
        let trusted = TrustedProxies::parse(options.trusted_proxies.as_deref())?;
        if trusted.is_some() {
            tracing::info!(
                "Mandataires de confiance : {}",
                options.trusted_proxies.as_deref().unwrap_or_default()
            );
        }
        let services = services(&options, context, tls).await?;

        let mut routes = Routes::default();
        endpoints::map(&mut routes);
        AdminWeb::map(&mut routes);
        if let Some(provider) = &services.oidc {
            oidc::map(&mut routes, provider);
            let clients: Vec<_> = provider.options.clients.iter().map(|c| c.id.as_str()).collect();
            tracing::info!(
                "Connexion des applications declarees (OIDC) : {}, emetteur {}",
                clients.join(", "),
                provider.options.issuer
            );
        }
        more(&mut routes);

        let failed = |e| ApiError::Core(CoreError::Io(e));
        let bind = options.bind_address;
        let mut listeners = Vec::new();
        let mut plain = None;
        let mut secure = None;
        if http != "off" {
            let address = if http == "local" { Ipv4Addr::LOCALHOST.into() } else { bind };
            let listener = Listener::bind(address, options.port, ListenerKind::Api, None)
                .await
                .map_err(failed)?;
            plain = Some(address_of("http", address, listener.port().map_err(failed)?));
            listeners.push(listener);
        }
        if let Some(tls) = &services.tls {
            let listener = Listener::bind(bind, options.tls_port, ListenerKind::Api, Some(tls.config.clone()))
                .await
                .map_err(failed)?;
            let port = listener.port().map_err(failed)?;
            tls.set_port(port);
            secure = Some(address_of("https", bind, port));
            listeners.push(listener);
        }
        if options.probe_port > 0 {
            listeners.push(
                Listener::bind(bind, options.probe_port, ListenerKind::Probes, None)
                    .await
                    .map_err(failed)?,
            );
        }
        let pipeline = Arc::new(Pipeline {
            services: Arc::new(services),
            routes,
            trusted,
        });
        let listeners = Listeners::serve(listeners, &pipeline);

        let contract = contract_version::full();
        if let Some(address) = &plain {
            let exposure = if http == "local" { "boucle locale seulement" } else { "public" };
            tracing::info!("API a l'ecoute sur {address} (contrat {contract}, HTTP en clair : {exposure})");
        }
        if let (Some(address), Some(tls)) = (&secure, &pipeline.services.tls) {
            tracing::info!(
                "API chiffree a l'ecoute sur {address} (contrat {contract}) ; {} ; empreinte SHA-256 du certificat : {}",
                tls.description,
                tls.fingerprint
            );
        }
        Ok(Self {
            pipeline,
            listeners,
            base_address: plain.or_else(|| secure.clone()).expect("un ecouteur au moins"),
            https_address: secure,
        })
    }

    pub fn services(&self) -> &Arc<Services> {
        &self.pipeline.services
    }

    /// Toutes les routes, avec leur decision d'acces.
    pub fn routes(&self) -> &Routes {
        &self.pipeline.routes
    }

    /// Empreinte SHA-256 du certificat servi (« AB:CD:… ») ; `None` sans TLS.
    pub fn tls_fingerprint(&self) -> Option<&str> {
        self.services().tls.as_ref().map(|tls| tls.fingerprint.as_str())
    }

    /// Debut de l'arret (ADR-0042) : /healthz/ready passe a 503 ; l'API continue de repondre jusqu'a [`stop`](Self::stop).
    pub fn begin_stopping(&self) {
        self.services().context.stopping.store(true, Ordering::Relaxed);
    }

    /// N'accepte plus rien et laisse cinq secondes aux requetes en cours.
    pub async fn stop(mut self) {
        self.begin_stopping();
        self.listeners.stop().await;
    }
}

fn address_of(scheme: &str, address: IpAddr, port: u16) -> String {
    match address {
        address if address.is_unspecified() => format!("{scheme}://localhost:{port}"),
        IpAddr::V6(address) => format!("{scheme}://[{address}]:{port}"),
        address => format!("{scheme}://{address}:{port}"),
    }
}

async fn services(options: &ApiOptions, context: ApiContext, tls: Option<TlsMaterial>) -> Result<Services> {
    let db = context.db.clone();
    let clock = options.clock.clone().unwrap_or_else(system_clock);
    let tokens = TokenService::create(&db, options.jwt_secret.as_deref(), options.token_lifetime).await?;
    // Comptes crees ou changes par une version plus ancienne, et premier demarrage apres la mise a jour : des regles qui donnent exactement leurs droits d'avant.
    iam_accounts::migrate(&db).await?;
    let users = Arc::new(UserService::new(&db));
    let audit = AuditService::new(&db);
    let throttle = Arc::new(LoginThrottle::new(options.login_throttle.clone()));
    let totp = TotpService::new(
        &db,
        &tokens,
        context.secrets.clone(),
        options.totp,
        throttle.clone(),
        audit.clone(),
        clock.clone(),
    );
    if let (true, Some(problem)) = (totp.required(), totp.key_problem()) {
        tracing::error!(
            "Double authentification exigee, mais aucune cle de chiffrement : {problem} Aucun compte ne pourra relier son telephone ni valider un code (les codes \
             de secours passent, les sessions ouvertes continuent). Corrigez la cle, ou RADIO_TOTP=off pour repasser au mot de passe seul."
        );
    }
    let sessions = Arc::new(SessionService::new(
        &db,
        totp.required(),
        options.totp_reverify,
        options.session_remember,
        clock.clone(),
    ));
    let access = Arc::new(AccessService::new(&db, options.access_cache_ttl, None, Some(sessions.clone())));
    // Un changement fait ici s'applique tout de suite dans ce processus.
    let changed = Arc::downgrade(&access);
    users.on_changed(move |id| {
        if let Some(access) = changed.upgrade() {
            access.invalidate(id);
        }
    });
    let oidc = options.oidc.clone().filter(|o| !o.clients.is_empty());
    Ok(Services {
        admin: AdminAuth::new(&db, users.clone(), clock),
        oidc: oidc.map(|o| Arc::new(OidcProvider::new(o, &db))),
        context,
        tokens,
        users,
        access,
        audit,
        throttle,
        totp,
        sessions,
        tls,
    })
}
