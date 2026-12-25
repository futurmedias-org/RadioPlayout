//! Un poste a l'antenne vit de ses battements : le serveur y repond vite quoi qu'il fasse. Pendant la generation de plusieurs jours sur SQLite, la version C# tient le
//! verrou d'ecriture tout le tirage et laisse le bail expirer ; ici le tirage se fait avant la transaction. Base injoignable : echec borne, antenne et etat intacts.

mod common;

use std::time::{Duration, Instant};

use chrono::TimeDelta;
use common::station::{Bench, Setup, eventually, tone};
use common::wire::Answer;
use common::{Http, TestDatabase};
use radio_contracts::{DateTime, ItemKind};
use radio_server_core::ServerAirState;
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::scheduling_service::GenerationOptions;
use radio_server_data::{Category, MediaItem, RadioDb};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

const STATION: &str = "/api/stations/RADIO";

struct Studio {
    http: Http,
    token: Value,
}

impl Studio {
    async fn takes_the_air(bench: &Bench) -> Self {
        let service = bench.host.service();
        service.store().playlist().append(tone("Antenne", 3600));
        eventually("serveur a l'antenne", 60, async || service.state() == ServerAirState::OnAir).await;
        let http = bench.login("julie").await;
        let request = json!({ "clientId": "studio-1", "clientName": "Studio 1", "force": false });
        let taken = http.post(&format!("{STATION}/control/request"), request).await.json();
        assert_eq!(taken["granted"], true, "{taken}");
        Studio {
            http,
            token: taken["token"].clone(),
        }
    }

    async fn beat(&self) -> (Answer, Duration) {
        let request = json!({
            "clientId": "studio-1", "clientName": "Studio 1", "contractMajor": radio_contracts::contract_version::MAJOR,
            "contractMinor": 0, "holdsAir": true, "lockToken": self.token, "clientUtc": DateTime::utc_now(),
        });
        let since = Instant::now();
        let answer = self.http.post(&format!("{STATION}/heartbeat"), request).await;
        (answer, since.elapsed())
    }
}

fn percentile(all: &mut [Duration], part: f64) -> Duration {
    all.sort_unstable();
    all[((all.len() - 1) as f64 * part) as usize]
}

/// Mediatheque assez grande pour que le tirage dure.
async fn library(db: &RadioDb, station_id: i32, titles: usize) {
    let mut db = db.context();
    let mut categories = [("MUSIC", ItemKind::Music), ("JINGLES", ItemKind::Jingle)].map(|(code, kind)| Category {
        station_id,
        code: code.into(),
        name: code.into(),
        kind,
        ..Default::default()
    });
    db.add_range(&mut categories).await.unwrap();
    let mut items: Vec<MediaItem> = (0..titles)
        .map(|i| {
            let category = usize::from(i % 20 == 0);
            MediaItem {
                station_id,
                category_id: Some(categories[category].id),
                kind: categories[category].kind,
                title: format!("Titre {i}"),
                artist: format!("Artiste {}", i % 700),
                file_path: format!("/absent/{i}.mp3"),
                file_path_hash: format!("h{i}"),
                duration_ms: if category == 1 { 8_000 } else { 180_000 + i as i32 % 60_000 },
                search_text: format!("titre {i}"),
                ..Default::default()
            }
        })
        .collect();
    db.add_range(&mut items).await.unwrap();
}

