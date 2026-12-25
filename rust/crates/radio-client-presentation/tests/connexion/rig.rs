//! Un poste relie a un serveur simule, par son vrai chemin : ecran de connexion, session, coquille, audio logiciel, horloge manuelle. Le meme dossier deux fois,
//! c'est le poste qui redemarre. Il n'ouvre pas de WebSocket : le transport simule ne porte que HTTP (voir `station_not_hosted` pour un vrai port).

use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

use chrono::NaiveDateTime;
use radio_audio::{AudioApi, AudioFormat, AudioOutputSettings};
use radio_client_core::{
    SharedConfig,
    api::{
        api_aircheck_store::ApiAircheckStore,
        api_client::ApiClient,
        api_media_store::ApiMediaStore,
        api_stores::{ApiCartwallStore, ApiCueStore, ApiLogStore, ApiVoiceTrackStore},
        http_station_link::HttpStationLink,
        media_localizer::{LocalizingCueStore, MediaLocalizer},
        station_sync_feed::StationSyncFeed,
        token_renewer::TokenRenewer,
        transport::HttpResponse,
    },
    client_session::{AirOutput, ClientSession, ClientSessionOptions},
    session_vault::{RememberedSession, SessionVault},
    spawn,
};
use radio_client_presentation::{
    abstractions::{Inbox, background, flush_disk, listen, off_thread, start},
    services::{
        BinderOptions, CartwallRemote, LiveStationBinder, LocalAirController, ManualUiClock, RemoteAirController, SessionAirController,
        SessionUiClock, SingleSkinManager, local_now,
    },
    session::{ServerLinks, SessionIdentity, SessionStores, StationAudio, StationSession},
    shell::{AntennaSwitchOptions, DialogHostViewModel, RootViewModel, ShellOptions, ShellViewModel, ToastService},
    view_models::{CartwallViewModel, ConnectOptions, ConnectStep, ConnectViewModel, ConnectionResult, MainViewModel},
};
use radio_contracts::{
    AirLockDto, ApiErrorDto, DateTime, EncoderStatusDto, HealthReportDto, HeartbeatResponse, LockHolderKind, LockResult, LoginRequest,
    LoginResponse, PlaylistEntryDto, ServerHealthDto, ServerInfoDto, SessionResumeRequest, StationStateDto, StationSummaryDto,
    TotpEnrollConfirmRequest, TotpEnrollConfirmResponse, TotpEnrollmentDto, TotpSessionRequest, TotpVerifyRequest, UserDto, UserRole,
    api_error_codes, contract_version, perm, station_hosting_states::ON_AIR, totp_guide,
};
use radio_ui::model::{Command, Dispatcher};
use url::Url;
use uuid::Uuid;

use super::{
    fake_api::{Answer, bare, cut, jwt, ok, with_status},
    harness::{FRAME, RecordingBrowser, Scratch, TestDecoders, ms, wait, wait_until},
    site::{Ask, Server, Site, press, refusal, web},
};

pub const GOOD_CODE: &str = "123456";
pub const RENEWAL: &str = "rs1.s1.c2VjcmV0LWRlLXRlc3Q";
pub const RECOVERY_CODES: [&str; 3] = ["7KQ2-M9XA-4TPF-H3ZC", "A1B2-C3D4-E5F6-G7H8", "J9K8-M7N6-P5Q4-R3S2"];
const HOUR: i64 = 3_600_000;

/// Le serveur : comptes, sessions (contrat 1.23 ou plus ancien), jetons au format JWT, et juste ce qu'il faut d'antenne pour faire tourner une session.
pub struct Radio {
    pub contract: String,
    /// Ce que le serveur attend apres le mot de passe ; `None` : session ouverte tout de suite.
    pub second_factor: Option<&'static str>,
    pub valid: HashSet<String>,
    pub last_issued: Option<String>,
    pub serial: u32,
    pub stations: Vec<StationSummaryDto>,
    pub playlist: Vec<PlaylistEntryDto>,
    pub recovery_codes_left: Option<i32>,

