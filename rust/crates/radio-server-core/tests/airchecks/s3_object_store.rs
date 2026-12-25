//! Porte de `Airchecks/S3ObjectStoreTests.cs` : client S3 et reglages (ADR-0057).

use std::time::Duration;

use chrono::NaiveDate;
use radio_contracts::DateTime;
use radio_server_core::CoreError;
use radio_server_core::airchecks::{
    AircheckS3Input, AircheckS3Loaded, AircheckS3Settings, AircheckS3SettingsStore, AircheckStoreFailure, LocalFingerprint, S3ObjectStore,
    UploadLimiter,
};
use radio_server_core::security::{KEY_FILE_NAME, ServerSecretBox};
use radio_server_data::{ServerSettingRow, params};
use reqwest::Client;
use sha2::{Digest, Sha256};

use super::s3_golden::read_all;
use crate::common::fake_s3::{BUCKET, FakeS3, StoredObject, hex, md5_hex};
use crate::common::http::eventually;
use crate::common::{TempDir, TestDatabase, secret_box};

fn noise(size: usize) -> Vec<u8> {
    let mut state = size as u64 | 1;
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) as u8
    };
    (0..size).map(|_| next()).collect()
}

fn store(settings: &AircheckS3Settings) -> S3ObjectStore {
    S3ObjectStore::new(settings, None).unwrap()
}

// ------------------------------------------------------------------ style d'adresse

#[tokio::test]
async fn virtual_host_style_puts_the_bucket_in_the_host_and_path_style_in_the_path() {
    let s3 = FakeS3::start().await;
    s3.state().virtual_host = Some("s3.service.test");
    let settings = AircheckS3Settings {
        endpoint: "http://s3.service.test".into(),
        path_style: false,
        ..s3.settings()
    };
    let http = Client::builder()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .resolve(&format!("{BUCKET}.s3.service.test"), ([127, 0, 0, 1], s3.port()).into())
        .build()
        .unwrap();
    let result = S3ObjectStore::test(&settings, Some(http)).await;
    assert!(result.success, "{}", result.summary());
    let put = s3.requests().into_iter().find(|r| r.method == "PUT").unwrap();
    assert!(put.path.starts_with("piges/.radio-test/"), "le bucket n'est pas dans le chemin");
    assert!(put.headers.to_lowercase().contains(&format!("host: {BUCKET}.s3.service.test")));

    s3.state().virtual_host = None;
    let path = S3ObjectStore::test(&s3.settings(), None).await;
    assert!(path.success, "{}", path.summary());
    let put = s3.requests().into_iter().rfind(|r| r.method == "PUT").unwrap();
    assert!(put.path.starts_with(&format!("{BUCKET}/piges/.radio-test/")));
    // Vrai aussi quand une autre crate du programme active la decompression de reqwest.
    assert!(!put.headers.to_lowercase().contains("accept-encoding"));
}

#[tokio::test]
async fn over_https_the_wire_format_stays_plain_whole_files_and_parts_alike() {
    let s3 = FakeS3::start_tls().await;
    // Le service presente un certificat de test : on l'accepte ici seulement, comme un service au certificat reconnu.
    let http = Client::builder()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .danger_accept_invalid_certs(true)
        .build()
        .unwrap();
    assert!(S3ObjectStore::test(&s3.settings(), Some(http.clone())).await.success);
    let dir = TempDir::new("s3-tls");
    let store = S3ObjectStore::new(&s3.settings(), Some(http)).unwrap();
    for size in [200_000, S3ObjectStore::MULTIPART_THRESHOLD as usize + 1000] {
        let data = noise(size);
        let path = dir.write(&format!("{size}.mp3"), &data);
        let fingerprint = LocalFingerprint::compute(&path, S3ObjectStore::PART_SIZE as u64).await.unwrap();
        let key = format!("piges/RADIO/2026-09-23/{size}.mp3");
        store.upload(&key, &path, &fingerprint, "audio/mpeg", None).await.unwrap();
        assert!(s3.object(&key).unwrap().data == data);
        let head = store.head(&key).await.unwrap().unwrap();
        assert!(
            fingerprint.etag_proves(&head.etag),
            "MD5, ou ETag composite des parties : calculés comme le service"
        );
    }
    let mut writes = s3.requests();
    writes.retain(|r| r.method == "PUT" && !r.path.contains(".radio-test"));
    assert!(writes.len() > 2, "un envoi entier, puis des parties");
    for write in writes {
        let headers = write.headers.to_lowercase();
        assert!(
            headers.contains("unsigned-payload"),
            "sur https, pas de double lecture du fichier pour signer"
        );
        assert!(headers.contains("content-md5"));
        for absent in ["aws-chunked", "x-amz-trailer", "x-amz-checksum-", "x-amz-sdk-checksum"] {
            assert!(!headers.contains(absent));
        }
    }
}

