//! Ecoute d'une pige qui n'est plus que sur S3 (ADR-0057) : le poste voit la meme chose que pour un fichier local (liste, taille, seuil, plages, nom, audit) et ne parle
//! jamais au bucket. Portage de `Airchecks/AircheckRemoteListenTests.cs`.

use std::sync::Arc;
use std::time::Duration;

use chrono::{Days, NaiveDate, TimeDelta};
use radio_contracts::{AircheckDayDto, StreamCodec};
use radio_server_api::hosting::{AircheckArchiveObserver, StationRuntime, StationRuntimeObserver};
use radio_server_core::airchecks::{AircheckArchiveOptions, AircheckArchiveService, AircheckS3Input, AircheckS3SettingsStore};
use radio_server_core::security::ServerSecretBox;
use radio_server_encoders::AircheckCatalog;

use crate::common::prometheus::{self, AIRCHECK_S3_FAMILIES};
use crate::common::station::{Bench, Setup, copy};
use crate::common::wire::Answer;
use crate::common::{Http, audit};
use crate::fake_s3::{ACCESS_KEY, BUCKET, FakeS3, SECRET_KEY};
use crate::{PARIS, S, bytes, logger, utc, write, yesterday};

const SIZE: usize = 1_500_000;

struct World {
    bench: Bench,
    s3: FakeS3,
    day: NaiveDate,
    catalog: Arc<AircheckCatalog>,
    archive: Arc<AircheckArchiveService>,
    secrets: Arc<ServerSecretBox>,
    metrics: Http,
}

impl World {
    /// 21h, envoyee puis effacee du disque.
    async fn new() -> Self {
        let mut setup = Setup::new().await;
        let (db, day) = (setup.database.db.clone(), yesterday());
        let (s3, secrets) = (FakeS3::start().await, setup.context.secrets.clone().unwrap());
        let root = setup.database.dir.join("piges");
        let catalog = Arc::new(AircheckCatalog::new(&root, "RADIO", PARIS, StreamCodec::Mp3, None));
        let options = AircheckArchiveOptions {
            quiet_after_write: TimeDelta::zero(),
            low_disk_bytes: 0,
            ..Default::default()
        };
        let archive = Arc::new(AircheckArchiveService::new(&db, Some(secrets.clone()), options));
        setup.context.aircheck_archive = Some(archive.clone());
        let port = free_port();
        setup.api.metrics_port = port;
        setup.api.metrics.min_render_interval = Duration::ZERO;
        let mine = catalog.clone();
        let logger = Arc::new(logger(&root, radio_contracts::DateTime::utc_now()));
        let mut linked: Option<StationRuntime> = None;
        let bench = setup
            .start_with(|r| {
                (r.airchecks, r.audio_logger) = (Some(mine), Some(logger));
                linked = Some(copy(r));
            })
            .await;
        let world = World {
            bench,
            s3,
            day,
            catalog,
            archive,
            secrets,
            metrics: Http::on(port, false),
        };
        world.configure(true).await;
        // Comme « run » : l'observateur relie le catalogue au service.
        let observer = AircheckArchiveObserver::new(world.archive.clone());
        observer.on_started(Arc::new(linked.unwrap())).await;
        let path = world.write(21, &bytes(SIZE, 21));
        world.archive.cycle(true, false).await;
        assert!(!path.exists(), "conservation a 0 : seule la copie reste");
        world
    }

    async fn configure(&self, enabled: bool) {
        let input = AircheckS3Input {
            enabled,
            endpoint: Some(self.s3.endpoint()),
            region: Some(String::new()),
            bucket: Some(BUCKET.into()),
            prefix: Some("piges".into()),
            access_key: Some(ACCESS_KEY.into()),
            secret_key: enabled.then(|| SECRET_KEY.into()),
            path_style: true,
            local_keep_hours: 0,
            max_upload_mbps: 10_000,
        };
        let store = AircheckS3SettingsStore::new(&self.bench.database.db, Some(self.secrets.clone()));
        store.save(&input).await.unwrap();
    }

    fn write(&self, hour: i32, content: &[u8]) -> std::path::PathBuf {
        write(&self.catalog, self.day, hour, content)
    }

    fn url(&self, hour: i32) -> String {
        format!("{S}/airchecks/{}/{hour}", self.day)
    }

    async fn julie(&self) -> Http {
        self.bench.login("julie").await
    }

