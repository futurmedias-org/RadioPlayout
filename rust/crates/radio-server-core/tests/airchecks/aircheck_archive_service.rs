//! Porte de `Airchecks/AircheckArchiveServiceTests.cs` : stockage S3 des piges (ADR-0057), contre le faux service en memoire. L'horloge est celle du
//! service, fixee sur 10h30 a Paris le 24/09/2026 ; les dates des fichiers sont posees en consequence.

use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{Days, NaiveDate, TimeDelta};
use radio_audio::{AudioFormat, TimeSpan};
use radio_contracts::{AudioLoggerStatusDto, DateTime, StreamCodec, TimeZone};
use radio_server_core::airchecks::{
    AircheckArchiveOptions, AircheckArchiveService, AircheckArchiveStatus, AircheckS3Input, AircheckS3SettingsStore, ArchiveStation,
    S3ObjectStore, known_hours,
};
use radio_server_core::security::ServerSecretBox;
use radio_server_data::{AircheckArchiveRow, DbError, params};
use radio_server_encoders::{AircheckCatalog, AudioLogger, AudioLoggerOptions, TonePcmSource};
use sha2::{Digest, Sha256};

use super::s3_golden::read_all;
use crate::common::fake_s3::{ACCESS_KEY, BUCKET, FakeS3, SECRET_KEY, hex};
use crate::common::http::eventually;
use crate::common::log::ThreadLines;
use crate::common::{Clock, TempDir, TestDatabase, ffmpeg, secret_box, sql, touch};

const PARIS: TimeZone = TimeZone::Europe__Paris;

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 9, 24).unwrap()
}

fn ago(days: u64) -> NaiveDate {
    today() - Days::new(days)
}

fn key(day: NaiveDate, hour: i32) -> String {
    format!("piges/RADIO/{day}/{hour:02}.mp3")
}

fn audio(bytes: usize, seed: i32) -> Vec<u8> {
    let mut state = seed as u32 | 1;
    let mut next = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state >> 24) as u8
    };
    (0..bytes).map(|_| next()).collect()
}

struct Rig {
    log: ThreadLines,
    root: TempDir,
    database: TestDatabase,
    s3: FakeS3,
    secrets: Arc<ServerSecretBox>,
    clock: Clock,
    current: Arc<Mutex<Option<PathBuf>>>,
    retention: Arc<AtomicI32>,
    incidents: Arc<Mutex<Vec<String>>>,
    catalog: Arc<AircheckCatalog>,
    service: Arc<AircheckArchiveService>,
}

impl Rig {
    async fn new() -> Self {
        let log = ThreadLines::start();
        let root = TempDir::new("s3");
        let database = TestDatabase::new().await;
        let current: Arc<Mutex<Option<PathBuf>>> = Arc::default();
        let seen = current.clone();
        let status = move || {
            Some(AudioLoggerStatusDto {
                is_recording: true,
                current_file: seen.lock().unwrap().as_ref().map(|p| p.to_str().unwrap().to_owned()),
                free_disk_bytes: 1 << 40,
                ..Default::default()
            })
        };
        let catalog = AircheckCatalog::new(root.path(), "RADIO", PARIS, StreamCodec::Mp3, Some(Arc::new(status)));
        let clock = Clock::at(DateTime::utc(2026, 9, 24, 8, 30, 0));
        let secrets = secret_box();
        let service = Arc::new(AircheckArchiveService::new(&database.db, Some(secrets.clone()), options(&clock)));
        let rig = Rig {
            log,
            s3: FakeS3::start().await,
            secrets,
            clock,
            current,
            retention: Arc::new(AtomicI32::new(30)),
            incidents: Arc::default(),
            catalog: Arc::new(catalog),
            service,
            database,
            root,
        };
        rig.attach(true);
        rig
    }

    fn attach(&self, with_logger: bool) {
        let (retention, incidents) = (self.retention.clone(), self.incidents.clone());
        self.service.attach(ArchiveStation {
            code: "RADIO".into(),
            catalog: self.catalog.clone(),
            retention_days: with_logger.then(|| Arc::new(move || retention.load(Ordering::SeqCst)) as _),
            incident: Some(Arc::new(move |m: &str| incidents.lock().unwrap().push(m.to_owned()))),
        });
        let service = self.service.clone();
        self.catalog
            .set_remote_hours(Some(Arc::new(move || service.visible_hours("RADIO"))));
    }

    /// Redemarrage du serveur : seul ce qui est en base ou sur le disque reste.
    async fn restart(&mut self, secrets: Arc<ServerSecretBox>, options: AircheckArchiveOptions, with_logger: bool) {
        self.service.dispose().await;
        self.service = Arc::new(AircheckArchiveService::new(&self.database.db, Some(secrets), options));
        self.attach(with_logger);
    }

    fn store(&self) -> AircheckS3SettingsStore {
        AircheckS3SettingsStore::new(&self.database.db, Some(self.secrets.clone()))
    }

    fn input(&self, keep_hours: i32) -> AircheckS3Input {
        AircheckS3Input {
            enabled: true,
            endpoint: Some(self.s3.endpoint()),
            region: Some("test-region-1".into()),
            bucket: Some(BUCKET.into()),
            prefix: Some("piges".into()),
            access_key: Some(ACCESS_KEY.into()),
            secret_key: Some(SECRET_KEY.into()),
            path_style: true,
            local_keep_hours: keep_hours,
            max_upload_mbps: 10_000,
        }
    }

    async fn configure(&self, keep_hours: i32) {
        self.save(self.input(keep_hours)).await;
    }

    async fn save(&self, input: AircheckS3Input) {
        self.store().save(&input).await.unwrap();
    }

    async fn cycle(&self) {
        self.service.cycle(true, false).await;
    }

    async fn purge(&self) {
        self.service.cycle(true, true).await;
    }

