//! Heure complete, ecrans compris (complement ADR-0011 du 2026-09-30) : une heure principale dans laquelle les evenements inserent deux ecrans (95 s a :15, 80 s a :45)
//! est remplie a 60:00 moins les ecrans (≈ 57:05) et fait 60:00 au total a −5 s / +10 s ; rejouee par le vrai moteur avec les ecrans inseres comme l'action InsertList
//! les insere, le top suivant part a HH:00:00 sans titre coupe de plus de 10 s ni trou de plus de 5 s. Sans ecran, l'heure fait 60:00. Placement des ecrans dans la
//! projection, calcul des ecrans d'une heure.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::actions::{ActionList, EventSchedule, ScheduledEvent};
use radio_automation::{EntryRef, EntryTiming, Playlist, PlaylistEntry, air_time};
use radio_contracts::{ConflictSeverity, CuePointsDto, DateTime, InsertPosition, ItemKind, ScheduleConflictDto, ScheduleConflictKind};
use radio_server_core::scheduling::log_generator::{HOUR_MS, HourPlan, HourRequest, HourTiming, LogGenerator, PlannedEntry};
use radio_server_core::scheduling::screen_reservation::{
    ScreenBreak, ScreenHourSize, ScreenInsertion, ScreenList, ScreenPlacement, screen_planner,
};
use radio_server_data::Clock;

use super::air::*;
use super::data::*;
use super::scenario::{JINGLES, clock_by_name, h0, scenario_context, to_playlist};

const PUB15_MS: i32 = 95_000;
const PUB45_MS: i32 = 80_000;

fn two_screens() -> [ScreenBreak; 2] {
    [
        screen_break(1, "PUB15", "Écran pub H15", 15, PUB15_MS),
        screen_break(2, "PUB45", "Écran pub H45", 45, PUB45_MS),
    ]
}

fn with_screens(generator: &mut LogGenerator, hour: DateTime, clock: &Arc<Clock>, screens: &[ScreenBreak]) -> HourPlan {
    generator.generate_hour(HourRequest {
        hour_start_utc: hour,
        clock: Some(clock.clone()),
        screens,
        ..Default::default()
    })
}

#[test]
fn main_hour_reserves_the_screens_and_totals_sixty_minutes_within_the_window() {
    for name in ["MUSIQUE", "JOURNEE", "ELECTRO", "HABILLAGE"] {
        let clock = clock_by_name(name);
        for seed in [11, 23, 37] {
            let mut generator = LogGenerator::new(scenario_context(seed));
            let plan = with_screens(&mut generator, h0(), &clock, &two_screens());
            assert_eq!(plan.screens_ms(), PUB15_MS + PUB45_MS);
            let content = plan.planned_ms - plan.screens_ms();
            assert!(
                in_window(content - 3_425_000),
                "{name} graine {seed} : la principale fait ≈ 57:05 : 60:00 moins 1:35 et 1:20 d'ecrans : {content}"
            );
            assert!(
                in_window(plan.delta_ms),
                "{name} graine {seed} : 60:00 au total, ecrans compris, a −5 s / +10 s"
            );
            assert_eq!(plan.planned_ms, HOUR_MS + plan.delta_ms);
            let badly_filled =
                |c: &ScheduleConflictDto| matches!(c.kind, ScheduleConflictKind::HourUnderrun | ScheduleConflictKind::HourOverrun);
            assert!(!plan.conflicts.iter().any(badly_filled), "{:#?}", plan.conflicts);

            let without = generate(&mut generator, h0() + TimeDelta::hours(1), &clock);
            assert_eq!(without.screens_ms(), 0);
            assert!(in_window(without.delta_ms), "{name} graine {seed} : sans ecran, l'heure fait 60:00");
        }
    }
}