    /// A la reprise, le code est du.
    pub resume_needs_code: bool,
    /// La session a ete terminee sur le serveur.
    pub ended: bool,
    /// Le code est du sur la session ouverte : un geste est refuse avec totp_session_required.
    pub code_due: bool,
    /// Echeance annoncee du code ; `None` : rien n'est redemande.
    pub due: Option<DateTime>,
    pub due_after_code: Option<DateTime>,
    pub remember_refused: bool,
    /// Codes donnes a chaque reprise.
    pub resumes: Vec<Option<String>>,
    pub logouts: Vec<Ask>,

    /// Poste demarre avant le reseau ou le VPN : chaque requete echoue.
    pub unreachable: bool,
    /// Le prochain appel authentifie est refuse une fois, jeton toujours valide (le renouvellement passe).
    pub refuse_once: bool,
    pub refresh_status: Option<u16>,
    pub refresh_cut: bool,
}

pub fn in_two_hours() -> DateTime {
    DateTime::utc_now().add_ms(2 * HOUR)
}

fn station_of(id: i32, code: &str, name: &str) -> StationSummaryDto {
    StationSummaryDto {
        id,
        code: code.to_owned(),
        name: name.to_owned(),
        time_zone: "Europe/Paris".to_owned(),
        is_enabled: true,
        media_count: 10,
        hosted: Some(true),
        state: Some(ON_AIR.to_owned()),
        ..StationSummaryDto::default()
    }
}

fn julie() -> UserDto {
    UserDto {
        id: 1,
        username: "julie".to_owned(),
        display_name: "Julie Martin".to_owned(),
        role: UserRole::Host,
        is_enabled: true,
        ..UserDto::default()
    }
}

fn code_refused() -> Option<Answer> {
    refusal(401, "code refusé", None, Some(api_error_codes::TOTP_INVALID))
}

fn unauthorized() -> Option<Answer> {
    refusal(401, "non authentifié", Some("jeton absent, invalide ou expiré"), None)
}

impl Radio {
    /// Sans second facteur ni echeance : deux stations.
    pub fn plain() -> Self {
        Self {
            contract: contract_version::full(),
            second_factor: None,
            valid: HashSet::new(),
            last_issued: None,
            serial: 0,
            stations: vec![station_of(1, "RADIO", "Ma radio"), station_of(2, "ROCK", "Radio Rock")],
            playlist: Vec::new(),
            recovery_codes_left: None,
            resume_needs_code: false,
            ended: false,
            code_due: false,
            due: None,
            due_after_code: None,
            remember_refused: false,
            resumes: Vec::new(),
            logouts: Vec::new(),
            unreachable: false,
            refuse_once: false,
            refresh_status: None,
            refresh_cut: false,
        }
    }

    /// Le code a la connexion, puis redemande dans deux heures ; une seule station.
    pub fn with_sessions() -> Self {
        Self {
            second_factor: Some(api_error_codes::TOTP_REQUIRED),
            due: Some(in_two_hours()),
            stations: vec![station_of(1, "RADIO", "Ma radio")],
            ..Self::plain()
        }
    }

    /// Un serveur anterieur aux sessions.
    pub fn older() -> Self {
        Self {
            contract: "1.22".to_owned(),
            second_factor: None,
            ..Self::with_sessions()
        }
    }

    fn has_sessions(&self) -> bool {
        self.contract == contract_version::full()
    }

    fn open(&mut self, remember: Option<bool>) -> LoginResponse {
        self.serial += 1;
        let now = DateTime::utc_now();
        let token = jwt(now, now.add_ms(12 * HOUR), self.serial);
        self.valid.insert(token.clone());
        self.last_issued = Some(token.clone());
        let due = self.due.filter(|_| self.has_sessions());
        let keeps = self.has_sessions() && remember == Some(true) && !self.remember_refused;
        LoginResponse {
            token,
            expires_utc: now.add_ms(12 * HOUR),
            user: julie(),
            stations: self.stations.clone(),
            server_contract: self.contract.clone(),
            server_version: "test".to_owned(),
            recovery_codes_left: None,
            renewal_token: keeps.then(|| RENEWAL.to_owned()),
            second_factor_due_utc: due,
            second_factor_minutes: due.map(|_| 120),
        }
    }

