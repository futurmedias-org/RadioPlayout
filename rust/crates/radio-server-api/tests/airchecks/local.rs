//! Portage de `Api/AircheckApiTests.cs`.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::{Days, NaiveDate, TimeDelta};
use radio_contracts::{
    AircheckDayDto, AircheckSettingsDto, AircheckSettingsUpdateDto, AudioLoggerStatusDto, StreamCodec, aircheck_conventions as rules, json,
};
use radio_server_data::{ServerSettingRow, params};
use radio_server_encoders::{AircheckCatalog, AudioLogger};
use serde_json::json as value;

use crate::common::station::{Bench, Setup};
use crate::common::{Http, audit};
use crate::{PARIS, S, bytes, logger, utc, write, yesterday};

/// Avant-hier complet sauf 03h, hier complet, « aujourd'hui » : 07h incomplete (serveur demarre en cours d'heure), 08h et 09h completes, 10h en cours. Le jour du test
/// est la veille du vrai : rien n'y bouge.
struct World {
    bench: Bench,
    root: PathBuf,
    today: NaiveDate,
    logger: Arc<AudioLogger>,
}

const FULL: usize = 1_200_000;

impl World {
    async fn new() -> Self {
        let setup = Setup::new().await;
        let root = setup.database.dir.join("piges");
        let today = yesterday();
        let now = utc(today, 10, 30);
        let bare = AircheckCatalog::new(&root, "RADIO", PARIS, StreamCodec::Mp3, None);
        let put = |day, hour, size| write(&bare, day, hour, &bytes(size, hour as usize));
        for hour in 0..24 {
            if hour != 3 {
                put(today - Days::new(2), hour, FULL);
            }
            put(today - Days::new(1), hour, FULL);
        }
        for (hour, size) in [(7, 300_000), (8, FULL), (9, 1_300_000)] {
            put(today, hour, size);
        }
        let current = put(today, 10, 200_000).to_str().unwrap().to_owned();
        // L'heure en cours vient d'un etat fabrique : le logger ne tourne pas.
        let status = move || {
            Some(AudioLoggerStatusDto {
                is_recording: true,
                current_file: Some(current.clone()),
                current_file_started_utc: Some(now - TimeDelta::minutes(30)),
                bytes_written: 200_000,
                files_kept: 52,
                free_disk_bytes: 1 << 40,
                ..Default::default()
            })
        };
        let catalog = AircheckCatalog::new(&root, "RADIO", PARIS, StreamCodec::Mp3, Some(Arc::new(status)));
        let logger = Arc::new(logger(&root, now));
        let mine = logger.clone();
        let bench = setup
            .start_with(|r| {
                r.airchecks = Some(Arc::new(catalog));
                r.audio_logger = Some(mine);
            })
            .await;
        World {
            bench,
            root,
            today,
            logger,
        }
    }

    fn day(&self, ago: u64) -> NaiveDate {
        self.today - Days::new(ago)
    }

    fn folder(&self, ago: u64) -> PathBuf {
        self.root.join("RADIO").join(self.day(ago).to_string())
    }

    async fn setting(&self, key: &str) -> Option<String> {
        let mut db = self.bench.database.db.context();
        let row = db.query::<ServerSettingRow>().filter("`Key` = ?", params![key]).first().await;
        row.unwrap().map(|r| r.value)
    }

    /// (compte, detail) des reglages de piges traces, tous reussis.
    async fn settings_audit(&self) -> Vec<(String, String)> {
        let rows = audit(&self.bench.database.db, "airchecks.settings").await;
        assert!(rows.iter().all(|r| r.success));
        rows.into_iter().map(|r| (r.user, r.details.unwrap())).collect()
    }
}

fn hour(day: NaiveDate, hour: i32) -> String {
    format!("{S}/airchecks/{day}/{hour}")
}

async fn list(http: &Http, from: NaiveDate, to: NaiveDate) -> Vec<AircheckDayDto> {
    http.get(&format!("{S}/airchecks?from={from}&to={to}")).await.dto()
}

async fn settings(http: &Http) -> AircheckSettingsDto {
    http.get(&format!("{S}/airchecks/settings")).await.dto()
}

