//! Creneau d'horloge « Condition » de bout en bout sur SQLite (contrat 1.30, complement ADR-0011 du 2026-11-11) : chaque chemin qui lit une horloge pour derouler une
//! heure (generation, simulation, « Régénérer la suite ») lit aussi les cas ; une condition dont les cas ont disparu de la base s'ecrit en erreur sur chacun de ces
//! chemins ; un flash venu d'un cas est replace par « Régénérer la suite » et n'est jamais classe « plus prévu par l'horloge ».
//! Horloge du test : heure fixe :00, jingle, remplissage, condition a heure fixe :10 (en semaine de 06:30 a 14:15 : le flash ; sinon rien), remplissage.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::TimeDelta;
use radio_automation::{DateTimeSpans as _, EntryStatus, EntryTiming, PlaylistEntry};
use radio_contracts::{
    ClockSlotBranchDto, ClockSlotDto, ClockSlotKind, ConflictSeverity, DateTime, ItemKind, LogHourDto, ScheduleConflictDto,
    ScheduleConflictKind, clock_conditions,
};
use radio_server_core::scheduling::log_generator::PlannedEntry;
use radio_server_core::scheduling::log_loader::{LoaderPlaylist, RegenerateRequest};
use radio_server_core::scheduling::scheduling_service::{Author, GenerationOptions, TailRequest};
use radio_server_core::scheduling::{LogLoader, SchedulingService};
use radio_server_data::{ClockSlotBranch, MediaItem, params};
use radio_server_encoders::UtcNow;

use super::common::{TestDatabase, add_station, item};
use super::data::*;
use super::support::MemoryStore;

struct Radio {
    database: TestDatabase,
    service: SchedulingService,
    station: i32,
    music: i32,
    jingle: i64,
    flash: i64,
}

fn after(minutes: i64) -> DateTime {
    t0() + TimeDelta::minutes(minutes)
}

fn seeded(seed: i32) -> GenerationOptions {
    GenerationOptions {
        seed: Some(seed),
        ..Default::default()
    }
}

/// En semaine de 06:30 a 14:15.
fn until_quarter_past_two(kind: ClockSlotKind) -> ClockSlotBranchDto {
    ClockSlotBranchDto {
        days_mask: WEEK_DAYS,
        from_minute: 6 * 60 + 30,
        to_minute: 14 * 60 + 15,
        kind: Some(kind),
        ..Default::default()
    }
}

fn slot(kind: ClockSlotKind, label: &str) -> ClockSlotDto {
    ClockSlotDto {
        kind,
        label: Some(label.into()),
        ..Default::default()
    }
}

/// Repere de l'heure pile, heure fixe.
fn top_of_hour() -> ClockSlotDto {
    ClockSlotDto {
        kind: ClockSlotKind::Marker,
        timing: 1,
        ..Default::default()
    }
}

impl Radio {
    async fn new() -> Self {
        let database = TestDatabase::new().await;
        let station = add_station(&database.db, "RADIO").await;
        let category = async |code, name, kind| kind_category(&database.db, station, code, name, kind, None).await;
        let music = category("MUS", "Musique", ItemKind::Music).await;
        let jingles = category("JIN", "Jingles", ItemKind::Jingle).await;
        let news = category("INF", "Informations", ItemKind::News).await;
        let song = |i: i32| {
            let ms = (180 + (i * 7) % 61) * 1000;
            let base = item(
                station,
                &format!("Artiste {:03}", i % 60),
                &format!("Titre {i:04}"),
                &format!("/m/{i:06}.flac"),
            );
            MediaItem {
                category_id: Some(music),
                kind: ItemKind::Music,
                album: Some(format!("Album {}", i / 12)),
                energy: Some(1 + i % 10),
                duration_ms: ms,
                auto_cue_out_ms: Some(ms),
                auto_segue_ms: Some(ms - 4000),
                ..base
            }
        };
        let short = |category, kind, title: &str, path: &str, duration_ms| MediaItem {
            category_id: Some(category),
            kind,
            duration_ms,
            ..item(station, "", title, path)
        };
        let mut items: Vec<MediaItem> = (0..400).map(song).collect();
        items.push(short(jingles, ItemKind::Jingle, "Jingle", "/j/0.wav", 8000));
        items.push(short(news, ItemKind::News, "Flash info", "/i/flash.wav", 60_000));
        database.db.context().add_range(&mut items).await.unwrap();
        Radio {
            service: SchedulingService::new(database.db.clone()),
            station,
            music,
            jingle: items[400].id,
            flash: items[401].id,
            database,
        }
    }

