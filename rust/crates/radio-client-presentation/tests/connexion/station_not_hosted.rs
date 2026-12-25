//! Station dont l'antenne ne tourne pas sur le serveur (contrat 1.15) : un etat de la station, pas une panne. Liste des stations avec leur etat a la connexion,
//! poste ouvert sur une station arretee, passage tout seul a l'antenne, fermeture 1001 du WebSocket. Le code d'erreur et la fermeture seuls sont dans les tests
//! de `radio-client-core` (hosting.rs).

use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use radio_client_core::{
    api::{
        api_client::ApiClient,
        api_stores::ApiLogStore,
        http_station_link::HttpStationLink,
        station_hosting_monitor::{StationHostingMonitor, StationHostingMonitorOptions},
        station_sync_feed::SyncSource,
    },
    client_session::ClientSession,
    log_store::LogStore,
};
use radio_client_presentation::{
    antenne::AntenneScreenViewModel,
    services::{BinderOptions, LiveStationBinder, LocalAirController, RemoteAirController, SessionAirController, station_hosting_text},
    shell::{Severity, StatusBandViewModel},
    view_models::MainViewModel,
};
use radio_contracts::{
    DateTime, LoginResponse, ServerInfoDto, StationSummaryDto, UserRole, contract_version,
    station_hosting_states::{ERROR, ON_AIR, PENDING, STARTING, STOPPED},
};
use radio_ui::model::Subscription;

use super::{
    bench::{self, Bench},
    fake_api::{Answer, ok, user},
    harness::{Scratch, settle, wait_until},
    hosting_server::{CODE, HostingServer},
    site::{Ask, Server, Site, call, enabled, press, run},
};

// ------------------------------------------------------------------ ecran de connexion

