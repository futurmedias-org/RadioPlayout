//! Porte de `SecoursCoverageTests.cs`. Ce que le serveur sait du secours sans lui parler : la liste du chart, et les sorties en base.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use radio_contracts::{EncoderProfileDto, StreamCodec, StreamServerKind};
use radio_server_core::encoders::HouseIcecastOptions;
use radio_server_core::secours::{SecoursCoverage, SecoursReadiness, SecoursWatch};
use radio_server_data::EncoderProfileRow;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::common::{TestDatabase, add_station, sql};
use crate::doubles::{external, local};

fn house() -> HouseIcecastOptions {
    HouseIcecastOptions::new("icecast-local")
}

fn evaluate(profiles: &[EncoderProfileDto]) -> SecoursReadiness {
    SecoursReadiness::evaluate("RADIO", profiles, &BTreeMap::new(), Some(&house()))
}

fn disabled() -> EncoderProfileDto {
    EncoderProfileDto {
        is_enabled: false,
        ..local()
    }
}

fn in_codec(codec: StreamCodec) -> EncoderProfileDto {
    EncoderProfileDto { codec, ..local() }
}

#[track_caller]
fn assert_says(readiness: &SecoursReadiness, parts: &[&str]) {
    let problem = readiness.problem.as_deref().expect("un probleme");
    for part in parts {
        assert!(problem.contains(part), "« {part} » attendu dans « {problem} »");
    }
}

#[test]
fn the_list_of_the_chart_says_which_stations_are_covered() {
    assert!(
        SecoursCoverage::parse(None).is_empty(),
        "sans variable : ni avertissement, ni alerte, ni metrique"
    );
    assert!(SecoursCoverage::parse(Some("  ")).is_empty());
    let two = SecoursCoverage::parse(Some("RADIO, autre"));
    assert!(!two.is_empty());
    assert!(two.covers("radio") && two.covers("AUTRE"));
    assert!(!two.covers("TROISIEME"));
    assert!(SecoursCoverage::parse(Some("*")).covers("NIMPORTE"));
}

#[test]
fn an_active_local_output_on_the_station_mount_feeds_the_secours() {
    let readiness = evaluate(&[EncoderProfileDto { id: 3, ..local() }, external()]);
    assert!(readiness.can_take_over());
    assert_eq!(readiness.problem, None);
    assert_eq!((readiness.feed_id, readiness.feed_name.as_deref()), (Some(3), Some("web")));
    assert_eq!(readiness.mount, "/radio");
    assert!(readiness.feeds(3));
    assert!(!readiness.feeds(2), "une sortie externe n'alimente pas le repli");
}

#[test]
fn a_disabled_output_is_named_with_the_consequence() {
    let readiness = evaluate(&[disabled()]);
    assert!(!readiness.can_take_over());
    assert_eq!(readiness.feed_id, Some(1), "la sortie a reactiver");
    assert!(!readiness.feeds(1), "desactivee, elle n'alimente plus rien");
    assert_says(&readiness, &["« web »", "/radio", "désactivée", "flux de secours"]);
}

#[test]
fn without_any_output_the_problem_says_so() {
    let readiness = evaluate(&[]);
    assert!(!readiness.can_take_over());
    assert_eq!(readiness.feed_id, None);
    assert_says(&readiness, &["Aucune sortie vers /radio"]);
}

#[test]
fn only_the_station_mount_on_the_local_icecast_counts() {
    let on = |mount: &str| EncoderProfileDto {
        mount: mount.into(),
        ..local()
    };
    let elsewhere = EncoderProfileDto {
        host: "flux.example.org".into(),
        ..local()
    };
    assert!(
        !evaluate(&[on("/autre")]).can_take_over(),
        "le chart ne donne un repli qu'a /<code>"
    );
    assert!(
        !evaluate(std::slice::from_ref(&elsewhere)).can_take_over(),
        "pas sur l'Icecast local"
    );
    assert!(
        evaluate(&[on("/RADIO")]).can_take_over(),
        "casse ignoree, comme le choix du processus de secours"
    );
    let unknown = SecoursReadiness::evaluate("RADIO", &[elsewhere], &BTreeMap::new(), None);
    assert!(
        unknown.can_take_over(),
        "Icecast local inconnu de ce serveur : le montage seul decide"
    );
}

