//! Piges : la liste, le telechargement et les reglages par l'API, les heures qui ne sont plus que sur S3, et ce que l'antenne ne doit pas savoir du stockage.
//! Portage de `Api/AircheckApiTests.cs`, `Airchecks/AircheckRemoteListenTests.cs` et `Airchecks/AircheckS3BoundariesTests.cs`. La reprise d'un fichier par le poste
//! est prouvee avec `radio-client-core`.

#[path = "../common/mod.rs"]
mod common;
#[allow(dead_code)]
#[path = "../../../radio-server-core/tests/common/fake_s3.rs"]
mod fake_s3;
#[allow(dead_code)]
#[path = "../../../radio-server-core/tests/common/http.rs"]
mod http;

mod boundaries;
mod local;
mod remote;

use std::path::{Path, PathBuf};

use chrono::{NaiveDate, TimeDelta};
use radio_audio::AudioFormat;
use radio_contracts::{DateTime, TimeZone};
use radio_server_encoders::{AircheckCatalog, AudioLogger, AudioLoggerOptions, TonePcmSource};

const S: &str = "/api/stations/RADIO";
const PARIS: TimeZone = TimeZone::Europe__Paris;

/// La veille, a Paris : une journee finie, quelle que soit l'heure du test.
fn yesterday() -> NaiveDate {
    (DateTime::utc_now().in_zone(PARIS).naive() - TimeDelta::days(1)).date()
}

/// L'instant UTC d'une heure locale de Paris.
fn utc(day: NaiveDate, hour: u32, minute: u32) -> DateTime {
    let local = day.and_hms_opt(hour, minute, 0).unwrap().and_local_timezone(PARIS);
    let utc = local.earliest().unwrap().naive_utc();
    DateTime::new(utc, radio_contracts::DateTimeKind::Utc)
}

fn bytes(count: usize, seed: usize) -> Vec<u8> {
    (0..count).map(|i| ((i * 7 + seed) % 251) as u8).collect()
}

/// Un fichier d'heure, a sa place dans le dossier du logger, ferme depuis trois heures.
fn write(catalog: &AircheckCatalog, day: NaiveDate, hour: i32, content: &[u8]) -> PathBuf {
    let path = catalog.path_for(day, hour);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
    let closed = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 3600);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(closed)
        .unwrap();
    path
}

/// Un logger jamais demarre : sa retention et sa qualite servent, a l'heure `now`.
fn logger(root: &Path, now: DateTime) -> AudioLogger {
    let options = AudioLoggerOptions {
        min_free_bytes: 0,
        time_zone: PARIS,
        ..AudioLoggerOptions::new(root, "RADIO")
    };
    let source = std::sync::Arc::new(TonePcmSource::new(AudioFormat::new(48_000, 2)));
    AudioLogger::with_time(options, "ffmpeg", source, std::sync::Arc::new(move || now)).unwrap()
}
