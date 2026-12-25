//! Logger d'antenne : fichiers par periode, rotation sans perte visible, purge par anciennete, disque plein, retention et qualite a chaud.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::NaiveDate;
use radio_audio::TimeSpan;
use radio_contracts::{DateTime, StreamCodec, TimeZone, aircheck_conventions};
use radio_server_encoders::{AudioLogger, AudioLoggerOptions, DEFAULT_RETENTION_DAYS, TonePcmSource};

use crate::common::{TempDir, wait_until};
use crate::{Seen, ffmpeg_or_skip, format, pause_ms, secs};

fn options(root: &TempDir) -> AudioLoggerOptions {
    AudioLoggerOptions::new(root.path(), "RADIO")
}

/// 64 kb/s, un fichier toutes les 2 s, disque jamais plein.
fn two_seconds(root: &TempDir) -> AudioLoggerOptions {
    AudioLoggerOptions {
        bitrate_kbps: 64,
        retention_days: 7,
        min_free_bytes: 0,
        rotation: TimeSpan::from_secs(2),
        ..options(root)
    }
}

fn tone() -> Arc<TonePcmSource> {
    Arc::new(TonePcmSource::new(format()))
}

/// Attend que FFmpeg ait ecrit la premiere trame du fichier courant (demarrage du processus sous charge) et rend son debit.
async fn bitrate_when_written(path: &str) -> u32 {
    let first = || std::fs::read(path).ok().and_then(|bytes| frame_bitrates(&bytes).first().copied());
    wait_until(secs(5), || first().is_some()).await;
    first().unwrap_or(0)
}

/// Debits (kb/s) des trames MPEG-1 Layer III du fichier, de trame en trame (longueur = 144 x debit / frequence + bourrage) : un en-tete ID3v2
/// eventuel est saute, comme une trame d'information Xing / Info (debit du conteneur, pas de son) ; la premiere synchro valide est cherchee
/// dans les 8 premiers ko. Une trame tronquee en fin de fichier (fichier encore ouvert) n'est pas comptee.
fn frame_bitrates(bytes: &[u8]) -> Vec<u32> {
    const KBPS: [u32; 16] = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0];
    const RATES: [u32; 4] = [44100, 48000, 32000, 0];
    let header = |at: usize| -> Option<(u32, usize)> {
        let h = bytes.get(at..at + 4)?;
        if h[0] != 0xFF || h[1] & 0xFE != 0xFA {
            return None; // synchro, MPEG-1, Layer III
        }
        let (kbps, rate) = (KBPS[usize::from(h[2] >> 4)], RATES[usize::from(h[2] >> 2 & 3)]);
        (kbps != 0 && rate != 0).then(|| (kbps, (144_000 * kbps / rate + u32::from(h[2] >> 1 & 1)) as usize))
    };
    let is_info_frame = |at: usize| {
        let side = if bytes[at + 3] >> 6 == 3 { 17 } else { 32 }; // informations annexes : mono 17 octets, stereo 32
        let tag = at + 4 + if bytes[at + 1] & 1 == 0 { 2 } else { 0 } + side;
        matches!(bytes.get(tag..tag + 4), Some(b"Xing" | b"Info"))
    };
    let mut at = 0;
    if bytes.len() >= 10 && bytes.starts_with(b"ID3") {
        at = 10 + bytes[6..10].iter().fold(0, |size, b| size << 7 | usize::from(b & 0x7F));
    }
    let limit = bytes.len().min(at + 8192);
    while at < limit && header(at).is_none() {
        at += 1;
    }
    let mut result = Vec::new();
    while let Some((kbps, length)) = header(at) {
        if at + length > bytes.len() {
            break;
        }
        if !result.is_empty() || !is_info_frame(at) {
            result.push(kbps);
        }
        at += length;
    }
    result
}

fn file_bitrates(path: &str) -> Vec<u32> {
    frame_bitrates(&std::fs::read(path).unwrap())
}

fn files_under(directory: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .flat_map(|day| std::fs::read_dir(day.unwrap().path()).unwrap())
        .map(|file| file.unwrap().path())
        .collect();
    files.sort();
    files
}