#[tokio::test]
async fn a_certificate_the_server_does_not_trust_is_said_as_such() {
    let s3 = FakeS3::start_tls().await;
    let result = S3ObjectStore::test(&s3.settings(), None).await;
    assert!(!result.success);
    assert!(result.summary().contains("Certificat TLS"));
    assert!(s3.state().objects.is_empty());
}

#[tokio::test]
async fn a_read_back_does_not_trip_on_an_etag_that_is_not_a_fingerprint() {
    let s3 = FakeS3::start().await;
    let data = noise(300_000);
    let object = StoredObject {
        data: data.clone(),
        etag: "0123456789abcdef0123456789abcdef".into(),
        last_modified: DateTime::utc_now(),
        content_type: None,
    };
    s3.state().objects.insert("cle".into(), object);
    let store = store(&s3.settings());
    let hash = store.hash_object("cle", data.len() as i64, None).await.unwrap();
    assert_eq!(hash, hex(&Sha256::digest(&data)));
    assert!(read_all(store.open_read("cle", 0).await.unwrap()).await == data);
    assert!(read_all(store.open_read("cle", 299_990).await.unwrap()).await == data[299_990..]);
}

#[tokio::test]
async fn an_inventory_goes_through_every_page() {
    let s3 = FakeS3::start().await;
    s3.state().list_page_size = 3;
    for i in 0..10 {
        s3.put(&format!("a/{i}"), vec![0; i + 1]);
    }
    s3.put("b/ailleurs", vec![0]);
    let seen = store(&s3.settings()).list("a/").await.unwrap();
    assert_eq!(seen.len(), 10);
    assert!(seen.iter().all(|o| o.key.starts_with("a/")));
    let third = seen.iter().find(|o| o.key == "a/3").unwrap();
    assert_eq!(third.size_bytes, 4);
    assert_eq!(third.etag, md5_hex(&[0; 4]), "sans guillemets, en minuscules");
}

#[tokio::test]
async fn a_missing_object_is_null_and_a_missing_bucket_is_an_error() {
    let s3 = FakeS3::start().await;
    assert_eq!(store(&s3.settings()).head("absent").await.unwrap(), None);
    let wrong = store(&AircheckS3Settings {
        bucket: "autre-bucket".into(),
        ..s3.settings()
    });
    assert_eq!(wrong.list("x").await.unwrap_err().kind, AircheckStoreFailure::BucketMissing);
}

/// Un inventaire coupe en route n'est pas un inventaire : rien n'en sort.
#[tokio::test]
async fn an_inventory_is_all_or_nothing() {
    let s3 = FakeS3::start().await;
    s3.put("a/0", vec![0]);
    s3.put("a/1", vec![0]);
    // Une page annoncee tronquee sans dire ou reprendre.
    s3.state().list_page_size = 0;
    let store = store(&s3.settings());
    assert_eq!(store.list("a/").await.unwrap_err().cause, "inattendu:XmlException");
}