#[test]
fn screen_list_generation_ignores_reservations() {
    // Un ecran (liste separee avec duree cible) ne reserve rien : les ecrans ne s'inserent que dans la liste principale.
    let plan = LogGenerator::new(scenario_context(11)).generate_hour(HourRequest {
        hour_start_utc: h0(),
        clock: Some(clock("PUB", vec![fill(0, src(JINGLES))])),
        log_list_id: 7,
        target_ms: Some(60_000),
        screens: &two_screens(),
        ..Default::default()
    });
    assert_eq!(plan.screens_ms(), 0);
    assert!((55_000..=70_000).contains(&plan.planned_ms), "{}", plan.planned_ms);
}

// ------------------------------------------------------------------ projection : place des ecrans

/// Lignes de musique de 3:00.
fn three_minute_lines(count: usize) -> Vec<PlannedEntry> {
    let one = |i| PlannedEntry {
        kind: ItemKind::Music,
        title: format!("T{i}"),
        file_path: format!("/m/{i}"),
        duration_ms: 180_000,
        cues: CuePointsDto {
            cue_out_ms: Some(180_000),
            ..Default::default()
        },
        air_length_ms: 180_000,
        ..Default::default()
    };
    (0..count).map(one).collect()
}

fn project(lines: &mut [PlannedEntry], screens: &[ScreenBreak]) -> (i32, i32, Vec<ScheduleConflictDto>) {
    let mut conflicts = Vec::new();
    let timing = HourTiming::new(t0(), TimeSpan::from_secs(30)).screens(screens);
    let (planned, delta) = timing.apply(lines, &mut conflicts);
    (planned, delta, conflicts)
}

#[test]
fn projection_places_the_screen_where_insert_list_puts_it() {
    let rows = [
        (ScreenPlacement::AfterNext, 7, 21 * 60_000), // part a 16:00 pendant la ligne 5 (15:00-18:00) : apres la ligne 6
        (ScreenPlacement::AfterCurrent, 6, 18 * 60_000), // position Top : juste apres la ligne 5
    ];
    for (placement, first_shifted, natural_start) in rows {
        let mut lines = three_minute_lines(21);
        let screen = with(screen_break(1, "PUB15", "Écran", 16, PUB15_MS), |s| s.placement = placement);
        let (planned, delta, conflicts) = project(&mut lines, &[screen]);
        let start = |line: usize| lines[line].scheduled_at_utc;
        assert_eq!(
            start(first_shifted - 1),
            t0().add_ms(natural_start - 180_000),
            "{placement:?} : la ligne avant l'ecran n'a pas bouge"
        );
        assert_eq!(
            start(first_shifted),
            t0().add_ms(natural_start + i64::from(PUB15_MS)),
            "{placement:?} : l'ecran passe juste avant"
        );
        assert_eq!(planned, 21 * 180_000 + PUB15_MS);
        assert_eq!(delta, planned - HOUR_MS);
        let overruns: Vec<_> = conflicts.iter().filter(|c| c.kind == ScheduleConflictKind::HourOverrun).collect();
        assert_eq!(overruns.len(), 1);
        assert!(overruns[0].message.contains("écrans compris"), "{overruns:?}");
    }
}

#[test]
fn projection_starts_a_hard_screen_at_its_time_and_counts_leftover_screens_before_the_top() {
    let mut lines = three_minute_lines(19); // 57:00 de lignes
    let hard = with(screen_break(1, "PUB15", "Écran", 16, 60_000), |s| {
        s.placement = ScreenPlacement::AtTime
    });
    let (planned, ..) = project(&mut lines, &[hard, screen_break(2, "PUB59", "Écran de fin", 59, 30_000)]);
    // La ligne 5 (15:00) est coupee a 16:00, l'ecran joue 16:00-17:00, la ligne 6 part a 17:00.
    assert_eq!(lines[6].scheduled_at_utc, t0() + TimeDelta::minutes(17));
    // L'ecran de 59:00 part apres la derniere ligne (il n'a pas trouve sa place avant) et compte dans l'heure.
    let last = lines[18].scheduled_at_utc;
    assert_eq!(i64::from(planned), (last - t0()).num_milliseconds() + 180_000 + 30_000);
    assert_eq!(
        last,
        t0() + TimeDelta::minutes(17 + 12 * 3),
        "lignes 6 a 18 enchainees depuis 17:00"
    );
}