/// Un seul fil d'execution, comme sur un pod a un processeur.
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn a_studio_on_air_keeps_its_lease_while_days_are_generated_on_sqlite() {
    let setup = Setup::new().await;
    let (db, id) = (setup.database.db.clone(), setup.station_id);
    library(&db, id, 3000).await;
    let scheduling = SchedulingService::new(db.clone());
    scheduling.create_default_programming(id, "STD").await.unwrap();
    let bench = setup.start().await;
    let studio = Studio::takes_the_air(&bench).await;

    let from = DateTime::utc_now() + TimeDelta::hours(1);
    let generation = tokio::spawn(async move {
        let options = GenerationOptions {
            overwrite: false,
            all_lists: true,
            ..Default::default()
        };
        scheduling.generate(id, from, from + TimeDelta::days(4), &options).await.unwrap()
    });
    let mut waits = Vec::new();
    while !generation.is_finished() {
        let (answer, wait) = studio.beat().await;
        assert_eq!(answer.status, 200, "{}", answer.text());
        let lease = answer.json()["leaseRenewed"].clone();
        assert_eq!(lease, true, "bail perdu pendant la generation, battement de {wait:?}");
        waits.push(wait);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let report = generation.await.unwrap();
    assert!(report.hours_generated >= 4 * 24, "{}", report.hours_generated);
    let (count, median, longest) = (waits.len(), percentile(&mut waits, 0.5), percentile(&mut waits, 1.0));
    eprintln!(
        "{count} battements pendant {:.1} s de generation : mediane {median:?}, plus long {longest:?}",
        report.elapsed_seconds
    );
    // Le bail d'un poste dure dix secondes : large meme sur une machine tres chargee.
    assert!(
        median < Duration::from_secs(1) && longest < Duration::from_secs(5),
        "{median:?} {longest:?}"
    );
    assert_eq!(bench.host.service().state(), ServerAirState::Standby, "le studio garde l'antenne");
    bench.stop().await;
}

/// Un relais vers MariaDB : coupe, il refuse les connexions et ferme celles qui sont ouvertes, comme un serveur arrete.
struct Relay {
    port: u16,
    target: u16,
    up: CancellationToken,
}

impl Relay {
    async fn new(target: u16) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let up = CancellationToken::new();
        tokio::spawn(Self::relay(listener, target, up.clone()));
        Relay { port, target, up }
    }

    async fn relay(listener: TcpListener, target: u16, up: CancellationToken) {
        while let Some(Ok((mut inside, _))) = up.run_until_cancelled(listener.accept()).await {
            let up = up.clone();
            tokio::spawn(up.run_until_cancelled_owned(async move {
                if let Ok(mut outside) = TcpStream::connect(("127.0.0.1", target)).await {
                    _ = tokio::io::copy_bidirectional(&mut inside, &mut outside).await;
                }
            }));
        }
    }

    fn cut(&self) {
        self.up.cancel();
    }

    async fn restore(&mut self) {
        // Les connexions coupees peuvent garder le port un instant.
        for _ in 0..100 {
            if let Ok(listener) = TcpListener::bind(("127.0.0.1", self.port)).await {
                self.up = CancellationToken::new();
                tokio::spawn(Self::relay(listener, self.target, self.up.clone()));
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("port du relais encore pris");
    }
}

/// MariaDB arretee pendant qu'un studio tient l'antenne : les demandes qui lisent la base (compte, verrou) echouent apres les essais de reprise du C#, sept secondes ;
/// la sante repond aussitot, le serveur reprend l'antenne, et tout repart au retour de la base.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_mariadb_gives_the_air_back_to_the_server_and_never_blocks_the_api() {
    let Some(server) = std::env::var("RADIO_TEST_MARIADB").ok().filter(|s| !s.is_empty()) else {
        return;
    };
    let port = server.split(';').find_map(|p| p.strip_prefix("Port=")).expect("Port= attendu");
    let mut relay = Relay::new(port.parse().unwrap()).await;
    let database = TestDatabase::maria_on(&server.replace(&format!("Port={port}"), &format!("Port={}", relay.port))).await;
    let bench = Setup::on(database).await.start().await;
    let studio = Studio::takes_the_air(&bench).await;
    let (first, _) = studio.beat().await;
    assert_eq!(first.json()["leaseRenewed"], true);

    relay.cut();
    let health = async || {
        let since = Instant::now();
        let answer = studio.http.get("/api/health").await;
        (answer.status, since.elapsed())
    };
    let ((beat, beat_wait), (status, health_wait)) = tokio::join!(studio.beat(), health());
    eprintln!(
        "base arretee : battement {} en {beat_wait:?}, sante {status} en {health_wait:?}",
        beat.status
    );
    assert_eq!((beat.status, status), (500, 200));
    assert!(beat_wait < Duration::from_secs(12), "{beat_wait:?}");
    assert!(health_wait < Duration::from_secs(3), "{health_wait:?}");
    // Le bail expire pendant la panne, le serveur reprend l'antenne sans la base.
    let service = bench.host.service();
    eventually("reprise par le serveur", 60, async || service.state() == ServerAirState::OnAir).await;

    relay.restore().await;
    let since = Instant::now();
    eventually("battement servi au retour de la base", 30, async || {
        studio.beat().await.0.status == 200
    })
    .await;
    eprintln!("base revenue : battement servi en {:?}", since.elapsed());
    bench.stop().await;
}