    fn resume(&mut self, ask: &Ask) -> Option<Answer> {
        let request: SessionResumeRequest = ask.read();
        self.resumes.push(request.code.clone());
        if self.ended || request.renewal_token != RENEWAL {
            let code = api_error_codes::SESSION_ENDED;
            return refusal(401, "session terminée", Some("session terminée : reconnectez-vous"), Some(code));
        }
        match request.code.as_deref() {
            None if self.resume_needs_code => return code_due(),
            Some(code) if self.resume_needs_code && code != GOOD_CODE => return code_refused(),
            _ => self.resume_needs_code = false,
        }
        ok(&self.open(None))
    }

    /// Les routes d'avant le jeton ; `None` : il en faut un.
    fn open_route(&mut self, ask: &Ask) -> Option<Answer> {
        match ask.path() {
            "/api/health" => ok(&ServerHealthDto {
                status: "Ok".to_owned(),
                uptime_seconds: 60,
                ..ServerHealthDto::default()
            }),
            "/api/version" => ok(&ServerInfoDto {
                version: "test".to_owned(),
                contract: self.contract.clone(),
                ..ServerInfoDto::default()
            }),
            "/api/auth/login" => {
                let request: LoginRequest = ask.read();
                match self.second_factor {
                    _ if request.password != "secret" => refusal(401, "identifiants refusés", None, None),
                    None => ok(&self.open(request.remember)),
                    Some(next) => with_status(
                        403,
                        &ApiErrorDto {
                            error: "code requis".to_owned(),
                            server_contract: Some(self.contract.clone()),
                            code: Some(next.to_owned()),
                            challenge: Some("jeton-court".to_owned()),
                            ..ApiErrorDto::default()
                        },
                    ),
                }
            }
            "/api/auth/totp/verify" => {
                let request: TotpVerifyRequest = ask.read();
                if request.code != GOOD_CODE {
                    return code_refused();
                }
                let recovery_codes_left = self.recovery_codes_left;
                ok(&LoginResponse {
                    recovery_codes_left,
                    ..self.open(request.remember)
                })
            }
            "/api/auth/totp/enroll" => ok(&TotpEnrollmentDto {
                issuer: totp_guide::ISSUER.to_owned(),
                account: "julie".to_owned(),
                secret: "JBSWY3DPEHPK3PXP".to_owned(),
                otp_auth_uri: "otpauth://totp/x".to_owned(),
                qr_rows: vec!["1".repeat(21); 21],
                digits: 6,
                period_seconds: 30,
            }),
            "/api/auth/totp/enroll/confirm" => {
                if ask.read::<TotpEnrollConfirmRequest>().code != GOOD_CODE {
                    return code_refused();
                }
                ok(&TotpEnrollConfirmResponse {
                    login: self.open(None),
                    recovery_codes: RECOVERY_CODES.map(str::to_owned).to_vec(),
                })
            }
            "/api/auth/resume" if self.has_sessions() => self.resume(ask),
            "/api/auth/logout" if self.has_sessions() => {
                self.logouts.push(ask.clone());
                self.ended = true;
                bare(204)
            }
            "/api/auth/totp/session" if self.has_sessions() && ask.bearer.is_some() => {
                if ask.read::<TotpSessionRequest>().code != GOOD_CODE {
                    return code_refused();
                }
                self.code_due = false;
                self.due = Some(self.due_after_code.unwrap_or_else(in_two_hours));
                ok(&self.open(None))
            }
            "/api/auth/refresh" => match self.refresh_status {
                _ if self.refresh_cut => cut(),
                Some(status) => refusal(status, "refus simulé", None, None),
                None if !self.knows(ask) => unauthorized(),
                None => ok(&self.open(None)),
            },
            _ => None,
        }
    }

