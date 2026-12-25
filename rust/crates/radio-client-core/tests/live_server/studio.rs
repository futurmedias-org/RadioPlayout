//! Cartwall, comptes, piges, sorties, synchronisation et hébergement sur le vrai serveur.

use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_automation::cartwall::CartwallLayout;
use radio_client_core::Error;
use radio_client_core::aircheck_store::AircheckStore;
use radio_client_core::api::api_aircheck_store::ApiAircheckStore;
use radio_client_core::api::api_client::ApiClient;
use radio_client_core::api::api_media_store::ApiMediaStore;
use radio_client_core::api::api_stereo_tool_store::{ApiBroadcastOutputStore, ApiStereoToolStore};
use radio_client_core::api::api_stores::ApiCartwallStore;
use radio_client_core::api::api_user_admin_store::ApiUserAdminStore;
use radio_client_core::api::http_station_link::HttpStationLink;
use radio_client_core::api::station_hosting_monitor::{StationHostingMonitor, StationHostingMonitorOptions};
use radio_client_core::api::station_sync_feed::{StationSyncFeed, SyncSource};
use radio_client_core::cartwall_store::CartwallStore;
use radio_client_core::client_session::{ClientSession, ClientSessionOptions, LinkState};
use radio_client_core::media_store::MediaStore;
use radio_client_core::station_link::StationLink;
use radio_client_core::user_admin_store::UserAdminStore;
use radio_contracts::{
    BroadcastOutputUpsertDto, CategoryCreateRequest, DateTime, HostingDto, IncidentDto, PermissionRuleDto, StationHostingDto,
    StationUpdateRequest, UserUpsertRequest, station_hosting_states, sync_domains,
};

use super::scratch::Scratch;
use super::server::{PASSWORD, Server};
use super::within;