    /// Un fichier d'heure, ecrit deux heures avant l'horloge du test (ferme).
    fn write(&self, day: NaiveDate, hour: i32) -> PathBuf {
        self.write_at(day, hour, 300_000, self.clock.now() - TimeDelta::hours(2))
    }

    fn write_at(&self, day: NaiveDate, hour: i32, bytes: usize, written: DateTime) -> PathBuf {
        let path = self.catalog.path_for(day, hour);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, audio(bytes, 1 + hour)).unwrap();
        touch(&path, written);
        path
    }

    async fn row(&self, day: NaiveDate, hour: i32) -> Option<AircheckArchiveRow> {
        let mut db = self.database.db.context();
        let row = db
            .query::<AircheckArchiveRow>()
            .filter("`LocalDate` = ? AND `Hour` = ?", params![day, hour]);
        row.first().await.unwrap()
    }

    fn status(&self) -> AircheckArchiveStatus {
        self.service.status_of("RADIO").unwrap()
    }

    fn listed(&self, day: NaiveDate, hour: i32) -> bool {
        self.catalog.find(day, hour).is_some()
    }

    fn incidents(&self) -> Vec<String> {
        self.incidents.lock().unwrap().clone()
    }

    fn logged(&self, text: &str) -> usize {
        self.log.lines().iter().filter(|l| l.contains(text)).count()
    }

    fn keys(&self) -> Vec<String> {
        self.s3.state().objects.keys().cloned().collect()
    }

    fn data(&self, key: &str) -> Vec<u8> {
        self.s3.object(key).unwrap().data
    }

    fn put_paths(&self) -> Vec<String> {
        let mut requests = self.s3.requests();
        requests.retain(|r| r.method == "PUT");
        requests.into_iter().map(|r| r.path).collect()
    }
}

/// Seuil d'espace a 0 : ces tests ne dependent pas de la place libre de la machine qui les fait tourner ; le test du disque bas pose le sien.
fn options(clock: &Clock) -> AircheckArchiveOptions {
    AircheckArchiveOptions {
        utc_now: clock.reader(),
        backoff: vec![TimeDelta::minutes(1)],
        low_disk_bytes: 0,
        ..Default::default()
    }
}

// ------------------------------------------------------------------ envoi et verification

#[tokio::test]
async fn a_closed_hour_goes_to_the_expected_key_is_verified_and_stays_on_disk_during_the_keep_time() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    let path = rig.write(ago(1), 5);
    rig.cycle().await;

    let stored = rig.s3.object(&key(ago(1), 5)).unwrap();
    assert!(stored.data == std::fs::read(&path).unwrap());
    assert_eq!(stored.content_type.as_deref(), Some("audio/mpeg"));
    let row = rig.row(ago(1), 5).await.unwrap();
    assert_eq!(row.verified_at_utc.unwrap().naive(), rig.clock.now().naive());
    assert_eq!(row.size_bytes, 300_000);
    assert_eq!(row.sha256, Some(hex(&Sha256::digest(&stored.data))));
    assert_eq!(row.e_tag, Some(stored.etag));
    assert!(path.exists(), "la conservation locale n'est pas passee");

    let status = rig.status();
    assert_eq!((status.pending_files, status.uploaded_files, status.remote_hours), (0, 1, 1));
    assert_eq!(status.last_upload_file.as_deref(), Some("RADIO_2026-09-23_05h.mp3"));
    assert_eq!(status.last_error, None);
    assert_eq!(rig.logged("Information Piges S3 : 1 fichier(s) envoyé(s) et vérifié(s)"), 1);
}

#[tokio::test]
async fn the_sdk_sends_nothing_that_compatible_services_refuse() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    rig.write(ago(1), 5);
    rig.cycle().await;
    let requests = rig.s3.requests();
    let puts: Vec<_> = requests.iter().filter(|r| r.method == "PUT").collect();
    assert_eq!(puts.len(), 1);
    let headers = &puts[0].headers;
    assert!(headers.to_lowercase().contains("content-md5"));
    for absent in ["x-amz-trailer", "aws-chunked", "x-amz-sdk-checksum", "x-amz-checksum-"] {
        assert!(!headers.to_lowercase().contains(absent));
    }
    assert!(headers.contains(&format!("Credential={ACCESS_KEY}/")) && headers.contains("/test-region-1/s3/aws4_request"));
    assert_eq!(rig.s3.count("GET"), 0, "l'ETag est le MD5 attendu : pas de telechargement inutile");
}

#[tokio::test]
async fn a_large_file_goes_in_parts_and_the_composite_etag_proves_it_without_downloading() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    let size = S3ObjectStore::MULTIPART_THRESHOLD as usize + 3 * 1024 * 1024;
    let path = rig.write_at(ago(1), 6, size, rig.clock.now() - TimeDelta::hours(2));
    rig.cycle().await;
    let stored = rig.s3.object(&key(ago(1), 6)).unwrap();
    assert!(stored.data == std::fs::read(&path).unwrap());
    assert_eq!(
        stored.content_type.as_deref(),
        Some("application/xml"),
        "le faux service garde le dernier type recu"
    );
    assert!(stored.etag.ends_with("-5"), "67 Mo en parties de 16 Mo");
    assert_eq!(rig.s3.count("PUT"), 5);
    assert_eq!(rig.s3.count("GET"), 0);
    assert!(rig.row(ago(1), 6).await.unwrap().verified_at_utc.is_some());
    assert!(rig.s3.open_uploads().is_empty());
}

#[tokio::test]
async fn hours_go_oldest_first_with_existing_ones_on_activation() {
    let rig = Rig::new().await;
    rig.write(ago(2), 23);
    rig.write(ago(1), 1);
    rig.write(ago(1), 0);
    rig.configure(48).await;
    rig.cycle().await;
    let expected = [key(ago(2), 23), key(ago(1), 0), key(ago(1), 1)].map(|k| format!("{BUCKET}/{k}"));
    assert_eq!(rig.put_paths(), expected);
}

