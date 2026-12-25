//! Porte de `ApiServer.cs` et de `ApiOptions`, `ApiContext` (`StationRuntime.cs`) : demarrage, services partages, arret.

use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::TimeDelta;
use radio_audio::analysis::AudioAnalyzer;
use radio_contracts::{DateTime, contract_version};
use radio_server_core::actions::EventService;
use radio_server_core::administration::{MediaAdminService, StationAdminService};
use radio_server_core::airchecks::AircheckArchiveService;
use radio_server_core::alerts::{AlertHub, DiscordWebhookClient};
use radio_server_core::encoders::{EncoderProfileService, HouseIcecastOptions};
use radio_server_core::reporting::ReportService;
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::secours::SecoursCoverage;
use radio_server_core::security::ServerSecretBox;
use radio_server_core::updates::PosteFeedMirror;
use radio_server_core::voice_tracking::{VoiceTrackScheduleService, VoiceTrackService};
use radio_server_core::{CartwallService, CoreError, MediaCueService, MediaLibraryService, MediaUploadService};
use radio_server_data::scanning::MediaScanner;
use radio_server_data::{RadioDb, ServerSettingsStore, iam_accounts};

use crate::admin::{AdminAuth, AdminWeb, BeforeScan, ScanJobs};
use crate::endpoints::{self, UpdatesFeed};
use crate::error::{ApiError, Result};
use crate::generation_jobs::GenerationJobs;
use crate::hosting::{SingleStationHosting, StationHosting, StationRuntimeObserver, WsHubs};
use crate::http::{Listener, ListenerKind, Listeners, Pipeline, Routes, TrustedProxies};
use crate::metrics::{MetricsExporter, MetricsOptions};
use crate::oidc::{self, OidcOptions, OidcProvider};
use crate::security::{
    AccessService, AuditService, LoginThrottle, LoginThrottleOptions, SessionService, TlsMaterial, TokenService, TotpService, UserService,
};
use crate::stereo_tool_ui_proxy::StereoToolUiProxy;
use crate::support::{Clock, system_clock};
use crate::ws_hub::WsHub;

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
    /// Port de l'export Prometheus (ADR-0052) : HTTP en clair, sans authentification, qui ne sert que `/metrics` ; 0 = pas d'export.
    pub metrics_port: u16,
    pub metrics: MetricsOptions,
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
    /// Periode de diffusion de l'etat d'antenne par le WebSocket.
    pub ws_period: Duration,
    /// Relecture des droits d'un WebSocket ouvert (ADR-0059).
    pub access_sweep: Duration,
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
            metrics_port: 0,
            metrics: MetricsOptions::default(),
            trusted_proxies: None,
            login_throttle: LoginThrottleOptions::default(),
            oidc: None,
            totp: false,
            totp_reverify: None,
            session_remember: Some(SessionService::DEFAULT_REMEMBER),
            access_cache_ttl: None,
            ws_period: Duration::from_millis(250),
            access_sweep: Duration::from_secs(15),
            clock: None,
        }
    }
}

