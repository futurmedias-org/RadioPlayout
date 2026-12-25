//! Appartenance a plusieurs categories (complement ADR-0006 du 2026-11-17) vue par le generateur : un titre sans categorie secondaire est tire exactement comme avant
//! (meme graine, meme log, empreinte epinglee sur la branche principale), un titre secondaire dans une categorie peut etre tire par elle, et les separations restent
//! calculees sur le titre.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use chrono::{TimeDelta, Timelike as _};
use radio_contracts::{
    CategoryRuleDto, ClockSlotDto, ClockSlotKind, DateTime, GenerationReportDto, ItemKind, LogEntryDto, LogHourDto,
    MediaCategoryMembershipRequest, PickSourceDto,
};
use radio_server_core::MediaLibraryService;
use radio_server_core::scheduling::catalog::{Candidate, MediaCatalog};
use radio_server_core::scheduling::log_generator::{HourPlan, LogGenerator};
use radio_server_core::scheduling::rotation_selector::{CategoryRules, MAX_RELAX_LEVEL, PickRequest, RotationSelector};
use radio_server_core::scheduling::scheduling_service::GenerationOptions;
use radio_server_core::scheduling::separation_index::SeparationIndex;
use radio_server_core::scheduling::{DotnetRandom, SchedulingService};
use radio_server_data::{Category, CategoryRule, MediaItem, RotationRules, params};

use super::air::AirSimulation;
use super::common::{TestDatabase, add_station, item};
use super::data::*;
use super::scenario::{self, CLASSIQUES, CURRENT, RECURRENT, clock_by_name, h0, scenario_context, to_playlist};

/// Empreinte du log de 24 h de la station de test (graine 5), calculee sur la branche principale AVANT la fonctionnalite, avec ce meme test. Elle ne doit jamais changer
/// tant qu'aucun titre n'a de categorie secondaire.
const MAIN_LOG_FINGERPRINT: &str = "1A05C743A390C10F18579E60819B628A282FA0957F3F41353C91413F432C2AEC";

struct Radio {
    database: TestDatabase,
    service: SchedulingService,
    station: i32,
    hit: i32,
    club: i32,
    gold: i32,
    gold_sub: i32,
    spare: i32,
    jingle: i64,
}

fn slot(kind: ClockSlotKind, label: &str, source: PickSourceDto) -> ClockSlotDto {
    ClockSlotDto {
        kind,
        label: Some(label.into()),
        source,
        ..Default::default()
    }
}

fn marker_dto(offset_ms: i32, timing: i32) -> ClockSlotDto {
    ClockSlotDto {
        kind: ClockSlotKind::Marker,
        offset_ms,
        timing,
        ..Default::default()
    }
}

/// « O » de .NET pour une date relue de la base (sans fuseau, donc sans « Z » final).
fn round_trip(at: DateTime) -> String {
    let naive = at.naive();
    format!("{}.{:07}", naive.format("%Y-%m-%dT%H:%M:%S"), naive.nanosecond() / 100)
}

impl Radio {
    async fn new() -> Self {
        let database = TestDatabase::new().await;
        let station = add_station(&database.db, "RADIO").await;
        let category = async |code, name, kind, parent| kind_category(&database.db, station, code, name, kind, parent).await;
        let hit = category("HIT", "Courant", ItemKind::Music, None).await;
        let club = category("DANSE", "Danse", ItemKind::Music, None).await;
        let gold = category("GOLD", "Classiques", ItemKind::Music, None).await;
        let spare = category("RESERVE", "Réserve", ItemKind::Music, None).await;
        let jingles = category("JIN", "Jingles", ItemKind::Jingle, None).await;
        let gold_sub = category("GOLD80", "Classiques 80", ItemKind::Music, Some(gold)).await;
        let categories = [hit, hit, club, gold, gold_sub];
        let song = |i: i32| {
            let ms = (170 + (i * 11) % 71) * 1000;
            let base = item(
                station,
                &format!("Artiste {:03}", i % 70),
                &format!("Titre {i:04}"),
                &format!("/m/{i:05}.flac"),
            );
            MediaItem {
                category_id: Some(categories[i as usize % categories.len()]),
                kind: ItemKind::Music,
                album: Some(format!("Album {}", i / 9)),
                year: Some(1975 + i % 50),
                energy: Some(1 + i % 10),
                duration_ms: ms,
                auto_cue_out_ms: Some(ms),
                auto_segue_ms: Some(ms - 3500),
                last_played_at: (i % 3 == 0).then(|| t0() - TimeDelta::hours(30) + TimeDelta::minutes(i.into())),
                ..base
            }
        };
        let jingle = |j: i32| MediaItem {
            category_id: Some(jingles),
            kind: ItemKind::Jingle,
            duration_ms: 8000,
            ..item(station, "", &format!("Jingle {j}"), &format!("/j/{j}.wav"))
        };
        let mut items: Vec<MediaItem> = (0..400).map(song).chain((0..4).map(jingle)).collect();
        database.db.context().add_range(&mut items).await.unwrap();
        Radio {
            service: SchedulingService::new(database.db.clone()),
            database,
            station,
            hit,
            club,
            gold,
            gold_sub,
            spare,
            jingle: items[400].id,
        }
    }