async fn save(http: &Http, days: i32, kbps: Option<i32>) -> crate::common::wire::Answer {
    let mut body = value!({ "retentionDays": days });
    if let Some(kbps) = kbps {
        body["bitrateKbps"] = kbps.into();
    }
    http.put(&format!("{S}/airchecks/settings"), body).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listing_shows_existing_hours_with_flags_newest_day_first_for_hosts_only() {
    let w = World::new().await;
    let julie = w.bench.login("julie").await;
    let days = list(&julie, w.day(10), w.today + Days::new(1)).await;
    assert_eq!(days.iter().map(|d| d.local_date).collect::<Vec<_>>(), [w.today, w.day(1), w.day(2)]);
    assert_eq!(
        days[2].hours.len(),
        23,
        "03h manque avant-hier : seules les heures qui existent sont listees"
    );
    assert!(days[1].hours.iter().all(|h| h.is_complete && !h.is_recording));
    let today = &days[0].hours;
    let seen: Vec<_> = today.iter().map(|h| (h.hour, h.is_complete, h.is_recording)).collect();
    // 07h : 300 Ko, le serveur a demarre en cours d'heure.
    assert_eq!(seen, [(7, false, false), (8, true, false), (9, true, false), (10, false, true)]);
    assert_eq!(today[1].file_name, format!("RADIO_{}_08h.mp3", w.today));
    assert_eq!(today[1].started_utc, Some(utc(w.today, 8, 0)));
    assert_eq!(today[3].size_bytes, 200_000);
    assert_eq!(today[3].started_utc, Some(utc(w.today, 10, 0)), "debut reel de l'enregistrement");

    let one = list(&julie, w.day(1), w.day(1)).await;
    assert_eq!(one.iter().map(|d| d.local_date).collect::<Vec<_>>(), [w.day(1)]);
    // Sans bornes : le serveur prend la journee locale de la station et la retention maximale.
    let all: Vec<AircheckDayDto> = julie.get(&format!("{S}/airchecks")).await.dto();
    assert_eq!(all.len(), 3);
    let backwards = format!("{S}/airchecks?from={}&to={}", w.today, w.day(5));
    julie.get(&backwards).await.refusal(400);

    let visitor = w.bench.login("visiteur").await;
    visitor
        .get(&format!("{S}/airchecks?from={}&to={}", w.day(1), w.today))
        .await
        .refusal(403);
    visitor.get(&format!("{S}/airchecks/settings")).await.refusal(403);
    w.bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn download_streams_the_file_with_ranges_names_it_refuses_the_current_hour_and_audits() {
    let w = World::new().await;
    let julie = w.bench.login("julie").await;
    let expected = bytes(FULL, 21);
    let target = hour(w.day(1), 21);
    let name = format!("RADIO_{}_21h.mp3", w.day(1));

    let full = julie.get(&target).await;
    assert_eq!(full.status, 200);
    assert_eq!(full.header("content-type"), Some("audio/mpeg"));
    assert!(full.header("content-disposition").unwrap().contains(&name));
    assert_eq!(full.header("accept-ranges"), Some("bytes"));
    assert!(full.body == expected);

    let partial = julie.with("Range", "bytes=1000-1999").get(&target).await;
    assert_eq!(partial.status, 206, "une reprise ou un lecteur qui se deplace demandent une plage");
    assert!(partial.body == expected[1000..2000]);
    // La reprise du poste : la fin du fichier.
    let end = julie.with("Range", "bytes=700000-").get(&target).await;
    assert_eq!(end.header("content-range"), Some(&*format!("bytes 700000-{}/{FULL}", FULL - 1)));
    assert!(end.status == 206 && end.body == expected[700_000..]);

    let current = julie.get(&hour(w.today, 10)).await.refusal(409);
    assert!(current.error.contains("en cours"), "{}", current.error);
    assert!(current.detail.unwrap().contains("prochaine heure ronde"));
    assert_eq!(julie.get(&hour(w.day(2), 3)).await.status, 404, "03h manque avant-hier");
    julie.get(&hour(w.today, 24)).await.refusal(400);
    // Une heure incomplete reste telechargeable : c'est de l'antenne.
    assert_eq!(julie.get(&hour(w.today, 7)).await.status, 200);

    let visitor = w.bench.login("visiteur").await;
    visitor.get(&target).await.refusal(403);

    let rows = audit(&w.bench.database.db, "airchecks.download").await;
    assert_eq!(
        rows.len(),
        2,
        "le fichier complet et l'heure incomplete ; une plage n'est pas auditee"
    );
    assert_eq!(rows[0].user, "julie");
    assert!(rows[0].details.as_deref().unwrap().contains(&name));
    w.bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_are_persisted_applied_to_the_logger_audited_and_guarded_by_role() {
    let w = World::new().await;
    let (julie, prog) = (w.bench.login("julie").await, w.bench.login("prog").await);
    let read = settings(&julie).await;
    assert_eq!(read.retention_days, 30);
    assert_eq!(read.root_directory, w.root.join("RADIO").to_str().unwrap());
    assert_eq!(read.files_kept, 23 + 24 + 4);
    assert_eq!(read.used_bytes, 47 * FULL as i64 + 300_000 + FULL as i64 + 1_300_000 + 200_000);
    assert!(read.free_bytes > 0);

    save(&julie, 45, None).await.refusal(403);
    assert_eq!(w.logger.retention_days(), 30, "rien n'a change");
    for bad in [0, 366, -3] {
        save(&prog, bad, None).await.refusal(400);
    }
    assert_eq!(save(&prog, 1, None).await.dto::<AircheckSettingsDto>().retention_days, 1);
    assert_eq!(w.logger.retention_days(), 1, "applique au logger sans redemarrage");
    assert_eq!(
        w.setting("logger.retentionDays:RADIO").await.as_deref(),
        Some("1"),
        "survit au redemarrage du serveur"
    );
    assert_eq!(settings(&julie).await.retention_days, 1);

    // Effet a la purge suivante (rotation horaire) : un jour de retention garde hier et aujourd'hui, avant-hier sort.
    assert!(w.folder(2).exists());
    let logger = w.logger.clone();
    let kept = tokio::task::spawn_blocking(move || logger.purge()).await.unwrap().unwrap();
    assert!(!w.folder(2).exists() && w.folder(1).exists());
    assert_eq!(kept, 24 + 4);
    assert_eq!(settings(&julie).await.files_kept, 28);

    let [(user, details)] = &w.settings_audit().await[..] else {
        panic!("un seul reglage trace")
    };
    assert!(user == "prog" && details.contains("30 → 1 jour"), "{user} : {details}");
    w.bench.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quality_is_persisted_applied_to_the_logger_without_restart_audited_validated_and_guarded_by_role() {
    let w = World::new().await;
    let (julie, prog) = (w.bench.login("julie").await, w.bench.login("prog").await);
    assert_eq!((settings(&julie).await.bitrate_kbps, w.logger.bitrate_kbps()), (128, 128));

    save(&julie, 30, Some(192)).await.refusal(403);
    for bad in [100, 0, -64, 48, 1000] {
        let refused = save(&prog, 30, Some(bad)).await.refusal(400);
        assert!(
            refused.error.contains("qualité"),
            "{bad} kb/s n'est pas un debit propose : {}",
            refused.error
        );
    }
    assert_eq!(w.logger.bitrate_kbps(), 128, "rien n'a change");
    let key = "logger.bitrateKbps:RADIO";
    assert_eq!(
        w.setting(key).await.as_deref(),
        Some("128"),
        "ecrite au demarrage, un refus n'y touche pas"
    );

    let saved: AircheckSettingsDto = save(&prog, 30, Some(192)).await.dto();
    assert_eq!((saved.bitrate_kbps, saved.retention_days), (192, 30));
    let applied = (w.logger.bitrate_kbps(), w.logger.retention_days());
    assert_eq!(applied, (192, 30), "le prochain fichier (heure ronde) sera encode a 192 kb/s");
    assert_eq!(w.setting(key).await.as_deref(), Some("192"));
    assert_eq!(settings(&julie).await.bitrate_kbps, 192);

    // Un client anterieur n'envoie que la retention : la qualite reste telle quelle.
    let legacy: AircheckSettingsDto = save(&prog, 45, None).await.dto();
    assert_eq!((legacy.retention_days, legacy.bitrate_kbps), (45, 192));
    assert_eq!(w.logger.bitrate_kbps(), 192);
    let both: AircheckSettingsDto = save(&prog, 30, Some(128)).await.dto();
    assert_eq!((both.bitrate_kbps, w.logger.retention_days()), (128, 30));

    // Un reglage inchange n'encombre pas la trace.
    let expected = [
        "qualité 128 → 192 kb/s",
        "rétention 30 → 45 jour(s)",
        "rétention 45 → 30 jour(s) · qualité 192 → 128 kb/s",
    ];
    assert_eq!(w.settings_audit().await, expected.map(|d| ("prog".to_owned(), d.to_owned())));
    w.bench.stop().await;
}

/// Ajout compatible du contrat : un serveur ou un client anterieur ne connait pas bitrateKbps.
#[test]
fn settings_without_the_quality_field_read_as_the_default_and_an_update_without_it_leaves_it_alone() {
    let read = r#"{"retentionDays":30,"rootDirectory":"/piges/RADIO","usedBytes":10,"freeBytes":20,"filesKept":3}"#;
    let read: AircheckSettingsDto = json::WEB.from_str(read).unwrap();
    assert_eq!((read.bitrate_kbps, read.retention_days), (128, 30));
    let update: AircheckSettingsUpdateDto = json::WEB.from_str(r#"{"retentionDays":45}"#).unwrap();
    assert_eq!(update.bitrate_kbps, None, "un client anterieur ne touche pas a la qualite");
    assert_eq!(rules::BITRATE_CHOICES, [64, 96, 128, 160, 192, 256, 320]);
    assert!(rules::is_valid_bitrate(128) && !rules::is_valid_bitrate(112), "pas de valeur libre");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_without_aircheck_catalog_answers_a_clear_404() {
    // --no-logger sans racine connue : les points d'entree existent et l'expliquent.
    let bench = Setup::new()
        .await
        .start_with(|r| (r.airchecks, r.audio_logger) = (None, None))
        .await;
    let julie = bench.login("julie").await;
    let refused = julie.get(&format!("{S}/airchecks")).await.refusal(404);
    assert_eq!(refused.error, "piges indisponibles");
    bench.stop().await;
}