    /// Avec l'horloge du test sur toute la grille.
    async fn programmed() -> Self {
        let radio = Self::new().await;
        let clock_id = radio.save_clock(0).await;
        radio.service.set_grid(radio.station, &every_hour(clock_id)).await.unwrap();
        radio
    }

    fn fill(&self) -> ClockSlotDto {
        ClockSlotDto {
            source: src_dto(self.music),
            ..slot(ClockSlotKind::Fill, "Musique")
        }
    }

    async fn save_clock(&self, id: i32) -> i32 {
        let flash = ClockSlotBranchDto {
            media_item_id: Some(self.flash),
            ..until_quarter_past_two(ClockSlotKind::Item)
        };
        let slots = vec![
            top_of_hour(),
            ClockSlotDto {
                media_item_id: Some(self.jingle),
                ..slot(ClockSlotKind::Item, "Jingle")
            },
            self.fill(),
            ClockSlotDto {
                offset_ms: 10 * 60_000,
                timing: 1,
                branches: Some(vec![flash]),
                ..slot(ClockSlotKind::Condition, "Flash")
            },
            self.fill(),
        ];
        let clock = with(clock_dto(self.station, "COND", "Flash selon l'heure", slots), |c| c.id = id);
        self.service.save_clock(&clock, None).await.unwrap().id
    }

    async fn hour(&self, hour: DateTime) -> LogHourDto {
        self.service.hour(self.station, hour, 0).await.unwrap().unwrap()
    }

    async fn simulated_conflicts(&self) -> Vec<ScheduleConflictDto> {
        let hours = self.service.simulate(self.station, t0(), after(60), Some(3)).await.unwrap();
        assert_eq!(hours.len(), 1);
        hours.into_iter().flat_map(|h| h.conflicts).collect()
    }

    /// La suite d'une heure ou le flash doit etre replace.
    fn tail(&self, at_ms: i32, until_ms: Option<i32>) -> TailRequest {
        TailRequest {
            at_ms,
            until_ms,
            obligations: [(self.flash, 0)].into_iter().collect(),
            seed: Some(5),
            ..Default::default()
        }
    }
}

fn errors(conflicts: &[ScheduleConflictDto]) -> Vec<&ScheduleConflictDto> {
    conflicts.iter().filter(|c| c.severity == ConflictSeverity::Error).collect()
}

#[tokio::test]
async fn generation_reads_the_cases_from_the_database_and_places_the_content_of_the_right_one() {
    let radio = Radio::programmed().await;
    // T0 : lundi 12:00 a Paris. A 12:10, 13:10 et 14:10 le flash est du ; a 15:10 la plage est finie (« Sinon : rien »).
    let report = radio.service.generate(radio.station, t0(), after(240), &seeded(3)).await.unwrap();
    assert_eq!(report.hours_generated, 4);
    assert_eq!(report.errors(), 0, "{:#?}", report.conflicts);
    let hours = radio.service.hours(radio.station, t0(), after(240), true, 0).await.unwrap();
    assert_eq!(hours.len(), 4);
    let flashes = |h: &LogHourDto| -> Vec<_> {
        let flashes = h.entries.iter().filter(|e| e.media_item_id == Some(radio.flash));
        flashes
            .map(|e| (e.kind, e.timing, e.fixed_time_utc, e.source_label.clone()))
            .collect()
    };
    let hard = EntryTiming::Hard.value();
    for h in &hours[..3] {
        let due = Some(h.hour_start_utc + TimeDelta::minutes(10));
        assert_eq!(
            flashes(h),
            [(ItemKind::News, hard, due, Some("Flash".to_owned()))],
            "heure de {}",
            h.hour_start_utc
        );
        assert!(in_window(h.delta_ms), "{}", h.delta_ms);
    }
    let last = &hours[3];
    assert_eq!(flashes(last), [], "15:10 : la plage est finie");
    let timed = last.entries.iter().filter(|e| e.timing != EntryTiming::Normal.value()).count();
    assert_eq!(timed, 1, "le top seulement : le créneau sans contenu ne pose aucune heure");
    assert!(in_window(last.delta_ms), "{}", last.delta_ms);
}