    /// Horloge qui tire dans chaque categorie (sous-categorie comprise par GOLD), avec des regles de categorie et une heure souple.
    async fn program(&self) {
        let s = &self.service;
        let rules = with(s.rules(self.station).await.unwrap(), |r| {
            (r.title_separation_min, r.artist_separation_min) = (180, 45);
        });
        s.save_rules(self.station, &rules).await.unwrap();
        let club_rule = CategoryRuleDto {
            category_id: self.club,
            artist_separation_min: Some(60),
            max_per_hour: Some(3),
            ..Default::default()
        };
        let gold_rule = CategoryRuleDto {
            category_id: self.gold,
            title_separation_min: Some(240),
            ..Default::default()
        };
        for rule in [club_rule, gold_rule] {
            s.save_category_rule(&rule).await.unwrap();
        }
        use ClockSlotKind::{Fill, Item, Pick};
        let jingle = || {
            with(slot(Item, "Jingle", PickSourceDto::default()), |s| {
                s.media_item_id = Some(self.jingle)
            })
        };
        let slots = vec![
            marker_dto(0, 1),
            jingle(),
            slot(Pick, "Courant", src_dto(self.hit)),
            slot(Pick, "Danse", src_dto(self.club)),
            slot(Pick, "Classique", src_dto(self.gold)),
            slot(Pick, "Courant énergique", with(src_dto(self.hit), |s| s.energy_min = Some(6))),
            slot(Fill, "Danse", src_dto(self.club)),
            marker_dto(30 * 60_000, 2),
            jingle(),
            slot(Pick, "Classique 80", src_dto(self.gold_sub)),
            slot(Fill, "Courant", src_dto(self.hit)),
        ];
        let clock = clock_dto(self.station, "MULTI", "Toutes les couleurs", slots);
        let clock = s.save_clock(&clock, None).await.unwrap();
        s.set_grid(self.station, &every_hour(clock.id)).await.unwrap();
    }

    /// Programme la station et genere 24 h ; rend les heures et l'empreinte du log.
    async fn generate_day(&self) -> (Vec<LogHourDto>, String) {
        self.program().await;
        let end = t0() + TimeDelta::hours(24);
        let options = GenerationOptions {
            seed: Some(5),
            ..Default::default()
        };
        let report = self.service.generate(self.station, t0(), end, &options).await.unwrap();
        assert_eq!(report.hours_generated, 24);
        let hours = self.service.hours(self.station, t0(), end, true, 0).await.unwrap();
        let print = fingerprint(&describe(&hours, &report));
        (hours, print)
    }

    async fn music(&self, category: i32) -> Vec<i64> {
        let mut db = self.database.db.context();
        let items = db
            .query::<MediaItem>()
            .filter("`StationId` = ? AND `CategoryId` = ?", params![self.station, category])
            .order_by("`Id`");
        items.to_list().await.unwrap().into_iter().map(|m| m.id).collect()
    }

    async fn add_secondary(&self, category_id: i32, ids: impl IntoIterator<Item = i64>) {
        let request = MediaCategoryMembershipRequest {
            ids: ids.into_iter().collect(),
            category_id,
            ..Default::default()
        };
        let library = MediaLibraryService::new(&self.database.db);
        let result = library.set_secondary_category(self.station, &request).await.unwrap();
        assert!(result.refused.is_empty(), "{result:?}");
    }
}