#[tokio::test]
async fn a_restart_does_not_send_again_and_a_copy_already_there_is_recognized_without_a_new_upload() {
    let mut rig = Rig::new().await;
    rig.configure(48).await;
    let path = rig.write(ago(1), 5);
    rig.cycle().await;
    let puts = rig.s3.count("PUT");

    // Redemarrage : l'index revient de la base, rien n'est relu ni renvoye.
    rig.restart(rig.secrets.clone(), options(&rig.clock), true).await;
    rig.cycle().await;
    assert_eq!(rig.s3.count("PUT"), puts);
    assert_eq!(rig.status().pending_files, 0);

    // Arret entre l'envoi et la note en base : la copie est dans le bucket, la base ne le sait pas.
    sql(&rig.database.db, "DELETE FROM `AircheckArchive`").await;
    rig.restart(rig.secrets.clone(), options(&rig.clock), true).await;
    rig.cycle().await;
    assert_eq!(rig.s3.count("PUT"), puts, "meme taille, meme empreinte : pas d'envoi");
    assert!(rig.row(ago(1), 5).await.unwrap().verified_at_utc.is_some());
    assert!(path.exists());
}

#[tokio::test]
async fn a_longer_copy_in_the_bucket_is_never_overwritten_by_a_shorter_local_file() {
    let rig = Rig::new().await;
    rig.configure(0).await;
    let path = rig.write_at(ago(1), 5, 100_000, rig.clock.now() - TimeDelta::hours(2));
    let longer = audio(500_000, 1);
    rig.s3.put(&key(ago(1), 5), longer.clone());
    rig.cycle().await;
    assert!(rig.data(&key(ago(1), 5)) == longer);
    assert!(path.exists(), "en cas de doute, on garde");
    assert_eq!(
        rig.status().last_error.unwrap(),
        "Le bucket garde une copie de RADIO_2026-09-23_05h.mp3 plus longue que le fichier local : rien n'est écrasé."
    );
}

#[tokio::test]
async fn the_upload_is_throttled() {
    let rig = Rig::new().await;
    // 8 Mb/s = 1 Mo/s.
    rig.save(AircheckS3Input {
        max_upload_mbps: 8,
        ..rig.input(48)
    })
    .await;
    rig.write_at(ago(1), 5, 1_500_000, rig.clock.now() - TimeDelta::hours(2));
    let watch = Instant::now();
    rig.cycle().await;
    assert!(rig.s3.has(&key(ago(1), 5)));
    assert!(watch.elapsed() > Duration::from_millis(1200), "1,5 Mo a 1 Mo/s");
}

#[tokio::test]
async fn an_existing_sqlite_database_gets_the_table_and_its_unique_index() {
    let rig = Rig::new().await;
    let db = &rig.database.db;
    sql(db, "DROP TABLE \"AircheckArchive\"").await;
    db.initialize_schema().await.unwrap();
    db.initialize_schema().await.unwrap(); // idempotent
    rig.configure(48).await;
    rig.write(ago(1), 5);
    rig.cycle().await;
    assert!(rig.row(ago(1), 5).await.unwrap().verified_at_utc.is_some());
    let mut again = AircheckArchiveRow {
        station_code: "RADIO".into(),
        local_date: ago(1),
        hour: 5,
        ..Default::default()
    };
    let refused = db.context().add(&mut again).await;
    assert!(
        matches!(refused, Err(DbError::Update(_))),
        "une ligne par station, journée et heure"
    );
}

// ------------------------------------------------------------------ panne et reprise

#[tokio::test]
async fn a_connection_cut_during_the_upload_leaves_the_local_file_and_the_next_attempt_succeeds() {
    let rig = Rig::new().await;
    rig.configure(0).await;
    let path = rig.write_at(ago(1), 5, 400_000, rig.clock.now() - TimeDelta::hours(2));
    rig.s3.state().drop_writes = u32::MAX; // le client refait un essai de lui-meme : toute ecriture est coupee
    rig.cycle().await;
    assert!(path.exists());
    assert!(rig.row(ago(1), 5).await.is_none(), "rien de verifie");
    assert!(rig.keys().is_empty());
    assert_eq!(rig.status().pending_files, 1);
    assert_eq!(rig.s3.count("PUT"), 2);

    rig.s3.state().drop_writes = 0;
    rig.cycle().await;
    assert!(rig.data(&key(ago(1), 5)) == audio(400_000, 1 + 5));
    assert!(rig.row(ago(1), 5).await.unwrap().verified_at_utc.is_some());
}

#[tokio::test]
async fn a_failed_part_aborts_the_upload_and_a_later_attempt_starts_over() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    let size = S3ObjectStore::MULTIPART_THRESHOLD as usize + 1024;
    let path = rig.write_at(ago(1), 6, size, rig.clock.now() - TimeDelta::hours(2));
    rig.s3.state().fail_next_part = Some(3);
    rig.cycle().await;
    assert!(path.exists());
    assert!(rig.row(ago(1), 6).await.is_none());
    assert!(rig.keys().is_empty());
    assert!(rig.s3.open_uploads().is_empty(), "une partie abandonnee se paye au stockage");
    assert!(rig.status().last_error.unwrap().contains("InvalidPart"));

    rig.clock.advance(TimeDelta::minutes(2));
    rig.cycle().await;
    assert_eq!(rig.data(&key(ago(1), 6)).len(), size);
}

