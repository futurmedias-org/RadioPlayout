//! Catalogue des piges : lecture de l'arborescence du logger, heure en cours, completude, occupation, noms de telechargement.

use std::sync::Arc;

use chrono::NaiveDate;
use radio_contracts::{AudioLoggerStatusDto, DateTime, StreamCodec, TimeZone, aircheck_conventions};
use radio_server_encoders::AircheckCatalog;

use crate::common::TempDir;

const PARIS: TimeZone = TimeZone::Europe__Paris;

fn write(root: &TempDir, day: &str, name: &str, bytes: usize) -> String {
    let dir = root.file("RADIO").join(day);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, vec![0; bytes]).unwrap();
    path.to_string_lossy().into_owned()
}

fn date(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}

#[test]
fn lists_existing_hours_by_day_newest_first_with_recording_and_completeness() {
    let root = TempDir::new("radio-airchecks");
    write(&root, "2026-09-22", "08.mp3", 1_500_000);
    write(&root, "2026-09-22", "09.mp3", 1_500_000);
    write(&root, "2026-09-23", "23.mp3", 1_500_000);
    write(&root, "2026-09-24", "07.mp3", 400_000); // serveur demarre a 07h50 : incomplete
    write(&root, "2026-09-24", "08.mp3", 1_500_000);
    let current = write(&root, "2026-09-24", "09.mp3", 250_000); // en cours d'ecriture
    write(&root, "2026-09-24", "notes.txt", 10); // etranger : ignore
    write(&root, "2026-09-24", "99.mp3", 10); // heure impossible : ignoree
    std::fs::create_dir(root.file("RADIO/brouillon")).unwrap();
    let started = DateTime::utc(2026, 9, 24, 7, 0, 0);
    let status = AudioLoggerStatusDto {
        is_recording: true,
        current_file: Some(current),
        current_file_started_utc: Some(started),
        bytes_written: 250_000,
        files_kept: 5,
        free_disk_bytes: 1 << 40,
        last_error: None,
        restarts: 0,
        stalled_seconds: None,
    };
    let logger = Arc::new(move || Some(status.clone()));
    let catalog = AircheckCatalog::new(root.path(), "RADIO", PARIS, StreamCodec::Mp3, Some(logger));

    let days = catalog.list(date(2026, 9, 1), date(2026, 9, 30)).unwrap();
    let dates: Vec<_> = days.iter().map(|d| d.local_date).collect();
    assert_eq!(dates, [date(2026, 9, 24), date(2026, 9, 23), date(2026, 9, 22)]);
    let today = &days[0];
    assert_eq!(today.hours.iter().map(|h| h.hour).collect::<Vec<_>>(), [7, 8, 9]);
    assert_eq!(today.total_bytes(), 400_000 + 1_500_000 + 250_000);
    let [seven, eight, nine] = &today.hours[..] else { unreachable!() };
    assert!(!seven.is_complete, "moins d'un Mo : le serveur a demarre en cours d'heure");
    assert!(!seven.is_recording);
    assert_eq!(
        seven.started_utc,
        Some(DateTime::utc(2026, 9, 24, 5, 0, 0)),
        "07h a Paris en ete = 05h UTC"
    );
    assert_eq!(seven.file_name, "RADIO_2026-09-24_07h.mp3");
    assert!(eight.is_complete);
    assert!(nine.is_recording);
    assert!(!nine.is_complete, "un fichier en cours d'ecriture n'est jamais complet");
    assert_eq!(nine.started_utc, Some(started), "debut reel donne par le logger");
    assert_eq!(nine.size_bytes, 250_000);
    assert!(catalog.is_current(&catalog.path_for(date(2026, 9, 24), 9)));
    assert!(!catalog.is_current(&catalog.path_for(date(2026, 9, 24), 8)));

    let one = catalog.list(date(2026, 9, 23), date(2026, 9, 23)).unwrap();
    assert!(one.len() == 1 && one[0].local_date == date(2026, 9, 23));
    assert!(catalog.list(date(2026, 10, 1), date(2026, 10, 2)).unwrap().is_empty());
    assert_eq!(catalog.find(date(2026, 9, 22), 8).unwrap().size_bytes, 1_500_000);
    assert!(catalog.find(date(2026, 9, 22), 10).is_none());
    assert!(catalog.find(date(2026, 9, 22), 24).is_none());

    let (used, files) = catalog.usage().unwrap();
    assert_eq!(files, 6, "les six heures ; ni notes.txt ni 99.mp3");
    assert_eq!(used, 1_500_000 * 4 + 400_000 + 250_000);
    assert!(catalog.free_bytes() > 0);
    assert_eq!(catalog.station_directory(), root.file("RADIO"));
    assert_eq!(catalog.content_type(), "audio/mpeg");
    assert_eq!(catalog.download_name(date(2026, 9, 23), 21), "RADIO_2026-09-23_21h.mp3");
}

#[test]
fn empty_or_missing_root_lists_nothing_and_measures_zero() {
    let root = TempDir::new("radio-airchecks");
    let catalog = AircheckCatalog::new(root.file("absent"), "RADIO", PARIS, StreamCodec::Mp3, None);
    assert!(catalog.list(date(2026, 1, 1), date(2026, 12, 31)).unwrap().is_empty());
    assert_eq!(catalog.usage().unwrap(), (0, 0));
    assert!(catalog.find(date(2026, 9, 24), 10).is_none());
    assert!(
        !catalog.is_current(&catalog.path_for(date(2026, 9, 24), 10)),
        "sans logger, aucune heure n'est en cours"
    );
    assert_eq!(
        catalog.local_date(DateTime::utc(2026, 9, 24, 22, 30, 0)),
        date(2026, 9, 25),
        "00h30 a Paris"
    );
}

#[test]
fn codec_drives_extension_content_type_and_download_name() {
    let root = TempDir::new("radio-airchecks");
    let opus = AircheckCatalog::new(root.path(), "RADIO", PARIS, StreamCodec::Opus, None);
    assert_eq!(opus.extension(), ".ogg");
    assert_eq!(opus.content_type(), "audio/ogg");
    assert_eq!(opus.download_name(date(2026, 9, 23), 5), "RADIO_2026-09-23_05h.ogg");
    let flac = AircheckCatalog::new(root.path(), "RADIO", PARIS, StreamCodec::Flac, None);
    assert_eq!(flac.extension(), ".ogg", "FLAC en conteneur Ogg, comme Opus (ADR-0040)");
    assert_eq!(flac.content_type(), "audio/ogg");
    assert_eq!(
        aircheck_conventions::file_name("AUTRE", date(2026, 1, 2), 0, "mp3"),
        "AUTRE_2026-01-02_00h.mp3"
    );
    assert!(aircheck_conventions::is_valid_retention(1));
    assert!(aircheck_conventions::is_valid_retention(365));
    assert!(!aircheck_conventions::is_valid_retention(0));
    assert!(!aircheck_conventions::is_valid_retention(366));
}