/// Le log tel que l'antenne le recevra (element, instant, timing, source, note) et les conflits, ligne par ligne.
fn describe(hours: &[LogHourDto], report: &GenerationReportDto) -> String {
    let mut log = String::new();
    for h in hours {
        writeln!(log, "H {} {}", round_trip(h.hour_start_utc), h.delta_ms).unwrap();
        for e in &h.entries {
            let fields = [
                e.position.to_string(),
                e.media_item_id.map(|id| id.to_string()).unwrap_or_default(),
                e.title.clone(),
                round_trip(e.scheduled_at_utc),
                e.timing.to_string(),
                e.fixed_time_utc.map(round_trip).unwrap_or_default(),
                e.air_length_ms.to_string(),
                e.source_label.clone().unwrap_or_default(),
                e.note.clone().unwrap_or_default(),
            ];
            writeln!(log, "{}", fields.join("|")).unwrap();
        }
    }
    for c in &report.conflicts {
        let position = c.position.map(|p| p.to_string()).unwrap_or_default();
        // Les conflits viennent du rapport en mémoire, en UTC : « Z » final.
        let (at, detail) = (round_trip(c.hour_start_utc), c.detail.as_deref().unwrap_or_default());
        writeln!(log, "C {}|{}|{at}Z|{position}|{}|{detail}", c.kind, c.severity, c.message).unwrap();
    }
    log
}

#[tokio::test]
async fn without_secondary_categories_the_log_is_identical_to_the_main_branch() {
    let (_, print) = Radio::new().await.generate_day().await;
    assert_eq!(
        print, MAIN_LOG_FINGERPRINT,
        "sans categorie secondaire, meme graine, meme log que la branche principale"
    );
}

#[tokio::test]
async fn secondary_categories_that_no_source_draws_from_leave_the_log_identical() {
    // Une categorie secondaire que rien ne tire (ni horloge, ni sequence) : le catalogue la connait, le tirage ne la voit jamais.
    let radio = Radio::new().await;
    let hits = radio.music(radio.hit).await.into_iter().step_by(2);
    radio.add_secondary(radio.spare, hits.chain(radio.music(radio.gold).await)).await;
    assert_eq!(radio.generate_day().await.1, MAIN_LOG_FINGERPRINT);
}

#[tokio::test]
async fn each_category_draws_the_title_and_separation_stays_on_the_title() {
    // Un tiers des titres « Courant » sont aussi « Danse », et quelques « Classiques » aussi « Courant ».
    let radio = Radio::new().await;
    let also_dance: HashSet<i64> = radio.music(radio.hit).await.into_iter().step_by(3).collect();
    radio.add_secondary(radio.club, also_dance.iter().copied()).await;
    radio
        .add_secondary(radio.hit, radio.music(radio.gold).await.into_iter().take(10))
        .await;
    let (hours, print) = radio.generate_day().await;
    assert_ne!(
        print, MAIN_LOG_FINGERPRINT,
        "les categories tirent maintenant aussi leurs titres secondaires"
    );

    let mut entries: Vec<&LogEntryDto> = hours
        .iter()
        .flat_map(|h| &h.entries)
        .filter(|e| e.kind == ItemKind::Music)
        .collect();
    entries.sort_by_key(|e| e.scheduled_at_utc);
    let label = |e: &LogEntryDto| e.source_label.clone().unwrap();
    for source in ["Danse", "Courant"] {
        let mut drawn = entries.iter().filter(|e| label(e) == source);
        assert!(
            drawn.any(|e| also_dance.contains(&e.media_item_id.unwrap())),
            "« {source} » tire des titres rangés dans « Courant » et aussi « Danse »"
        );
    }

    let mut by_title: HashMap<i64, Vec<&LogEntryDto>> = HashMap::new();
    for e in entries {
        by_title.entry(e.media_item_id.unwrap()).or_default().push(e);
    }
    // Separation sur le titre : jamais deux passages a moins de 3 h, quelle que soit la categorie qui l'a tire, sauf regles ignorees (note de la ligne).
    for pair in by_title.values().flat_map(|passes| passes.windows(2)) {
        let apart = pair[1].scheduled_at_utc - pair[0].scheduled_at_utc >= TimeDelta::hours(3);
        assert!(
            apart || pair[1].note.as_ref().is_some_and(|n| !n.is_empty()),
            "{} : {} {} puis {} {}",
            pair[1].title,
            label(pair[0]),
            pair[0].scheduled_at_utc,
            label(pair[1]),
            pair[1].scheduled_at_utc
        );
    }
    let both =
        |passes: &&Vec<&LogEntryDto>| passes.iter().any(|e| label(e) == "Danse") && passes.iter().any(|e| label(e).starts_with("Courant"));
    let crossed = by_title.values().filter(both).count();
    assert!(crossed > 0, "des titres passent par leurs deux categories dans la journee");
}