#[tokio::test(flavor = "multi_thread")]
async fn flac_is_refused_by_the_logger_with_a_clear_message() {
    // Les piges restent compressees (ADR-0040) : le FLAC sert a alimenter Stereo Tool, pas a remplir le disque des piges.
    let root = TempDir::new("radio-logger");
    let flac = AudioLoggerOptions {
        codec: StreamCodec::Flac,
        ..two_seconds(&root)
    };
    let error = AudioLogger::new(flac, "ffmpeg", tone()).err().unwrap().to_string();
    assert!(error.contains("FLAC") && error.contains("MP3, AAC ou Opus"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn bitrate_changed_at_runtime_applies_to_the_next_file_while_the_current_one_keeps_its_own() {
    let ffmpeg = ffmpeg_or_skip!();
    let root = TempDir::new("radio-logger");
    let logger = AudioLogger::new(two_seconds(&root), &ffmpeg, tone()).unwrap();
    assert_eq!(logger.bitrate_kbps(), 64, "valeur des options au demarrage");
    logger.start().unwrap();
    pause_ms(700).await;
    let current = || logger.status().current_file.unwrap();
    let before = current();
    logger.set_bitrate_kbps(192).unwrap();
    assert_eq!(logger.bitrate_kbps(), 192, "lu par la rotation suivante");
    // Rotation suivante (au plus 2 s) : le fichier en cours au moment du changement est ferme, avec la fin de son encodage.
    assert!(wait_until(secs(10), || current() != before).await, "rotation toutes les 2 s");
    let next = current();
    let frames = file_bitrates(&before);
    assert!(
        !frames.is_empty(),
        "le fichier ferme contient son son, meme s'il n'a vecu qu'une fraction de periode"
    );
    assert!(
        frames.iter().all(|k| *k == 64),
        "le fichier en cours au moment du changement garde son debit d'un bout a l'autre : {frames:?}"
    );
    assert_eq!(
        bitrate_when_written(&next).await,
        192,
        "le fichier suivant prend la nouvelle qualite des sa premiere trame : rien de l'encodeur precedent n'y deborde"
    );
    // Encore une rotation : la nouvelle qualite tient, sans redemarrage.
    assert!(wait_until(secs(10), || current() != next).await, "rotation toutes les 2 s");
    let after = current();
    let frames = file_bitrates(&next);
    assert!(
        !frames.is_empty() && frames.iter().all(|k| *k == 192),
        "fichier entier a 192 kb/s : {frames:?}"
    );
    assert_eq!(bitrate_when_written(&after).await, 192, "le fichier d'apres aussi");
    assert!(logger.status().is_recording);
    logger.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bitrate_must_be_one_of_the_proposed_values_at_startup_and_at_runtime() {
    let root = TempDir::new("radio-logger");
    let logger = AudioLogger::new(options(&root), "ffmpeg", tone()).unwrap();
    assert_eq!(
        logger.bitrate_kbps(),
        128,
        "128 kb/s par defaut depuis le 2026-09-24 : 64 kb/s a ete juge mediocre a l'ecoute"
    );
    assert_eq!(aircheck_conventions::DEFAULT_BITRATE_KBPS, 128);
    assert_eq!(aircheck_conventions::BITRATE_CHOICES, [64, 96, 128, 160, 192, 256, 320]);
    for kbps in aircheck_conventions::BITRATE_CHOICES {
        logger.set_bitrate_kbps(*kbps).unwrap();
        assert_eq!(logger.bitrate_kbps(), *kbps);
    }
    assert!(
        logger.set_bitrate_kbps(100).is_err(),
        "pas de valeur libre : FFmpeg arrondirait en silence a un palier MPEG"
    );
    assert_eq!(logger.bitrate_kbps(), 320, "une valeur refusee ne change rien");
    let bad = AudioLoggerOptions {
        bitrate_kbps: 112,
        ..options(&root)
    };
    assert!(AudioLogger::new(bad, "ffmpeg", tone()).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn rotates_on_period_boundaries_and_produces_mp3_files() {
    let ffmpeg = ffmpeg_or_skip!();
    let root = TempDir::new("radio-logger");
    let logger = AudioLogger::new(two_seconds(&root), &ffmpeg, tone()).unwrap();
    logger.start().unwrap();
    pause_ms(5500).await;
    let status = logger.status();
    assert!(status.is_recording);
    assert!(status.bytes_written > 20_000, "64 kb/s = 8 ko/s : {}", status.bytes_written);
    let files = files_under(&root.file("RADIO"));
    assert!(files.iter().all(|f| f.extension().unwrap() == "mp3"));
    assert!(
        (3..=4).contains(&files.len()),
        "un fichier par periode de 2 s sur 5,5 s (la premiere periode est partielle) : {files:?}"
    );
    for file in &files[1..files.len() - 1] {
        let bytes = std::fs::read(file).unwrap();
        assert!(
            bytes.len() > 8000,
            "{} : une periode pleine de 2 s a 8 ko/s ({})",
            file.display(),
            bytes.len()
        );
        assert_eq!(bytes[0], 0xFF, "trame MP3");
    }
    // Meme le fichier partiel est un MP3 valide (il peut etre vide si la periode partielle etait trop courte).
    assert!(matches!(std::fs::read(&files[0]).unwrap().first(), None | Some(0xFF)));
    assert_eq!(status.current_file.as_deref(), files.last().unwrap().to_str());
    let day = files[0].parent().unwrap().file_name().unwrap().to_str().unwrap();
    assert!(day.len() == 10 && NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok(), "{day}");
    logger.dispose().await;
}

fn write_days(root: &TempDir, days: &[&str], names: &[&str]) {
    for day in days {
        let dir = root.file("RADIO").join(day);
        std::fs::create_dir_all(&dir).unwrap();
        for name in names {
            std::fs::write(dir.join(name), [0; 10]).unwrap();
        }
    }
}

fn logger_at(options: AudioLoggerOptions, now: DateTime) -> AudioLogger {
    AudioLogger::with_time(options, "ffmpeg", tone(), Arc::new(move || now)).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn purge_removes_day_folders_older_than_the_retention_and_counts_kept_files() {
    let root = TempDir::new("radio-logger");
    let kept_two_days = AudioLoggerOptions {
        retention_days: 2,
        min_free_bytes: 0,
        ..options(&root)
    };
    let days = ["2026-09-17", "2026-09-18", "2026-09-19", "2026-09-20", "2026-09-21"];
    write_days(&root, &days, &["10.mp3", "11.mp3"]);
    std::fs::create_dir(root.file("RADIO/notes")).unwrap(); // dossier etranger : jamais touche
    let logger = logger_at(kept_two_days, DateTime::utc(2026, 9, 21, 12, 0, 0));
    assert_eq!(logger.purge().unwrap(), 6, "3 jours gardes (19, 20, 21) x 2 fichiers");
    assert!(!root.file("RADIO/2026-09-17").exists());
    assert!(!root.file("RADIO/2026-09-18").exists());
    assert!(root.file("RADIO/2026-09-19").exists());
    assert!(root.file("RADIO/notes").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn retention_changed_at_runtime_applies_to_the_next_purge_and_stays_within_bounds() {
    let root = TempDir::new("radio-logger");
    let month = AudioLoggerOptions {
        retention_days: 30,
        min_free_bytes: 0,
        ..options(&root)
    };
    let days = ["2026-09-10", "2026-09-20", "2026-09-22", "2026-09-23", "2026-09-24"];
    write_days(&root, &days, &["10.mp3"]);
    let logger = logger_at(month, DateTime::utc(2026, 9, 24, 12, 0, 0));
    assert_eq!(logger.retention_days(), 30, "valeur des options au demarrage");
    assert_eq!(logger.purge().unwrap(), 5, "tout tient dans 30 jours");

    logger.set_retention_days(2).unwrap();
    assert_eq!(
        logger.purge().unwrap(),
        3,
        "22, 23 et 24 septembre gardes : la nouvelle retention est lue par la purge suivante"
    );
    assert!(!root.file("RADIO/2026-09-10").exists());
    assert!(!root.file("RADIO/2026-09-20").exists());
    assert!(root.file("RADIO/2026-09-22").exists());
    assert_eq!(logger.status().files_kept, 3);

    assert!(logger.set_retention_days(0).is_err());
    assert!(logger.set_retention_days(366).is_err());
    assert_eq!(logger.retention_days(), 2, "une valeur refusee ne change rien");
    let bad = AudioLoggerOptions {
        retention_days: 0,
        ..options(&root)
    };
    assert!(AudioLogger::new(bad, "ffmpeg", tone()).is_err());
    assert_eq!(DEFAULT_RETENTION_DAYS, 30, "un mois : le minimum legal, reglable depuis le client");
    assert_eq!(options(&root).retention_days, 30);
}

#[tokio::test(flavor = "multi_thread")]
async fn paths_and_boundaries_follow_the_station_local_hour() {
    let root = TempDir::new("radio-logger");
    let paris = AudioLoggerOptions {
        time_zone: TimeZone::Europe__Paris,
        ..options(&root)
    };
    let logger = AudioLogger::new(paris, "ffmpeg", tone()).unwrap();
    let now = DateTime::utc(2026, 9, 21, 22, 30, 0); // 00:30 le 22/09 a Paris
    assert_eq!(logger.current_path_for(now), root.file("RADIO/2026-09-22/00.mp3"));
    assert_eq!(logger.next_boundary(now), DateTime::utc(2026, 9, 21, 23, 0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn low_disk_space_pauses_recording_with_an_incident_instead_of_filling_the_disk() {
    let ffmpeg = ffmpeg_or_skip!();
    let root = TempDir::new("radio-logger");
    let full = AudioLoggerOptions {
        min_free_bytes: i64::MAX,
        rotation: TimeSpan::from_secs(2),
        ..options(&root)
    };
    let incidents: Seen<String> = Seen::new();
    let logger = AudioLogger::new(full, &ffmpeg, tone()).unwrap();
    let seen = incidents.clone();
    logger.on_incident(move |i| seen.push(i.to_owned()));
    logger.start().unwrap();
    pause_ms(600).await;
    assert!(!logger.status().is_recording);
    let incidents = incidents.all();
    assert!(incidents.len() == 1 && incidents[0].contains("suspendu"), "{incidents:?}");
    assert!(!root.file("RADIO").exists(), "aucun fichier ouvert");
    logger.dispose().await;
}