    fn knows(&self, ask: &Ask) -> bool {
        ask.bearer.as_ref().is_some_and(|bearer| self.valid.contains(bearer))
    }
}

fn code_due() -> Option<Answer> {
    refusal(
        403,
        "code requis",
        Some(totp_guide::REVERIFY_REFUSED),
        Some(api_error_codes::TOTP_SESSION_REQUIRED),
    )
}

impl Site for Radio {
    fn answer(&mut self, ask: &Ask) -> Option<Answer> {
        if self.unreachable {
            return cut();
        }
        if let Some(answer) = self.open_route(ask) {
            return Some(answer);
        }
        if !self.knows(ask) || std::mem::take(&mut self.refuse_once) {
            return unauthorized();
        }
        let held = AirLockDto {
            station_id: 1,
            holder_kind: LockHolderKind::Client,
            holder_id: Some("poste".to_owned()),
            holder_name: Some("Studio".to_owned()),
            lease_until_utc: Some(DateTime::utc_now().add_ms(60_000)),
            forced: false,
        };
        match ask.path() {
            "/api/auth/me" => {
                let me = format!(r#"{{"user":{},"stations":{}}}"#, web(&julie()), web(&self.stations));
                Some(Ok(HttpResponse::json(200, me)))
            }
            "/api/stations" if self.code_due => code_due(),
            "/api/stations" => ok(&self.stations),
            p if p.ends_with("/state") => ok(&StationStateDto {
                station_id: 1,
                station_code: "RADIO".to_owned(),
                server_utc: DateTime::utc_now(),
                lock: AirLockDto::free(1),
                mode: 2,
                playlist: self.playlist.clone(),
                ..StationStateDto::default()
            }),
            p if p.ends_with("/heartbeat") => ok(&HeartbeatResponse {
                accepted: true,
                server_utc: DateTime::utc_now(),
                lock: held,
                lease_renewed: true,
                message: None,
            }),
            p if p.ends_with("/control/request") => ok(&LockResult {
                granted: true,
                lock: held,
                token: Some(Uuid::new_v4()),
                message: None,
            }),
            p if p.ends_with("/control/release") => ok(&true),
            p if p.ends_with("/encoders/status") => ok(&Vec::<EncoderStatusDto>::new()),
            p if p.ends_with("/health") => ok(&HealthReportDto::default()),
            p if p.ends_with("/asrun") => ok(&0),
            _ => refusal(404, "inconnu", None, None),
        }
    }
}

/// Ce que la racine de composition garde pour ouvrir une antenne.
struct Launcher {
    config: SharedConfig,
    dir: PathBuf,
    audio: Arc<StationAudio>,
    clock: Rc<ManualUiClock>,
    toasts: Rc<ToastService>,
    dialogs: Rc<DialogHostViewModel>,
    utc_now: Rc<Cell<DateTime>>,
    opened: Cell<u32>,
    root: RefCell<Weak<RootViewModel>>,
}

enum FromSession {
    Info(String),
    CodeAccepted,
}

impl Launcher {
    fn air(&self) -> AirOutput {
        let engine = &self.audio.engine;
        let bus = engine.create_bus("AIR").unwrap();
        let settings = AudioOutputSettings {
            api: AudioApi::Null,
            format: AudioFormat::STUDIO48,
            latency_ms: 20,
            ..AudioOutputSettings::default()
        };
        engine.open_output(&bus, &settings).unwrap();
        AirOutput {
            audio: engine.clone(),
            bus,
            player_buses: Vec::new(),
        }
    }

