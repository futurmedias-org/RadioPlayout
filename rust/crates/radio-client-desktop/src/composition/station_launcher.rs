//! Ouverture d'une antenne : la demonstration, ou un serveur (telecommande ou studio local).

use std::{
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use async_trait::async_trait;
use radio_audio::{
    decoding::FfmpegDecoderFactory,
    rendering::{FfmpegHookRenderer, HookRenderer},
};
use radio_automation::{AutomationOptions, PlaylistEntry};
use radio_client_core::{
    ClientConfig, Error, SharedConfig,
    api::{
        api_aircheck_store::ApiAircheckStore,
        api_client::ApiClient,
        api_media_store::ApiMediaStore,
        api_stores::{ApiCartwallStore, ApiCueStore, ApiLogStore, ApiVoiceTrackStore},
        http_station_link::HttpStationLink,
        media_localizer::{LocalizingCueStore, MediaLocalizer},
        station_sync_feed::StationSyncFeed,
        token_renewer::TokenRenewer,
    },
    client_session::{AirOutput, ClientSession, ClientSessionOptions},
    cue_store::CueStore,
    log_store::LogStore,
    media_store::MediaStore,
    spawn,
};
use radio_client_presentation::{
    abstractions::{Inbox, background, blocking, listen, off_thread, start},
    services::{
        AuditionPflPlayer, BinderOptions, CartwallRemote, DialogService, EntryFactory, LiveStationBinder, LocalAirController,
        RemoteAirController, SessionAirController, SessionUiClock, SingleSkinManager, UiClock, demo_media_store,
    },
    session::{
        ServerLinks, SessionIdentity, SessionStores, StationSession, demo_media,
        demo_station_factory::{self, DemoFiles, DemoOptions},
    },
    view_models::{
        CartMedia, CartwallViewModel, ConnectViewModel, ConnectionResult, MainViewModel, MediaInsertTarget, PlaylistInsertTarget,
    },
};
use radio_contracts::{perm, sync_domains};
use uuid::Uuid;

use super::audio_host::AudioHost;
use crate::log::Log;

pub struct StationLauncher {
    config: SharedConfig,
    audio: Arc<AudioHost>,
    clock: Rc<dyn UiClock>,
    dialogs: Rc<dyn DialogService>,
    data_dir: PathBuf,
    log: Log,
}

/// Ce que les taches du serveur ont a dire a l'antenne ouverte.
enum FromServer {
    Info(String),
    Changed(Vec<String>),
    CodeAccepted,
}

impl StationLauncher {
    pub fn new(
        config: SharedConfig,
        audio: Arc<AudioHost>,
        clock: Rc<dyn UiClock>,
        dialogs: Rc<dyn DialogService>,
        data_dir: &Path,
        log: Log,
    ) -> Rc<Self> {
        Rc::new(Self {
            config,
            audio,
            clock,
            dialogs,
            data_dir: data_dir.to_owned(),
            log,
        })
    }

    pub async fn open_demo(&self) -> Result<Rc<StationSession>, String> {
        let dir = self.data_dir.clone();
        let files = blocking(move || DemoFiles::open(&dir, demo_media::files(&dir))).await;
        let files = files.ok_or("Démonstration indisponible")?.map_err(|error| error.to_string())?;
        let options = DemoOptions {
            duration_reader: Some(demo_media_store::duration_reader(self.audio.decoders.clone())),
            ..DemoOptions::default()
        };
        let session = demo_station_factory::create(&*self.clock, &self.dialogs, &self.audio.station, &files, options);
        // Micro reel du poste quand il y en a un : en demonstration aussi, la prise du voice track s'enregistre vraiment.
        if let Some(simulated) = session.studio() {
            simulated.dispose();
        }
        session.set_studio(self.audio.studio(&self.data_dir));
        let cartwall = session.cartwall.clone();
        start(async move { drop(cartwall.load().await) });
        Ok(session)
    }

    /// `clock` : l'horloge de cette session, fermee avec elle.
    pub async fn open_live(&self, opened: &ConnectionResult, clock: &Rc<SessionUiClock>) -> Result<Rc<StationSession>, String> {
        let (api, station, config) = (opened.api.clone(), opened.station.clone(), opened.config.snapshot());
        let user = api.user().ok_or("Session sans utilisateur")?;
        let link = Arc::new(HttpStationLink::new(api.clone(), &station.code));
        // Les cartes son s'ouvrent sur ce fil : un pilote ASIO refuse les autres.
        let output = opened.studio_local.then(|| self.air()).transpose()?;
        let air_bus = output.as_ref().map(|output| output.bus.clone());
        let prepared = {
            let (dir, link, api, code) = (self.data_dir.clone(), link.clone(), api.clone(), station.code.clone());
            blocking(move || prepare(&dir, &config, link, api, station.id, &code, output)).await
        };
        let prepared = prepared.ok_or("Ouverture interrompue")?.map_err(|error| error.to_string())?;
        let client = prepared.client;

        let cartwall = CartwallViewModel::new(
            CartwallRemote::new(self.audio.station.cartwall.clone()),
            Arc::new(prepared.layouts),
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
        main.set_air(Some(SessionAirController::new(client.clone(), remote.clone(), local.clone())));
        // Micro a l'antenne : studio local seulement, sur le bus du player A, jamais la pre-ecoute. En telecommande l'antenne est generee par le serveur :
        // le bouton MICRO est grise et dit que le micro passe par la console.
        let microphone = air_bus.map(|bus| self.audio.live_microphone(&bus));
        main.set_microphone(microphone.as_ref().map(|microphone| microphone.device()));
        let media: Arc<dyn MediaStore> = Arc::new(ApiMediaStore::new(api.clone(), &station.code));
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

        let cache = self.data_dir.join("cache");
        let localizer = Arc::new(MediaLocalizer::new(api.clone(), opened.config.read(ClientConfig::mapping), cache));
        let cues: Arc<dyn CueStore> = Arc::new(LocalizingCueStore::new(Arc::new(ApiCueStore::new(api.clone())), localizer.clone()));
        let log_store: Arc<dyn LogStore> = Arc::new(ApiLogStore::new(api.clone(), &station.code));
        local.set_entry_factory(Arc::new(LibraryEntries {
            media: media.clone(),
            localizer: localizer.clone(),
        }));
        self.connect_cues(&main, &cues, &localizer);
        // Une ligne engagee par le moteur du poste porte « PART » et ses gestes sont grises.
        let engaged = Rc::downgrade(&binder);
        main.set_committed_probe(Some(Rc::new(move |entry| {
            engaged.upgrade().is_some_and(|binder| binder.is_committed(entry))
        })));
        // Telecommande : le poste ne sait pas ce que le serveur a charge ; « PRÊT » seulement quand le studio local tient l'antenne.
        let holder = client.clone();
        main.set_holds_air_probe(Some(Rc::new(move || holder.holds_air())));
        // En ASSIST, seul le moteur du poste dit s'il tire les heures fixes : le contrat du serveur ne le porte pas.
        let (holder, fires) = (client.clone(), AutomationOptions::default().hard_times_fire_in_assist);
        main.set_assist_hard_times_probe(Some(Rc::new(move || holder.holds_air().then_some(fires))));
        connect_library(&main, &cartwall, &media, &localizer);
        cartwall
            .can_prepare
            .set(user.access().can(perm::CARTWALL_MODIFIER, Some(&station.code)));
        connect_hours(&main, &log_store, station.id);
        if let Ok(zone) = station.time_zone.parse() {
            main.station_time_zone.set(zone);
        }

        let stores = SessionStores {
            cues,
            media,
            log: log_store,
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
        let session = StationSession::new(main.clone(), cartwall.clone(), stores, identity, server_links(opened, &client));
        session.set_studio(self.audio.studio(&self.data_dir));
        let holder = client.clone();
        session.set_holds_air(move || holder.holds_air());

        let sync = StationSyncFeed::new(link.clone());
        self.keep_open(&session, &api, &link, &sync, &client, &renewer, &binder);
        if let Some(microphone) = microphone {
            session.own(move || Box::pin(async move { _ = blocking(move || microphone.dispose()).await }));
        }

        let inbox = {
            let (account, rights) = (api.clone(), Rc::downgrade(&binder));
            let (info, shown) = (Rc::downgrade(&main), Rc::downgrade(&session));
            Inbox::new(move |message| match message {
                FromServer::Info(text) => {
                    if let Some(main) = info.upgrade() {
                        main.last_info.set(text);
                    }
                }
                FromServer::Changed(domains) => {
                    let Some((session, main)) = shown.upgrade().zip(info.upgrade()) else {
                        return;
                    };
                    session.sync.notify(&domains);
                    // LOG modifie ailleurs : les en-tetes d'heure de l'Antenne relisent leur etat (puce « LOG MODIFIÉ »).
                    if domains.iter().any(|domain| domain == sync_domains::LOG) {
                        start(async move { main.refresh_log_changed().await });
                    }
                }
                // Le message « access » du WebSocket ne redit pas les droits si le socket s'est rouvert entre l'echeance et le code.
                FromServer::CodeAccepted => {
                    if let Some((binder, user)) = rights.upgrade().zip(account.user()) {
                        binder.apply_access(user.access());
                    }
                }
            })
        };
        let send = inbox.sender();
        session.keep(listen(&api, ApiClient::code_accepted, move |()| send(FromServer::CodeAccepted)));
        let (send, hosting) = (inbox.sender(), binder.hosting().clone());
        session.keep(listen(&sync, StationSyncFeed::changed, move |domains| {
            // Station modifiee dans l'administration : l'hebergement est relu tout de suite, le poste se rebranche des qu'elle tourne.
            if domains.iter().any(|domain| domain == sync_domains::SETTINGS) {
                hosting.check_now();
            }
            send(FromServer::Changed(domains.clone()));
        }));
        let send = inbox.sender();
        session.keep(inbox);

        start(async move { drop(cartwall.load().await) });
        link.start_web_socket();
        sync.start();
        let (hosting, log, studio_local) = (binder.hosting().clone(), self.log.clone(), opened.studio_local);
        spawn(async move {
            let Err(error) = take_place(&client, studio_local, &send).await else {
                return;
            };
            if let Error::Api(refusal) = &error
                && refusal.is_station_not_hosted()
            {
                // Un etat de la station, deja ecrit par la liaison (puce, ecran Antenne), pas une panne.
                hosting.report_not_hosted(refusal.not_hosted_reason());
                return;
            }
            log.write(&format!("Session : {error}"));
            let what = if matches!(error, Error::Api(_)) {
                "Antenne indisponible"
            } else {
                "Serveur injoignable"
            };
            send(FromServer::Info(format!("{what} : {error}")));
        });
        Ok(session)
    }

    fn air(&self) -> Result<AirOutput, String> {
        let (air, air_b) = self.config.read(|config| (config.air.clone(), config.air_b.clone()));
        let open = |name, config| self.audio.air_bus(name, config).map_err(|error| error.to_string());
        let bus = open("AIR", &air)?;
        let player_buses = match &air_b {
            Some(config) => vec![bus.clone(), open("AIR B", config)?],
            None => Vec::new(),
        };
        Ok(AirOutput {
            audio: self.audio.station.engine.clone(),
            bus,
            player_buses,
        })
    }

    /// Marqueurs et pre-ecoute : le fichier de la lettre reseau, sinon la copie telechargee.
    fn connect_cues(&self, main: &Rc<MainViewModel>, cues: &Arc<dyn CueStore>, localizer: &Arc<MediaLocalizer>) {
        let read = {
            let cues = cues.clone();
            Rc::new(move |id: i64| {
                let cues = cues.clone();
                Box::pin(background(async move { cues.get(id).await })) as _
            })
        };
        let (localizer, log) = (localizer.clone(), self.log.clone());
        let resolve = Rc::new(move |item: &Rc<radio_client_presentation::view_models::PlaylistItemViewModel>| {
            let wanted = item.media_item_id.zip(Some(item.file_path.clone()).filter(|path| !path.is_empty()));
            let (localizer, log) = (localizer.clone(), log.clone());
            Box::pin(async move {
                let Some((id, path)) = wanted else { return Ok(None) };
                match background(async move { localizer.ensure(id, &path).await }).await {
                    Ok(path) => Ok(Some(text_of(path))),
                    Err(error) => {
                        log.write(&format!("Fichier {id} indisponible : {error}"));
                        Ok(None)
                    }
                }
            }) as _
        });
        main.set_pfl(Some(AuditionPflPlayer::new(
            self.audio.station.pfl_audition.clone(),
            read.clone(),
            resolve,
        )));
        main.set_cue_loader(Some(Rc::new(move |item| read(item.media_item_id.unwrap_or(item.id)))));
        main.reload_deck_cues();
    }

    /// Ce que ferme la session, dans l'ordre inverse.
    #[allow(clippy::too_many_arguments)]
    fn keep_open(
        &self,
        session: &Rc<StationSession>,
        api: &Arc<ApiClient>,
        link: &Arc<HttpStationLink>,
        sync: &Arc<StationSyncFeed>,
        client: &Arc<ClientSession>,
        renewer: &Arc<TokenRenewer>,
        binder: &Rc<LiveStationBinder>,
    ) {
        session.keep(api.clone());
        let (link, sync, client, renewer) = (link.clone(), sync.clone(), client.clone(), renewer.clone());
        session.own(move || Box::pin(async move { _ = off_thread(async move { link.close().await }).await }));
        session.own(move || Box::pin(async move { _ = off_thread(async move { sync.close().await }).await }));
        session.own(move || Box::pin(async move { _ = off_thread(async move { client.close().await }).await }));
        session.own(move || Box::pin(async move { _ = off_thread(async move { renewer.close().await }).await }));
        // Droits changes pendant la connexion : les boutons suivent ; le son et la session ne bougent pas.
        binder
            .access_changed
            .on(&Rc::downgrade(session), |session, access| session.update_access(access.clone()));
        let binder = binder.clone();
        session.own(move || {
            binder.dispose();
            Box::pin(std::future::ready(()))
        });

        let writer = |sentence: fn(&str) -> String| {
            let (log, api) = (self.log.clone(), Arc::downgrade(api));
            move |(): &()| {
                let user = api.upgrade().and_then(|api| api.user()).map(|user| user.username);
                log.write(&sentence(&user.unwrap_or_default()));
            }
        };
        session.keep(listen(
            api,
            ApiClient::session_expired,
            writer(|user| format!("Session expirée ({user})")),
        ));
        session.keep(listen(
            api,
            ApiClient::session_restored,
            writer(|user| format!("Session rouverte ({user})")),
        ));
        let due = writer(|user| format!("Code du téléphone attendu ({user}) : gestes refusés jusqu'au code, l'antenne continue"));
        session.keep(listen(api, ApiClient::code_due, due));
        session.keep(listen(
            api,
            ApiClient::code_accepted,
            writer(|user| format!("Code du téléphone accepté ({user})")),
        ));
    }
}

struct Prepared {
    client: Arc<ClientSession>,
    layouts: ApiCartwallStore,
}

/// Les dossiers et les fichiers de l'antenne, hors du fil de l'interface.
fn prepare(
    dir: &Path,
    config: &ClientConfig,
    link: Arc<HttpStationLink>,
    api: Arc<ApiClient>,
    station_id: i32,
    code: &str,
    output: Option<AirOutput>,
) -> radio_client_core::Result<Prepared> {
    let two_players = output.as_ref().is_some_and(|output| !output.player_buses.is_empty());
    let hooks = FfmpegDecoderFactory::locate()
        .map(|ffmpeg| FfmpegHookRenderer::with_options(ffmpeg, dir.join("hooks"), FfmpegHookRenderer::DEFAULT_TIMEOUT))
        .transpose()
        .map_err(|error| Error::InvalidOperation(error.to_string()))?;
    let options = ClientSessionOptions {
        cache_bytes: config.cache_bytes,
        path_mapping: config.mapping(),
        automation: Some(AutomationOptions {
            player_count: if two_players { 2 } else { 3 },
            hook_renderer: hooks.map(|hooks| Arc::new(hooks) as Arc<dyn HookRenderer>),
            ..AutomationOptions::default()
        }),
        ..ClientSessionOptions::new(
            client_identity(dir),
            &config.client_name,
            station_id,
            dir.join("cache"),
            dir.join(format!("asrun-{code}.jsonl")),
        )
    };
    Ok(Prepared {
        client: Arc::new(ClientSession::new(link, options, output)?),
        layouts: ApiCartwallStore::new(api, code, dir).map_err(|error| Error::Io(Arc::new(error)))?,
    })
}

/// Connexion du poste a l'antenne ; en studio local, il la prend.
async fn take_place(client: &ClientSession, studio_local: bool, send: &impl Fn(FromServer)) -> radio_client_core::Result<()> {
    client.start().await?;
    if studio_local {
        let lock = client.take_air(false).await?;
        if !lock.granted {
            let why = lock.message.unwrap_or_else(|| "antenne indisponible".to_owned());
            send(FromServer::Info(format!("Studio local refusé : {why} — poste en télécommande.")));
        }
    }
    Ok(())
}

/// Mediatheque du serveur : glisser vers la playlist, recherche de l'Antenne, preparation du cartoucheur.
fn connect_library(
    main: &Rc<MainViewModel>,
    cartwall: &Rc<CartwallViewModel>,
    media: &Arc<dyn MediaStore>,
    localizer: &Arc<MediaLocalizer>,
) {
    let drops = PlaylistInsertTarget::new(main.clone(), media.clone());
    main.set_media_drop_handler(Some(Rc::new(move |id, index| {
        let drops = drops.clone();
        Box::pin(async move { Ok(drops.insert_at(id, index).await) })
    })));
    let searched = media.clone();
    let search: radio_client_presentation::view_models::MediaSearcher = Rc::new(move |query| {
        let media = searched.clone();
        Box::pin(background(async move { media.page(&query).await }))
    });
    cartwall.set_media_searcher(Some(search.clone()));
    main.set_media_searcher(Some(search));
    let (media, localizer) = (media.clone(), localizer.clone());
    cartwall.set_media_resolver(Some(Rc::new(move |id| {
        let (media, localizer) = (media.clone(), localizer.clone());
        Box::pin(background(async move {
            let Some(detail) = media.detail(id).await?.filter(|detail| !detail.is_missing) else {
                return Ok(None);
            };
            let local = match localizer.ensure(id, &detail.file_path).await {
                Ok(path) => Some(text_of(path)),
                Err(_) => Path::new(&detail.file_path).is_file().then(|| detail.file_path.clone()),
            };
            Ok(local.map(|local_path| CartMedia {
                id: detail.id,
                title: detail.title,
                artist: detail.artist,
                kind: detail.kind,
                duration_ms: detail.duration_ms,
                cues: detail.cues,
                source_path: detail.file_path,
                local_path,
            }))
        }))
    })));
}

/// « Charger une heure », et le LOG modifie d'une heure deja chargee.
fn connect_hours(main: &Rc<MainViewModel>, log: &Arc<dyn LogStore>, station_id: i32) {
    let store = log.clone();
    main.set_log_hours_source(Some(Rc::new(move |from, to| {
        let store = store.clone();
        Box::pin(background(async move { store.get_hours(station_id, from, to).await }))
    })));
    let store = log.clone();
    main.set_reload_hour_source(Some(Rc::new(move |hour, confirmed, token| {
        let store = store.clone();
        Box::pin(background(async move {
            store.reload_loaded_hour(station_id, hour, confirmed, token.as_deref()).await
        }))
    })));
    let store = log.clone();
    main.set_reloads_hours(Some(Rc::new(move || store.edits_loaded_hours())));
}

/// Ce que la session sait demander au serveur.
fn server_links(opened: &ConnectionResult, client: &Arc<ClientSession>) -> ServerLinks {
    let (api, config, keeper) = (&opened.api, &opened.config, &opened.keeper);
    let reconnect = {
        let (api, config, keeper) = (api.clone(), config.clone(), keeper.clone());
        move || ConnectViewModel::for_reconnect(&config, api.clone(), Some(keeper.clone()))
    };
    // Un serveur anterieur au contrat 1.23 ne redemande jamais le code : ni volet, ni entree dans la palette.
    let enter_code = api.server_has_sessions().then(|| -> Rc<dyn Fn() -> Rc<ConnectViewModel>> {
        let (api, config, keeper) = (api.clone(), config.clone(), keeper.clone());
        Rc::new(move || ConnectViewModel::for_session_code(&config, api.clone(), Some(keeper.clone())))
    });
    let (is_due, due, minutes) = (api.clone(), api.clone(), api.clone());
    let (ending, ended, about, triggered) = (api.clone(), keeper.clone(), api.clone(), api.clone());
    let (client, code) = (client.clone(), opened.station.code.clone());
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
        server_info: Some(Rc::new(move || {
            let api = about.clone();
            Box::pin(background(async move { api.version().await }))
        })),
        server_trigger: Some(Rc::new(move |key| {
            let (api, path) = (triggered.clone(), trigger_path(&code, &key));
            Box::pin(async move {
                match background(async move { api.post_only(&path, &()).await }).await {
                    Ok(()) => Ok(None),
                    Err(Error::Api(refusal)) => Ok(Some(refusal.to_string())),
                    Err(error) => Err(error.to_string()),
                }
            })
        })),
    }
}

fn trigger_path(code: &str, key: &str) -> String {
    // `Uri.EscapeDataString` : tout sauf les lettres, les chiffres et « -_.~ ».
    let escaped: String = key.bytes().fold(String::new(), |mut text, byte| {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            text.push(byte.into());
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
        text
    });
    format!("/api/stations/{code}/triggers/Rest/{escaped}")
}

/// Lignes ajoutees a l'antenne depuis la mediatheque, en studio local.
struct LibraryEntries {
    media: Arc<dyn MediaStore>,
    localizer: Arc<MediaLocalizer>,
}

#[async_trait]
impl EntryFactory for LibraryEntries {
    async fn entry(&self, id: i64) -> radio_client_core::Result<Option<PlaylistEntry>> {
        let Some(detail) = self.media.detail(id).await?.filter(|detail| !detail.is_missing) else {
            return Ok(None);
        };
        let Ok(path) = self.localizer.ensure(id, &detail.file_path).await else {
            return Ok(None);
        };
        Ok(Some(PlaylistEntry {
            media_item_id: Some(id),
            kind: detail.kind,
            title: detail.title,
            artist: detail.artist,
            file_path: text_of(path),
            duration_ms: detail.duration_ms,
            fade_out_ms: detail.cues.fade_out_ms.unwrap_or(3000),
            cues: detail.cues,
            note: Some("médiathèque".to_owned()),
            ..PlaylistEntry::default()
        }))
    }
}

/// Identite durable du poste aupres du serveur : ses commandes et son verrou d'antenne la portent.
fn client_identity(dir: &Path) -> String {
    let file = dir.join("client-id.txt");
    // Le nom de la machine, comme le nom par defaut du poste.
    let machine = ClientConfig::default().client_name.clone();
    let known = match fs::read_to_string(&file) {
        Ok(text) => text.trim_start_matches('\u{feff}').trim().to_owned(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return machine,
    };
    if !known.is_empty() {
        return known;
    }
    let fresh = format!("{machine}-{}", &Uuid::new_v4().simple().to_string()[..8]);
    match fs::write(&file, &fresh) {
        Ok(()) => fresh,
        Err(_) => machine,
    }
}

fn text_of(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Scratch;

    #[test]
    fn a_post_keeps_its_identity() {
        let scratch = Scratch::new("identity");
        let first = client_identity(scratch.path());
        assert_eq!(client_identity(scratch.path()), first);
        let machine = ClientConfig::default().client_name.clone();
        assert_eq!(first.len(), machine.len() + 9);
        assert!(first.starts_with(&machine));
        fs::write(scratch.path().join("client-id.txt"), " STUDIO-1-abcdef12\r\n").unwrap();
        assert_eq!(client_identity(scratch.path()), "STUDIO-1-abcdef12");
    }

    #[test]
    fn a_console_key_is_escaped() {
        assert_eq!(trigger_path("RADIO", "fader-3"), "/api/stations/RADIO/triggers/Rest/fader-3");
        assert_eq!(
            trigger_path("RADIO", "été/1"),
            "/api/stations/RADIO/triggers/Rest/%C3%A9t%C3%A9%2F1"
        );
    }
}