// ------------------------------------------------------------------ ecrans d'une heure : l'evenement fait foi

fn hourly(code: &str, minute: &str, lead_seconds: i32) -> ScreenInsertion {
    ScreenInsertion {
        list_code: code.into(),
        schedule: EventSchedule::hourly(minute, 0, lead_seconds),
        position: InsertPosition::Next,
        timing: EntryTiming::Normal,
        offset_seconds: 0,
        event_name: format!("Écran {code}"),
    }
}

fn screen_list(id: i32, code: &str, name: &str, target_ms: i32) -> ScreenList {
    ScreenList {
        id,
        code: code.into(),
        name: name.into(),
        target_ms: Some(target_ms),
    }
}

#[test]
fn planner_takes_planned_screen_hours_then_list_targets_and_flags_screens_nothing_inserts() {
    let hours = [0, 1, 2].map(|h| t0() + TimeDelta::hours(h)); // lundi 21/09 12:00 Paris
    let lists = [
        screen_list(1, "PUB15", "Écran pub H15", 95_000),
        screen_list(2, "PUB45", "Écran pub H45", 80_000),
        screen_list(3, "ORPHELIN", "Écran sans événement", 60_000),
    ];
    let insertions = [hourly("pub15", "15", 5), hourly("PUB45", "45", 0)];
    let size = |planned_ms, entries| ScreenHourSize { planned_ms, entries };
    let sizes = HashMap::from([
        ((1, hours[0]), size(97_000, 5)), // ecran genere : sa duree planifiee
        ((1, hours[1]), size(0, 0)),      // ecran genere vide : rien d'insere
        ((3, hours[0]), size(60_000, 3)), // planifie, mais aucun evenement ne l'insere
    ]);
    let has_clock = |list, hour| hour != hours[2] || list != 2;
    let plan = screen_planner::plan(&hours, paris(), &lists, &insertions, &sizes, has_clock);
    let found = |hour: usize| -> Vec<(String, i32, i32, bool)> {
        let screens = plan.for_hour(hours[hour], &[]);
        screens
            .into_iter()
            .map(|s| (s.code, s.offset_ms, s.length_ms, s.estimated))
            .collect()
    };
    let pub45 = || ("PUB45".to_owned(), 45 * 60_000, 80_000, true);
    assert_eq!(found(0), [("PUB15".to_owned(), 15 * 60_000 - 5_000, 97_000, false), pub45()]);
    assert_eq!(found(1), [pub45()], "l'ecran vide ne reserve rien");
    let last: Vec<_> = found(2).into_iter().map(|(code, _, length, _)| (code, length)).collect();
    assert_eq!(
        last,
        [("PUB15".to_owned(), 95_000)],
        "PUB45 n'a pas d'horloge a cette heure : rien a inserer"
    );
    assert_eq!(plan.not_inserted.keys().collect::<Vec<_>>(), [&hours[0]]);
    let conflicts = plan.conflicts(hours[0], paris(), &[]);
    assert_eq!(conflicts.len(), 1);
    let c = &conflicts[0];
    assert_eq!(
        (c.kind, c.severity),
        (ScheduleConflictKind::ScreenNotInserted, ConflictSeverity::Warning)
    );
    assert!(
        c.message.contains("Écran sans événement") && c.message.contains("12 h"),
        "{}",
        c.message
    );
    assert!(!c.message.contains("UTC"), "{}", c.message);
}