fn also(c: Candidate, secondary: &[i32]) -> Candidate {
    with(c, |c| c.secondary_category_ids = secondary.to_vec())
}

#[test]
fn six_hours_with_secondary_categories_play_on_the_real_engine_without_gap_late_top_or_title_repeated_too_soon() {
    // Station de rejeu d'antenne : un classique sur trois est aussi « courant » (jamais diffuse : en tete de l'ordre), un courant sur quatre aussi « recurrent » ; les
    // autres courants sont passes il y a 30 h, hors de toute separation.
    let station = scenario::library(7).into_iter().map(|c| match c.category_id {
        Some(CLASSIQUES) if c.id % 3 == 0 => also(c, &[CURRENT]),
        Some(CURRENT) => {
            let secondary: &[i32] = if c.id % 4 == 0 { &[RECURRENT] } else { &[] };
            also(c, secondary).with_last_ref(Some(h0() - TimeDelta::hours(30)))
        }
        _ => c,
    });
    // Memes regles que la station de rejeu, autre catalogue.
    let mut generator = LogGenerator::new(with(scenario_context(23), |c| c.catalog = catalog(station)));
    let names = ["JOURNEE", "MUSIQUE", "HABILLAGE", "JOURNEE", "MUSIQUE", "JOURNEE"];
    let hour = |h| h0() + TimeDelta::hours(h);
    let plans: Vec<HourPlan> = (0..)
        .zip(names)
        .map(|(h, name)| generate(&mut generator, hour(h), &clock_by_name(name)))
        .collect();
    let current = format!("cat {CURRENT}");
    let crossed = plans.iter().flat_map(|p| &p.entries).any(|e| {
        let secondary = e.candidate.as_ref().is_some_and(|c| !c.secondary_category_ids.is_empty());
        secondary && e.source_label.as_ref() == Some(&current) && e.category_id == Some(CLASSIQUES)
    });
    assert!(crossed, "un classique est tire par la categorie courant");

    let mut sim = AirSimulation::new(h0());
    let load = |s: &AirSimulation, plan: &HourPlan| s.playlist.insert_hour(plan.hour_start_utc, to_playlist(plan))[0].id();
    let mut top_lines = vec![load(&sim, &plans[0])];
    let (mut longest, mut idle_since) = (TimeDelta::zero(), None);
    sim.engine.play_next();
    let end = hour(5) + TimeDelta::minutes(30);
    sim.run_with(end, |s| {
        let next = plans.get(top_lines.len());
        if let Some(plan) = next.filter(|p| s.now() >= p.hour_start_utc - TimeDelta::minutes(15)) {
            top_lines.push(load(s, plan));
        }
        if s.engine.current().is_none() || s.engine.current_remaining() == radio_audio::TimeSpan::ZERO {
            idle_since.get_or_insert(s.now());
        } else if let Some(since) = idle_since.take() {
            longest = longest.max(s.now() - since);
        }
    });

    assert!(longest < TimeDelta::seconds(10), "aucun silence a l'antenne : {longest}");
    for (plan, line) in plans.iter().zip(&top_lines).skip(1) {
        super::air::assert_starts(&sim, *line, plan.hour_start_utc, 50);
    }
    // Sur ce qui a reellement joue : un titre ne repasse pas avant 2 h (separation titre de la station) sans que la ligne le dise.
    let mut played = sim.list();
    played.retain(|e| e.kind == ItemKind::Music && e.started_at_utc.is_some());
    played.sort_by_key(|e| e.started_at_utc);
    assert!(played.len() > 60, "{}", played.len());
    let relaxed = plans.iter().flat_map(|p| &p.entries).filter(|e| e.note.is_some());
    let relaxed: HashSet<Option<i64>> = relaxed.map(|e| e.media_item_id).collect();
    let mut last: HashMap<Option<i64>, DateTime> = HashMap::new();
    for e in &played {
        let start = e.started_at_utc.unwrap();
        if last
            .insert(e.media_item_id, start)
            .is_some_and(|before| start - before < TimeDelta::hours(2))
        {
            assert!(
                relaxed.contains(&e.media_item_id),
                "« {} » repasse a {start} : seulement si la ligne dit que les regles ont ete assouplies",
                e.title
            );
        }
    }
}