#[tokio::test]
async fn a_service_down_stops_the_round_keeps_everything_and_comes_back_by_itself() {
    let rig = Rig::new().await;
    rig.configure(0).await;
    let paths = [rig.write(ago(1), 5), rig.write(ago(1), 6)];
    rig.s3.state().down = true;
    rig.cycle().await;
    rig.cycle().await;
    assert!(paths.iter().all(|p| p.exists()));
    let status = rig.status();
    assert_eq!(status.pending_files, 2);
    assert!(status.last_error.unwrap().contains("injoignable"));
    assert!(status.retry_at_utc.is_some());
    assert!(status.failures > 0);

    rig.s3.state().down = false;
    rig.cycle().await;
    assert_eq!(rig.keys().len(), 2);
    assert_eq!((rig.status().last_error, rig.status().retry_at_utc), (None, None));
}

#[tokio::test]
async fn a_service_that_hangs_only_delays_the_background_task() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    rig.write(ago(1), 5);
    rig.s3.state().hang = true;
    let mut cycle = Box::pin(rig.service.cycle(true, false));
    assert!(tokio::time::timeout(Duration::from_millis(300), &mut cycle).await.is_err());
    // Rien de ce que l'antenne lit n'attend : la liste et l'etat repondent pendant que l'appel est suspendu.
    let watch = Instant::now();
    assert_eq!(rig.catalog.list(ago(2), today()).unwrap().len(), 1);
    assert_eq!(rig.status().pending_files, 1);
    assert!(watch.elapsed() < Duration::from_millis(200));
    // L'arret interrompt l'appel suspendu.
    let watch = Instant::now();
    tokio::join!(rig.service.dispose(), cycle);
    assert!(watch.elapsed() < Duration::from_secs(1));
}

// ------------------------------------------------------------------ empreinte

#[tokio::test]
async fn a_wrong_fingerprint_keeps_the_local_file_and_records_nothing() {
    let rig = Rig::new().await;
    rig.configure(0).await;
    let path = rig.write(ago(1), 5);
    rig.s3.state().corrupt_on_write = true;
    rig.cycle().await;
    assert!(path.exists());
    assert!(rig.row(ago(1), 5).await.is_none());
    assert!(rig.status().last_error.unwrap().contains("empreinte"));

    // Un tour plus tard : l'erreur ne repart pas au journal, et un service reparti refait une copie juste.
    rig.clock.advance(TimeDelta::minutes(2));
    rig.cycle().await;
    assert_eq!(rig.logged("empreinte"), 1, "une ligne par cause");
    rig.s3.state().corrupt_on_write = false;
    rig.clock.advance(TimeDelta::minutes(2));
    rig.cycle().await;
    assert!(rig.data(&key(ago(1), 5)) == audio(300_000, 1 + 5));
    assert!(!path.exists(), "copie enfin verifiee, conservation a 0");
}

#[tokio::test]
async fn an_etag_that_is_not_a_fingerprint_is_settled_by_reading_the_object_back() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    let path = rig.write(ago(1), 5);
    rig.s3.state().opaque_etag = true;
    rig.cycle().await;
    assert!(rig.s3.count("GET") > 0, "l'ETag ne prouve rien : on relit");
    assert!(rig.row(ago(1), 5).await.unwrap().verified_at_utc.is_some());
    assert!(path.exists());
}

#[tokio::test]
async fn a_copy_replaced_in_the_bucket_after_verification_is_not_trusted_for_deletion() {
    let rig = Rig::new().await;
    rig.configure(1).await;
    let path = rig.write(ago(1), 5);
    rig.cycle().await;
    let key = key(ago(1), 5);
    rig.s3.put(&key, audio(300_000, 99));
    rig.clock.advance(TimeDelta::hours(2));
    rig.cycle().await;
    assert!(path.exists(), "l'objet n'est plus celui qu'on a verifie");

    // Le tour suivant renvoie le fichier : meme taille mais autre empreinte, la copie est refaite.
    rig.cycle().await;
    assert!(rig.data(&key) == std::fs::read(&path).unwrap());
}

#[tokio::test]
async fn an_object_gone_from_the_bucket_before_the_deletion_sends_the_file_again() {
    let rig = Rig::new().await;
    rig.configure(1).await;
    let path = rig.write(ago(1), 5);
    rig.cycle().await;
    rig.s3.state().objects.clear();
    rig.clock.advance(TimeDelta::hours(2));
    rig.cycle().await;
    assert!(path.exists());
    rig.cycle().await;
    assert!(rig.s3.has(&key(ago(1), 5)));
}

// ------------------------------------------------------------------ heure en cours

#[tokio::test]
async fn the_file_being_written_is_never_touched_even_if_it_looks_old() {
    let rig = Rig::new().await;
    rig.configure(0).await;
    let path = rig.write_at(ago(1), 5, 300_000, rig.clock.now() - TimeDelta::days(1));
    *rig.current.lock().unwrap() = Some(path.clone());
    rig.purge().await;
    assert!(rig.keys().is_empty());
    assert!(path.exists());
    assert_eq!(rig.status().pending_files, 0, "il n'attend pas : il s'ecrit");

    *rig.current.lock().unwrap() = None;
    rig.cycle().await;
    assert!(rig.s3.has(&key(ago(1), 5)));
}

#[tokio::test]
async fn the_file_of_the_current_local_hour_is_never_taken_without_a_logger_status_either() {
    let rig = Rig::new().await;
    rig.configure(0).await;
    let current = rig.write(today(), 10); // 10h30 a Paris
    let previous = rig.write(today(), 9);
    rig.cycle().await;
    assert!(current.exists());
    assert_eq!(rig.keys(), [key(today(), 9)]);
    assert!(!previous.exists());
}

#[tokio::test]
async fn a_file_that_just_moved_waits() {
    let rig = Rig::new().await;
    rig.configure(0).await;
    let path = rig.write_at(today(), 9, 300_000, rig.clock.now() - TimeDelta::seconds(5));
    rig.cycle().await;
    assert!(rig.keys().is_empty());
    assert!(path.exists());
}