#[test]
fn planner_reads_hard_insertions_and_named_lists_and_ignores_disabled_events() {
    let actions = |text| ActionList::parse_text(text, None).unwrap();
    let event = |name: &str, minute, text| ScheduledEvent {
        name: name.into(),
        schedule: EventSchedule::hourly(minute, 0, 0),
        actions: actions(text),
        ..Default::default()
    };
    // Les noms se comparent sans casse : la table est en majuscules.
    let named = HashMap::from([("ECRANS".to_owned(), actions("InsertList list=PUB45; PlayNext"))]);
    let events = [
        event("Top", "0", "InsertList list=PUB15 timing=Hard offset=900"),
        event("Liste", "40", "RunList name=ecrans"),
        with(event("Coupe", "50", "InsertList list=PUB50"), |e| e.is_enabled = false),
    ];
    let insertions = screen_planner::from_events(&events, &named);
    let codes: Vec<_> = insertions.iter().map(|i| i.list_code.as_str()).collect();
    assert_eq!(codes, ["PUB15", "PUB45"]);
    let lists = [
        screen_list(1, "PUB15", "H15", 95_000),
        screen_list(2, "PUB45", "H45", 80_000),
        screen_list(3, "PUB50", "H50", 30_000),
    ];
    let plan = screen_planner::plan(&[t0()], paris(), &lists, &insertions, &HashMap::new(), |_, _| true);
    let screens = plan.for_hour(t0(), &[]);
    let found: Vec<_> = screens.iter().map(|s| (s.code.as_str(), s.offset_ms, s.placement)).collect();
    let expected = [
        ("PUB15", 15 * 60_000, ScreenPlacement::AtTime),
        ("PUB45", 40 * 60_000, ScreenPlacement::AfterNext),
    ];
    assert_eq!(found, expected);
}

// ------------------------------------------------------------------ rejeu d'antenne : ecrans inseres a :15 et :45

/// Lignes d'un ecran comme InsertList les pose : ouverture, spots, comblage, fermeture (sans segue : chaque ligne dure jusqu'a son cue-out).
fn screen(code: &str, lengths: &[i32]) -> Vec<PlaylistEntry> {
    let one = |(ms, i): (&i32, usize)| {
        let edge = i == 0 || i == lengths.len() - 1;
        let kind = if edge { ItemKind::Jingle } else { ItemKind::Ad };
        with(line(&format!("{code} {}", i + 1), kind, *ms), |l| {
            l.artist = String::new();
            l.cues.fade_out_ms = None;
            l.note = Some(code.into());
        })
    };
    lengths.iter().zip(0..).map(one).collect()
}

/// Insertion d'un ecran par l'action InsertList (position Next) : apres le premier element en attente, comme le serveur.
fn insert_list(playlist: &Playlist, lines: &[PlaylistEntry]) -> Vec<EntryRef> {
    let first = playlist.with(|list| list.iter().position(EntryRef::is_pending).map_or(list.len(), |first| first + 1));
    (first..).zip(lines).map(|(at, line)| playlist.insert(at, line.clone())).collect()
}

#[test]
fn a_screen_inserted_in_front_of_preloaded_lines_takes_a_player_and_starts_on_the_segue() {
    // Titre en fondu de 4 s, jingle « sur intro » (le suivant part 0,5 s apres lui), « Suite » deja prechargee dans le troisieme player. L'ecran insere a 10 s (InsertList,
    // position Next : apres le jingle) doit partir au segue du jingle ; il attendait la fin du fondu du titre (3,5 s de retard), faute de player libre.
    let mut sim = AirSimulation::new(h0());
    let lines = [
        segue(line("Titre", ItemKind::Music, 30_000), 26_000, 4_000),
        segue(line("Jingle", ItemKind::Jingle, 4_000), 500, 0),
        line("Suite", ItemKind::Music, 60_000),
        line("Encore", ItemKind::Music, 60_000),
    ];
    let ids = lines.map(|l| sim.playlist.append(l).id());
    let mut aired = Vec::new();
    sim.engine.play_next();
    sim.run_with(h0() + TimeDelta::seconds(60), |s| {
        if aired.is_empty() && s.now() >= h0() + TimeDelta::seconds(10) {
            aired = insert_list(&s.playlist, &screen("PUB15", &[5_000, 24_000, 3_000]));
        }
    });
    assert_starts(&sim, ids[1], h0().add_ms(26_000), 50);
    // L'ecran part au segue du jingle, pas a la fin du fondu du titre.
    assert_starts(&sim, aired[0].id(), h0().add_ms(26_500), 50);
    // « Suite » a rendu son player puis repart apres l'ecran, a l'heure.
    assert_starts(&sim, ids[2], h0().add_ms(26_500 + 32_000), 50);
}

