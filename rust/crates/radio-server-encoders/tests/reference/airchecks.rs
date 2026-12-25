use std::collections::HashMap;
use std::fs::{self, File};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chrono::{LocalResult, NaiveDate, TimeZone as _};
use radio_audio::{AudioFormat, TimeSpan};
use radio_contracts::{AircheckHourDto, ArgumentError, AudioLoggerStatusDto, DateTime, DateTimeKind, StreamCodec, TimeZone};
use radio_server_encoders::{AircheckCatalog, AudioLogger, AudioLoggerOptions, RemoteSizes, TonePcmSource};

use crate::common::TempDir;
use crate::common::log::ThreadLines;
use crate::lines::Lines;

const ZONES: [TimeZone; 5] = [
    TimeZone::Europe__Paris,
    TimeZone::UTC,
    TimeZone::America__St_Johns,
    TimeZone::Australia__Lord_Howe,
    TimeZone::Asia__Kolkata,
];

fn titled(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

fn iso(t: Option<DateTime>) -> String {
    let Some(t) = t else {
        return "<null>".to_owned();
    };
    let kind = match t.kind() {
        DateTimeKind::Utc => "Utc",
        DateTimeKind::Unspecified => "Unspecified",
    };
    format!(
        "{}.{:07} {kind}",
        t.naive().format("%Y-%m-%dT%H:%M:%S"),
        t.ticks().rem_euclid(10_000_000)
    )
}

fn day(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}

fn source() -> Arc<TonePcmSource> {
    Arc::new(TonePcmSource::new(AudioFormat::new(48000, 2)))
}

fn logger(options: AudioLoggerOptions) -> AudioLogger {
    AudioLogger::new(options, "ffmpeg", source()).unwrap()
}

/// La frontiere de la version C#, a l'heure affichee ; une heure double y est la seconde.
fn csharp_boundary(utc: DateTime, zone: TimeZone, period: i64) -> DateTime {
    let local = DateTime::new(utc.in_zone(zone).naive(), DateTimeKind::Unspecified).ticks();
    let next = DateTime::from_ticks((local / period + 1) * period, DateTimeKind::Unspecified);
    match zone.from_local_datetime(&next.naive()) {
        LocalResult::Single(at) | LocalResult::Ambiguous(_, at) => DateTime::new(at.naive_utc(), DateTimeKind::Utc),
        LocalResult::None => DateTime::from_ticks(utc.ticks() + period - utc.ticks() % period, DateTimeKind::Utc),
    }
}

/// Une heure d'un catalogue. Celle qui revient en automne commence a son premier passage ; la version C# donnait le second.
fn hour(
    w: &mut Lines,
    key: &str,
    zone: TimeZone,
    date: NaiveDate,
    hour: i32,
    start: Option<DateTime>,
    text: impl Fn(Option<DateTime>) -> String,
) {
    let local = date.and_hms_opt(hour as u32, 0, 0).unwrap();
    match zone.from_local_datetime(&local) {
        LocalResult::Ambiguous(first, second) if (second - first).num_minutes() == 60 => {
            let at = |t: chrono::NaiveDateTime| Some(DateTime::new(t, DateTimeKind::Utc));
            assert_eq!(start, at(first.naive_utc()), "{key}");
            w.corrected(key, text(start), text(at(second.naive_utc())));
        }
        _ => w.show(key, text(start)),
    }
}

#[tokio::test]
async fn aircheck_paths_and_hour_boundaries_are_those_of_the_csharp_version() {
    let mut w = Lines::open("airchecks-rotation.txt");
    for zone in ZONES {
        for (name, seconds) in [("1h", 3600), ("30s", 30), ("2h", 7200), ("7min", 420)] {
            let logger = logger(AudioLoggerOptions {
                rotation: TimeSpan::from_secs(seconds),
                time_zone: zone,
                ..AudioLoggerOptions::new("/piges", "RADIO")
            });
            for (month, d, hour) in [(3, 28, 22), (10, 24, 21), (4, 4, 13), (12, 31, 20)] {
                let start = DateTime::utc(2026, month, d, hour, 0, 0).ticks();
                for i in 0..24 {
                    let utc = DateTime::from_ticks(start + i * (17 * 600_000_000 + 1_234_567), DateTimeKind::Utc);
                    let key = format!("{zone} {name} {}", iso(Some(utc)));
                    let shown = |path: String, next| format!("{path} {}", iso(Some(next)));
                    let next = logger.next_boundary(utc);
                    let path = logger.current_path_for(utc).display().to_string();
                    let old_next = csharp_boundary(utc, zone, TimeSpan::from_secs(seconds).ticks());
                    let (now, old) = (shown(path.clone(), next), shown(path.replace("02b.mp3", "02.mp3"), old_next));
                    if now == old {
                        w.show(&key, now);
                    } else {
                        // Passage a l'heure d'hiver : deux heures d'antenne dans un fichier.
                        assert!(month == 10 || zone == TimeZone::Australia__Lord_Howe, "{key}");
                        assert!(next <= old_next && (next - utc).num_seconds() <= seconds, "{key}");
                        w.corrected(&key, now, old);
                    }
                }
            }
        }
    }
    for codec in [StreamCodec::Aac, StreamCodec::Opus, StreamCodec::Mp3] {
        let logger = logger(AudioLoggerOptions {
            codec,
            rotation: TimeSpan::from_secs(59 * 60),
            ..AudioLoggerOptions::new("piges relatives", "RADIO")
        });
        let path = logger.current_path_for(DateTime::local(2026, 1, 2, 3, 4, 5));
        w.show(&format!("codec {codec}"), path.display());
    }
    w.finish();
}

fn paris(w: &mut Lines, key: &str, date: NaiveDate, h: &AircheckHourDto) {
    // Une heure en cours donne le debut de l'enregistrement.
    hour(w, key, TimeZone::Europe__Paris, date, h.hour, h.started_utc, |started_utc| {
        shown(&AircheckHourDto { started_utc, ..h.clone() })
    });
}

fn shown(h: &AircheckHourDto) -> String {
    format!(
        "{} {} complete={} recording={} {}",
        h.size_bytes,
        iso(h.started_utc),
        titled(h.is_complete),
        titled(h.is_recording),
        h.file_name
    )
}

/// Meme arborescence que l'outil C# : (chemin, taille).
const FILES: [(&str, usize); 22] = [
    ("RADIO/2026-10-24/23.mp3", 2_000_000),
    ("RADIO/2026-10-25/00.mp3", 1_048_576),
    ("RADIO/2026-10-25/01.mp3", 1_048_575),
    ("RADIO/2026-10-25/02.mp3", 5),
    ("RADIO/2026-10-25/03.mp3", 0),
    ("RADIO/2026-10-25/7.mp3", 11),
    ("RADIO/2026-10-25/99.mp3", 12),
    ("RADIO/2026-10-25/24.mp3", 13),
    ("RADIO/2026-10-25/.mp3", 14),
    ("RADIO/2026-10-25/123.mp3", 15),
    ("RADIO/2026-10-25/ab.mp3", 16),
    ("RADIO/2026-10-25/05.aac", 17),
    ("RADIO/2026-10-25/05.mp3.tmp", 18),
    ("RADIO/2026-10-25/ 6.mp3", 19),
    ("RADIO/2026-10-25/+8.mp3", 20),
    ("RADIO/2026-03-29/02.mp3", 21),
    ("RADIO/2026-03-29/03.mp3", 22),
    ("RADIO/2026-3-29/04.mp3", 23),
    ("RADIO/divers/05.mp3", 24),
    ("RADIO/2026-13-01/05.mp3", 25),
    ("AUTRE/2026-10-25/05.mp3", 26),
    ("RADIO/2026-10-26/10.MP3", 27),
];

fn catalog(root: &str, station: &str, codec: StreamCodec, status: Option<AudioLoggerStatusDto>) -> AircheckCatalog {
    let status = status.map(|s| Arc::new(move || Some(s.clone())) as _);
    AircheckCatalog::new(root, station, TimeZone::Europe__Paris, codec, status)
}

#[test]
fn the_catalogue_of_a_tree_is_that_of_the_csharp_version() {
    let mut w = Lines::open("airchecks-catalog.txt");
    let temp = TempDir::new("ref-airchecks");
    let root = temp.text();
    let written = SystemTime::UNIX_EPOCH + Duration::from_secs(DateTime::utc(2026, 10, 25, 1, 2, 3).to_utc().timestamp() as u64);
    for (path, size) in FILES {
        let full = temp.file(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(&full, vec![0; size]).unwrap();
        File::options().write(true).open(&full).unwrap().set_modified(written).unwrap();
    }
    let autumn = day(2026, 10, 25);
    let current = temp.file("RADIO/2026-10-25/../2026-10-25/00.mp3");
    let status = AudioLoggerStatusDto {
        is_recording: true,
        current_file: Some(current.to_string_lossy().into_owned()),
        current_file_started_utc: Some(DateTime::utc(2026, 10, 24, 22, 10, 0)),
        bytes_written: 1,
        files_kept: 2,
        free_disk_bytes: 3,
        last_error: None,
        restarts: 0,
        stalled_seconds: None,
    };
    let remote: RemoteSizes = Arc::new(HashMap::from([
        ((autumn, 0), 1),
        ((autumn, 4), 3_000_000),
        ((day(2026, 10, 20), 12), 100),
        ((day(2026, 1, 1), 1), 7),
    ]));
    let with_remote = catalog(&root, "RADIO", StreamCodec::Mp3, None);
    with_remote.set_remote_hours(Some(Arc::new(move || Some(remote.clone()))));
    for (name, catalog) in [
        ("mp3", catalog(&root, "RADIO", StreamCodec::Mp3, None)),
        ("en cours", catalog(&root, "RADIO", StreamCodec::Mp3, Some(status))),
        ("aac", catalog(&root, "RADIO", StreamCodec::Aac, None)),
        ("distant", with_remote),
        ("vide", catalog(&root, "RIEN", StreamCodec::Mp3, None)),
    ] {
        for d in catalog.list(day(2026, 3, 1), day(2026, 12, 31)).unwrap() {
            for h in &d.hours {
                paris(&mut w, &format!("{name} liste {} {}", d.local_date, h.hour), d.local_date, h);
            }
        }
        for h in catalog.local_hours().unwrap() {
            let path = h.path.to_string_lossy().replace(&root, "RACINE");
            let last_write = iso(Some(h.last_write_utc));
            w.show(
                &format!("{name} locale"),
                format!("{} {} {path} {} {last_write}", h.date, h.hour, h.size_bytes),
            );
        }
        let (bytes, count) = catalog.usage().unwrap();
        w.show(&format!("{name} occupation"), format!("{bytes} {count}"));
        w.show(
            &format!("{name} courant"),
            format!(
                "{} {} {}",
                titled(catalog.current_file().is_some()),
                titled(catalog.is_current(&temp.file("RADIO/2026-10-25/00.mp3"))),
                titled(catalog.is_current(&temp.file("RADIO/2026-10-25/01.mp3")))
            ),
        );
        for d in [autumn, day(2026, 3, 29), day(2026, 10, 20)] {
            for hour in -1..=24 {
                if let Some(h) = catalog.find(d, hour) {
                    paris(&mut w, &format!("{name} heure {d} {hour}"), d, &h);
                }
                if (0..24).contains(&hour)
                    && let Some(size) = catalog.remote_only_size(d, hour)
                {
                    w.show(&format!("{name} distante {d} {hour}"), size);
                }
            }
        }
    }

    // Debut en UTC de chaque heure, jours de changement d'heure compris, lu par des heures distantes (aucun fichier a creer).
    for zone in ZONES {
        let catalog = AircheckCatalog::new("/nulle-part", "RADIO", zone, StreamCodec::Mp3, None);
        for d in [
            day(2026, 3, 29),
            day(2026, 3, 8),
            autumn,
            day(2026, 11, 1),
            day(2026, 4, 5),
            day(2026, 10, 4),
            day(2026, 7, 1),
        ] {
            let hours: RemoteSizes = Arc::new((0..24).map(|h| ((d, h), 1)).collect());
            catalog.set_remote_hours(Some(Arc::new(move || Some(hours.clone()))));
            let days = catalog.list(d, d).unwrap();
            assert_eq!(days.len(), 1);
            for h in &days[0].hours {
                hour(&mut w, &format!("début {zone} {d} {}", h.hour), zone, d, h.hour, h.started_utc, iso);
            }
        }
    }
    w.finish();
}

#[tokio::test]
async fn logger_messages_are_those_of_the_csharp_version() {
    let mut w = Lines::open("airchecks-logger.txt");
    let mut refused = |name: &str, result: Result<(), ArgumentError>| {
        let message = result.err().map(|e| e.to_string());
        w.add(name, message.as_deref());
    };
    let build = |change: &dyn Fn(&mut AudioLoggerOptions)| {
        let mut options = AudioLoggerOptions::new("/piges", "RADIO");
        change(&mut options);
        AudioLogger::new(options, "ffmpeg", source()).map(drop)
    };
    for days in [0, 1, 365, 366, -5] {
        refused(&format!("rétention {days}"), build(&|o| o.retention_days = days));
    }
    for kbps in [0, 64, 100, 128, 320] {
        refused(&format!("qualité {kbps}"), build(&|o| o.bitrate_kbps = kbps));
    }
    refused("flac", build(&|o| o.codec = StreamCodec::Flac));
    let log = ThreadLines::start();
    let logger = logger(AudioLoggerOptions::new("/piges", "RADIO"));
    refused("changement rétention 0", logger.set_retention_days(0));
    refused("changement qualité 1", logger.set_bitrate_kbps(1));
    logger.set_retention_days(45).unwrap();
    logger.set_bitrate_kbps(192).unwrap();
    w.show("journal", log.joined());

    let mut i = 0;
    for recording in [true, false] {
        for error in [None, Some(""), Some(" "), Some("disque plein")] {
            for (stalled, restarts) in [(None, 0), (Some(12.5), 0), (Some(13.5), 2), (Some(0.4), 1)] {
                for file in [None, Some("/piges/RADIO/2026-10-08/05.mp3")] {
                    let status = AudioLoggerStatusDto {
                        is_recording: recording,
                        current_file: file.map(str::to_owned),
                        current_file_started_utc: None,
                        bytes_written: 0,
                        files_kept: 0,
                        free_disk_bytes: 0,
                        last_error: error.map(str::to_owned),
                        restarts,
                        stalled_seconds: stalled,
                    };
                    let (health, message) = AudioLogger::health(&status);
                    let problem = AudioLogger::problem(&status).unwrap_or_else(|| "<null>".to_owned());
                    w.show(&format!("santé {i:03}"), format!("{health} {message} / {problem}"));
                    i += 1;
                }
            }
        }
    }
    w.finish();
}
