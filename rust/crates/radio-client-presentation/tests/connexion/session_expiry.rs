//! Session expiree cote poste : heartbeat et sondage s'arretent au premier refus sans renouvellement possible, la fenetre l'ecrit et propose « Se reconnecter »,
//! la reconnexion relance tout.

use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

use radio_client_core::{SharedConfig, api::http_station_link::HttpStationLink, session_vault::SessionVault};
use radio_client_presentation::{
    abstractions::{flush_disk, listen},
    services::{BinderOptions, LiveStationBinder},
    view_models::{ConnectOptions, ConnectViewModel},
};
use radio_contracts::{DateTime, StationSummaryDto};

use super::{
    bench::{Bench, close},
    fake_api::{TokenServer, jwt},
    harness::{Scratch, settle, wait, wait_until},
    site::{call, enabled, keep, press, run, token},
};

const ENCODERS: &str = "/encoders/status";
const REFRESH: &str = "/api/auth/refresh";

fn config(scratch: &Scratch) -> SharedConfig {
    let config = scratch.config();
    config.update(|c| c.server_url = "http://serveur:8080".to_owned());
    config
}

#[test]
fn after_expiry_heartbeat_and_polling_stop_the_window_says_so_and_reconnecting_restarts_them() {
    let (server, bench) = (TokenServer::new(), Bench::new());
    let (api, vm) = (server.client(), bench.vm.clone());
    let opening = api.clone();
    call(async move { opening.login("julie", "secret", None, false).await }).unwrap();
    let expired = Arc::new(AtomicU32::new(0));
    let count = expired.clone();
    let _expired = listen(
        &api,
        |api| api.session_expired(),
        move |_| {
            count.fetch_add(1, Ordering::SeqCst);
        },
    );
    let link = Arc::new(HttpStationLink::new(api.clone(), "RADIO1"));
    let session = bench.session(&link, 1);
    let station = StationSummaryDto {
        id: 1,
        code: "RADIO1".to_owned(),
        name: "Ma Radio".to_owned(),
        is_enabled: true,
        media_count: 100,
        ..StationSummaryDto::default()
    };
    let options = BinderOptions {
        poll_interval: Some(Duration::from_millis(50)),
        ..BinderOptions::default()
    };
    let binder = LiveStationBinder::new(
        vm.clone(),
        link.clone(),
        session.clone(),
        station,
        &api.user().unwrap(),
        &*bench.clock,
        options,
    );
    let starting = session.clone();
    call(async move { starting.start().await }).unwrap();
    wait_until("le heartbeat et le sondage", || {
        server.count("/heartbeat") >= 3 && server.count(ENCODERS) >= 3
    });
    assert!(!vm.is_session_expired.get());

    // Le serveur refuse desormais le jeton, renouvellement compris (jeton expire, compte desactive).
    server.set(|faults| faults.reject_all = true);
    wait_until("la session expiree", || vm.is_session_expired.get());
    // Plusieurs periodes de heartbeat et de sondage.
    for _ in 0..10 {
        settle();
    }
    let refused = server.log.lock().unwrap().iter().filter(|line| line.status == 401).count();
    assert!(
        refused <= 4,
        "heartbeat, renouvellement et au plus les sondages deja en vol, pas {refused}"
    );
    assert_eq!(server.count(REFRESH), 1);
    assert_eq!(expired.load(Ordering::SeqCst), 1);
    assert!(session.is_server_link_suspended());

    // La fenetre l'ecrit : puce ambre SESSION EXPIREE, lecture seule, bandeau et bouton.
    assert_eq!(vm.server_label(), "SESSION EXPIRÉE");
    assert!(vm.is_server_chip_alert());
    assert!(!vm.has_control.get());
    assert_eq!(vm.control_label(), "ANTENNE : SERVEUR (session expirée, lecture seule)");
    assert_eq!(
        vm.session_expired_text(),
        "Session expirée : reconnectez-vous pour reprendre la télécommande."
    );
    assert!(!vm.session_expired_while_on_air.get());
    assert!(vm.session_expired_detail().contains("l'antenne continue sur le serveur"));
    assert!(vm.last_info.get().starts_with("Session expirée"));
    assert!(!enabled(&vm.reconnect_command), "sans ecran de reconnexion branche");
    let opened = Rc::new(Cell::new(0));
    let count = opened.clone();
    vm.set_reconnect_handler(Some(Rc::new(move || count.set(count.get() + 1))));
    press(&vm.reconnect_command);
    assert_eq!(opened.get(), 1);

    // « Se reconnecter » : l'ecran rouvre la session sur le client de l'antenne ; heartbeat et sondage repartent.
    server.set(|faults| faults.reject_all = false);
    let config = config(&bench.scratch);
    let connect = ConnectViewModel::for_reconnect(&config, api.clone(), None);
    let reconnected = Rc::new(Cell::new(0));
    let count = reconnected.clone();
    connect.reconnected.subscribe(move |()| count.set(count.get() + 1)).forever();
    connect.password.set("secret");
    run(&connect.login_command);

    assert!(!connect.has_error.get(), "{}", connect.status.get());
    assert_eq!(reconnected.get(), 1);
    assert!(!api.is_session_expired());
    assert_eq!(token(&config), api.token());
    wait_until("la fin du bandeau", || !vm.is_session_expired.get());
    assert_ne!(vm.server_label(), "SESSION EXPIRÉE");
    assert!(vm.has_control.get(), "animateur en telecommande");
    assert!(!session.is_server_link_suspended());
    let (beats, polls) = (server.count("/heartbeat"), server.count(ENCODERS));
    wait_until("la reprise du heartbeat et du sondage", || {
        server.count("/heartbeat") > beats + 2 && server.count(ENCODERS) > polls + 2
    });
    binder.dispose();
    close(&session, &link);
}