#[tokio::test]
async fn a_file_that_grew_after_verification_goes_again_and_is_not_deleted() {
    let rig = Rig::new().await;
    rig.configure(1).await;
    let path = rig.write(ago(1), 5);
    rig.cycle().await;
    // Le logger a rouvert le fichier (redemarrage dans la meme heure, horloge corrigee) : il a grandi.
    rig.write_at(ago(1), 5, 350_000, rig.clock.now() - TimeDelta::hours(1));
    rig.clock.advance(TimeDelta::hours(2));
    rig.cycle().await;
    assert!(path.exists());
    assert_eq!(rig.data(&key(ago(1), 5)).len(), 350_000);
}

// ------------------------------------------------------------------ conservation locale

#[tokio::test]
async fn the_local_file_goes_only_when_the_keep_time_has_passed_after_verification() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    let path = rig.write(ago(1), 5);
    rig.cycle().await;
    assert!(path.exists());

    rig.clock.advance(TimeDelta::hours(47));
    rig.cycle().await;
    assert!(path.exists(), "47 h sur 48");

    rig.clock.advance(TimeDelta::minutes(61));
    rig.cycle().await;
    assert!(!path.exists(), "48 h passees, copie retrouvee telle quelle");
    assert!(!path.parent().unwrap().exists(), "journee passee vide : le dossier part aussi");
    let row = rig.row(ago(1), 5).await.unwrap();
    assert_eq!(row.local_deleted_at_utc.unwrap().naive(), rig.clock.now().naive());

    let hour = rig.catalog.find(ago(1), 5).expect("elle reste listee, sur S3");
    assert_eq!(hour.size_bytes, 300_000);
}

#[tokio::test]
async fn a_service_unreachable_at_deletion_time_keeps_the_file() {
    let rig = Rig::new().await;
    rig.configure(1).await;
    let path = rig.write(ago(1), 5);
    rig.cycle().await;
    rig.clock.advance(TimeDelta::hours(2));
    rig.s3.state().down = true;
    rig.cycle().await;
    assert!(path.exists());
    rig.s3.state().down = false;
    rig.cycle().await;
    assert!(!path.exists());
}

#[tokio::test]
async fn today_folder_stays_even_if_empty() {
    let rig = Rig::new().await;
    rig.configure(0).await;
    let path = rig.write(today(), 9);
    rig.cycle().await;
    assert!(!path.exists());
    assert!(path.parent().unwrap().exists(), "le logger y ecrit l'heure suivante");
}

// ------------------------------------------------------------------ purge distante

#[tokio::test]
async fn the_remote_purge_applies_the_retention_and_stays_inside_the_recognized_keys() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    rig.s3.state().list_page_size = 2;
    let limit = ago(30);
    let past = ago(31);
    let expired = [key(past, 4), key(ago(70), 23)];
    let young = [key(limit, 0), key(ago(1), 5)];
    let untouched = [
        format!("piges/RADIO/{past}/05.mp3.bak"),
        format!("piges/RADIO/{past}/5.mp3"),
        format!("piges/RADIO/{past}/24.mp3"),
        format!("piges/RADIO/{past}/sous/05.mp3"),
        "piges/RADIO/notes.txt".into(),
        "piges/RADIO/2026-13-01/05.mp3".into(),
        format!("piges/RADIO/{past}/05.wav"),
        format!("piges/RADIOTROIS/{past}/05.mp3"),
        format!("piges/AUTRE/{past}/05.mp3"),
        format!("ailleurs/RADIO/{past}/05.mp3"),
        format!("RADIO/{past}/05.mp3"),
        "piges/.radio-test/essai.txt".into(),
    ];
    for k in expired.iter().chain(&young).chain(&untouched) {
        rig.s3.put(k, audio(1000, 1));
    }
    rig.purge().await;
    let keys = rig.keys();
    assert!(expired.iter().all(|k| !keys.contains(k)), "plus vieux que la retention");
    assert!(
        young.iter().all(|k| keys.contains(k)),
        "jamais plus jeune que la retention : meme regle que la purge locale"
    );
    assert!(
        untouched.iter().all(|k| keys.contains(k)),
        "forme non reconnue, autre station ou hors du prefixe : on n'y touche pas"
    );
    assert_eq!(rig.s3.count("DELETE"), 2);
}

#[tokio::test]
async fn the_remote_purge_reads_the_current_retention() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    rig.s3.put(&key(ago(20), 1), audio(1000, 1));
    rig.purge().await;
    assert_eq!(rig.keys().len(), 1);
    rig.retention.store(10, Ordering::SeqCst);
    rig.purge().await;
    assert!(rig.keys().is_empty());
    assert!(rig.row(ago(20), 1).await.is_none(), "son heure disparait de l'index");
}

#[tokio::test]
async fn a_purge_that_fails_does_no_harm_and_says_it_once() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    rig.s3.put(&key(ago(40), 1), audio(1000, 1));
    rig.s3.put(&key(ago(1), 1), audio(1000, 1));
    rig.s3.state().refuse.insert("DELETE", (403, "AccessDenied"));
    rig.purge().await;
    rig.purge().await;
    assert_eq!(rig.keys().len(), 2);
    assert_eq!(rig.logged("purge du bucket impossible"), 1, "une ligne par cause");
    assert!(rig.status().last_error.unwrap().contains("effacer"));

    rig.s3.state().refuse.clear();
    rig.s3.state().refuse.insert("LIST", (500, "InternalError"));
    rig.purge().await;
    assert_eq!(rig.keys().len(), 2, "inventaire impossible : rien de plus n'est efface");
    assert!(rig.service.visible_hours("RADIO").is_some());
}