    /// Le meme assemblage que la racine de composition, sans micro, sans ecoute et sans WebSocket.
    fn session(&self, opened: &ConnectionResult, clock: &Rc<SessionUiClock>) -> Rc<StationSession> {
        let (api, station) = (opened.api.clone(), opened.station.clone());
        let user = api.user().unwrap();
        let link = Arc::new(HttpStationLink::new(api.clone(), &station.code));
        let queue = self.dir.join(format!("asrun-{}.jsonl", station.code));
        let options = ClientSessionOptions::new("poste", "STUDIO-1", station.id, self.dir.join("cache"), queue);
        let output = opened.studio_local.then(|| self.air());
        let client = Arc::new(ClientSession::new(link.clone(), options, output).unwrap());

        let layouts = Arc::new(ApiCartwallStore::new(api.clone(), &station.code, &self.dir).unwrap());
        let cartwall = CartwallViewModel::new(
            CartwallRemote::new(self.audio.cartwall.clone()),
            layouts,
            &**clock,
            self.dialogs.clone(),
            station.id,
            true,
        );
        let main = MainViewModel::new(
            &**clock,
            self.dialogs.clone(),
            Rc::new(SingleSkinManager::default()),
            cartwall.clone(),
        );
        main.server_encrypted.set(Some(api.is_encrypted()));
        let (remote, local) = (RemoteAirController::new(link.clone()), LocalAirController::new(client.clone()));
        main.set_air(Some(SessionAirController::new(client.clone(), remote.clone(), local)));
        cartwall
            .can_prepare
            .set(user.access().can(perm::CARTWALL_MODIFIER, Some(&station.code)));
        let binder = LiveStationBinder::new(
            main.clone(),
            link.clone(),
            client.clone(),
            station.clone(),
            &user,
            &**clock,
            BinderOptions::default(),
        );
        remote
            .state_returned
            .on(&Rc::downgrade(&binder), |binder, state| binder.on_state(Arc::new(state.clone())));
        let renewer = TokenRenewer::new(api.clone(), Some(self.config.clone()));
        renewer.start();

        let localizer = Arc::new(MediaLocalizer::new(api.clone(), None, self.dir.join("cache")));
        let stores = SessionStores {
            cues: Arc::new(LocalizingCueStore::new(Arc::new(ApiCueStore::new(api.clone())), localizer)),
            media: Arc::new(ApiMediaStore::new(api.clone(), &station.code)),
            log: Arc::new(ApiLogStore::new(api.clone(), &station.code)),
            voice_tracks: Arc::new(ApiVoiceTrackStore::new(api.clone(), &station.code, user.username.clone())),
            airchecks: Arc::new(ApiAircheckStore::new(api.clone(), &station.code)),
        };
        let identity = SessionIdentity {
            is_demo: false,
            station_id: station.id,
            station_code: station.code.clone(),
            user_name: user.username.clone(),
            access: user.access(),
            api_base: Some(api.base_address().clone()),
        };
        let session = StationSession::new(main.clone(), cartwall.clone(), stores, identity, links(opened, &client));
        let holder = client.clone();
        session.set_holds_air(move || holder.holds_air());
        let sync = StationSyncFeed::new(link.clone());

        let (api_kept, link_kept, sync_kept, client_kept, renewer_kept, binder_kept) =
            (api.clone(), link.clone(), sync.clone(), client.clone(), renewer, binder.clone());
        session.keep(api_kept);
        session.own(move || Box::pin(async move { _ = off_thread(async move { link_kept.close().await }).await }));
        session.own(move || Box::pin(async move { _ = off_thread(async move { sync_kept.close().await }).await }));
        session.own(move || Box::pin(async move { _ = off_thread(async move { client_kept.close().await }).await }));
        session.own(move || Box::pin(async move { _ = off_thread(async move { renewer_kept.close().await }).await }));
        session.own(move || {
            binder_kept.dispose();
            Box::pin(std::future::ready(()))
        });
        binder
            .access_changed
            .on(&Rc::downgrade(&session), |session, access| session.update_access(access.clone()));

        // Code accepte : la session retrouve tous les droits du compte, que porte la reponse, sans attendre le WebSocket.
        let account = api.clone();
        let (rights, info) = (Rc::downgrade(&binder), main.clone());
        let inbox = Inbox::new(move |message| match message {
            FromSession::Info(text) => drop(info.last_info.set(text)),
            FromSession::CodeAccepted => {
                if let Some((binder, user)) = rights.upgrade().zip(account.user()) {
                    binder.apply_access(user.access());
                }
            }
        });
        let send = inbox.sender();
        session.keep(listen(&api, ApiClient::code_accepted, move |()| send(FromSession::CodeAccepted)));
        let send = inbox.sender();
        session.keep(inbox);
        start(async move { drop(cartwall.load().await) });
        sync.start();
        let studio_local = opened.studio_local;
        spawn(async move {
            let opening = async {
                client.start().await?;
                if studio_local {
                    let lock = client.take_air(false).await?;
                    if !lock.granted {
                        let why = lock.message.unwrap_or_else(|| "antenne indisponible".to_owned());
                        send(FromSession::Info(format!("Studio local refusé : {why} — poste en télécommande.")));
                    }
                }
                Ok::<(), radio_client_core::Error>(())
            };
            if let Err(error) = opening.await {
                send(FromSession::Info(format!("Serveur injoignable : {error}")));
            }
        });
        session
    }