// ------------------------------------------------------------------ catalogue et selecteur, en memoire

#[test]
fn a_source_matches_the_primary_or_a_secondary_category_including_sub_categories() {
    let category = |id, code: &str, parent_id| Category {
        id,
        code: code.into(),
        parent_id,
        ..Default::default()
    };
    let categories = [
        category(1, "HIT", None),
        category(2, "DANSE", None),
        category(3, "GOLD", None),
        category(4, "GOLD80", Some(3)),
    ];
    let mut catalog = catalog([also(cand(1, "A", "X", 200), &[2, 4]), of_two(cand(2, "B", "Y", 200))]).with_categories(&categories);
    assert_eq!(matching(&mut catalog, &src(1)), [1]);
    assert_eq!(matching(&mut catalog, &src(2)), [1, 2]);
    assert_eq!(
        matching(&mut catalog, &src(3)),
        [1],
        "GOLD tire sa sous-categorie GOLD80, ou le titre est en secondaire"
    );
    assert_eq!(catalog.pool_size(&src(2)), 2);
    let recent = with(src(1), |s| s.year_from = Some(2000));
    assert_eq!(
        catalog.pool_size(&recent),
        0,
        "les autres filtres de la source s'appliquent toujours"
    );
}

/// Range dans la categorie 2.
fn of_two(c: Candidate) -> Candidate {
    with(c, |c| c.category_id = Some(2))
}

/// Vingt tirages dans la categorie 2 : element, palier, regles enfreintes.
fn draw(
    items: &[&Arc<Candidate>],
    history: &SeparationIndex,
    rules: RotationRules,
    caps: &CategoryRules,
    counts: Option<&HashMap<i32, i32>>,
) -> Vec<(i64, i32, Option<String>)> {
    let rules = with(rules, |r| {
        r.no_consecutive_slow = false;
        r.random_window_percent = 100;
    });
    let source = src(2);
    let mut selector = RotationSelector {
        catalog: &mut MediaCatalog::new(items.iter().map(|c| Arc::clone(c))),
        history,
        rules: &rules,
        category_rules: caps,
        rng: &mut DotnetRandom::new(1),
    };
    let request = with(PickRequest::new(&source, t0(), t0().in_zone(paris())), |r| {
        r.hour_category_counts = counts
    });
    let mut one = || {
        let o = selector.pick(&request);
        (o.item.unwrap().id, o.relax_level, o.violations)
    };
    (0..20).map(|_| one()).collect()
}

#[test]
fn a_title_that_just_played_in_one_category_is_kept_out_of_the_other() {
    let a = Arc::new(also(cand(1, "A", "X", 200), &[2]));
    let b = Arc::new(of_two(cand(2, "B", "Y", 200)));
    let mut history = SeparationIndex::new();
    history.record(&a, t0() - TimeDelta::minutes(30)); // passe il y a 30 min, tire par HIT
    let drawn = |items: &[&Arc<Candidate>]| draw(items, &history, rules_of(0, 180, 0), &CategoryRules::new(), None);
    assert!(
        drawn(&[&a, &b]).iter().all(|(id, ..)| *id == 2),
        "DANSE ne le reprend pas : la separation est celle du titre"
    );
    let (id, level, violations) = &drawn(&[&a])[0];
    assert_eq!(
        (*id, *level),
        (1, MAX_RELAX_LEVEL),
        "seul dans DANSE, il ne passe qu'en ignorant les regles, et c'est dit"
    );
    assert!(violations.as_ref().unwrap().contains("même titre"));
}

#[test]
fn category_rules_and_caps_follow_the_primary_category_wherever_the_title_is_drawn() {
    let a = Arc::new(also(cand(1, "A", "X", 200), &[2])); // range dans HIT, aussi dans DANSE
    let c = Arc::new(of_two(cand(3, "C", "Z", 200)));
    let cap = CategoryRule {
        category_id: 2,
        max_per_hour: Some(1),
        ..Default::default()
    };
    let counts = HashMap::from([(2, 1)]); // plafond de DANSE atteint dans l'heure
    let caps = CategoryRules::from([(2, cap)]);
    let drawn = draw(&[&a, &c], &SeparationIndex::new(), rules_of(0, 0, 0), &caps, Some(&counts));
    assert!(
        drawn.iter().all(|(id, ..)| *id == 1),
        "le plafond de DANSE s'applique aux titres ranges dans DANSE, pas a ceux qui y sont en secondaire"
    );
}