#[test]
fn the_banner_says_the_station_keeps_playing_when_the_studio_holds_the_air() {
    let bench = Bench::new();
    let vm = &bench.vm;
    vm.is_session_expired.set(true);
    vm.session_expired_while_on_air.set(true);
    assert_eq!(
        vm.session_expired_detail(),
        "Ce poste continue de jouer l'antenne en studio local ; sans reconnexion, le serveur la reprendra à la fin du bail."
    );
    assert_eq!(vm.server_label(), "SESSION EXPIRÉE");
    vm.server_connected.set(true);
    assert!(
        vm.is_server_chip_alert(),
        "la session expiree reste ecrite en ambre meme si le lien est bon"
    );
    vm.is_session_expired.set(false);
    assert!(!vm.is_server_chip_alert());
}

#[test]
fn the_reconnect_screen_keeps_the_server_prefills_the_account_and_refuses_another_account() {
    let (server, scratch) = (TokenServer::new(), Scratch::new());
    let api = server.client();
    let opening = api.clone();
    call(async move { opening.login("julie", "secret", None, false).await }).unwrap();
    server.set(|faults| faults.reject_all = true);
    let refused = api.clone();
    call(async move { refused.get::<Vec<StationSummaryDto>>("/api/stations").await }).unwrap_err();
    assert!(api.is_session_expired());
    server.set(|faults| faults.reject_all = false);

    let config = config(&scratch);
    config.update(|c| c.last_user = Some("paul".to_owned()));
    let vm = ConnectViewModel::for_reconnect(&config, api.clone(), None);

    assert!(vm.is_reconnect());
    assert_eq!(vm.heading(), "Reconnexion");
    assert_eq!(vm.server_url.get(), "http://serveur:8080");
    assert!(!vm.can_edit_server(), "le serveur de l'antenne ouverte");
    assert_eq!(
        vm.username.get(),
        "julie",
        "le compte de l'antenne, pas le dernier compte de l'ecran"
    );
    assert!(vm.status.get().starts_with("Session expirée"));
    assert!(!vm.has_error.get(), "« Session expirée » est une information, pas une erreur");
    wait(vm.start());
    assert!(
        !server.requests().contains(&"GET /api/auth/me".to_owned()),
        "pas de reprise par jeton en reconnexion"
    );

    let sent = server.sent();
    vm.username.set("paul");
    vm.password.set("secret");
    run(&vm.login_command);
    assert!(vm.has_error.get());
    assert_eq!(
        vm.status.get(),
        "Ce poste est ouvert avec le compte « julie » : reconnectez-vous avec ce compte, ou fermez l'antenne pour en changer."
    );
    assert_eq!(server.sent(), sent, "garde ecrite avant tout appel");
    assert!(api.is_session_expired());

    vm.username.set("julie");
    vm.password.set("mauvais");
    run(&vm.login_command);
    assert!(vm.has_error.get());
    assert!(vm.status.get().contains("identifiants refusés"));
    assert!(api.is_session_expired());
}

#[test]
fn a_resumed_token_with_minutes_left_is_renewed_before_the_station_opens_and_the_new_one_is_kept() {
    const MINUTE: i64 = 60_000;
    let now = DateTime::utc_now();
    let stored = jwt(now.add_ms(-715 * MINUTE), now.add_ms(5 * MINUTE), 999);
    let screen = |server: &Arc<TokenServer>, config: &SharedConfig| {
        server.accept(&stored);
        keep(config, &stored);
        let server = server.clone();
        let options = ConnectOptions {
            api_factory: Some(Rc::new(move |_| server.client())),
            ..ConnectOptions::default()
        };
        let vm = ConnectViewModel::new(config, options);
        wait(vm.start());
        vm
    };
    let (server, scratch) = (TokenServer::new(), Scratch::new());
    let config = config(&scratch);
    let vm = screen(&server, &config);

    assert!(vm.is_authenticated.get(), "{}", vm.status.get());
    assert_eq!(vm.status.get(), "Session reprise.");
    assert_eq!(server.count(REFRESH), 1);
    let issued = token(&config).unwrap();
    assert_ne!(issued, stored);
    assert!(server.valid.lock().unwrap().contains(&issued), "le jeton neuf du serveur");
    flush_disk();
    let kept = config.read(SessionVault::for_config).load().unwrap();
    assert_eq!(kept.bearer_token.as_ref(), Some(&issued), "le coffre garde le jeton neuf");
    let written = std::fs::read_to_string(config.read(|c| c.storage_path.clone()).unwrap()).unwrap();
    assert!(!written.contains(&issued), "jamais en clair dans client.json");

    // Compte desactive entre deux lancements : le jeton repris est refuse au renouvellement, le mot de passe est redemande.
    let (server, scratch) = (TokenServer::new(), Scratch::new());
    server.set(|faults| faults.refresh_status = Some(401));
    let vm = screen(&server, &self::config(&scratch));
    assert!(!vm.is_authenticated.get());
    assert_eq!(vm.status.get(), "Session expirée : entrez votre mot de passe.");
}