pub(super) struct Hosted(pub(super) Vec<(&'static str, &'static str, Option<&'static str>)>);

impl Hosted {
    fn stations(&self) -> Vec<StationSummaryDto> {
        let one = |(id, (code, state, reason)): (i32, &(&str, &str, Option<&str>))| StationSummaryDto {
            id,
            code: (*code).to_owned(),
            name: format!("Station {code}"),
            time_zone: "Europe/Paris".to_owned(),
            is_enabled: true,
            media_count: 10,
            hosted: Some(*state == ON_AIR),
            state: Some((*state).to_owned()),
            state_reason: reason.map(str::to_owned),
            ..StationSummaryDto::default()
        };
        (1..).zip(&self.0).map(one).collect()
    }
}

impl Site for Hosted {
    fn answer(&mut self, ask: &Ask) -> Option<Answer> {
        match ask.path() {
            "/api/version" => ok(&ServerInfoDto {
                version: "test".to_owned(),
                contract: contract_version::full(),
                ..ServerInfoDto::default()
            }),
            "/api/auth/login" => ok(&LoginResponse {
                token: "jeton".to_owned(),
                expires_utc: DateTime::utc_now().add_ms(12 * 3_600_000),
                user: user(UserRole::Admin),
                stations: self.stations(),
                server_contract: contract_version::full(),
                ..LoginResponse::default()
            }),
            "/api/stations" => ok(&self.stations()),
            _ => None,
        }
    }
}

#[test]
fn the_connect_screen_lists_each_station_with_its_state_and_any_station_can_be_opened() {
    let server = Server::new(Hosted(vec![
        ("RADIO", ON_AIR, None),
        ("AUTRE", STARTING, None),
        ("TEST-1", STOPPED, Some("hors de la liste des stations de ce serveur")),
        ("TEST-2", ERROR, Some("démarrage en échec : carte son introuvable")),
        (
            "TEST-3",
            PENDING,
            Some("limite de 3 station(s) hébergée(s) atteinte (RADIO_MAX_STATIONS)"),
        ),
    ]));
    let scratch = Scratch::new();
    let config = scratch.config();
    config.update(|c| {
        c.server_url = "https://serveur.exemple:8443".to_owned();
        c.last_station = Some("TEST-1".to_owned());
    });
    let vm = server.screen(&config, None);
    vm.username.set("admin");
    vm.password.set("secret");
    run(&vm.login_command);

    let station = |code: &str| vm.stations().to_vec().into_iter().find(|station| station.code == code);
    let selected = || vm.selected_station.get().unwrap();
    assert!(!vm.has_error.get(), "{}", vm.status.get());
    let listed: Vec<_> = vm
        .stations()
        .to_vec()
        .iter()
        .map(|s| (s.code.clone(), station_hosting_text::pill(s.dto().state.as_deref())))
        .collect();
    let expected = [
        ("RADIO", "À L'ANTENNE"),
        ("AUTRE", "DÉMARRAGE"),
        ("TEST-1", "ARRÊTÉE"),
        ("TEST-2", "EN ERREUR"),
        ("TEST-3", "EN ATTENTE"),
    ];
    assert_eq!(listed, expected.map(|(code, pill)| (code.to_owned(), pill.to_owned())));
    assert_eq!(
        station("TEST-2").unwrap().dto().state_reason.as_deref(),
        Some("démarrage en échec : carte son introuvable")
    );
    assert_eq!(selected().code, "TEST-1", "la derniere station ouverte, meme arretee");
    assert!(vm.show_selected_hosting());
    assert_eq!(
        vm.selected_hosting_text(),
        "L'antenne de TEST-1 est arrêtée sur le serveur. Vous pouvez l'ouvrir : la Médiathèque, la Programmation et la préparation des voix \
         fonctionnent ; l'écran Antenne dira quand elle tourne."
    );
    assert!(enabled(&vm.connect_command), "une station arretee s'ouvre quand meme");
    vm.selected_station.set(station("RADIO"));
    assert!(!vm.show_selected_hosting(), "a l'antenne : rien a dire");

    // L'antenne qui demarrait tourne : « Actualiser » relit les etats sans changer de station.
    server.site().0[1].1 = ON_AIR;
    vm.selected_station.set(station("AUTRE"));
    assert!(vm.show_selected_hosting());
    run(&vm.refresh_stations_command);
    assert_eq!(selected().code, "AUTRE");
    assert_eq!(selected().dto().state.as_deref(), Some(ON_AIR));
    assert!(!vm.show_selected_hosting());

    let opened = Rc::new(RefCell::new(None));
    let store = opened.clone();
    vm.connected
        .subscribe(move |result| drop(store.replace(Some(result.station.code.clone()))))
        .forever();
    vm.selected_station.set(station("TEST-2"));
    press(&vm.connect_command);
    wait_until("l'ouverture", || opened.borrow().is_some());
    assert_eq!(opened.take().as_deref(), Some("TEST-2"));

    // Serveur 1.14 : aucun etat, aucune puce.
    assert_eq!(station_hosting_text::pill(None), "");
}

// ------------------------------------------------------------------ poste ouvert sur une station arretee

/// Le graphe du poste relie : liaison, session (heartbeat 50 ms), liaison fenetre et suivi aux periodes courtes.
struct Post {
    server: Arc<HostingServer>,
    api: Arc<ApiClient>,
    link: Arc<HttpStationLink>,
    session: Arc<ClientSession>,
    vm: Rc<MainViewModel>,
    binder: Rc<LiveStationBinder>,
    hosting: Arc<StationHostingMonitor>,
    status: Rc<StatusBandViewModel>,
    antenne: Rc<AntenneScreenViewModel>,
    infos: Rc<RefCell<Vec<String>>>,
    _seen: Subscription,
    _bench: Bench,
}

impl Post {
    fn open(idle_interval: Duration) -> Self {
        let (server, bench) = (HostingServer::start(), Bench::new());
        let api = ApiClient::new(server.address(), None);
        let opening = api.clone();
        let login = call(async move { opening.login("julie", "secret", None, false).await }).unwrap();
        let station = login.stations[0].clone();
        let link = Arc::new(HttpStationLink::new(api.clone(), CODE));
        let session = bench.session(&link, station.id);
        let vm = bench.vm.clone();
        let options = StationHostingMonitorOptions {
            link: Some(link.clone()),
            session: Some(session.clone()),
            initial: Some(station.clone()),
            starting_interval: Some(Duration::from_millis(200)),
            idle_interval: Some(idle_interval),
            ..StationHostingMonitorOptions::default()
        };
        let hosting = Arc::new(StationHostingMonitor::new(api.clone(), CODE, options));
        let infos = Rc::new(RefCell::new(Vec::new()));
        let seen = infos.clone();
        let _seen = vm.last_info.subscribe(move |info: &String| seen.borrow_mut().push(info.clone()));
        let options = BinderOptions {
            poll_interval: Some(Duration::from_millis(100)),
            hosting: Some(hosting.clone()),
        };
        let binder = LiveStationBinder::new(
            vm.clone(),
            link.clone(),
            session.clone(),
            station,
            &login.user,
            &*bench.clock,
            options,
        );
        let (remote, local) = (RemoteAirController::new(link.clone()), LocalAirController::new(session.clone()));
        vm.set_air(Some(SessionAirController::new(session.clone(), remote, local)));
        let post = Self {
            status: StatusBandViewModel::new(vm.clone(), false),
            antenne: AntenneScreenViewModel::with(vm.clone(), &*bench.clock, None, CODE),
            server,
            api,
            link,
            session,
            vm,
            binder,
            hosting,
            infos,
            _seen,
            _bench: bench,
        };
        let (link, session) = (post.link.clone(), post.session.clone());
        // Une antenne absente n'est pas une erreur.
        call(async move {
            link.start_web_socket();
            session.start().await
        })
        .unwrap();
        post
    }

    fn state(&self) -> Option<String> {
        self.vm.air_hosting_state.get()
    }

    fn is_stopped(&self) -> bool {
        self.state().as_deref() == Some(STOPPED)
    }

    fn has_info(&self, text: &str) -> bool {
        self.infos.borrow().iter().any(|info| info.contains(text))
    }
}

impl Drop for Post {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.binder.dispose();
            bench::close(&self.session, &self.link);
            self.server.close();
        }
    }
}