#[tokio::test]
async fn stale_multipart_uploads_under_the_prefix_are_returned_and_recent_ones_stay() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    let old = rig.clock.now() - TimeDelta::days(2);
    rig.s3.abandon_upload(&key(ago(1), 1), old);
    rig.s3.abandon_upload(&key(today(), 9), DateTime::utc_now() + TimeDelta::days(365));
    rig.s3.abandon_upload("ailleurs/RADIO/2026-01-01/01.mp3", old);
    rig.purge().await;
    let mut left = rig.s3.open_uploads();
    left.sort();
    assert_eq!(left, ["ailleurs/RADIO/2026-01-01/01.mp3".to_owned(), key(today(), 9)]);
}

#[tokio::test]
async fn the_inventory_finds_hours_the_database_forgot_and_flags_those_gone_from_the_bucket() {
    let rig = Rig::new().await;
    rig.configure(0).await;
    rig.s3.put(&key(ago(3), 7), audio(2_000_000, 1));
    let path = rig.write(ago(1), 5);
    rig.cycle().await;
    assert!(!path.exists());
    rig.purge().await;

    let found = rig.catalog.find(ago(3), 7).unwrap();
    assert!(found.is_complete, "taille plausible, venue de l'inventaire");
    let row = rig.row(ago(3), 7).await.unwrap();
    assert_eq!(row.verified_at_utc, None, "vu dans le bucket, jamais compare");
    let days = rig.catalog.list(ago(5), today()).unwrap();
    assert_eq!(days.iter().map(|d| d.hours.len()).sum::<usize>(), 2);

    rig.s3.state().objects.remove(&key(ago(1), 5));
    rig.clock.advance(TimeDelta::minutes(5));
    rig.purge().await;
    assert!(!rig.listed(ago(1), 5), "plus dans le bucket : l'heure n'est plus proposee");
    assert!(rig.row(ago(1), 5).await.unwrap().missing_since_utc.is_some());
    assert_eq!(rig.status().missing_hours, 1);
    let incidents = rig.incidents();
    assert_eq!(incidents.iter().filter(|i| i.contains("ne sont plus dans le bucket")).count(), 1);

    // Un objet qui revient (bucket corrige) est de nouveau propose.
    rig.s3.put(&key(ago(1), 5), audio(300_000, 1));
    rig.clock.advance(TimeDelta::minutes(5));
    rig.purge().await;
    assert!(rig.listed(ago(1), 5));
    assert_eq!(rig.status().missing_hours, 0);
}

// ------------------------------------------------------------------ a chaud, desactivation, retrait

#[tokio::test]
async fn settings_apply_without_a_restart_and_a_new_bucket_prefix_is_followed() {
    let rig = Rig::new().await;
    let prefixed = |prefix: &str| AircheckS3Input {
        prefix: Some(prefix.into()),
        ..rig.input(48)
    };
    rig.write(ago(1), 5);
    rig.cycle().await;
    assert!(rig.s3.requests().is_empty(), "aucun reglage : le service ne parle a personne");

    rig.save(prefixed("premier")).await;
    rig.service.refresh();
    rig.cycle().await;
    assert_eq!(rig.keys().len(), 1);
    assert!(rig.keys()[0].starts_with("premier/"));

    rig.save(prefixed("second")).await;
    rig.service.refresh();
    rig.clock.advance(TimeDelta::minutes(1));
    rig.purge().await;
    let row = rig.row(ago(1), 5).await.unwrap();
    assert!(row.missing_since_utc.is_some(), "rien sous le nouveau prefixe");
    rig.cycle().await;
    let moved = key(ago(1), 5).replace("piges/", "second/");
    assert!(
        rig.s3.has(&moved),
        "le fichier est encore la : il repart vers le nouvel emplacement"
    );
}

fn fast() -> AircheckArchiveOptions {
    AircheckArchiveOptions {
        reload_every: TimeDelta::milliseconds(100),
        scan_every: TimeDelta::milliseconds(100),
        scan_delay: TimeDelta::zero(),
        quiet_after_write: TimeDelta::zero(),
        first_purge_delay: TimeDelta::hours(1),
        ..Default::default()
    }
}

#[tokio::test]
async fn the_background_loop_picks_up_a_change_on_its_own() {
    let mut rig = Rig::new().await;
    rig.retention.store(3650, Ordering::SeqCst);
    rig.restart(rig.secrets.clone(), fast(), true).await;
    rig.service.start();
    let day = DateTime::utc_now().date() - Days::new(3);
    let written = DateTime::utc_now() - TimeDelta::hours(1);
    rig.write_at(day, 5, 300_000, written);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(rig.keys().is_empty(), "pas encore de reglage");
    rig.configure(48).await;
    rig.service.refresh();
    eventually("envoi", || rig.s3.has(&key(day, 5))).await;
    eventually("note", || rig.status().uploaded_files == 1).await;

    // Desactive puis nouveau fichier : plus rien ne part, sans redemarrage.
    rig.save(AircheckS3Input {
        enabled: false,
        ..rig.input(48)
    })
    .await;
    rig.service.refresh();
    eventually("arret", || !rig.status().active).await;
    rig.write_at(day, 6, 300_000, written);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(rig.keys().len(), 1);
    rig.service.dispose().await;
}

#[tokio::test]
async fn disabling_deletes_nothing_stops_everything_and_keeps_reading() {
    let rig = Rig::new().await;
    rig.configure(0).await;
    let gone = rig.write(ago(1), 5);
    let content = std::fs::read(&gone).unwrap();
    rig.cycle().await;
    assert!(!gone.exists());
    rig.s3.put(&key(ago(40), 1), audio(1000, 1));
    let kept = rig.write(ago(1), 6);

    rig.save(AircheckS3Input {
        enabled: false,
        ..rig.input(0)
    })
    .await;
    rig.service.refresh();
    let before = rig.s3.requests().len();
    rig.purge().await;
    assert_eq!(rig.s3.requests().len(), before, "plus aucune requete");
    assert!(kept.exists());
    assert!(
        rig.s3.has(&key(ago(40), 1)),
        "desactiver n'efface rien, meme ce qui depasse la retention"
    );
    assert!(!rig.status().active);

    assert!(
        rig.listed(ago(1), 5),
        "deja envoyee : reste listee tant que le bucket est configure"
    );
    let remote = rig.service.open_remote("RADIO", ago(1), 5).await.unwrap().unwrap();
    assert_eq!(remote.size_bytes, 300_000);
    assert_eq!(remote.last_write_utc, Some(rig.clock.now() - TimeDelta::hours(2)));
    assert!(read_all(remote.read_from(0).await.unwrap()).await == content);
    assert!(read_all(remote.read_from(299_000).await.unwrap()).await == content[299_000..]);
    assert!(read_all(remote.read_from(300_000).await.unwrap()).await.is_empty());
    assert!(rig.service.open_remote("RADIO", ago(1), 9).await.unwrap().is_none());
}