#[tokio::test]
async fn simulation_reads_the_cases_too() {
    let radio = Radio::programmed().await;
    let hours = radio.service.simulate(radio.station, t0(), after(240), Some(3)).await.unwrap();
    let others: Vec<_> = hours.iter().map(|h| h.entries - h.music_entries).collect();
    assert_eq!(others, [2, 2, 2, 1], "le jingle, et le flash tant que son cas vaut");
    for h in &hours {
        assert!(errors(&h.conflicts).is_empty(), "{:#?}", h.conflicts);
        assert!(in_window(h.delta_ms), "{}", h.delta_ms);
    }
}

#[tokio::test]
async fn the_tail_of_a_loaded_hour_reads_the_cases_and_places_the_flash_at_its_time() {
    let radio = Radio::programmed().await;
    let plan = async |at_ms| {
        radio
            .service
            .plan_loaded_tail(radio.station, t0(), &radio.tail(at_ms, None))
            .await
            .unwrap()
    };
    for at_ms in [0, 3 * 60_000 + 20_000, 9 * 60_000] {
        let tail = plan(at_ms).await;
        let flashes = tail.plan.entries.iter().filter(|e| e.media_item_id == Some(radio.flash));
        let flashes: Vec<_> = flashes.map(|e: &PlannedEntry| (e.timing, e.fixed_time_utc)).collect();
        assert_eq!(flashes, [(EntryTiming::Hard, Some(after(10)))], "reprise à {at_ms} ms");
        assert_eq!(tail.missing_obligations, [], "replacé");
        assert_eq!(tail.dropped_obligations, [], "replacé");
        let condition = tail.plan.slots.iter().find(|s| s.position == 3).unwrap();
        assert_eq!(condition.kind, ClockSlotKind::Item);
    }
    // Reprise apres 10:00, flash pas encore diffuse : il ouvre la suite.
    let late = plan(14 * 60_000).await;
    let first = &late.plan.entries[0];
    assert_eq!((first.media_item_id, first.timing), (Some(radio.flash), EntryTiming::Normal));
    assert_eq!(late.dropped_obligations, []);
}

#[tokio::test]
async fn a_flash_from_a_case_that_finds_no_room_is_missing_never_no_longer_planned_by_the_clock() {
    let radio = Radio::programmed().await;
    let plan = async |hour| {
        let request = radio.tail(2 * 60_000, Some(8 * 60_000));
        radio.service.plan_loaded_tail(radio.station, hour, &request).await.unwrap()
    };
    // La suite s'arrete a 08:00 (ligne gardee) : le flash de 10:00 ne peut pas y entrer. L'horloge le place a coup sur (son cas vaut a 12:10) : il manque de place avant
    // l'arret, il n'est pas « plus prévu par l'horloge ».
    let tail = plan(t0()).await;
    assert!(tail.plan.entries.iter().all(|e| e.media_item_id != Some(radio.flash)));
    assert_eq!(tail.missing_obligations, [(radio.flash, 0)]);
    assert_eq!(tail.dropped_obligations, []);

    // A 15:00 le cas ne vaut plus (« Sinon : rien ») : la, l'horloge ne le prevoit vraiment plus.
    let later = plan(after(180)).await;
    assert_eq!(later.missing_obligations, []);
    assert_eq!(later.dropped_obligations, [(radio.flash, 0)]);
}