/// Un envoi abandonne par son appelant (reglages changes, arret) rend ses parties au service.
#[tokio::test]
async fn a_dropped_upload_gives_its_parts_back() {
    let s3 = FakeS3::start().await;
    let dir = TempDir::new("s3-abandon");
    let path = dir.write("large.mp3", noise(S3ObjectStore::MULTIPART_THRESHOLD as usize));
    let fingerprint = LocalFingerprint::compute(&path, S3ObjectStore::PART_SIZE as u64).await.unwrap();
    let store = store(&s3.settings());
    let slow = std::sync::Arc::new(UploadLimiter::new(100_000));
    let upload = store.upload("cle", &path, &fingerprint, "audio/mpeg", Some(&slow));
    assert!(tokio::time::timeout(Duration::from_millis(500), upload).await.is_err());
    tokio::time::timeout(Duration::from_secs(5), store.settled()).await.unwrap();
    assert_eq!(s3.open_uploads(), Vec::<String>::new());
    eventually("envoi rendu", || s3.count("DELETE") == 1).await;
    assert!(s3.state().objects.is_empty());
}

#[tokio::test]
async fn errors_carry_no_response_text_and_no_key() {
    let s3 = FakeS3::start().await;
    s3.state().refuse.insert("DELETE", (403, "SignatureDoesNotMatch"));
    let store = store(&s3.settings());
    let refused = store.delete("cle").await.unwrap_err();
    assert!(!refused.message.contains("message du service") && refused.message.contains("clé secrète fausse"));
    assert!(refused.blocks_everything());
    s3.state().refuse.insert("DELETE", (400, "<script>alert(1)</script>"));
    let weird = store.delete("cle").await.unwrap_err();
    assert!(!weird.message.contains("script") && weird.message.contains("HTTP 400"));
    assert!(!weird.blocks_everything(), "un refus isolé ne bloque pas les autres fichiers");
}

// ------------------------------------------------------------------ cles

fn keys() -> AircheckS3Settings {
    AircheckS3Settings {
        prefix: "piges/antenne".into(),
        ..Default::default()
    }
}

#[test]
fn only_the_exact_form_is_recognized() {
    for (key, recognized) in [
        ("piges/antenne/RADIO/2026-09-23/21.mp3", true),
        ("piges/antenne/RADIO/2026-09-23/00.mp3", true),
        ("piges/antenne/RADIO/2026-09-23/23.mp3", true),
        ("piges/antenne/RADIO/2026-09-23/24.mp3", false),
        ("piges/antenne/RADIO/2026-09-23/2.mp3", false),
        ("piges/antenne/RADIO/2026-09-23/021.mp3", false),
        ("piges/antenne/RADIO/2026-13-23/21.mp3", false),
        ("piges/antenne/RADIO/2026-09-23/21.wav", false),
        ("piges/antenne/RADIO/2026-09-23/21.mp3.bak", false),
        ("piges/antenne/RADIO/2026-09-23/sous/21.mp3", false),
        ("piges/antenne/RADIO2/2026-09-23/21.mp3", false),
        ("piges/RADIO/2026-09-23/21.mp3", false),
        ("RADIO/2026-09-23/21.mp3", false),
        ("piges/antenne/RADIO/", false),
    ] {
        assert_eq!(keys().parse_key(key, "RADIO", ".mp3").is_some(), recognized, "{key}");
    }
}

#[test]
fn a_key_reads_back_what_it_was_built_from_with_or_without_prefix() {
    let day = NaiveDate::from_ymd_opt(2026, 9, 3).unwrap();
    for prefix in ["piges/antenne", ""] {
        let settings = AircheckS3Settings {
            prefix: prefix.into(),
            ..Default::default()
        };
        let key = settings.key_for("RADIO", day, "07", ".mp3");
        assert!(key.ends_with("RADIO/2026-09-03/07.mp3"));
        assert_eq!(settings.parse_key(&key, "RADIO", ".mp3"), Some((day, 7)));
    }
    assert_eq!(keys().key_for("RADIO", day, "07", ".mp3"), "piges/antenne/RADIO/2026-09-03/07.mp3");
}

// ------------------------------------------------------------------ reglages

fn input() -> AircheckS3Input {
    AircheckS3Input {
        enabled: true,
        endpoint: Some("https://s3.exemple.org".into()),
        region: Some(String::new()),
        bucket: Some("mon-bucket".into()),
        prefix: Some(String::new()),
        access_key: Some("ACCES".into()),
        secret_key: Some("secret".into()),
        path_style: true,
        local_keep_hours: 48,
        max_upload_mbps: 16,
    }
}

