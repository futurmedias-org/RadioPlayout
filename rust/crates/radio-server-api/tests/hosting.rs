//! Hebergement de plusieurs stations dans un processus (ADR-0049, contrat 1.15) : des stations reelles (moteur audio, service d'antenne, encodeurs ffmpeg vers
//! l'Icecast de diagnostic) derriere une seule API. Portage de `Hosting/MultiStationHostingTests.cs`, `SingleStationModeTests.cs`, `MutedStationTextTests.cs` et
//! `OutputStartOrderTests.cs`.

mod common;

use std::time::{Duration, Instant};

use common::hosting::{HostingBed, free_port};
use common::prometheus::parse;
use common::station::{eventually, start_host};
use common::ws::{Message, WsClient};
use common::{Http, port};
use radio_contracts::{DateTime, EncoderState, LevelsDto, api_error_codes};
use radio_server_api::hosting::{SingleStationHosting, StationHosting, StationHostingOptions};
use radio_server_core::encoders::{StereoToolStore, stereo_tool_settings};
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::{AirLockService, ServerAirState};
use radio_server_data::{ServerSettingsStore, Station};
use serde_json::{Value, json};

const HOT: &str = "onAir";

fn codes(list: &Value) -> Vec<&str> {
    list.as_array().unwrap().iter().map(|s| s["code"].as_str().unwrap()).collect()
}

fn find<'a>(list: &'a Value, code: &str) -> &'a Value {
    let found = list.as_array().unwrap().iter().find(|s| s["code"] == code);
    found.unwrap_or_else(|| panic!("{code} absente de {list}"))
}