#[tokio::test]
async fn cases_lost_in_the_database_are_written_as_an_error_on_every_path_that_unrolls_the_clock() {
    let radio = Radio::programmed().await;
    // Les cas disparaissent de la base (donnee abimee) : le creneau Condition reste, sans rien.
    let mut db = radio.database.db.context();
    assert_eq!(db.query::<ClockSlotBranch>().delete().await.unwrap(), 2);
    let clocks = radio.service.clocks(radio.station).await.unwrap();
    let branches = clocks[0].slots[3].branches.as_deref();
    assert_eq!(branches, Some(&[][..]), "le créneau est lu tel qu'il est : une condition sans cas");

    let assert_said = |conflicts: &[ScheduleConflictDto], path: &str| {
        let errors = errors(conflicts);
        assert_eq!(errors.len(), 1, "{path} : {errors:#?}");
        assert_eq!(errors[0].kind, ScheduleConflictKind::ItemUnavailable, "{path}");
        let message = "Le créneau « Flash » (condition) n'a aucun cas : rien n'a été programmé pour ce créneau.";
        assert_eq!(errors[0].message, message, "{path}");
        assert!(errors[0].advice.as_ref().unwrap().contains("HORLOGES"), "{path}");
    };
    let report = radio.service.generate(radio.station, t0(), after(60), &seeded(3)).await.unwrap();
    assert_said(&report.conflicts, "génération");
    assert_said(&radio.hour(t0()).await.conflicts, "heure enregistrée");
    assert_said(&radio.simulated_conflicts().await, "simulation");
    let request = TailRequest {
        at_ms: 60_000,
        seed: Some(5),
        ..Default::default()
    };
    let tail = radio.service.plan_loaded_tail(radio.station, t0(), &request).await.unwrap();
    assert_said(&tail.plan.conflicts, "régénérer la suite");

    // Reenregistree depuis un poste a jour avec ses cas : elle se deroule de nouveau.
    radio.save_clock(clocks[0].id).await;
    let conflicts = radio.simulated_conflicts().await;
    assert!(errors(&conflicts).is_empty(), "{conflicts:#?}");
}

#[tokio::test]
async fn replacing_a_line_drawn_by_a_case_draws_again_in_the_source_of_that_case() {
    let radio = Radio::new().await;
    let loud = with(src_dto(radio.music), |s| (s.energy_min, s.energy_max) = (Some(9), Some(10))); // deux titres sur dix
    let cases = vec![
        ClockSlotBranchDto {
            source: Some(loud),
            ..until_quarter_past_two(ClockSlotKind::Pick)
        },
        clock_conditions::otherwise(Some(ClockSlotKind::Item), Some(radio.jingle), None, None),
    ];
    let slots = vec![
        top_of_hour(),
        ClockSlotDto {
            branches: Some(cases),
            ..slot(ClockSlotKind::Condition, "Ouverture")
        },
        radio.fill(),
    ];
    let clock = clock_dto(radio.station, "FORT", "Titre fort selon l'heure", slots);
    let clock = radio.service.save_clock(&clock, None).await.unwrap();
    radio.service.set_grid(radio.station, &every_hour(clock.id)).await.unwrap();
    let mut db = radio.database.db.context();
    let items = db
        .query::<MediaItem>()
        .filter("`StationId` = ?", params![radio.station])
        .to_list()
        .await
        .unwrap();
    let energy: HashMap<i64, Option<i32>> = items.into_iter().map(|m| (m.id, m.energy)).collect();

    let report = radio.service.generate(radio.station, t0(), after(60), &seeded(3)).await.unwrap();
    assert_eq!(report.errors(), 0);
    let mut hour = radio.hour(t0()).await;
    let opening = |hour: &LogHourDto| hour.entries[0].media_item_id.unwrap();
    assert!(energy[&opening(&hour)] >= Some(9), "le cas tire dans sa source");
    // « Remplacer », plusieurs fois : toujours dans la source du cas (catégorie et filtre d'énergie), jamais dans toute la catégorie.
    for seed in 1..=8 {
        let was = opening(&hour);
        let (id, author) = (hour.entries[0].id, Author::default());
        let replaced = radio.service.replace_entry(radio.station, id, None, Some(seed), author, None);
        hour = replaced.await.unwrap();
        assert_ne!(opening(&hour), was);
        assert!(energy[&opening(&hour)] >= Some(9), "remplacement {seed}");
    }
}