#[tokio::test]
async fn removing_the_configuration_hides_the_hours_but_forgets_nothing() {
    let rig = Rig::new().await;
    rig.configure(0).await;
    rig.write(ago(1), 5);
    rig.cycle().await;
    assert!(rig.listed(ago(1), 5));

    assert!(rig.store().remove().await.unwrap());
    rig.service.refresh();
    rig.purge().await;
    assert!(!rig.listed(ago(1), 5), "plus de bucket configure");
    assert!(rig.service.open_remote("RADIO", ago(1), 5).await.unwrap().is_none());
    assert!(rig.s3.has(&key(ago(1), 5)));
    let known = known_hours(&rig.database.db).await.unwrap();
    assert_eq!(known, (1, 300_000), "la page peut dire ce qui reste la-bas");

    rig.configure(0).await;
    rig.service.refresh();
    rig.cycle().await;
    assert!(rig.listed(ago(1), 5), "reconfigure : elle revient");
}

#[tokio::test]
async fn a_station_without_logger_can_read_but_never_sends_nor_deletes() {
    let mut rig = Rig::new().await;
    rig.configure(0).await;
    rig.write(ago(1), 5);
    rig.cycle().await;
    let kept = rig.write(ago(1), 6);
    rig.restart(rig.secrets.clone(), options(&rig.clock), false).await;
    rig.purge().await;
    assert!(kept.exists());
    assert_eq!(rig.keys().len(), 1);
    assert!(rig.put_paths().iter().all(|p| !p.ends_with("06.mp3")));
    assert!(rig.listed(ago(1), 5), "les piges envoyees restent lisibles");
}

// ------------------------------------------------------------------ une panne se voit

#[tokio::test]
async fn a_significant_delay_makes_one_incident_one_log_line_per_cause_and_recovery_is_announced() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    rig.write_at(ago(1), 5, 300_000, rig.clock.now() - TimeDelta::minutes(10));
    rig.s3.state().refuse.insert("PUT", (403, "AccessDenied"));
    rig.s3.state().refuse.insert("HEAD", (403, ""));
    rig.cycle().await;
    assert!(!rig.status().late, "10 minutes : pas encore significatif");
    assert!(rig.incidents().is_empty());

    for _ in 0..5 {
        rig.clock.advance(TimeDelta::minutes(30));
        rig.cycle().await;
    }
    let status = rig.status();
    assert!(status.late);
    let problem = status.problem.unwrap();
    assert!(problem.starts_with("1 fichier(s) de piges en attente d'envoi sur S3, depuis 2 h 40 min : Accès refusé"));
    assert_eq!(rig.incidents(), [format!("Piges : envoi S3 en retard. {problem}")]);
    assert_eq!(rig.logged("envoi en attente"), 1, "une ligne par cause, pas une par essai");
    assert_eq!(rig.logged("Warning RADIO : Piges : envoi S3 en retard"), 1);

    rig.s3.state().refuse.clear();
    rig.clock.advance(TimeDelta::minutes(30));
    rig.cycle().await;
    assert!(!rig.status().late);
    assert_eq!(rig.status().problem, None);
    assert_eq!(rig.incidents().len(), 2);
    assert_eq!(rig.incidents()[1], "Piges : envoi S3 rétabli.");
    assert_eq!(rig.logged("Information Piges S3 : envoi rétabli"), 1);
}

#[tokio::test]
async fn a_big_backlog_that_moves_is_not_a_failure() {
    let rig = Rig::new().await;
    rig.write_at(ago(20), 1, 300_000, rig.clock.now() - TimeDelta::days(20));
    rig.write_at(ago(19), 1, 300_000, rig.clock.now() - TimeDelta::days(19));
    rig.configure(48).await;
    rig.cycle().await;
    assert!(!rig.status().late);
    assert!(rig.incidents().is_empty());
}

#[tokio::test]
async fn one_file_that_keeps_failing_is_seen_even_when_the_others_go() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    rig.write(ago(1), 5);
    rig.s3.put(&key(ago(1), 5), audio(900_000, 1)); // plus longue que le fichier local : jamais ecrasee
    for hour in 1..=6 {
        rig.write_at(today(), hour, 300_000, rig.clock.now() - TimeDelta::minutes(40));
        rig.clock.advance(TimeDelta::minutes(30));
        rig.cycle().await;
    }
    assert!(rig.status().late);
    assert!(rig.status().uploaded_files > 0);
}

#[tokio::test]
async fn disk_running_low_with_files_waiting_is_said_once() {
    let mut rig = Rig::new().await;
    rig.configure(48).await;
    let low = AircheckArchiveOptions {
        low_disk_bytes: i64::MAX,
        ..options(&rig.clock)
    };
    rig.restart(rig.secrets.clone(), low, true).await;
    rig.write(ago(1), 5);
    rig.s3.state().down = true;
    rig.cycle().await;
    rig.cycle().await;
    assert!(rig.status().low_disk);
    assert_eq!(rig.incidents().iter().filter(|i| i.contains("Go libres")).count(), 1);
}