/// Plusieurs periodes de heartbeat et de sondage.
fn let_it_run() {
    for _ in 0..10 {
        settle();
    }
}

#[test]
fn a_post_opened_on_a_stopped_station_says_so_without_server_lost_alerts_and_without_hammering_the_server() {
    // Relecture lente jamais atteinte : ce qui part apres le refus ne vient que d'une boucle.
    let post = Post::open(Duration::from_secs(3600));
    let vm = &post.vm;
    wait_until("la session et le WebSocket ont vu le refus", || {
        post.session.is_air_not_hosted() && post.link.is_air_suspended()
    });
    let_it_run();

    // Barre d'etat : l'etat de la station, jamais une panne du serveur.
    assert!(post.is_stopped());
    assert_eq!(vm.air_hosting_reason.get().as_deref(), Some("station désactivée"));
    assert!(vm.server_connected.get());
    assert!(vm.database_connected.get());
    assert_eq!(vm.server_label(), "ANTENNE ARRÊTÉE");
    assert!(vm.is_server_chip_alert());
    assert!(!vm.active_alerts.to_vec().contains(&"BASE PERDUE".to_owned()));
    let detail = vm.technical_detail();
    assert!(
        detail.starts_with("Serveur : OK ; antenne arrêtée — station désactivée"),
        "{detail}"
    );
    let chips = post.status.chips();
    let chip = |key: &str| chips.iter().find(|chip| chip.key == key).unwrap();
    assert_eq!(chip("server").label, "ANTENNE ARRÊTÉE");
    assert_eq!(chip("server").severity, Severity::Warning);
    assert!(chip("server").detail.contains("station désactivée") && chip("server").detail.contains("ce n'est pas une panne"));
    assert_eq!(chip("base").label, "BASE OK");
    assert!(
        !chips
            .iter()
            .any(|chip| ["SERVEUR PERDU", "BASE PERDUE", "PIGES OK"].contains(&&*chip.label))
    );
    assert!(!vm.has_control.get(), "aucune commande n'a de destinataire");
    assert_eq!(vm.control_label(), "ANTENNE : ARRÊTÉE SUR LE SERVEUR");

    // Ecran Antenne : un etat vide qui dit quoi faire, sans alerte d'antenne.
    let screen = &post.antenne;
    assert!(screen.show_air_not_hosted());
    assert_eq!(screen.air_not_hosted_title(), "Antenne arrêtée sur le serveur");
    assert_eq!(
        screen.air_not_hosted_message(),
        "L'antenne de TEST-1 ne tourne pas sur le serveur : station désactivée. Elle démarre depuis l'administration (Stations)."
    );
    assert_eq!(screen.air_not_hosted_pill(), "ARRÊTÉE");
    assert!(!screen.has_alerts.get());
    assert!(vm.playlist.is_empty());

    // Aucune alerte « Serveur injoignable » ; pas de boucle : quelques requetes d'antenne, puis le seul suivi de la liste.
    assert!(!post.has_info("injoignable"));
    assert!(post.server.count("/heartbeat") <= 1, "le heartbeat s'arrete au premier refus");
    assert!(post.server.count("/encoders/status") <= 1);
    assert_eq!(
        post.server.view().web_socket_refused,
        1,
        "le WebSocket refuse ne se rouvre pas en boucle"
    );
    assert!(post.server.count("/api/stations") <= 3);

    // Les donnees de la station restent servies (Médiathèque, Programmation).
    let log = ApiLogStore::new(post.api.clone(), CODE);
    assert!(call(async move { log.get_categories(1).await }).unwrap().is_empty());
}