#[test]
fn on_air_the_two_screens_fit_and_the_next_top_starts_on_the_hour() {
    let pub15 = screen("PUB15", &[1_000, 24_000, 3_000, 31_000, 30_000, 3_000, 3_000]);
    let pub45 = screen("PUB45", &[1_000, 24_000, 3_000, 31_000, 18_000, 3_000]);
    let length = |screen: &[PlaylistEntry]| -> i32 {
        let ms = screen
            .iter()
            .map(|e| air_time::line_ms(e.kind, Some(&e.file_path), &e.cues, e.duration_ms));
        ms.sum()
    };
    assert_eq!((length(&pub15), length(&pub45)), (PUB15_MS, PUB45_MS));
    for (name, seed) in [("JOURNEE", 11), ("MUSIQUE", 23), ("HABILLAGE", 37)] {
        let clock = clock_by_name(name);
        let mut generator = LogGenerator::new(scenario_context(seed));
        let top = h0() + TimeDelta::hours(1);
        let plan = with_screens(&mut generator, h0(), &clock, &two_screens());
        let next = with_screens(&mut generator, top, &clock, &two_screens());

        let mut sim = AirSimulation::new(h0());
        let lines = sim.playlist.insert_hour(h0(), to_playlist(&plan));
        // Evenements d'ecran a :15 et :45 (action InsertList, position Next), heure suivante chargee a H:45 comme le chargeur.
        let mut due = [(15, &pub15), (45, &pub45)].into_iter().peekable();
        let mut aired = Vec::new();
        let mut top_line = 0;
        let mut watch = TopWatch::default();
        sim.engine.play_next();
        sim.run_with(top + TimeDelta::seconds(20), |s| {
            if let Some((_, screen)) = due.next_if(|(minute, _)| s.now() >= h0() + TimeDelta::minutes(*minute)) {
                aired.extend(insert_list(&s.playlist, screen));
            }
            if top_line == 0 && s.now() >= top - TimeDelta::minutes(15) {
                top_line = s.playlist.insert_hour(top, to_playlist(&next))[0].id();
            }
            // Au top : trou (rien a enchainer depuis) ou reste de l'heure, ecrans compris.
            watch.observe(s, &[top]);
        });

        assert_eq!(aired.len(), 13);
        assert!(
            aired.iter().all(|e| sim.start_of(e.id()).is_some()),
            "{name} : les deux ecrans sont passes dans l'heure"
        );
        let real = watch.end_offset[&top];
        println!("{name} : plan {} ms, fin reelle {real} ms", plan.delta_ms);
        assert!(real >= -5_000, "{name} : jamais plus de 5 s de trou avant le top : {real}");
        assert!(real <= 10_000, "{name} : au plus 10 s coupees en fondu par le top : {real}");
        assert!(
            (real - i64::from(plan.delta_ms)).abs() <= 1000,
            "{name} : la projection place les ecrans ou l'antenne les joue : la fin reelle est celle du plan"
        );
        let (drift, title) = worst_drift(&sim, lines.iter().zip(&plan.entries));
        assert!(
            drift < 1000,
            "{name} : chaque ligne de l'heure part a son heure projetee, ecrans compris ({title})"
        );
        assert_starts(&sim, top_line, top, 50);
    }
}