async fn login(server: &Server, user: &str) -> Arc<ApiClient> {
    let api = ApiClient::new(server.url(), None);
    api.login(user, PASSWORD, Some("essai"), false).await.unwrap();
    api
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande le serveur C#"]
async fn cartwall_users_airchecks_and_outputs_are_read_and_written_on_a_real_server() {
    let server = Server::one_station();
    let tmp = Scratch::new();
    let api = login(&server, "regie").await;

    let cartwall = ApiCartwallStore::new(api.clone(), "RADIO", tmp.at("cartwall")).unwrap();
    let mut layout = cartwall.load(1).await.unwrap();
    layout.pages[0].name = "Page « é »".to_owned();
    cartwall.save(1, &layout).await.unwrap();
    let read = cartwall.load(1).await.unwrap();
    assert_eq!(read.to_json(), layout.to_json());
    assert_eq!(CartwallLayout::from_json(&read.to_json()).unwrap().pages[0].name, "Page « é »");

    let users = ApiUserAdminStore::new(api.clone());
    let request = UserUpsertRequest {
        username: "élodie b".to_owned(),
        display_name: "Élodie".to_owned(),
        password: Some(PASSWORD.to_owned()),
        is_enabled: true,
        rules: Some(vec![PermissionRuleDto {
            pattern: "piges.*".to_owned(),
            station: Some("RADIO".to_owned()),
            deny: false,
        }]),
        ..UserUpsertRequest::default()
    };
    assert_eq!(users.upsert(&request).await.unwrap().display_name, "Élodie");
    let known = users.list().await.unwrap();
    assert_eq!(known.iter().find(|u| u.username == request.username).unwrap().rules, request.rules);
    assert!(users.delete(&request.username).await.unwrap());
    assert!(!users.list().await.unwrap().iter().any(|u| u.username == request.username));
    let host = ApiUserAdminStore::new(login(&server, "julie").await);
    assert!(matches!(host.list().await, Err(Error::UserAdmin { status: Some(403), .. })));

    // Une pige d'hier, relue à l'octet près ; celle de l'heure en cours est refusée par le serveur.
    let today = DateTime::utc_now().date();
    let yesterday = today.pred_opt().unwrap();
    let folder = server.at(&format!("airlog/RADIO/{yesterday}"));
    fs::create_dir_all(&folder).unwrap();
    let recording = vec![0xA5; 300_000];
    fs::write(folder.join("10.mp3"), &recording).unwrap();
    let airchecks = ApiAircheckStore::new(api.clone(), "RADIO");
    let settings = airchecks.settings().await.unwrap();
    assert!(settings.root_directory.contains("airlog"));
    assert_eq!(airchecks.save_settings(12, Some(192)).await.unwrap().retention_days, 12);
    let days = airchecks.list(yesterday, today.succ_opt().unwrap()).await.unwrap();
    let mut hours: Vec<_> = days.iter().flat_map(|d| d.hours.iter().map(|h| (d.local_date, h.hour))).collect();
    hours.sort_unstable();
    assert_eq!(hours[0], (yesterday, 10));
    airchecks.download(yesterday, 10, &tmp.at("pige.mp3"), None).await.unwrap();
    assert_eq!(fs::read(tmp.at("pige.mp3")).unwrap(), recording);
    let current = hours.last().unwrap();
    let refused = airchecks
        .fetch_for_listening(current.0, current.1, &tmp.at("ecoute.mp3"), None)
        .await;
    assert_eq!(refused.unwrap_err().api().unwrap().status, 409);

    let outputs = ApiBroadcastOutputStore::new(api.clone(), "RADIO");
    let output = BroadcastOutputUpsertDto {
        name: "Sortie d'essai".to_owned(),
        host: "127.0.0.1".to_owned(),
        port: 9,
        mount: "/essai".to_owned(),
        user: "source".to_owned(),
        password: Some("factice".to_owned()),
        bitrate_kbps: 128,
        sample_rate: 48_000,
        channels: 2,
        ..BroadcastOutputUpsertDto::default()
    };
    let saved = outputs.save(&output).await.unwrap();
    assert_eq!(outputs.list().await.unwrap().len(), 1);
    assert!(!outputs.test(&output).await.unwrap().success, "rien n'écoute sur ce port");
    assert!(outputs.delete(saved.id).await.unwrap());

    let tool = ApiStereoToolStore::new(api.clone(), "RADIO");
    tool.status().await.unwrap();
    let preset = tmp.write("préréglage.sts", "[Stereo Tool]\nVersion=1050\n");
    match tool.upload_sts(&preset, None).await {
        Ok(_) => tool.download_active_sts(&tmp.at("actif.sts")).await.unwrap(),
        Err(e) => assert!(matches!(e, Error::StereoTool { .. }), "{e:?}"),
    }
}

/// `LiveServerSyncTests`, sans l'administration web.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande le serveur C#"]
async fn categories_created_by_the_api_and_the_cli_reach_the_post_without_restarting() {
    let server = Server::one_station();
    let api = login(&server, "regie").await;
    let link = Arc::new(HttpStationLink::new(api.clone(), "RADIO"));
    let feed = StationSyncFeed::new(link.clone());
    let changes = Arc::new(Mutex::new(Vec::new()));
    let seen = changes.clone();
    feed.changed()
        .subscribe(move |domains: &Vec<String>| seen.lock().unwrap().extend(domains.iter().cloned()));
    link.start_web_socket();
    feed.start();
    within(10, || {
        link.is_web_socket_connected() && feed.known().len() == sync_domains::ALL.len()
    })
    .await;
    let polls = feed.polls();
    let store = ApiMediaStore::new(api.clone(), "RADIO");
    let seen = async |code: &str| {
        within(15, || changes.lock().unwrap().iter().any(|d| d == sync_domains::CATEGORIES)).await;
        assert!(store.categories().await.unwrap().iter().any(|c| c.code == code));
        changes.lock().unwrap().clear();
    };

    let other = ApiMediaStore::new(login(&server, "regie").await, "RADIO");
    let request = CategoryCreateRequest {
        code: "API1".to_owned(),
        name: Some("Créée par l'API".to_owned()),
        ..CategoryCreateRequest::default()
    };
    other.create_category(&request).await.unwrap();
    seen("API1").await;
    server.cli(&["category", "add", "RADIO", "CLI1", "Créée en ligne de commande"]);
    seen("CLI1").await;
    assert_eq!(feed.polls(), polls, "le WebSocket suffit");

    // WebSocket fermé : GET S/sync prend le relais.
    let cut = StationSyncFeed::with(Arc::new(HttpStationLink::new(api.clone(), "RADIO")), Duration::from_millis(300));
    let seen_by_polling = Arc::new(Mutex::new(false));
    let seen = seen_by_polling.clone();
    cut.changed().subscribe(move |domains: &Vec<String>| {
        if domains.iter().any(|d| d == sync_domains::CATEGORIES) {
            *seen.lock().unwrap() = true;
        }
    });
    cut.start();
    within(5, || cut.known().len() == sync_domains::ALL.len()).await;
    let request = CategoryCreateRequest {
        code: "API2".to_owned(),
        ..request
    };
    other.create_category(&request).await.unwrap();
    within(10, || *seen_by_polling.lock().unwrap()).await;
    cut.close().await;
    feed.close().await;
    link.close().await;
}

/// `LiveServerHostingTests`, sans l'écran.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "demande le serveur C#"]
async fn a_station_enabled_in_the_administration_goes_from_stopped_to_on_air_on_the_post_without_restarting() {
    let server = Server::all_stations();
    let tmp = Scratch::new();
    let api = login(&server, "regie").await;
    let hosting = async || {
        let all: HostingDto = api.get("/api/hosting").await.unwrap();
        all.stations.into_iter().find(|s| s.code == "TEST").unwrap()
    };
    let enable = async |on: bool| {
        let request = StationUpdateRequest {
            is_enabled: Some(on),
            ..StationUpdateRequest::default()
        };
        let _: StationHostingDto = api.put("/api/stations/TEST", &request).await.unwrap();
    };
    let reaches = async |state: &str| {
        for _ in 0..300 {
            if hosting().await.state == state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("TEST n'est jamais « {state} »");
    };
    reaches(station_hosting_states::ON_AIR).await;
    enable(false).await;
    reaches(station_hosting_states::STOPPED).await;
    assert!(!api.fetch_stations().await.unwrap().iter().any(|s| s.code == "TEST"));

    // Le poste s'ouvre sur la station arrêtée : ce n'est pas une panne du serveur.
    let link = Arc::new(HttpStationLink::new(api.clone(), "TEST"));
    let options = ClientSessionOptions::new("essai", "Essai", 2, tmp.at("cache"), tmp.at("asrun.jsonl"));
    let session = Arc::new(ClientSession::new(link.clone(), options, None).unwrap());
    let options = StationHostingMonitorOptions {
        link: Some(link.clone()),
        session: Some(session.clone()),
        ..StationHostingMonitorOptions::default()
    };
    let monitor = StationHostingMonitor::new(api.clone(), "TEST", options);
    link.start_web_socket();
    session.start().await.unwrap();
    monitor.start();
    within(15, || session.is_air_not_hosted() && link.is_air_suspended()).await;
    within(10, || monitor.current().is_some_and(|s| s.state == station_hosting_states::STOPPED)).await;
    assert_eq!(monitor.current().unwrap().reason.as_deref(), Some("station désactivée"));
    assert!(monitor.is_reachable());
    ApiMediaStore::new(api.clone(), "TEST").categories().await.unwrap();

    // Activée : le poste se branche seul. Désactivée : fermeture 1001, puis plus aucun essai.
    enable(true).await;
    monitor.check_now();
    within(40, || {
        link.is_web_socket_connected() && session.server_state().is_some() && !session.is_air_not_hosted()
    })
    .await;
    assert_eq!(session.server_state().unwrap().station_code, "TEST");
    within(5, || session.link() == LinkState::Connected).await;
    let incident = IncidentDto {
        at_utc: DateTime::utc_now(),
        kind: "essai".to_owned(),
        message: "incident d'essai".to_owned(),
        ..IncidentDto::default()
    };
    link.report_incident(&incident).await.unwrap();
    link.health().await.unwrap();
    link.encoder_status().await.unwrap();
    assert!(link.get_state().await.unwrap().server_on_air);
    enable(false).await;
    within(30, || link.is_air_suspended() && !link.is_web_socket_connected()).await;
    within(20, || monitor.current().is_some_and(|s| s.state == station_hosting_states::STOPPED)).await;
    session.close().await;
}