fn resolve(input: AircheckS3Input) -> Result<AircheckS3Settings, String> {
    let db = radio_server_data::RadioDb::open(radio_server_data::DbProvider::Sqlite, "Data Source=/inexistant/radio.db").unwrap();
    let store = AircheckS3SettingsStore::new(&db, Some(secret_box()));
    store.resolve(&input, &AircheckS3Loaded::default()).map_err(|e| match e {
        CoreError::Argument(text) => text,
        other => panic!("{other}"),
    })
}

#[test]
fn a_service_address_is_normalized() {
    for (typed, expected) in [
        ("https://s3.exemple.org/", "https://s3.exemple.org"),
        ("https://s3.exemple.org", "https://s3.exemple.org"),
        ("  http://minio.local:9000/  ", "http://minio.local:9000"),
    ] {
        let input = AircheckS3Input {
            endpoint: Some(typed.into()),
            ..input()
        };
        assert_eq!(resolve(input).unwrap().endpoint, expected);
    }
}

#[test]
fn a_blank_region_takes_the_protocol_default_and_prefixes_are_cleaned() {
    assert_eq!(resolve(input()).unwrap().region, "us-east-1");
    let region = AircheckS3Input {
        region: Some("fr-par".into()),
        ..input()
    };
    assert_eq!(resolve(region).unwrap().region, "fr-par");
    let prefix = AircheckS3Input {
        prefix: Some("/piges/antenne/".into()),
        ..input()
    };
    assert_eq!(resolve(prefix).unwrap().prefix, "piges/antenne");
    assert_eq!(resolve(input()).unwrap().prefix, "");
}

#[test]
fn a_dangerous_prefix_is_refused() {
    for prefix in ["a/../b", "a//b", "a b", "./a"] {
        let input = AircheckS3Input {
            prefix: Some(prefix.into()),
            ..input()
        };
        assert!(resolve(input).unwrap_err().starts_with("Préfixe refusé"));
    }
}

#[test]
fn a_bad_bucket_name_is_refused_without_being_copied() {
    for bucket in ["x", "-debut", "avec espace", "avec/barre"] {
        let input = AircheckS3Input {
            bucket: Some(bucket.into()),
            ..input()
        };
        let message = resolve(input).unwrap_err();
        assert!(message.starts_with("Nom de bucket refusé") && (bucket == "x" || !message.contains(bucket)));
    }
}

#[test]
fn numbers_out_of_bounds_are_refused() {
    let numbers = |local_keep_hours, max_upload_mbps| {
        resolve(AircheckS3Input {
            local_keep_hours,
            max_upload_mbps,
            ..input()
        })
    };
    assert!(numbers(-1, 16).is_err());
    assert!(numbers(AircheckS3Settings::MAX_LOCAL_KEEP_HOURS + 1, 16).is_err());
    assert!(numbers(48, 0).is_err());
    assert_eq!(numbers(0, 16).unwrap().local_keep_hours, 0);
}

#[test]
fn a_settings_object_never_prints_its_secret() {
    let settings = AircheckS3Settings {
        secret_key: "VRAI-SECRET".into(),
        ..resolve(input()).unwrap()
    };
    assert!(!settings.to_string().contains("VRAI-SECRET"));
    assert!(!format!("{settings:?}").contains("VRAI-SECRET"));
}