#[tokio::test]
async fn without_a_readable_secret_nothing_leaves_and_the_page_will_say_why() {
    let mut rig = Rig::new().await;
    rig.configure(0).await;
    let path = rig.write(ago(1), 5);
    rig.restart(secret_box(), options(&rig.clock), true).await;
    rig.cycle().await;
    assert!(rig.s3.requests().is_empty());
    assert!(path.exists());
    let status = rig.status();
    assert!(status.last_error.unwrap().contains("ne se déchiffre pas"));
    assert_eq!(status.pending_files, 1);
    let refused = rig.service.open_remote("RADIO", ago(1), 5).await.err().unwrap();
    assert!(refused.message.contains("ne se déchiffre pas"));
}

#[tokio::test]
async fn the_secret_never_reaches_the_log_the_status_or_the_requests() {
    let rig = Rig::new().await;
    rig.configure(0).await;
    rig.write(ago(1), 5);
    rig.s3.state().refuse.insert("PUT", (403, "SignatureDoesNotMatch"));
    rig.cycle().await;
    rig.s3.state().refuse.clear();
    rig.s3.state().down = true;
    rig.clock.advance(TimeDelta::minutes(5));
    rig.cycle().await;
    rig.s3.state().down = false;
    rig.clock.advance(TimeDelta::minutes(5));
    rig.purge().await;

    let log = rig.log.joined();
    assert!(log.contains("Signature refusée") && !log.contains(SECRET_KEY));
    assert!(
        !log.contains("message du service"),
        "le texte de la reponse du service ne sort pas d'ici"
    );
    assert!(rig.s3.requests().iter().all(|r| !r.headers.contains(SECRET_KEY)));
    assert!(!format!("{:?}", rig.status()).contains(SECRET_KEY));
    let stored = radio_server_data::ServerSettingsStore::new(&rig.database.db);
    let stored = stored.get(AircheckS3SettingsStore::SETTING_KEY).await.unwrap().unwrap();
    assert!(!stored.contains(SECRET_KEY), "chiffree au repos");
}

/// Corrige : le dossier illisible d'une station faisait echouer tout le tour, et plus aucune station n'envoyait.
#[cfg(unix)]
#[tokio::test]
async fn an_unreadable_folder_does_not_hold_the_other_stations_back() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    let broken = TempDir::new("s3-ferme");
    let catalog = AircheckCatalog::new(broken.path(), "FERME", PARIS, StreamCodec::Mp3, None);
    let folder = broken.join("FERME/2026-09-20");
    std::fs::create_dir_all(&folder).unwrap();
    let rights = |mode| std::fs::set_permissions(&folder, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    rights(0);
    if catalog.local_hours().is_ok() {
        eprintln!("test ignore : ce compte lit tous les dossiers");
        return;
    }
    rig.service.detach("RADIO");
    rig.service.attach(ArchiveStation {
        code: "FERME".into(),
        catalog: Arc::new(catalog),
        retention_days: Some(Arc::new(|| 30)),
        incident: None,
    });
    rig.attach(true);
    rig.write(ago(1), 5);
    rig.cycle().await;
    assert!(rig.s3.has(&key(ago(1), 5)));
    rig.cycle().await;
    assert_eq!(rig.logged("Piges S3 : tour en échec ("), 1);
    rights(0o755);
}

/// Corrige : des reglages illisibles juste apres un changement laissaient tous les transferts suivants annules.
#[tokio::test]
async fn settings_unreadable_for_a_moment_do_not_stop_the_transfers_for_good() {
    let rig = Rig::new().await;
    rig.configure(48).await;
    rig.cycle().await;
    rig.write(ago(1), 5);
    let db = &rig.database.db;
    sql(db, "ALTER TABLE `ServerSettings` RENAME TO `Ailleurs`").await;
    rig.service.refresh();
    rig.cycle().await;
    sql(db, "ALTER TABLE `Ailleurs` RENAME TO `ServerSettings`").await;
    rig.cycle().await;
    assert!(rig.s3.has(&key(ago(1), 5)));
}

/// Le logger n'a aucun lien avec ce service : un vrai logger (FFmpeg, pompe, rotation) continue pendant que le service s'acharne sur un S3 muet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dead_service_does_not_disturb_a_real_logger() {
    let Some(ffmpeg) = ffmpeg() else { return };
    let rig = Rig::new().await;
    let logger = AudioLogger::new(
        AudioLoggerOptions {
            min_free_bytes: 0,
            rotation: TimeSpan::from_secs(1),
            time_zone: PARIS,
            stall_timeout: TimeSpan::from_secs(1),
            ..AudioLoggerOptions::new(rig.root.path(), "RADIO")
        },
        ffmpeg.to_str().unwrap(),
        Arc::new(TonePcmSource::new(AudioFormat::new(48_000, 2))),
    )
    .unwrap();
    let running = AircheckArchiveService::new(&rig.database.db, Some(rig.secrets.clone()), fast());
    running.attach(ArchiveStation {
        code: "RADIO".into(),
        catalog: rig.catalog.clone(),
        retention_days: Some(Arc::new(|| 30)),
        incident: None,
    });
    let day = DateTime::utc_now().date() - Days::new(3);
    rig.write_at(day, 5, 300_000, DateTime::utc_now() - TimeDelta::hours(1));
    rig.configure(48).await;
    rig.s3.state().hang = true;
    logger.start().unwrap();
    running.start();
    tokio::time::sleep(Duration::from_millis(3500)).await;
    assert_eq!(logger.restarts(), 0, "le chien de garde du logger n'a rien vu");
    assert_eq!(logger.stalled_seconds(), None);
    let status = logger.status();
    assert!(status.is_recording && status.bytes_written > 0);
    let files = rig.catalog.local_hours().unwrap().len();
    assert!(files >= 1, "le logger ecrit pendant que l'envoi attend");
    running.dispose().await;
    logger.dispose().await;
}
