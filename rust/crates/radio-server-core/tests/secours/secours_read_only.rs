//! Porte de `SecoursReadOnlyTests.cs`, moins la garde elle-meme (`radio-server-data`). Le secours n'ecrit jamais en base : un cycle complet (veille, perte de la source,
//! jeu du moteur, retour) laisse la base identique, avec des SELECT seulement.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::TimeSpan;
use radio_automation::{DateTimeSpans, PlaylistEntry, SystemClock};
use radio_contracts::{DateTime, LockHolderKind};
use radio_server_core::encoders::{EncoderProfileService, HouseIcecastOptions};
use radio_server_core::secours::{
    SecoursHealthEndpoint, SecoursOptions, SecoursReader, SecoursService, SecoursState, StreamSecoursFactory,
};
use radio_server_data::{AirLock, LogEntryRow, LogHourRow, RadioDb, ReadOnlyCommandGuard, params};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

use crate::common::playout::{seed, wait_until};
use crate::common::{TestDatabase, add_station, sql};
use crate::doubles::{FakeFactory, FakeMonitor, external, local, next, on_air};
use crate::secours_playout::options;

/// Le secours au rythme des tests.
fn fast() -> SecoursOptions {
    SecoursOptions {
        icecast: Some(HouseIcecastOptions::new("icecast-local")),
        poll_interval: Duration::from_millis(20),
        snapshot_interval: Duration::from_millis(30),
        stations_interval: Duration::from_millis(60),
        plan_interval: Duration::from_millis(100),
        return_delay: TimeSpan::from_millis(100),
        return_fade: TimeSpan::from_millis(100),
        ..options(0.0)
    }
}

async fn save_outputs(db: &RadioDb, station: i32) {
    let service = EncoderProfileService::new(db);
    for output in [local(), external()] {
        let output = radio_contracts::EncoderProfileDto {
            id: 0,
            station_id: station,
            ..output
        };
        service.save(&output).await.unwrap();
    }
}

fn service(db: &RadioDb, options: SecoursOptions, factory: &Arc<FakeFactory>, monitor: &Arc<FakeMonitor>) -> SecoursService {
    let read_only = db.guarded(ReadOnlyCommandGuard::default());
    SecoursService::with(
        &read_only,
        Arc::new(options),
        factory.clone(),
        monitor.clone(),
        Arc::new(SystemClock),
    )
}

fn state(secours: &SecoursService) -> Option<SecoursState> {
    secours.stations().first().map(|s| s.state())
}

fn current(secours: &SecoursService) -> Option<PlaylistEntry> {
    secours.stations().first()?.current()
}