#[test]
fn the_post_plugs_itself_into_the_air_as_soon_as_it_runs_and_a_1001_close_brings_the_stopped_state_back_without_a_reconnect_loop() {
    let post = Post::open(Duration::from_millis(600));
    let (server, vm) = (&post.server, &post.vm);
    wait_until("l'antenne arretee", || post.is_stopped() && post.link.is_air_suspended());

    // Activee dans l'administration : demarrage, puis a l'antenne.
    server.set(STARTING, None);
    post.hosting.check_now(); // synchronisation « settings »
    wait_until("le demarrage", || post.state().as_deref() == Some(STARTING));
    assert_eq!(vm.server_label(), "ANTENNE EN DÉMARRAGE");
    assert!(
        post.antenne
            .air_not_hosted_message()
            .starts_with("L'antenne de TEST-1 démarre sur le serveur.")
    );
    server.set(ON_AIR, None);

    wait_until("le poste se branche tout seul", || {
        post.state().is_none() && post.link.is_web_socket_connected() && vm.playlist.len() == 1
    });
    wait_until("heartbeat et etat repris", || {
        !post.session.is_air_not_hosted() && post.session.server_state().is_some()
    });
    wait_until("le serveur annonce relie", || vm.server_label() == "SERVEUR OK");
    assert!(!vm.is_server_chip_alert());
    assert!(vm.has_control.get(), "animateur en telecommande");
    assert_eq!(vm.current.get().unwrap().title, "Titre d'essai");
    assert!(!post.antenne.show_air_not_hosted());
    assert_eq!(server.view().web_socket_accepted, 1);
    assert!(post.has_info("L'antenne de TEST-1 tourne sur le serveur : ce poste s'y est branché."));
    wait_until("le heartbeat tourne de nouveau", || server.count("/heartbeat") >= 3);

    // Desactivee pendant la connexion : fermeture 1001 « station_not_hosted » ; la station redevient arretee, sans boucle de reconnexion.
    server.stop_station();
    wait_until("la fermeture 1001 donne le meme etat", || {
        post.is_stopped() && post.link.is_air_suspended() && post.session.is_air_not_hosted()
    });
    assert_eq!(vm.server_label(), "ANTENNE ARRÊTÉE");
    assert!(vm.database_connected.get());
    assert!(vm.playlist.is_empty());
    let beats = server.count("/heartbeat");
    let_it_run();
    assert_eq!(server.view().web_socket_refused, 1, "seulement l'ouverture refusee du depart");
    // Une seule requete peut etre deja en route ; une boucle en ferait six.
    assert!(
        server.count("/heartbeat") <= beats + 1,
        "plus de heartbeat vers une antenne arretee"
    );
    assert!(!post.has_info("injoignable"));
    assert!(post.has_info("Antenne de TEST-1 arrêtée sur le serveur : station désactivée"));

    // Et de nouveau a l'antenne : le meme WebSocket se rouvre.
    server.set(ON_AIR, None);
    wait_until("la reouverture", || post.state().is_none() && post.link.is_web_socket_connected());
    assert_eq!(server.view().web_socket_accepted, 2);
}

#[test]
fn a_disabled_station_missing_from_the_list_is_read_from_its_air_state_and_the_real_server_loss_keeps_its_display() {
    let post = Post::open(Duration::from_millis(600));
    post.server.view().listed = false; // desactivee : GET /api/stations ne la donne plus
    post.hosting.check_now();
    wait_until("l'antenne arretee", || post.is_stopped() && post.hosting.checks() >= 1);
    let hosting = post.hosting.clone();
    let status = call(async move { hosting.check().await }).unwrap().unwrap();
    assert_eq!(status.reason.as_deref(), Some("station désactivée"), "lue dans le 404 de S/state");

    // Serveur arrete pour de bon : la vraie perte du serveur reste « SERVEUR PERDU ».
    post.server.close();
    wait_until("la perte du serveur", || !post.vm.server_connected.get());
    assert_eq!(post.vm.server_label(), "SERVEUR PERDU");
    assert!(!post.vm.database_connected.get());
}