async fn first_state(ws: &mut WsClient, code: &str) {
    let Message::Text(text) = ws.next().await else {
        panic!("aucun etat pour {code}")
    };
    assert!(text.contains("\"type\":\"state\""), "{text}");
    assert!(text.contains(&format!("\"stationCode\":\"{code}\"")), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_stations_share_one_process_with_their_own_routes_websockets_locks_encoders_and_streams() {
    let Some(mut bed) = HostingBed::new(&["RADIO", "AUTRE"]).await else {
        return;
    };
    // RADIO est la station deja installee : sa racine est la mediatheque elle-meme et ne doit pas bouger.
    let media = bed.media_root().display().to_string();
    let radio = bed.station("RADIO").await.id;
    bed.sql(&format!(
        "INSERT INTO ScanRoots (StationId, Path, IsEnabled, Recursive, DefaultKind, Watch) VALUES ({radio}, '{media}', 1, 1, 0, 0)"
    ))
    .await;
    bed.start().await;
    let admin = bed.admin().await;
    for code in ["RADIO", "AUTRE"] {
        admin.on_air(code).await;
    }

    let stations = admin.get("/api/stations").await;
    assert_eq!(codes(&stations).len(), 2);
    for (code, url) in [
        ("RADIO", "https://flux.example.org/radio"),
        ("AUTRE", "https://flux.example.org/autre"),
    ] {
        let station = find(&stations, code);
        assert_eq!((&station["hosted"], &station["state"]), (&json!(true), &json!(HOT)));
        assert_eq!(station["streamUrl"], url);
        let state = admin.get(&format!("/api/stations/{code}/state")).await;
        assert_eq!(state["stationCode"], code);
    }

    // Un hub par station, chacun pousse l'etat de sa station.
    for code in ["RADIO", "AUTRE"] {
        first_state(&mut admin.socket(code).await, code).await;
    }

    // Un studio prend RADIO ; AUTRE reste au serveur.
    let request = json!({ "clientId": "studio-1", "clientName": "Studio 1", "force": false });
    let granted = admin.post("/api/stations/RADIO/control/request", request).await;
    assert_eq!(granted["granted"], true);
    let holder = async |code: &str| admin.get(&format!("/api/stations/{code}/state")).await["lock"]["holderKind"].clone();
    assert_eq!((holder("RADIO").await, holder("AUTRE").await), (json!(2), json!(1)));

    // Une sortie « web » pour chacune, vers /<code>, et chacune diffuse sur son point de montage.
    let house = bed.icecast.port();
    let web = format!("SELECT COUNT(*) FROM EncoderProfiles WHERE Name = 'web' AND Codec = 0 AND BitrateKbps = 128 AND Port = {house}");
    assert_eq!(bed.count(&web).await, 2);
    assert_eq!(
        bed.count("SELECT COUNT(*) FROM EncoderProfiles WHERE Mount IN ('/radio', '/autre')")
            .await,
        2
    );
    eventually("les deux flux connectes", 60, async || bed.live("/radio") && bed.live("/autre")).await;
    let status = admin.get("/api/stations/AUTRE/encoders/status").await;
    assert_eq!(status.as_array().unwrap().iter().filter(|e| e["name"] == "web").count(), 1);

    let health = admin.get("/api/health").await;
    assert_eq!(health["hostingMode"], "all");
    let mut hosted: Vec<&str> = health["hostedStations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect();
    hosted.sort_unstable();
    assert_eq!(hosted, ["AUTRE", "RADIO"]);
    assert_eq!(health["station"], Value::Null, "plusieurs stations : pas de station unique");

    // La station deja installee garde sa racine ; la nouvelle recoit la sienne sous la mediatheque.
    let autre = bed.station("AUTRE").await.id;
    for (id, path) in [(radio, media.clone()), (autre, format!("{media}/AUTRE"))] {
        let of = |more: &str| format!("SELECT COUNT(*) FROM ScanRoots WHERE StationId = {id}{more}");
        assert_eq!(bed.count(&of("")).await, 1);
        assert_eq!(bed.count(&of(&format!(" AND Path = '{path}'"))).await, 1, "{path}");
    }
    assert!(bed.media_root().join("AUTRE").is_dir());
    bed.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn generation_runs_per_station_in_the_same_process() {
    let Some(mut bed) = HostingBed::new(&["RADIO", "AUTRE"]).await else {
        return;
    };
    for code in ["RADIO", "AUTRE"] {
        let id = bed.station(code).await.id;
        let scheduling = SchedulingService::new(bed.database.db.clone());
        scheduling.create_default_programming(id, "STD").await.unwrap();
    }
    bed.start().await;
    let admin = bed.admin().await;
    let day = DateTime::utc_now().naive().date() + chrono::Days::new(2);
    let (from, to) = (format!("{day}T00:00:00Z"), format!("{day}T03:00:00Z"));
    let generate = async |code: &str| {
        let target = format!("/api/stations/{code}/log/generate");
        admin
            .post(&target, json!({ "fromUtc": from, "toUtc": to, "overwrite": true }))
            .await["hoursGenerated"]
            .clone()
    };
    let both = tokio::join!(generate("RADIO"), generate("AUTRE"));
    assert_eq!(
        both,
        (json!(3), json!(3)),
        "une generation a la fois par station, mais les deux stations en meme temps"
    );
    for code in ["RADIO", "AUTRE"] {
        let id = bed.station(code).await.id;
        let hours = format!("SELECT COUNT(*) FROM LogHours WHERE StationId = {id} AND LogListId = 0 AND HourStartUtc >= '{day}'");
        assert_eq!(bed.count(&hours).await, 3, "{code}");
    }
    bed.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_station_created_by_the_api_or_by_another_process_starts_hot() {
    let Some(mut bed) = HostingBed::new(&["RADIO"]).await else {
        return;
    };
    bed.start().await;
    let admin = bed.admin().await;

    let body = json!({ "code": "AUTRE", "name": "Autre radio", "timeZone": "Europe/Brussels" });
    let created = admin.post("/api/stations", body).await;
    assert_eq!(created["code"], "AUTRE");
    assert!(["starting", HOT].contains(&created["state"].as_str().unwrap()), "{created}");
    admin.hosted_as("AUTRE", HOT).await;
    assert_eq!(admin.get("/api/stations/AUTRE/state").await["stationCode"], "AUTRE");

    // Par un autre processus (« station add ») : pas de signal en memoire, la relecture de la table la trouve.
    let other = common::open(&bed.database.dir.join("radio.db"));
    common::add_station(&other, "TEST", "Station de test").await;
    admin.hosted_as("TEST", HOT).await;
    for code in ["TEST", "RADIO"] {
        assert_eq!(admin.get(&format!("/api/stations/{code}/state")).await["stationCode"], code);
    }

    let double = admin.http.post("/api/stations", json!({ "code": "autre" })).await;
    assert_eq!(double.status, 409);
    bed.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn disabling_stops_cleanly_enabling_restarts_and_deleting_removes_without_touching_the_other() {
    let Some(mut bed) = HostingBed::new(&["RADIO", "AUTRE"]).await else {
        return;
    };
    bed.start().await;
    let admin = bed.admin().await;
    let autre = bed.station("AUTRE").await.id;
    for code in ["RADIO", "AUTRE"] {
        admin.on_air(code).await;
    }
    eventually("flux AUTRE connecte", 60, async || bed.live("/autre")).await;
    let mut ws = admin.socket("AUTRE").await;
    first_state(&mut ws, "AUTRE").await;

    // WebSocket ferme (1001 station_not_hosted), verrou rendu, flux ferme ; l'autre continue.
    assert_eq!(admin.enable("AUTRE", false).await["isEnabled"], false);
    admin.hosted_as("AUTRE", "stopped").await;
    // Les messages deja en file (versions, etat) partent, puis la fermeture.
    let mut drained = 0;
    let closed = loop {
        match ws.next().await {
            Message::Text(_) => drained += 1,
            other => break other,
        }
        assert!(drained < 100, "le serveur ferme le WebSocket de la station arretee");
    };
    assert_eq!(closed, Message::Close(Some(1001), api_error_codes::STATION_NOT_HOSTED.into()));
    let lock = AirLockService::new(&bed.database.db).get(autre).await.unwrap();
    assert!(!lock.is_held_at(DateTime::utc_now()), "verrou d'antenne rendu");
    eventually("encodeur ferme", 30, async || !bed.live("/autre")).await;
    eventually("l'autre station continue", 60, async || bed.live("/radio")).await;
    assert_eq!(admin.hosting("AUTRE").await["stateReason"], "station désactivée");

    // Station arretee : 404 avec le code stable, que le poste distingue d'une panne.
    let refused = admin.http.get("/api/stations/AUTRE/state").await;
    assert_eq!(
        (refused.status, refused.read("code")),
        (404, api_error_codes::STATION_NOT_HOSTED.into())
    );
    let detail = refused.read("detail");
    assert!(detail.contains("arrêtée") && detail.contains("désactivée"), "{detail}");
    assert_eq!(admin.get("/api/stations/RADIO/state").await["serverOnAir"], true);

    admin.enable("AUTRE", true).await;
    admin.hosted_as("AUTRE", HOT).await;
    eventually("flux AUTRE reconnecte", 60, async || bed.live("/autre")).await;

    // Supprimee : confirmation exigee, puis arret et disparition ; RADIO ne bouge pas.
    assert_eq!(admin.http.delete("/api/stations/AUTRE").await.status, 400);
    let deleted = admin.http.delete("/api/stations/AUTRE?confirm=AUTRE").await;
    assert_eq!((deleted.status, deleted.text()), (200, "true".to_owned()));
    for (table, column) in [("Stations", "Id"), ("EncoderProfiles", "StationId"), ("AirLocks", "StationId")] {
        let left = format!("SELECT COUNT(*) FROM {table} WHERE {column} = {autre}");
        assert_eq!(bed.count(&left).await, 0, "{table}");
    }
    assert_eq!(codes(&admin.get("/api/hosting").await["stations"]), ["RADIO"]);
    assert_eq!(codes(&admin.get("/api/stations").await), ["RADIO"]);
    assert_eq!(admin.get("/api/stations/RADIO/state").await["serverOnAir"], true);
    let hosts = bed.manager().hosts();
    assert_eq!(hosts.iter().map(|h| h.station_code()).collect::<Vec<_>>(), ["RADIO"]);
    drop(hosts);
    bed.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn beyond_the_limit_a_station_waits_with_the_reason_and_starts_when_a_place_frees_up() {
    let Some(mut bed) = HostingBed::new(&["RADIO", "AUTRE", "TEST"]).await else {
        return;
    };
    bed.start_with(StationHostingOptions {
        max_stations: 2,
        ..Default::default()
    })
    .await;
    let admin = bed.admin().await;
    for code in ["RADIO", "AUTRE"] {
        admin.hosted_as(code, HOT).await;
    }
    let hosting = admin.get("/api/hosting").await;
    assert_eq!((&hosting["maxStations"], &hosting["hostedCount"]), (&json!(2), &json!(2)));
    let test = find(&hosting["stations"], "TEST");
    assert_eq!((&test["state"], &test["hosted"]), (&json!("pending"), &json!(false)));
    let reason = test["stateReason"].as_str().unwrap();
    assert!(reason.contains("limite de 2") && reason.contains("RADIO_MAX_STATIONS"), "{reason}");
    assert_eq!(find(&admin.get("/api/stations").await, "TEST")["state"], "pending");

    admin.enable("RADIO", false).await;
    admin.hosted_as("TEST", HOT).await;
    assert_eq!(admin.hosting("RADIO").await["state"], "stopped");
    let hosts = bed.manager().hosts();
    let mut hosted: Vec<&str> = hosts.iter().map(|h| h.station_code()).collect();
    hosted.sort_unstable();
    assert_eq!(hosted, ["AUTRE", "TEST"]);
    drop(hosts);
    bed.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_station_that_fails_to_start_stays_in_error_without_touching_the_other_until_retried() {
    let Some(mut bed) = HostingBed::new(&["RADIO", "PANNE"]).await else {
        return;
    };
    bed.fail("PANNE", "dossier de la station inaccessible (essai)");
    bed.start().await;
    let admin = bed.admin().await;
    let failed = admin.hosting("PANNE").await;
    assert_eq!(failed["state"], "error");
    assert_eq!(
        failed["stateReason"],
        "démarrage en échec : dossier de la station inaccessible (essai)"
    );
    assert_eq!(admin.hosting("RADIO").await["state"], HOT);
    let refused = admin.http.get("/api/stations/PANNE/state").await;
    assert_eq!(refused.read("code"), api_error_codes::STATION_NOT_HOSTED);
    assert!(refused.read("detail").contains("en erreur"));

    // Pas de nouvel essai tout seul.
    let before = bed.manager().reconciliations();
    eventually("relectures periodiques", 30, async || bed.manager().reconciliations() >= before + 3).await;
    assert_eq!(admin.hosting("PANNE").await["state"], "error");

    // Nouvel essai par l'administration, cause levee : a l'antenne. Un essai sur une station a l'antenne est refuse (409).
    let retry = async || admin.http.post("/api/stations/PANNE/retry", Value::Null).await;
    assert_eq!(retry().await.read("state"), "error");
    bed.repair();
    let retried = retry().await.json();
    assert_eq!((&retried["state"], &retried["hosted"]), (&json!(HOT), &json!(true)));
    assert_eq!(retry().await.status, 409);
    assert_eq!(bed.count("SELECT COUNT(*) FROM Audit WHERE Action = 'station.retry'").await, 3);
    bed.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn list_mode_hosts_only_the_listed_stations() {
    let Some(mut bed) = HostingBed::new(&["RADIO", "AUTRE"]).await else {
        return;
    };
    let listed = StationHostingOptions::parse(Some("AUTRE"), None).unwrap().unwrap();
    bed.start_with(listed).await;
    let admin = bed.admin().await;
    let hosting = admin.get("/api/hosting").await;
    assert_eq!(hosting["mode"], "list");
    assert_eq!(find(&hosting["stations"], "AUTRE")["state"], HOT);
    let radio = find(&hosting["stations"], "RADIO");
    assert_eq!(radio["state"], "stopped");
    assert!(radio["stateReason"].as_str().unwrap().contains("RADIO_STATIONS=AUTRE"), "{radio}");
    assert_eq!(admin.http.post("/api/stations/RADIO/retry", Value::Null).await.status, 409);
    bed.stop().await;
}

#[test]
fn hosting_options_are_read_from_radio_stations() {
    let parse = |stations, max| StationHostingOptions::parse(stations, max).unwrap();
    assert!(parse(None, None).is_none(), "sans RADIO_STATIONS : une station");
    assert!(parse(Some(" "), Some("4")).is_none());
    let all = parse(Some("*"), None).unwrap();
    assert_eq!((all.codes, all.max_stations), (None, 10));
    assert_eq!(parse(Some("all"), Some("3")).unwrap().max_stations, 3);
    let list = parse(Some("RADIO, autre;radio"), None).unwrap();
    assert_eq!(list.codes.unwrap(), ["RADIO", "autre"]);
    assert!(StationHostingOptions::parse(Some("*"), Some("0")).is_err());
}

/// Mode une station (« run CODE ») inchange par l'ADR-0049.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_station_on_air_the_others_answer_station_not_hosted() {
    let Some(mut bed) = HostingBed::new(&["RADIO", "AUTRE"]).await else {
        return;
    };
    let id = bed.station("RADIO").await.id;
    let host = start_host(&bed.database.db, id, bed.options(false)).await;
    let hosting = std::sync::Arc::new(SingleStationHosting::new(Some(host.runtime().clone())));
    bed.start_api(hosting as std::sync::Arc<dyn StationHosting>).await;
    let admin = bed.admin().await;
    assert_eq!(admin.get("/api/stations/RADIO/state").await["stationCode"], "RADIO");
    let refused = admin.http.get("/api/stations/AUTRE/state").await;
    assert_eq!(refused.status, 404);
    assert_eq!(
        refused.json(),
        json!({
            "error": "station non tenue par ce serveur", "detail": "ce processus tient RADIO, pas AUTRE",
            "serverContract": null, "code": api_error_codes::STATION_NOT_HOSTED, "challenge": null, "permission": null,
        })
    );

    let health = admin.get("/api/health").await;
    assert_eq!(health["station"], "RADIO");
    assert!(health["airState"].is_string());
    assert_eq!(health["hostingMode"], "single");
    assert_eq!(health["hostedStations"], json!(["RADIO"]));

    let stations = admin.get("/api/stations").await;
    let (radio, autre) = (find(&stations, "RADIO"), find(&stations, "AUTRE"));
    assert_eq!((&radio["hosted"], &radio["state"]), (&json!(true), &json!(HOT)));
    assert_eq!((&autre["hosted"], &autre["state"]), (&json!(false), &json!("stopped")));
    assert!(autre["stateReason"].as_str().unwrap().contains("mode une station"));
    assert_eq!(
        radio["streamUrl"], "https://flux.example.org/radio",
        "sortie « web » creee aussi en mode une station"
    );

    // L'activation en base ne coupe pas l'antenne tenue ; ni nouvel essai ni suppression de la station tenue.
    admin.enable("RADIO", false).await;
    assert_eq!(admin.get("/api/stations/RADIO/state").await["stationCode"], "RADIO");
    assert_eq!(admin.http.post("/api/stations/AUTRE/retry", Value::Null).await.status, 409);
    let kept = admin.http.delete("/api/stations/RADIO?confirm=RADIO").await;
    assert!(kept.read("detail").contains("arrêtez ce serveur"), "{}", kept.text());
    let created = admin.post("/api/stations", json!({ "code": "NOUVELLE" })).await;
    assert_eq!(created["state"], "stopped");

    // Pas de dossier de mediatheque ajoute : les chemins ne changent pas.
    assert_eq!(bed.count("SELECT COUNT(*) FROM ScanRoots").await, 0);
    assert!(!bed.media_root().join("RADIO").exists());
    bed.stop().await;
    host.dispose().await;
}

/// Une station muette : son niveau vaut moins l'infini, et ni texte, ni API, ni /metrics ne le montrent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_muted_station_shows_no_infinity_in_health_api_or_metrics() {
    let Some(mut bed) = HostingBed::new(&["MUETTE"]).await else {
        return;
    };
    bed.metrics_port = free_port().await;
    bed.start().await;
    let runtime = bed.manager().get("MUETTE").unwrap();
    let silence = runtime.silence.as_ref().unwrap();
    eventually("la station muette mesure l'infini", 30, async || {
        silence.level_dbfs() == f64::NEG_INFINITY
    })
    .await;
    let health = runtime.health.as_ref().unwrap().evaluate();
    let check = health.checks.iter().find(|c| c.name == "silence").unwrap();
    for word in ["inf", "∞", "NaN"] {
        assert!(!check.message.contains(word), "{}", check.message);
    }

    let admin = bed.admin().await;
    let silence = admin.get("/api/stations/MUETTE/silence").await;
    assert_eq!(
        silence["levelDbfs"].as_f64(),
        Some(LevelsDto::FLOOR),
        "la meme convention que les niveaux du WebSocket"
    );

    let metrics = Http::on(bed.metrics_port, false).get("/metrics").await;
    assert_eq!(metrics.status, 200);
    let text = metrics.text();
    assert!(
        !text.contains("Inf\n") && !text.contains("Infinity") && !text.contains("NaN"),
        "{text}"
    );
    let peak = parse(&text)
        .unwrap()
        .value("radio_station_air_peak_dbfs", &[("station", "MUETTE"), ("channel", "left")]);
    assert_eq!(peak, Some(LevelsDto::FLOOR));
    drop(runtime);
    bed.stop().await;
}

/// Ordre de demarrage avec Stereo Tool (ADR-0051, complement du 2026-11-05) : retard et niveau poses avant le premier bloc du routeur, antenne jamais retenue, source
/// connectee apres le retard. Aucune playlist, binaire absent : l'attente va jusqu'a sa borne.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_host_returns_on_air_with_delay_and_level_already_set_and_the_output_connects_after_the_delay() {
    const DELAY_MS: i32 = 4000;
    let Some(bed) = HostingBed::new(&["RADIO"]).await else {
        return;
    };
    let options = bed.options(false);
    let settings = ServerSettingsStore::new(&bed.database.db);
    let absent = bed.database.dir.join("absent/stereo_tool_cmd");
    let values = stereo_tool_settings::StereoToolValues {
        command: absent.to_str(),
        web_port: Some(0),
        delay_ms: Some(DELAY_MS),
        low_latency: None,
    };
    let store = StereoToolStore::new(&options.stereo_tool_root, "RADIO");
    stereo_tool_settings::enable(&settings, &store, "RADIO", values).await.unwrap();
    stereo_tool_settings::set_output_gain(&settings, "RADIO", -6.0).await.unwrap();
    let Station { id, .. } = bed.station("RADIO").await;

    let since = Instant::now();
    let host = start_host(&bed.database.db, id, options).await;
    let returned = since.elapsed();
    let encoders = host.runtime().encoders.clone().unwrap();
    assert_eq!(
        encoders.router().output_delay_frames(),
        i64::from(DELAY_MS) * 48,
        "pose avant que le routeur ne parte"
    );
    assert_eq!(encoders.router().processed_gain_db(), -6.0);
    let connecting = encoders.statuses().iter().map(|s| s.state).collect::<Vec<_>>() == [EncoderState::Connecting];
    let connected = bed.icecast.source_connections();
    // Une machine tres chargee peut rendre la main apres le retard : rien a dire alors.
    if returned < Duration::from_millis(DELAY_MS as u64 / 2) {
        assert!(connecting && connected == 0, "la source attend encore son son");
    }
    eventually("le moteur prend l'antenne sans attendre les sorties", 20, async || {
        host.service().state() == ServerAirState::OnAir
    })
    .await;
    eventually("la source finit par prendre le montage", 60, async || bed.live("/radio")).await;
    assert!(
        since.elapsed() >= Duration::from_millis(DELAY_MS as u64),
        "pas avant la fin du retard"
    );
    drop(encoders);
    host.dispose().await;
    bed.stop().await;
}

/// Un seul WebSocket en mode une station : celui de la station tenue (`Hub` de la version C#).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_station_has_no_websocket() {
    let Some(mut bed) = HostingBed::new(&["RADIO"]).await else {
        return;
    };
    bed.start().await;
    let admin = bed.admin().await;
    first_state(&mut admin.socket("RADIO").await, "RADIO").await;
    let refused = admin.http.get("/ws/stations/ABSENTE").await;
    assert_ne!(refused.status, 101, "{}", port(bed.api()));
    bed.stop().await;
}