/// Tout le contenu de la base, table par table : la moindre ligne changee (verrou, as-run, incident, version de synchronisation, scan) se voit.
async fn dump(db: &RadioDb) -> Vec<String> {
    let mut db = db.context();
    let tables = "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name";
    let tables: Vec<String> = db.rows(tables, &params![]).await.unwrap();
    let mut lines = Vec::new();
    for table in tables {
        let columns = format!("SELECT name FROM pragma_table_info('{table}')");
        let columns: Vec<String> = db.rows(&columns, &params![]).await.unwrap();
        let columns: Vec<String> = columns.iter().map(|c| format!("quote(\"{c}\")")).collect();
        let rows = format!("SELECT '{table} ' || {} FROM \"{table}\" ORDER BY 1", columns.join(" || '|' || "));
        lines.extend(db.rows::<String>(&rows, &params![]).await.unwrap());
    }
    lines
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_cycle_of_the_service_writes_nothing() {
    // Une station avec ce qui attire les ecritures : une ligne a l'antenne, une suite, un verrou expire, une sortie locale, une sortie relayee, une heure de log.
    let database = TestDatabase::new().await;
    let db = &database.db;
    let station = add_station(db, "RADIO").await;
    let now = DateTime::utc_now();
    let hour = now
        .minus(TimeSpan::from_ticks(now.time_of_day_ticks() % 36_000_000_000))
        .plus(TimeSpan::from_secs(3600));
    seed(db, station, [on_air(now, "A", 200_000, 20.0), next("B", 0, 200_000)]).await;
    {
        let mut context = db.context();
        let mut lock = AirLock {
            station_id: station,
            holder_kind: LockHolderKind::Server.value(),
            holder_id: Some("ancien:server".into()),
            holder_name: Some("Ancien".into()),
            token: Uuid::new_v4(),
            lease_until_utc: Some(now.minus(TimeSpan::from_secs(30))),
            ..Default::default()
        };
        context.add(&mut lock).await.unwrap();
        let mut row = LogHourRow {
            station_id: station,
            hour_start_utc: hour,
            clock_name: Some("Horloge".into()),
            ..Default::default()
        };
        context.add(&mut row).await.unwrap();
        let mut line = LogEntryRow {
            log_hour_id: row.id,
            station_id: station,
            title: "Du log".into(),
            artist: "Artiste".into(),
            file_path: "const:0.3:480000".into(),
            duration_ms: 10_000,
            scheduled_at_utc: hour,
            ..Default::default()
        };
        context.add(&mut line).await.unwrap();
    }
    save_outputs(db, station).await;
    let service = EncoderProfileService::new(db);
    service.set_relay(station, "externe", Some("/radio")).await.unwrap();
    let before = dump(db).await;

    let commands = Arc::<Mutex<Vec<String>>>::default();
    let seen = Arc::clone(&commands);
    let read_only = db.guarded(ReadOnlyCommandGuard::with_observer(move |sql| {
        seen.lock().unwrap().push(sql.to_owned())
    }));
    // Faux encodeur et faux relais, vrai moteur : ce qui ecrirait, s'il ecrivait, c'est le moteur et ses abonnes.
    let options = Arc::new(fast());
    let real = StreamSecoursFactory::new(options.clone(), Arc::new(SystemClock));
    let factory = Arc::new(FakeFactory::with_playout(Arc::new(real)));
    let monitor = FakeMonitor::new(Some(&["/radio"]));
    let secours = SecoursService::with(&read_only, options, factory.clone(), monitor.clone(), Arc::new(SystemClock));
    secours.start();
    wait_until("en veille", 15.0, || state(&secours) == Some(SecoursState::Standby)).await;
    assert!(secours.is_ready() && secours.is_alive());
    assert_eq!(factory.relay().url, "http://icecast-local:8000/radio");
    tokio::time::sleep(Duration::from_millis(200)).await;

    monitor.source_on(&[]); // la source disparait
    wait_until("le secours prend le relais", 10.0, || state(&secours) == Some(SecoursState::OnAir)).await;
    wait_until("A reprend", 10.0, || current(&secours).is_some_and(|c| c.title == "A")).await;
    assert!(secours.stations()[0].position() > TimeSpan::from_millis(19_500));
    tokio::time::sleep(Duration::from_millis(300)).await;

    monitor.source_on(&["/radio"]); // elle revient
    wait_until("retour au silence", 10.0, || state(&secours) == Some(SecoursState::Standby)).await;
    assert!(factory.output().source().is_none());
    secours.dispose().await;

    let commands = commands.lock().unwrap().clone();
    assert!(!commands.is_empty());
    let other: Vec<_> = commands.iter().filter(|c| !c.trim_start().starts_with("SELECT")).collect();
    assert!(other.is_empty(), "une lecture seule ne fait que des SELECT : {other:?}");
    assert_eq!(
        dump(db).await,
        before,
        "ni verrou, ni as-run, ni incident, ni version de synchronisation, ni playlist : rien ne bouge"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_that_disappears_leaves_the_last_snapshot_in_place() {
    let database = TestDatabase::new().await;
    let db = &database.db;
    let station = add_station(db, "RADIO").await;
    save_outputs(db, station).await;
    seed(db, station, [on_air(DateTime::utc_now(), "A", 200_000, 0.0)]).await;
    let (monitor, factory) = (FakeMonitor::new(Some(&["/radio"])), Arc::<FakeFactory>::default());
    let options = SecoursOptions {
        initial_grace: TimeSpan::ZERO,
        loss_refresh_timeout: Duration::from_millis(100),
        ..fast()
    };
    let secours = service(db, options, &factory, &monitor);
    secours.start();
    wait_until("en veille", 15.0, || state(&secours) == Some(SecoursState::Standby)).await;

    for table in ["Stations", "PlaylistEntries", "EncoderProfiles"] {
        sql(db, &format!("ALTER TABLE `{table}` RENAME TO `{table}_off`")).await;
    }
    tokio::time::sleep(Duration::from_millis(150)).await;
    monitor.source_on(&[]);
    wait_until("le secours joue sans la base", 10.0, || {
        state(&secours) == Some(SecoursState::OnAir)
    })
    .await;
    assert_eq!(factory.playout().started_with().on_air_line().unwrap().title, "A");
    assert!(secours.is_alive(), "la base absente ne relance pas le pod");
    secours.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disabled_station_is_no_longer_covered() {
    let database = TestDatabase::new().await;
    let db = &database.db;
    let station = add_station(db, "RADIO").await;
    save_outputs(db, station).await;
    let (monitor, factory) = (FakeMonitor::new(Some(&["/radio"])), Arc::<FakeFactory>::default());
    let secours = service(db, fast(), &factory, &monitor);
    secours.start();
    wait_until("encodeur demarre", 15.0, || factory.outputs().len() == 1).await;
    sql(db, "UPDATE `Stations` SET `IsEnabled` = 0").await;
    wait_until("station retiree", 10.0, || secours.stations().is_empty()).await;
    let output = factory.output();
    wait_until("encodeur arrete", 10.0, || output.disposed()).await;
    secours.dispose().await;
}

#[tokio::test]
async fn a_station_outside_the_list_is_not_covered() {
    let database = TestDatabase::new().await;
    add_station(&database.db, "RADIO").await;
    add_station(&database.db, "AUTRE").await;
    let reader = SecoursReader::new(&database.db.guarded(ReadOnlyCommandGuard::default()));
    let listed = reader.read_stations(Some(&["radio".to_owned()])).await.unwrap();
    assert_eq!(listed.iter().map(|s| s.code.as_str()).collect::<Vec<_>>(), ["RADIO"]);
    assert_eq!(reader.read_stations(None).await.unwrap().len(), 2);
}

/// Premiere ligne de la reponse, et son corps.
async fn probe(port: u16, path: &str) -> (String, String) {
    let mut client = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    client.write_all(request.as_bytes()).await.unwrap();
    let mut answer = String::new();
    client.read_to_string(&mut answer).await.unwrap();
    let (head, body) = answer.split_once("\r\n\r\n").unwrap();
    (head.lines().next().unwrap().to_owned(), body.to_owned())
}

/// Sondes du pod : vivant tant que la boucle tourne, pret quand la base a repondu une fois, rien d'autre sur ce port.
#[tokio::test(flavor = "multi_thread")]
async fn live_and_ready_answer_and_nothing_else_does() {
    let database = TestDatabase::new().await;
    let db = &database.db;
    sql(db, "ALTER TABLE `Stations` RENAME TO `Stations_off`").await;
    let (monitor, factory) = (FakeMonitor::new(None), Arc::<FakeFactory>::default());
    let secours = service(db, fast(), &factory, &monitor);
    secours.start();
    let endpoint = SecoursHealthEndpoint::open(0, &secours).await.unwrap();
    let port = endpoint.port();

    let answer = |status: &str, body: &str| (format!("HTTP/1.0 {status}"), body.to_owned());
    assert_eq!(
        probe(port, "/healthz/live").await,
        answer("200 OK", "ok"),
        "la base absente ne relance jamais le pod"
    );
    assert_eq!(
        probe(port, "/healthz/ready").await,
        answer("503 Service Unavailable", "base jamais lue"),
        "un pod neuf sans instantane ne remplace pas l'ancien"
    );
    assert_eq!(probe(port, "/").await, answer("404 Not Found", "introuvable"));

    sql(db, "ALTER TABLE `Stations_off` RENAME TO `Stations`").await;
    wait_until("base lue", 15.0, || secours.is_ready()).await;
    assert_eq!(probe(port, "/healthz/ready").await, answer("200 OK", "ok"));
    drop(endpoint);
    secours.dispose().await;
    assert!(tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err(), "port rendu");
}