#[tokio::test]
async fn the_settings_row_is_one_atomic_value_that_fits_the_column() {
    let s3 = FakeS3::start().await;
    let database = TestDatabase::new().await;
    let store = AircheckS3SettingsStore::new(&database.db, Some(secret_box()));
    let long = AircheckS3Input {
        endpoint: Some(format!("https://{}.exemple.org", "s".repeat(200))),
        region: Some("region-1".into()),
        bucket: Some("b".repeat(63)),
        prefix: Some(["segment"; 30].join("/")[..200].into()),
        access_key: Some("a".repeat(256)),
        secret_key: Some("c".repeat(256)),
        path_style: false,
        ..input()
    };
    // Une adresse que l'analyse refuserait (etiquette de plus de 63 caracteres) n'est pas le sujet.
    let long = match store.save(&long).await {
        Ok(_) => None,
        Err(_) => Some(AircheckS3Input {
            endpoint: Some(s3.endpoint()),
            ..long
        }),
    };
    if let Some(input) = long {
        store.save(&input).await.unwrap();
    }
    let mut db = database.db.context();
    let rows = db
        .query::<ServerSettingRow>()
        .filter("`Key` = ?", params![AircheckS3SettingsStore::SETTING_KEY]);
    let rows = rows.to_list().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].value.len() < 2048, "la colonne Value fait 2048 caractères");
    assert!(AircheckS3SettingsStore::SETTING_KEY.len() < 64);
}

// ------------------------------------------------------------------ chiffrement

#[test]
fn a_secret_comes_back_only_with_the_same_key_and_the_same_purpose() {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    let secrets = secret_box();
    let stored = secrets.protect("mon-secret", "un.but").unwrap();
    assert!(!stored.contains("mon-secret") && stored.starts_with("v1."));
    assert_ne!(secrets.protect("mon-secret", "un.but").unwrap(), stored, "un nonce par chiffrement");
    assert_eq!(secrets.unprotect(Some(&stored), "un.but").as_deref(), Some("mon-secret"));
    assert_eq!(
        secrets.unprotect(Some(&stored), "autre.but"),
        None,
        "un secret recopié vers un autre réglage ne se relit pas"
    );
    assert_eq!(secret_box().unprotect(Some(&stored), "un.but"), None);
    let parts: Vec<&str> = stored.split('.').collect();
    let mut cipher = STANDARD.decode(parts[3]).unwrap();
    cipher[0] ^= 1;
    let altered = [parts[0], parts[1], parts[2], &STANDARD.encode(cipher)].join(".");
    assert_eq!(secrets.unprotect(Some(&altered), "un.but"), None, "altéré");
    assert_eq!(secrets.unprotect(Some("v9.a.b.c"), "un.but"), None);
    assert_eq!(secrets.unprotect(Some("n'importe quoi"), "un.but"), None);
    assert_eq!(secrets.unprotect(None, "un.but"), None);
}

#[test]
fn the_key_comes_from_the_setting_or_from_a_file_created_once() {
    const LONG: &str = "une-cle-bien-assez-longue-pour-servir-0123456789";
    let dir = TempDir::new("secrets");
    let configured = |key: Option<&str>| ServerSecretBox::from_configuration(key, Some(dir.path()));
    let first = configured(None);
    assert!(first.is_available());
    let path = dir.join(KEY_FILE_NAME);
    assert!(path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let stored = first.protect("s", "p").unwrap();
    assert_eq!(
        configured(None).unprotect(Some(&stored), "p").as_deref(),
        Some("s"),
        "relancé : même fichier, même clé"
    );

    let setting = configured(Some(LONG));
    assert_eq!(
        setting.unprotect(Some(&stored), "p"),
        None,
        "RADIO_SECRETS_KEY l'emporte sur le fichier"
    );
    let alone = ServerSecretBox::from_configuration(Some(LONG), None);
    assert_eq!(
        alone.unprotect(Some(&setting.protect("s", "p").unwrap()), "p").as_deref(),
        Some("s")
    );

    let too_short = configured(Some("courte"));
    assert!(!too_short.is_available());
    assert!(too_short.problem().unwrap().contains("trop courte"));
    assert!(
        matches!(too_short.protect("s", "p"), Err(CoreError::InvalidOperation(_))),
        "jamais de repli en clair"
    );
    assert!(!ServerSecretBox::from_configuration(None, None).is_available());

    std::fs::write(&path, "pas du base64 !").unwrap();
    assert!(
        !configured(None).is_available(),
        "fichier abîmé : on ne le remplace pas en silence, les secrets existants deviendraient illisibles"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "pas du base64 !");
}
