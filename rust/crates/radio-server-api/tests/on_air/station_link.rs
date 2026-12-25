//! Etat, battement, bail, telecommande, et ce que pousse le WebSocket.

use std::time::{Duration, Instant};

use radio_automation::PlayoutMode;
use radio_contracts::{
    CategoryDto, HealthReportDto, HealthStatus, HeartbeatResponse, LockHolderKind, LockResult, StationStateDto, SyncVersionsDto,
    contract_version, json as contract, sync_domains,
};
use radio_server_data::{AsRunEntry, params};
use serde_json::{Value, json};

use super::common::station::eventually;
use super::common::ws::{Message, WsClient};
use super::common::{Http, port};
use super::{S, World, accepted, assert_audited, command, message, now, send_command};

pub async fn state(http: &Http) -> StationStateDto {
    http.get(&format!("{S}/state")).await.dto()
}

pub async fn take_control(http: &Http) -> LockResult {
    let body = json!({ "clientId": "studio-1", "clientName": "Studio 1", "force": false });
    let result: LockResult = http.post(&format!("{S}/control/request"), body).await.dto();
    assert!(result.granted, "{:?}", result.message);
    result
}

pub async fn release_control(http: &Http, held: &LockResult) {
    let body = json!({ "clientId": "studio-1", "token": held.token.unwrap().to_string() });
    assert!(http.post(&format!("{S}/control/release"), body).await.dto::<bool>());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_observer_reads_the_air_and_commands_nothing_and_a_host_stays_in_its_station() {
    let world = World::new().await;
    let visitor = world.login("visiteur").await;
    assert_eq!(state(&visitor).await.station_code, "RADIO");
    send_command(&visitor, json!({ "kind": "PlayNext" })).await.refusal(403);
    visitor.get("/api/users").await.refusal(403);

    let julie = world.login("julie").await;
    julie.get("/api/stations/AUTRE/clocks").await.refusal(403);
    // Prise forcee : son droit a part.
    let force = json!({ "clientId": "s1", "clientName": "Studio 1", "force": true });
    julie.post(&format!("{S}/control/request"), force).await.refusal(403);
    assert_audited(&world.audit("control.force").await, "julie", false, |_| true);
    // Une station que ce processus ne tient pas : 404 qui le dit, jamais un etat vide.
    let elsewhere = world.login("admin").await.get("/api/stations/AUTRE/state").await.refusal(404);
    assert_eq!(elsewhere.code.as_deref(), Some("station_not_hosted"));
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn state_heartbeat_control_and_as_run_go_through_the_api() {
    let world = World::new().await;
    let station_id = world.bench.station_id;
    let julie = world.login("julie").await;
    assert_eq!(state(&julie).await.station_id, station_id);
    let beat = json!({
        "stationId": station_id, "clientId": "studio-1", "clientName": "Studio 1", "holdsAir": false, "lockToken": null,
        "contractMajor": contract_version::MAJOR,
    });
    assert!(
        julie
            .post(&format!("{S}/heartbeat"), beat)
            .await
            .dto::<HeartbeatResponse>()
            .accepted
    );
    let held = take_control(&julie).await;
    assert_eq!(state(&julie).await.lock.holder_kind, LockHolderKind::Client);
    // Un studio tient l'antenne : les commandes d'antenne de la telecommande sont refusees, pas l'edition de playlist.
    let refused = command(&julie, json!({ "kind": "PlayNext" })).await;
    assert!(!refused.accepted && message(&refused).contains("Studio 1"));
    let line = json!([{
        "clientKey": "k1", "mediaItemId": world.media_id, "kind": 0, "title": "Titre", "artist": "Artiste", "startedAtUtc": now(), "endedAtUtc": now(),
        "playedMs": 180_000, "source": "client", "holderName": "Studio 1", "listenersStart": 95, "listenersEnd": 97,
    }]);
    assert_eq!(julie.post(&format!("{S}/asrun"), line).await.dto::<i32>(), 1);
    release_control(&julie, &held).await;
    let mut db = world.bench.database.db.context();
    let stored = db.query::<AsRunEntry>().filter("`ClientKey` = ?", params!["k1"]).first().await;
    let stored = stored.unwrap().expect("ligne diffusee");
    assert_eq!((stored.listeners_start, stored.listeners_end), (Some(95), Some(97)));

    // Le verrou rendu, le serveur reprend l'antenne a son prochain tour et repasse en AUTO : l'attendre, sinon cette reprise peut defaire le mode pose plus bas.
    eventually("le serveur reprend l'antenne", 15, async || {
        state(&julie).await.lock.holder_kind == LockHolderKind::Server
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    let inserted = command(&julie, json!({ "kind": "Insert", "mediaItemId": world.media_id, "position": 2 })).await;
    accepted(&inserted);
    let lines = inserted.state.unwrap().playlist;
    assert_eq!(lines.iter().filter(|e| e.media_item_id == Some(world.media_id)).count(), 1);
    let assist = PlayoutMode::Assist.value();
    let mode = command(&julie, json!({ "kind": "SetMode", "mode": assist })).await;
    accepted(&mode);
    assert_eq!(mode.state.unwrap().mode, assist);
    assert!(!command(&julie, json!({ "kind": "Teleport" })).await.accepted);
    let not_on_air = command(&julie, json!({ "kind": "StopEntry", "entryId": 987_654 })).await;
    assert!(!not_on_air.accepted && message(&not_on_air).contains("antenne"));
    let health: HealthReportDto = julie.get(&format!("{S}/health")).await.dto();
    assert_eq!(health.status, HealthStatus::Ok);
    world.stop().await;

    let world = World::with_log().await;
    let julie = world.login("julie").await;
    let no_hour = command(&julie, json!({ "kind": "LoadNextHour" })).await;
    assert!(!no_hour.accepted && message(&no_hour).contains("aucune heure"));
    world.stop().await;
}

async fn socket(world: &World, http: &Http) -> WsClient {
    let token = http.token();
    let target = format!("/ws/stations/RADIO?contract={}&access_token={token}", contract_version::full());
    match WsClient::open(port(&world.bench.api), &target, &[]).await {
        Ok(ws) => ws,
        Err(answer) => panic!("{} {}", answer.status, answer.text()),
    }
}

/// Le prochain message de ce type.
async fn next(ws: &mut WsClient, kind: &str) -> Value {
    let limit = Instant::now() + Duration::from_secs(20);
    loop {
        assert!(Instant::now() < limit, "message « {kind} » non recu");
        let Message::Text(text) = ws.next().await else {
            panic!("WebSocket ferme")
        };
        let mut message: Value = serde_json::from_str(&text).unwrap();
        if message["type"] == kind {
            return message["data"].take();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_web_socket_pushes_the_state_at_once_then_on_change() {
    let world = World::new().await;
    let julie = world.login("julie").await;
    let mut ws = socket(&world, &julie).await;
    assert_eq!(next(&mut ws, "state").await["stationCode"], "RADIO");
    let live = PlayoutMode::Live.value();
    accepted(&command(&julie, json!({ "kind": "SetMode", "mode": live })).await);
    while next(&mut ws, "state").await["mode"] != live {}
    ws.close().await;
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_web_socket_sends_the_sync_versions_on_connect_then_the_domains_changed_elsewhere() {
    let world = World::new().await;
    let julie = world.login("julie").await;
    let mut ws = socket(&world, &julie).await;
    let read = |data: Value| contract::WEB.from_str::<SyncVersionsDto>(&data.to_string()).unwrap();
    let full = read(next(&mut ws, "sync").await);
    assert!(
        full.full,
        "versions completes a l'ouverture : le poste compare avec ce qu'il connait"
    );
    let mut domains: Vec<&str> = full.versions.keys().map(String::as_str).collect();
    let mut all = sync_domains::ALL.to_vec();
    domains.sort_unstable();
    all.sort_unstable();
    assert_eq!(domains, all);
    let categories = full.versions[sync_domains::CATEGORIES];

    // Un autre poste cree une categorie : le WebSocket le pousse, regroupe, vite.
    let started = Instant::now();
    let prog = world.login("prog").await;
    let created = prog
        .post(&format!("{S}/categories"), json!({ "code": "SYNC", "name": "Synchronisée" }))
        .await;
    created.dto::<CategoryDto>();
    let pushed = read(next(&mut ws, "sync").await);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!pushed.full);
    assert_eq!(pushed.versions.get(sync_domains::CATEGORIES), Some(&(categories + 1)));
    assert!(
        !pushed.versions.contains_key(sync_domains::CLOCKS),
        "seuls les domaines changes partent"
    );
    let read: SyncVersionsDto = julie.get(&format!("{S}/sync")).await.dto();
    assert_eq!(read.versions[sync_domains::CATEGORIES], categories + 1);
    world.stop().await;
}