#[test]
fn a_relayed_output_or_an_unsupported_format_does_not_feed_it() {
    let relayed = BTreeMap::from([(4, "/source".to_owned())]);
    let output = EncoderProfileDto { id: 4, ..local() };
    assert!(!SecoursReadiness::evaluate("RADIO", &[output], &relayed, Some(&house())).can_take_over());
    let flac = evaluate(&[in_codec(StreamCodec::Flac)]);
    assert!(!flac.can_take_over());
    assert_says(&flac, &["FLAC", "MP3 et AAC"]);
    assert!(evaluate(&[in_codec(StreamCodec::Aac)]).can_take_over());
}

#[test]
fn no_address_nor_password_in_the_text_that_leaves_for_discord() {
    for readiness in [evaluate(&[disabled()]), evaluate(&[]), evaluate(&[in_codec(StreamCodec::Opus)])] {
        let problem = readiness.problem.unwrap();
        assert!(!problem.contains("icecast-local") && !problem.contains("motdepasse"), "{problem}");
    }
}

/// Faux Icecast local : repond 200 (une source tient le montage) pour les montages donnes, 404 sinon ; `silent` : accepte et ne repond jamais.
struct FakeIcecast {
    port: i32,
    requests: Arc<Mutex<Vec<String>>>,
    server: tokio::task::JoinHandle<()>,
}

impl FakeIcecast {
    async fn open(silent: bool, mounts: &'static [&'static str]) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = i32::from(listener.local_addr().unwrap().port());
        let requests = Arc::<Mutex<Vec<String>>>::default();
        let seen = Arc::clone(&requests);
        let server = tokio::spawn(async move {
            loop {
                let (mut client, _) = listener.accept().await.unwrap();
                let seen = Arc::clone(&seen);
                tokio::spawn(async move {
                    let mut buffer = [0; 2048];
                    let read = client.read(&mut buffer).await.unwrap();
                    let line = String::from_utf8_lossy(&buffer[..read]).lines().next().unwrap().to_owned();
                    let path = line.split(' ').nth(1).unwrap().to_owned();
                    seen.lock().unwrap().push(line);
                    if silent {
                        std::future::pending::<()>().await;
                    }
                    if mounts.contains(&path.as_str()) {
                        let answer = b"HTTP/1.0 200 OK\r\nContent-Type: audio/mpeg\r\nicy-name: secours\r\n\r\n";
                        client.write_all(answer).await.unwrap();
                        _ = client.write_all(&[0; 4096]).await;
                        tokio::time::sleep(Duration::from_secs(2)).await;
                    } else {
                        let answer = b"HTTP/1.0 404 File Not Found\r\nContent-Type: text/html\r\n\r\n";
                        client.write_all(answer).await.unwrap();
                    }
                });
            }
        });
        FakeIcecast { port, requests, server }
    }
}