    fn shell(&self, opened: &ConnectionResult) -> Rc<ShellViewModel> {
        self.opened.set(self.opened.get() + 1);
        let clock = Rc::new(SessionUiClock::new(&*self.clock));
        let session = self.session(opened, &clock);
        let ticking = clock.clone();
        session.own(move || {
            ticking.dispose();
            Box::pin(std::future::ready(()))
        });
        let root = self.root.borrow().upgrade().unwrap();
        let (switching, leaving) = (Rc::downgrade(&root), Rc::downgrade(&root));
        let utc_now = self.utc_now.clone();
        let options = ShellOptions {
            utc_now: Rc::new(move || utc_now.get()),
            antenna: Some(AntennaSwitchOptions {
                stations: root.connect.shared_stations(),
                switch_to: Rc::new(move |station, studio_local| {
                    let root = switching.upgrade().unwrap();
                    Box::pin(async move { root.switch(&station, studio_local).await })
                }),
                sign_out: Some(Rc::new(move || {
                    let root = leaving.upgrade().unwrap();
                    Box::pin(async move { root.logout().await })
                })),
                read_stations: None,
            }),
            ..ShellOptions::new(self.config.clone(), self.dir.clone())
        };
        ShellViewModel::new(
            session,
            clock,
            self.toasts.clone(),
            self.dialogs.clone(),
            Rc::new(RecordingBrowser::default()),
            None,
            options,
        )
    }
}

/// Ce que la session sait demander au serveur : rendre l'antenne, se rouvrir, redonner le code, se terminer.
fn links(opened: &ConnectionResult, client: &Arc<ClientSession>) -> ServerLinks {
    let (api, config, keeper) = (&opened.api, &opened.config, &opened.keeper);
    let reconnect = {
        let (api, config, keeper) = (api.clone(), config.clone(), keeper.clone());
        move || ConnectViewModel::for_reconnect(&config, api.clone(), Some(keeper.clone()))
    };
    let enter_code = api.server_has_sessions().then(|| -> Rc<dyn Fn() -> Rc<ConnectViewModel>> {
        let (api, config, keeper) = (api.clone(), config.clone(), keeper.clone());
        Rc::new(move || ConnectViewModel::for_session_code(&config, api.clone(), Some(keeper.clone())))
    });
    let (is_due, due, minutes, ending, ended, client) =
        (api.clone(), api.clone(), api.clone(), api.clone(), keeper.clone(), client.clone());
    ServerLinks {
        release_air: Some(Rc::new(move || {
            let client = client.clone();
            Box::pin(background(async move {
                client.release_air().await;
                Ok(())
            }))
        })),
        reconnect: Some(Rc::new(reconnect)),
        enter_code,
        is_code_due: Some(Rc::new(move |now| {
            is_due.is_code_due() || is_due.second_factor_due_utc().is_some_and(|due| now >= due)
        })),
        code_due_utc: Some(Rc::new(move || due.second_factor_due_utc())),
        code_minutes: Some(Rc::new(move || minutes.second_factor_minutes())),
        end_server_session: Some(Rc::new(move || {
            let (api, keeper) = (ending.clone(), ended.clone());
            Box::pin(background(async move {
                api.logout(keeper.renewal_token().as_deref()).await;
                Ok(())
            }))
        })),
        ..ServerLinks::default()
    }
}

pub struct Rig {
    pub scratch: Rc<Scratch>,
    pub server: Arc<Server<Radio>>,
    pub config: SharedConfig,
    pub connect: Rc<ConnectViewModel>,
    pub root: Rc<RootViewModel>,
    pub toasts: Rc<ToastService>,
    pub dialogs: Rc<DialogHostViewModel>,
    /// Heure vue par la coquille (echeance du code), avancee a la main.
    pub utc_now: Rc<Cell<DateTime>>,
    launcher: Rc<Launcher>,
    clients: Rc<RefCell<Vec<Arc<ApiClient>>>>,
    now: Cell<NaiveDateTime>,
    studio_local: bool,
    stopped: Cell<bool>,
}

impl Rig {
    pub fn new(site: Radio, studio_local: bool) -> Self {
        Self::on(&Rc::new(Scratch::new()), &Server::new(site), studio_local)
    }