/// Ce dont l'API a besoin pour repondre, fourni par le programme : base, stations a l'antenne ici, secrets.
pub struct ApiContext {
    pub db: RadioDb,
    /// Stations dont ce processus fait tourner l'antenne (ADR-0049).
    pub hosting: Arc<dyn StationHosting>,
    /// Icecast maison (RADIO_ICECAST_*) : adresse publique du flux des stations.
    pub icecast: Option<HouseIcecastOptions>,
    pub server_version: String,
    /// Chiffrement des secrets en base (ADR-0057) ; `None` : aucune cle.
    pub secrets: Option<Arc<ServerSecretBox>>,
    /// Stations couvertes par le flux de secours (RADIO_SECOURS_STATIONS, ADR-0051) ; aucune : rien n'en parle.
    pub secours_coverage: SecoursCoverage,
    /// Mediatheque montee (RADIO_MEDIA_ROOT) : l'administration web n'accepte de racine de scan que dessous (ADR-0044) ; `None` : ligne de commande seulement.
    pub media_root: Option<PathBuf>,
    /// Dossier des voix enregistrees (RADIO_VOICETRACK_ROOT).
    pub voice_track_root: PathBuf,
    /// Dossier du flux de mise a jour du poste (Velopack, ADR-0037), servi sous /updates/ ; `None` : pas de flux.
    pub updates_root: Option<PathBuf>,
    /// Reprise des versions du poste depuis une source (ADR-0055) ; `None` : le dossier du flux se remplit a la main.
    pub poste_feed: Option<Arc<PosteFeedMirror>>,
    /// Interface Stereo Tool publiee par l'ingress d'administration (RADIO_STEREOTOOL_UI_URL) ; `None` : pas d'ingress dedie.
    pub stereo_tool_ui_url: Option<String>,
    /// Alertes Discord de ce processus (ADR-0053) ; `None` sans antenne, ou avec --no-alerts : la page se regle quand meme.
    pub alerts: Option<Arc<AlertHub>>,
    /// Client du bouton « Envoyer un test » ; `None` : celui du processus.
    pub alert_client: Option<Arc<DiscordWebhookClient>>,
    /// Stockage S3 des piges de ce processus (ADR-0057) ; `None` sans antenne, ou avec --no-aircheck-s3.
    pub aircheck_archive: Option<Arc<AircheckArchiveService>>,
    /// Analyseur audio : formes d'onde a la demande, scans lances depuis l'administration.
    pub analyzer: Option<Arc<AudioAnalyzer>>,
    pub started_utc: DateTime,
    /// Tests : attente avant un scan lance depuis l'administration.
    pub before_scan: Option<BeforeScan>,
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
            secours_coverage: SecoursCoverage::default(),
            media_root: None,
            voice_track_root: PathBuf::from("voicetracks"),
            updates_root: None,
            poste_feed: None,
            stereo_tool_ui_url: None,
            alerts: None,
            alert_client: None,
            aircheck_archive: None,
            analyzer: None,
            started_utc: DateTime::utc_now(),
            before_scan: None,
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
    /// Scans lances depuis l'administration.
    pub scans: ScanJobs,
    pub oidc: Option<Arc<OidcProvider>>,
    pub tls: Option<TlsMaterial>,
    /// Les WebSockets des stations a l'antenne ici.
    pub hubs: Arc<WsHubs>,
    /// Relecture des droits d'un WebSocket ouvert.
    pub access_sweep: Duration,
    /// Generations suivies, en tache de fond (contrat 1.27).
    pub generations: Arc<GenerationJobs>,
    pub station_admin: StationAdminService,
    pub settings: ServerSettingsStore,
    pub library: MediaLibraryService,
    pub media_admin: MediaAdminService,
    pub uploads: MediaUploadService,
    pub cues: MediaCueService,
    pub cartwall: CartwallService,
    pub scheduling: Arc<SchedulingService>,
    pub events: EventService,
    pub encoders: EncoderProfileService,
    /// Tickets et sessions de l'interface web de Stereo Tool.
    pub stereo_tool_ui: StereoToolUiProxy,
    pub voice_tracks: VoiceTrackService,
    pub voice_schedule: VoiceTrackScheduleService,
    pub reports: ReportService,
    /// Fichiers de `/updates/` ; `None` : pas de flux, ou dossier inaccessible.
    pub(crate) updates: Option<UpdatesFeed>,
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
        let services = Arc::new(services(&options, context, tls).await?);
        let hubs: Arc<dyn StationRuntimeObserver> = services.hubs.clone();
        services.context.hosting.observe(hubs).await;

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
        let metrics = metrics_listener(&options, services.tls.is_some()).await;
        let export = metrics.as_ref().and_then(|listener| listener.port().ok());
        listeners.extend(metrics);
        let pipeline = Arc::new(Pipeline {
            metrics: export.map(|_| Arc::new(MetricsExporter::new(&services, options.metrics))),
            services,
            routes,
            trusted,
        });
        if let Some(metrics) = &pipeline.metrics {
            pipeline.services.context.hosting.observe(metrics.clone()).await;
        }
        let listeners = Listeners::serve(listeners, &pipeline);
        pipeline.services.hubs.start();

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
        if let Some(port) = export {
            tracing::info!("Export Prometheus : http://{bind}:{port}/metrics");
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

    /// L'export Prometheus, quand son port est ouvert.
    pub fn metrics(&self) -> Option<&Arc<MetricsExporter>> {
        self.pipeline.metrics.as_ref()
    }

    /// Toutes les routes, avec leur decision d'acces.
    pub fn routes(&self) -> &Routes {
        &self.pipeline.routes
    }

    /// WebSocket d'une station a l'antenne ici.
    pub fn hub_for(&self, code: &str) -> Option<Arc<WsHub>> {
        self.services().hubs.get(code)
    }

    /// Empreinte SHA-256 du certificat servi (« AB:CD:… ») ; `None` sans TLS.
    pub fn tls_fingerprint(&self) -> Option<&str> {
        self.services().tls.as_ref().map(|tls| tls.fingerprint.as_str())
    }

    /// Debut de l'arret (ADR-0042) : /healthz/ready passe a 503 ; l'API continue de repondre jusqu'a [`stop`](Self::stop).
    pub fn begin_stopping(&self) {
        self.services().context.stopping.store(true, Ordering::Relaxed);
    }

    /// Ferme les WebSockets, laisse finir une generation en cours (borne), n'accepte plus rien et laisse cinq secondes aux requetes en cours.
    pub async fn stop(mut self) {
        self.begin_stopping();
        let services = self.services().clone();
        let hubs: Arc<dyn StationRuntimeObserver> = services.hubs.clone();
        services.context.hosting.unobserve(&hubs);
        if let Some(metrics) = &self.pipeline.metrics {
            let observer: Arc<dyn StationRuntimeObserver> = metrics.clone();
            services.context.hosting.unobserve(&observer);
            metrics.close();
        }
        services.hubs.dispose().await;
        services.stereo_tool_ui.close();
        // Avant les requetes : une generation en cours s'arrete a l'heure suivante et rend son verrou, l'ancienne route qui l'attend repond aussitot.
        services.generations.dispose().await;
        self.listeners.stop().await;
    }
}

/// L'ecouteur de l'export, `None` s'il est eteint ou mal regle (meme port que l'API ou les sondes, port pris) : cela ne doit jamais empecher l'API de demarrer, ni
/// donc coucher une antenne qui tourne ; c'est signale au journal et l'API demarre sans lui.
async fn metrics_listener(options: &ApiOptions, tls: bool) -> Option<Listener> {
    let port = options.metrics_port;
    if port == 0 {
        return None;
    }
    if port == options.port || port == options.probe_port || (tls && port == options.tls_port) {
        tracing::error!("RADIO_METRICS_PORT : le port {port} est deja celui de l'API ou des sondes ; export Prometheus desactive");
        return None;
    }
    Listener::bind(options.bind_address, port, ListenerKind::Metrics, None)
        .await
        .inspect_err(|e| tracing::error!("RADIO_METRICS_PORT : port {port} inutilisable ({e}) ; export Prometheus desactive"))
        .ok()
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
    let updates = context.updates_root.as_deref().and_then(UpdatesFeed::open);
    Ok(Services {
        hubs: Arc::new(WsHubs::new(options.ws_period, &db)),
        access_sweep: options.access_sweep,
        generations: Arc::new(GenerationJobs::new(&db, audit.clone())),
        station_admin: StationAdminService::new(&db),
        settings: ServerSettingsStore::new(&db),
        library: MediaLibraryService::new(&db),
        media_admin: MediaAdminService::new(&db),
        uploads: MediaUploadService::new(&db, MediaScanner::new(db.clone(), context.analyzer.clone())),
        cues: MediaCueService::new(&db, context.analyzer.clone()),
        cartwall: CartwallService::new(&db),
        scheduling: Arc::new(SchedulingService::new(db.clone())),
        events: EventService::new(&db),
        encoders: EncoderProfileService::new(&db),
        stereo_tool_ui: StereoToolUiProxy::default(),
        voice_tracks: VoiceTrackService::new(db.clone(), &context.voice_track_root),
        voice_schedule: VoiceTrackScheduleService::new(db.clone()),
        reports: ReportService::new(&db),
        updates,
        scans: ScanJobs::new(&db, context.analyzer.clone(), context.before_scan.clone()),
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