impl Drop for FakeIcecast {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// La station RADIO, sa sortie vers /radio du faux Icecast.
async fn station_on(port: i32) -> (TestDatabase, i32) {
    let database = TestDatabase::new().await;
    let id = add_station(&database.db, "RADIO").await;
    let mut output = EncoderProfileRow {
        station_id: id,
        name: "web".into(),
        server_kind: StreamServerKind::Icecast2,
        host: "127.0.0.1".into(),
        port,
        mount: "/radio".into(),
        codec: StreamCodec::Mp3,
        ..Default::default()
    };
    database.db.context().add(&mut output).await.unwrap();
    (database, id)
}

fn watch(database: &TestDatabase, coverage: &str, port: i32) -> SecoursWatch {
    let house = HouseIcecastOptions {
        port,
        ..HouseIcecastOptions::new("127.0.0.1")
    };
    SecoursWatch::new(&database.db, SecoursCoverage::parse(Some(coverage)), Some(house))
}

/// Couverte, alimentee, et le secours tourne (sa source tient /radio-secours sur l'Icecast local).
#[tokio::test(flavor = "multi_thread")]
async fn at_startup_the_server_knows_whether_the_secours_held_the_air_during_its_stop() {
    let icecast = FakeIcecast::open(false, &["/radio-secours"]).await;
    let (database, id) = station_on(icecast.port).await;
    let ask = async |coverage: &str| {
        let watch = watch(&database, coverage, icecast.port);
        watch.held_the_air(id, "RADIO", Duration::from_secs(5)).await
    };

    let (held, why) = ask("RADIO").await;
    assert!(held, "{why}");
    {
        let requests = icecast.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].starts_with("GET /radio-secours "), "{requests:?}");
    }
    assert!(ask("*").await.0);
    assert!(!ask("").await.0, "pas de secours");

    sql(&database.db, "ALTER TABLE `EncoderProfiles` RENAME TO `Ailleurs`").await;
    let elsewhere = ask("AUTRE").await;
    assert_eq!(
        elsewhere,
        (false, "station hors de RADIO_SECOURS_STATIONS".to_owned()),
        "aucune requete"
    );
    let (held, why) = ask("RADIO").await;
    assert!(!held, "base illisible : jamais « passé pendant l'arrêt » sur une supposition");
    assert!(why.starts_with("sorties non lues : "), "{why}");
    sql(&database.db, "ALTER TABLE `Ailleurs` RENAME TO `EncoderProfiles`").await;

    sql(&database.db, "UPDATE `EncoderProfiles` SET `IsEnabled` = 0").await;
    assert!(
        !ask("RADIO").await.0,
        "sortie locale desactivee : le secours n'avait pas de source, les auditeurs n'ont rien entendu"
    );
}

/// Pod de secours arrete ou en echec, station reactivee qu'il n'a pas encore reprise : pas de source sur /radio-secours. Icecast muet ou eteint : personne n'a rien
/// entendu.
#[tokio::test(flavor = "multi_thread")]
async fn a_secours_that_does_not_hold_its_mount_did_not_hold_the_air() {
    for state in ["absent", "muet", "eteint"] {
        let mounts: &[&str] = if state == "absent" {
            &["/autre-secours"]
        } else {
            &["/radio-secours"]
        };
        let icecast = FakeIcecast::open(state == "muet", mounts).await;
        let port = icecast.port;
        let icecast = (state != "eteint").then_some(icecast);
        tokio::task::yield_now().await;
        let (database, id) = station_on(port).await;
        let started = Instant::now();
        let (held, why) = watch(&database, "RADIO", port)
            .held_the_air(id, "RADIO", Duration::from_millis(800))
            .await;
        assert!(!held, "{state}");
        assert!(why.contains("/radio-secours"), "{state} : {why}");
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "le demarrage de la station n'attend jamais plus que la borne"
        );
        drop(icecast);
    }
}

/// Une requete pour toutes les stations couvertes.
#[tokio::test]
async fn the_state_of_every_covered_station_is_read_at_once() {
    let (database, id) = station_on(8000).await;
    let other = add_station(&database.db, "Autre").await;
    let stations = [(id, "RADIO".to_owned()), (other, "Autre".to_owned())];
    let all = watch(&database, "*", 8000).read(&stations).await.unwrap();
    assert_eq!(all.keys().collect::<Vec<_>>(), ["AUTRE", "RADIO"]);
    assert!(all["RADIO"].can_take_over());
    assert_says(&all["AUTRE"], &["Aucune sortie vers /autre"]);
    assert_eq!(watch(&database, "RADIO", 8000).read(&stations).await.unwrap().len(), 1);
    assert!(watch(&database, "", 8000).read(&stations).await.unwrap().is_empty());
}