    /// Le poste relance sur le meme dossier, face au meme serveur.
    pub fn restarted(&self) -> Self {
        self.stop();
        Self::on(&self.scratch, &self.server, self.studio_local)
    }

    pub fn on(scratch: &Rc<Scratch>, server: &Arc<Server<Radio>>, studio_local: bool) -> Self {
        let config = SharedConfig::load(Some(&scratch.dir().join("client.json")));
        config.update(|c| {
            c.client_name = "STUDIO-1".to_owned();
            if !c.has_server() {
                c.server_url = "https://serveur.exemple:8443".to_owned();
            }
        });
        let clients = Rc::new(RefCell::new(Vec::new()));
        let (made, site) = (clients.clone(), server.clone());
        let options = ConnectOptions {
            api_factory: Some(Rc::new(move |address: Url| {
                let client = site.client(address, None);
                made.borrow_mut().push(client.clone());
                client
            })),
            ..ConnectOptions::default()
        };
        let connect = ConnectViewModel::new(&config, options);
        let clock = ManualUiClock::new();
        let launcher = Rc::new(Launcher {
            config: config.clone(),
            dir: scratch.dir().to_owned(),
            audio: StationAudio::create_software(Arc::new(TestDecoders)).unwrap(),
            toasts: ToastService::new(&*clock),
            clock,
            dialogs: DialogHostViewModel::new(),
            utc_now: Rc::new(Cell::new(DateTime::utc_now())),
            opened: Cell::new(0),
            root: RefCell::default(),
        });
        let opening = launcher.clone();
        let root = RootViewModel::new(
            connect.clone(),
            Rc::new(|| panic!("pas de démonstration ici")),
            Rc::new(move |opened| Box::pin(std::future::ready(Ok(opening.shell(&opened))))),
        );
        root.air_release_fade.set(Duration::ZERO);
        launcher.root.replace(Rc::downgrade(&root));
        // La fenetre s'ouvre : l'ecran de connexion reprend de lui-meme la session gardee.
        start(connect.start());
        let rig = Self {
            scratch: scratch.clone(),
            server: server.clone(),
            config,
            connect,
            root,
            toasts: launcher.toasts.clone(),
            dialogs: launcher.dialogs.clone(),
            utc_now: launcher.utc_now.clone(),
            launcher,
            clients,
            now: Cell::new(local_now()),
            studio_local,
            stopped: Cell::new(false),
        };
        rig.tick(3);
        rig
    }

    pub fn live_client(&self) -> Arc<ApiClient> {
        self.clients.borrow().last().unwrap().clone()
    }

    pub fn shell(&self) -> Rc<ShellViewModel> {
        self.root.shell().expect("aucune coquille ouverte")
    }

    pub fn main(&self) -> Rc<MainViewModel> {
        self.shell().session.main.clone()
    }

    pub fn shells_opened(&self) -> u32 {
        self.launcher.opened.get()
    }