    async fn stop(self) {
        self.bench.stop().await;
        self.archive.dispose().await;
    }
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.local_addr().unwrap().port()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_listing_shows_a_remote_hour_like_a_local_one() {
    let w = World::new().await;
    // Une heure locale le meme jour, une heure courte seulement distante.
    let recent = w.write(3, &bytes(1_200_000, 3));
    let last = std::time::SystemTime::now() - Duration::from_secs(60);
    std::fs::File::options()
        .write(true)
        .open(recent)
        .unwrap()
        .set_modified(last)
        .unwrap();
    w.s3.put(&format!("piges/RADIO/{}/07.mp3", w.day), bytes(300_000, 7));
    // L'inventaire met l'index a jour : l'objet 07 n'etait pas connu.
    w.archive.cycle(true, true).await;

    let target = format!("{S}/airchecks?from={}&to={}", w.day - Days::new(1), w.day);
    let days: Vec<AircheckDayDto> = w.julie().await.get(&target).await.dto();
    assert_eq!(days.len(), 1);
    let hours = &days[0].hours;
    let seen: Vec<_> = hours.iter().map(|h| (h.hour, h.is_complete, h.is_recording)).collect();
    // 07h : 300 Ko, meme seuil qu'un fichier local.
    assert_eq!(seen, [(3, true, false), (7, false, false), (21, true, false)]);
    let remote = &hours[2];
    assert_eq!(remote.size_bytes, SIZE as i64, "taille exacte : le cache du poste la compare");
    assert_eq!(remote.file_name, format!("RADIO_{}_21h.mp3", w.day));
    assert_eq!(remote.started_utc, Some(utc(w.day, 21, 0)));
    w.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_server_relays_the_stream_with_ranges_exactly_like_a_file() {
    let w = World::new().await;
    let (julie, url, expected) = (w.julie().await, w.url(21), bytes(SIZE, 21));
    let full = julie.get(&url).await;
    assert_eq!(
        full.status,
        200,
        "{}",
        String::from_utf8_lossy(&full.body[..full.body.len().min(200)])
    );
    assert_eq!(full.header("content-type"), Some("audio/mpeg"));
    let name = format!("RADIO_{}_21h.mp3", w.day);
    assert!(full.header("content-disposition").unwrap().contains(&name));
    assert_eq!(full.header("content-length"), Some(&*SIZE.to_string()));
    assert_eq!(full.header("accept-ranges"), Some("bytes"));
    assert!(full.body == expected);

    let range = async |range: &str| -> Answer { julie.with("Range", range).get(&url).await };
    let middle = range("bytes=1000-1999").await;
    assert_eq!(middle.header("content-range"), Some(&*format!("bytes 1000-1999/{SIZE}")));
    assert!(middle.status == 206 && middle.body == expected[1000..2000]);
    let open = range("bytes=1499000-").await;
    assert!(open.status == 206 && open.body == expected[1_499_000..]);
    let suffix = range("bytes=-500").await;
    assert!(suffix.status == 206 && suffix.body == expected[SIZE - 500..]);
    assert_eq!(range(&format!("bytes={}-", SIZE + 10)).await.status, 416);
    // La reprise d'un fichier partiel par le poste.
    let resumed = range("bytes=700000-").await;
    assert!(resumed.status == 206 && resumed.body == expected[700_000..]);

    let port = w.s3.port().to_string();
    for (name, value) in &full.headers {
        let hidden = [port.as_str(), BUCKET, "X-Amz"].iter().all(|word| !value.contains(word));
        assert!(hidden && !name.starts_with("x-amz"), "le bucket n'apparait pas : {name}: {value}");
    }
    w.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listening_from_s3_is_audited_once_and_keeps_the_role_check() {
    let w = World::new().await;
    let (julie, url) = (w.julie().await, w.url(21));
    assert_eq!(julie.get(&url).await.status, 200);
    assert_eq!(julie.with("Range", "bytes=1000-1999").get(&url).await.status, 206);
    let rows = audit(&w.bench.database.db, "airchecks.download").await;
    assert_eq!(rows.len(), 1, "une reprise n'est pas un nouveau telechargement");
    assert!(rows[0].details.as_deref().unwrap().contains(&format!("RADIO_{}_21h.mp3", w.day)));
    w.bench.login("visiteur").await.get(&url).await.refusal(403);
    w.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_down_answers_a_clear_error_and_a_gone_object_a_404() {
    let w = World::new().await;
    let (julie, url) = (w.julie().await, w.url(21));
    w.s3.state().down = true;
    let down = julie.get(&url).await.refusal(503);
    assert!(down.error.contains("injoignable"), "{}", down.error);
    let detail = down.detail.unwrap_or_default();
    for secret in [w.s3.endpoint().as_str(), BUCKET, ACCESS_KEY] {
        assert!(!detail.contains(secret), "{detail}");
    }
    w.s3.state().down = false;

    w.s3.state().objects.clear();
    assert_eq!(julie.get(&url).await.status, 404);
    assert_eq!(julie.get(&w.url(5)).await.status, 404, "heure inconnue partout");
    w.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_file_is_preferred_and_the_bucket_is_not_asked() {
    let w = World::new().await;
    let expected = bytes(SIZE, 21);
    w.write(21, &expected);
    let before = w.s3.requests().len();
    assert!(w.julie().await.get(&w.url(21)).await.body == expected);
    assert_eq!(w.s3.requests().len(), before);
    w.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_piges_page_of_the_administration_keeps_working_and_tells_the_state() {
    let w = World::new().await;
    let browser = Http::bare(&w.bench.api);
    let session = browser.web_login("admin", "motdepasse1").await.read("cookie:radio_admin");
    let page = browser.with("Cookie", &format!("radio_admin={session}"));
    let page = page.get("/admin/piges?station=RADIO").await;
    assert_eq!(page.status, 200);
    let text = String::from_utf8(page.content()).unwrap();
    for expected in ["Stockage S3", "ACTIF", "1 heure(s) sur S3"] {
        assert!(text.contains(expected), "{expected}");
    }
    for secret in [BUCKET, ACCESS_KEY, &w.s3.endpoint()] {
        assert!(!text.contains(secret), "{secret}");
    }
    w.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_hour_is_listed_incomplete_and_answers_empty() {
    let w = World::new().await;
    let path = w.write(2, b"");
    w.archive.cycle(true, false).await;
    assert!(!path.exists(), "une heure vide se copie et s'efface comme une autre");
    let copy = w.s3.object(&format!("piges/RADIO/{}/02.mp3", w.day)).unwrap();
    assert!(copy.data.is_empty());

    let answer = w.julie().await.get(&w.url(2)).await;
    assert_eq!((answer.status, answer.body.len()), (200, 0));
    assert!(!w.catalog.find(w.day, 2).unwrap().is_complete);
    w.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_export_says_how_the_upload_goes_with_nothing_sensitive() {
    let w = World::new().await;
    let text = w.metrics.get("/metrics").await.text();
    let families = prometheus::parse(&text).unwrap();
    let station = [("station", "RADIO")];
    for name in AIRCHECK_S3_FAMILIES {
        let family = families.0.get(name).unwrap_or_else(|| panic!("{name} absente"));
        for sample in &family.samples {
            let labels: Vec<_> = sample.labels.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
            assert_eq!(labels, station, "{name} : aucune etiquette sensible");
        }
    }
    for (name, expected) in [
        ("uploaded_files_total", 1.0),
        ("uploaded_bytes_total", SIZE as f64),
        ("late", 0.0),
        ("pending_files", 0.0),
        ("remote_files", 1.0),
    ] {
        let name = format!("radio_aircheck_s3_{name}");
        assert_eq!(families.value(&name, &station), Some(expected), "{name}");
    }
    for secret in [BUCKET, ACCESS_KEY, SECRET_KEY, &w.s3.endpoint(), "piges/"] {
        assert!(!text.contains(secret), "{secret}");
    }

    // Desactive : les series disparaissent, comme le stockage.
    w.configure(false).await;
    w.archive.refresh();
    w.archive.cycle(true, false).await;
    let text = w.metrics.get("/metrics").await.text();
    assert!(!text.contains("radio_aircheck_s3_late"));
    w.stop().await;
}

/// Une API sans le service (« --no-api » mis a part, seul « run » le cree) ne connait que les fichiers locaux.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_api_without_the_service_only_knows_local_files() {
    let setup = Setup::new().await;
    let root = setup.database.dir.join("piges");
    let catalog = AircheckCatalog::new(&root, "RADIO", PARIS, StreamCodec::Mp3, None);
    let bench = setup.start_with(|r| r.airchecks = Some(Arc::new(catalog))).await;
    let day = yesterday();
    let julie = bench.login("julie").await;
    let days: Vec<AircheckDayDto> = julie.get(&format!("{S}/airchecks?from={day}&to={day}")).await.dto();
    assert!(days.is_empty());
    assert_eq!(julie.get(&format!("{S}/airchecks/{day}/21")).await.status, 404);
    bench.stop().await;
}