// ------------------------------------------------------------------ « Régénérer la suite » avec une vraie playlist

/// L'antenne a joue les `played` premieres lignes de l'heure T0 et joue la suivante depuis 30 s : rend « maintenant ».
fn air(store: &MemoryStore, played: usize) -> DateTime {
    store.edit(|list| {
        let hour: Vec<_> = list.iter().filter(|e| e.log_hour_utc() == Some(t0())).collect();
        for line in &hour[..played] {
            line.update(|e| {
                e.status = EntryStatus::Played;
                e.started_at_utc = e.scheduled_at_utc;
                e.ended_at_utc = e.scheduled_at_utc.map(|at| at.plus(e.air_length()));
            });
        }
        hour[played].update(|e| {
            e.status = EntryStatus::Playing;
            e.started_at_utc = e.scheduled_at_utc;
            e.scheduled_at_utc.unwrap() + TimeDelta::seconds(30)
        })
    })
}

#[tokio::test]
async fn regenerating_the_rest_of_a_loaded_hour_puts_the_flash_of_the_case_back_at_its_time() {
    for played in [1, 2] {
        let radio = Radio::programmed().await;
        radio.service.generate(radio.station, t0(), after(120), &seeded(1)).await.unwrap();
        let memory = Arc::new(MemoryStore::new(radio.station, &radio.database.db));
        let store: Arc<dyn LoaderPlaylist> = memory.clone();
        let loader = LogLoader::new(radio.database.db.clone()).with_scheduling(radio.service.clone());
        loader
            .load_due_hours(radio.station, &store, t0(), TimeDelta::minutes(5))
            .await
            .unwrap();
        let next = loader.load_next_hour(radio.station, &store, after(10)).await.unwrap();
        assert_eq!(next.hour_start_utc, Some(after(60)));

        let flash = || -> PlaylistEntry {
            let mut flashes = memory.list();
            flashes.retain(|e| e.log_hour_utc == Some(t0()) && e.media_item_id == Some(radio.flash));
            assert_eq!(flashes.len(), 1, "une fois, pas deux");
            flashes.remove(0)
        };
        let before = flash();
        assert_eq!((before.timing, before.fixed_time_utc), (EntryTiming::Hard, Some(after(10))));
        let now = air(&memory, played);
        assert!(now < after(9), "le flash de 10:00 est encore à venir");

        let clock: UtcNow = Arc::new(move || now);
        let regenerate = async |confirmed, preview_token| {
            let request = RegenerateRequest {
                confirmed,
                preview_token,
                requested_by: Some("Sam".into()),
                requested_from: Some("10.0.0.12".into()),
                ..Default::default()
            };
            loader
                .regenerate_loaded_hour(radio.station, &store, t0(), &clock, &request)
                .await
                .unwrap()
        };
        let preview = regenerate(false, None).await;
        assert_eq!(preview.refusal, None);
        assert!(
            preview.replaced.iter().any(|l| l.playlist_entry_id == Some(before.id)),
            "le flash à venir fait partie de la suite"
        );
        let done = regenerate(true, preview.preview_token).await;
        assert_eq!(
            done.refusal, None,
            "le flash vient d'un cas de l'horloge : il est replacé, jamais « plus prévu »"
        );
        assert!(done.applied);
        let added = done.added.iter().filter(|l| l.title == "Flash info");
        assert_eq!(added.map(|l| l.start_utc).collect::<Vec<_>>(), [Some(after(10))]);

        let flash = flash();
        assert_ne!(flash.id, before.id, "la ligne a été tirée à nouveau");
        assert_eq!(
            (flash.status, flash.timing, flash.fixed_time_utc),
            (EntryStatus::Queued, EntryTiming::Hard, Some(after(10)))
        );
        let log = radio.hour(t0()).await;
        let logged = log.entries.iter().filter(|e| e.media_item_id == Some(radio.flash)).count();
        assert_eq!(logged, 1, "le log de l'heure suit la playlist");
    }
}