    /// Ce que « Rester connecté » a garde sur le disque.
    pub fn kept(&self) -> Option<RememberedSession> {
        flush_disk();
        SessionVault::new(self.scratch.dir().join(SessionVault::FILE_NAME)).load()
    }

    pub fn written_config(&self) -> String {
        flush_disk();
        std::fs::read_to_string(self.scratch.dir().join("client.json")).unwrap()
    }

    pub fn tick(&self, frames: u32) {
        for _ in 0..frames {
            self.now.set(self.now.get() + FRAME);
            self.launcher.clock.advance_to(ms(40), self.now.get());
            Dispatcher::advance(FRAME);
        }
    }

    /// Fait tourner l'interface et son horloge jusqu'a ce que `done` soit vrai : le serveur simule et le moteur audio repondent sur d'autres fils.
    #[track_caller]
    pub fn until(&self, what: &str, mut done: impl FnMut() -> bool) {
        wait_until(what, || {
            self.tick(1);
            done()
        });
        self.tick(2);
    }

    #[track_caller]
    pub fn finish(&self, command: &Command) {
        press(command);
        self.until("la fin d'une commande", || !command.is_running());
    }

    /// Un appel ordinaire de la session : les stations du compte.
    #[track_caller]
    pub fn gesture(&self) -> radio_client_core::Result<Vec<StationSummaryDto>> {
        let api = self.live_client();
        super::site::call(async move { api.get("/api/stations").await })
    }

    /// Ecran de connexion : compte, mot de passe, case, code.
    #[track_caller]
    pub fn sign_in(&self, stay_signed_in: bool) {
        let connect = &self.connect;
        connect.username.set("julie");
        connect.password.set("secret");
        connect.stay_signed_in.set(stay_signed_in);
        self.finish(&connect.login_command);
        if connect.step.get() == ConnectStep::Code {
            connect.totp_code.set(GOOD_CODE);
            self.finish(&connect.submit_code_command);
        }
        assert!(connect.is_authenticated.get(), "{}", connect.status.get());
    }

    /// Puis l'antenne : la coquille s'ouvre.
    #[track_caller]
    pub fn open_air(&self) {
        let stations = self.connect.stations().to_vec();
        self.connect
            .selected_station
            .set(stations.into_iter().find(|station| station.code == "RADIO"));
        self.connect.studio_local.set(self.studio_local);
        press(&self.connect.connect_command);
        self.until("ouverture de l'antenne", || self.root.shell().is_some());
        self.tick(5);
    }

    /// Changement d'antenne en telecommande ; rend le refus.
    #[track_caller]
    pub fn switch(&self, code: &str) -> Option<String> {
        let root = self.root.clone();
        let station = self
            .connect
            .stations()
            .to_vec()
            .into_iter()
            .find(|station| station.code == code)
            .unwrap();
        let refusal = wait(async move { root.switch(station.dto(), false).await });
        self.tick(5);
        refusal
    }

    /// Le serveur ne reconnait plus le jeton, renouvellement compris, et un appel de la session s'en apercoit.
    #[track_caller]
    pub fn expire_session(&self) {
        self.server.site().valid.clear();
        self.gesture().expect_err("le jeton est refuse");
        self.until("la coquille le sait", || self.main().is_session_expired.get());
    }

    pub fn has_toast(&self, text: &str) -> bool {
        self.toasts.items().to_vec().iter().any(|toast| toast.message.contains(text))
    }

    /// La reprise du demarrage arrive a `done`, sans travail en cours.
    #[track_caller]
    pub fn started(&self, what: &str, mut done: impl FnMut() -> bool) {
        self.until(what, || done() && !self.connect.is_busy.get());
    }

    /// Ferme la fenetre sans effacer le dossier.
    pub fn stop(&self) {
        if self.stopped.replace(true) {
            return;
        }
        if let Some(shell) = self.root.shell() {
            let session = shell.session.clone();
            wait(async move { session.dispose().await });
        }
        let audio = self.launcher.audio.clone();
        wait(radio_client_presentation::abstractions::blocking(move || audio.dispose()));
        flush_disk();
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.stop();
        }
    }
}
