//! Ecrans dans l'heure (complement ADR-0011 du 2026-09-30, retour : « je n'ai pas les écrans pubs H15 et H45 ») : un creneau « Écran (liste séparée) » recopie les
//! lignes de l'heure de l'ecran a sa place dans l'heure principale, comme l'AllFromSubPlaylist de mAirList. Lignes a la bonne place et marquees de leur liste, total
//! 60:00 a −5 s / +10 s ecrans compris, ecran a heure fixe parti a 15:00 pile (le bloc d'avant vise 15:00), ecran enchaine derriere le bloc musical, ecran absent ecrit
//! sans reservation perdue, ecran pub vide sans repere orphelin, heure d'un creneau donnee a son premier element seulement ; rejeu moteur : l'ecran part a 15:00 et le
//! top suivant a HH:00:00.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{Days, TimeDelta};
use radio_automation::EntryTiming;
use radio_contracts::{ConflictSeverity, DateTime, ItemKind, ScheduleConflictDto, ScheduleConflictKind, schedule_conflict_text};
use radio_server_core::scheduling::log_generator::{CampaignBooking, HOUR_MS, HourPlan, HourRequest, LogGenerator, PlannedEntry};
use radio_server_core::scheduling::screen_reservation::{ScreenBreak, ScreenHour, ScreenList, ScreenPlan, screen_integration};
use radio_server_data::{Clock, ClockSlot};

use super::air::*;
use super::data::*;
use super::scenario::{JINGLES, TOPS, h0, library, scenario_context, screen_lines, screen_slot, template_fill, to_playlist};

const PUB15: i32 = 1;
const PUB45: i32 = 2;
const HARD: i32 = 1;

type Screens = HashMap<(i32, DateTime), Arc<ScreenHour>>;

fn minute(minutes: i64) -> DateTime {
    h0() + TimeDelta::minutes(minutes)
}

fn block_fill(pos: i32, until_ms: Option<i32>, label: &str) -> ClockSlot {
    labelled(template_fill(pos, 2, until_ms), label)
}

/// L'horloge « FLUX - General sans info » : top, bloc 1, `first`, jingle, bloc 2, `second`, jingle, bloc 3 jusqu'a la fin, repere de fin d'heure.
fn flux_clock(first: ClockSlot, second: ClockSlot, until: [Option<i32>; 2]) -> Arc<Clock> {
    let jingle = |pos| pick(pos, src(JINGLES), Some("JINGLE COURTS"));
    let slots = vec![
        pick(0, src(TOPS), Some("TOP HORAIRE AUTO")),
        block_fill(1, until[0], "Bloc 1"),
        first,
        jingle(3),
        block_fill(4, until[1], "Bloc 2"),
        second,
        jingle(6),
        block_fill(7, None, "Bloc 3 (fin d'heure)"),
        marker(8, 3_600_000, 1),
    ];
    clock("FLUX_GENERAL_SANS_INFO", slots)
}

const UNTIL: [Option<i32>; 2] = [Some(870_000), Some(2_660_000)];

/// Celle du staging une fois convertie : bloc 1 jusqu'a 14:30, Ecran PUB15 a 15:00, bloc 2 jusqu'a 44:20, Ecran PUB45 a 45:00 ; sans heure, ils s'enchainent.
fn staging_clock(timing: i32) -> Arc<Clock> {
    let at = |slot, offset| if timing == 0 { slot } else { timed(slot, timing, offset) };
    flux_clock(
        at(screen_slot(2, PUB15, "Ecran pub H15"), 900_000),
        at(screen_slot(5, PUB45, "Ecran pub H45"), 2_700_000),
        UNTIL,
    )
}

fn screen_hour(list_id: i32, minute: i32, lengths: &[i32]) -> ScreenHour {
    let code = format!("PUB{minute}");
    ScreenHour {
        list_id,
        entries: screen_lines(&code, lengths),
        name: format!("Ecran pub H{minute}"),
        code,
        ..Default::default()
    }
}

fn screen_hours(hours: &[DateTime]) -> Screens {
    let mut map = Screens::new();
    for hour in hours {
        let pub15 = screen_hour(PUB15, 15, &[1_000, 24_000, 3_000, 31_000, 30_000, 3_000, 3_000]); // 95 s
        let pub45 = screen_hour(PUB45, 45, &[1_000, 24_000, 3_000, 31_000, 18_000, 3_000]); // 80 s
        map.insert((PUB15, *hour), Arc::new(pub15));
        map.insert((PUB45, *hour), Arc::new(pub45));
    }
    map
}

fn generator(seed: i32, screens: Screens) -> LogGenerator {
    LogGenerator::new(with(scenario_context(seed), |c| c.screen_hours = screens))
}

/// Reservations des evenements « Écran PUB15 / PUB45 » (toujours actifs sur le staging) : elles ne doivent pas doubler un ecran integre.
fn event_reservations() -> [ScreenBreak; 2] {
    [
        screen_break(PUB15, "PUB15", "Ecran pub H15", 15, 95_000),
        screen_break(PUB45, "PUB45", "Ecran pub H45", 45, 80_000),
    ]
}

/// L'heure H0 du staging avec les reservations des evenements.
fn reserved(mut generator: LogGenerator) -> HourPlan {
    generator.generate_hour(HourRequest {
        hour_start_utc: h0(),
        clock: Some(staging_clock(HARD)),
        screens: &event_reservations(),
        ..Default::default()
    })
}

/// Position et nombre de lignes du bloc de l'ecran, d'un seul tenant.
#[track_caller]
fn block_of(plan: &HourPlan, list_id: i32) -> (usize, &[PlannedEntry]) {
    let of_list = |e: &PlannedEntry| e.screen_list_id == Some(list_id);
    let first = plan.entries.iter().position(of_list).expect("ecran absent de l'heure");
    let count = plan.entries.iter().filter(|e| of_list(e)).count();
    let block = &plan.entries[first..first + count];
    assert!(block.iter().all(of_list), "un seul bloc d'un tenant");
    (first, block)
}

fn has_conflict(plan: &HourPlan, test: impl Fn(&ScheduleConflictDto) -> bool) -> bool {
    plan.conflicts.iter().any(test)
}

fn titles(block: &[PlannedEntry]) -> Vec<&str> {
    block.iter().map(|e| e.title.as_str()).collect()
}

/// Fin de la ligne qui precede `index`, en ms depuis le debut de l'heure.
fn end_before(plan: &HourPlan, index: usize) -> i32 {
    let before = &plan.entries[index - 1];
    (before.scheduled_at_utc - h0()).num_milliseconds() as i32 + before.air_length_ms
}

#[test]
fn two_screen_slots_copy_the_screen_lines_in_place_and_the_hour_totals_sixty_minutes() {
    for seed in [11, 23, 37] {
        let plan = reserved(generator(seed, screen_hours(&[h0()])));
        let integrated: Vec<_> = plan.integrated.iter().map(|x| (x.code.as_str(), x.lines, x.air_ms)).collect();
        assert_eq!(integrated, [("PUB15", 7, 95_000), ("PUB45", 6, 80_000)], "graine {seed}");
        let (first15, p15) = block_of(&plan, PUB15);
        let (first45, p45) = block_of(&plan, PUB45);
        assert_eq!(
            titles(p15),
            ["PUB15 1", "PUB15 2", "PUB15 3", "PUB15 4", "PUB15 5", "PUB15 6", "PUB15 7"],
            "les lignes de l'ecran, dans l'ordre"
        );
        assert_eq!(titles(p45), ["PUB45 1", "PUB45 2", "PUB45 3", "PUB45 4", "PUB45 5", "PUB45 6"]);
        let grouped = |e: &PlannedEntry| e.screen_name.as_deref() == Some("Ecran pub H15") && e.source_label.is_some();
        assert!(p15.iter().all(grouped), "groupe nomme ; chaque ligne garde sa source");
        assert_eq!(
            plan.entries[first15 + 7].source_label.as_deref(),
            Some("JINGLE COURTS"),
            "le jingle du creneau suivant vient juste apres l'ecran"
        );
        assert!(plan.entries[..first15].iter().all(|e| e.screen_list_id.is_none()));

        assert_eq!((p15[0].timing, p15[0].fixed_time_utc), (EntryTiming::Hard, Some(minute(15))));
        assert_eq!(p15[0].scheduled_at_utc, minute(15), "l'ecran a heure fixe part a 15:00 pile");
        assert!(
            p15[1..].iter().all(|e| e.timing == EntryTiming::Normal),
            "une seule heure fixe par ecran : les lignes suivantes enchainent"
        );
        assert_eq!(p45[0].scheduled_at_utc, minute(45));
        assert!(
            in_window(end_before(&plan, first15) - 900_000),
            "le bloc 1 vise 15:00 (et non sa borne de 14:30) : ni trou ni coupure de plus de 10 s devant l'ecran"
        );
        assert!(in_window(end_before(&plan, first45) - 2_700_000), "graine {seed}");

        assert_eq!(
            plan.screens_ms(),
            0,
            "les ecrans integres ne sont plus reserves : leurs evenements ne les inserent pas"
        );
        assert!(
            in_window(plan.delta_ms),
            "graine {seed} : 60:00 au total, lignes d'ecran comprises : {}",
            plan.delta_ms
        );
        assert_eq!(plan.planned_ms, HOUR_MS + plan.delta_ms);
        use ScheduleConflictKind::{HourOverrun, HourUnderrun, MarkerGap};
        assert!(!has_conflict(&plan, |c| matches!(c.kind, MarkerGap | HourUnderrun | HourOverrun)));
    }
}

#[test]
fn an_untimed_screen_slot_follows_the_music_block_like_mairlist() {
    let plan = generate(&mut generator(5, screen_hours(&[h0()])), h0(), &staging_clock(0));
    let (first, p15) = block_of(&plan, PUB15);
    assert_eq!(p15[0].timing, EntryTiming::Normal, "enchaine : ni heure fixe ni repere");
    let start = (p15[0].scheduled_at_utc - h0()).num_milliseconds() as i32;
    assert_eq!(start, end_before(&plan, first), "l'ecran suit le dernier titre du bloc 1");
    assert!(in_window(start - 870_000), "le bloc 1 garde sa borne de 14:30 : {start}");
    assert!(
        in_window(plan.delta_ms),
        "60:00 au total, lignes d'ecran comprises : {}",
        plan.delta_ms
    );
    assert_eq!(plan.entries.iter().filter(|e| e.screen_list_id.is_some()).count(), 13);
}

#[test]
fn a_screen_not_generated_is_written_and_keeps_its_event_reservation() {
    // PUB15 genere, PUB45 absent : PUB15 integre, PUB45 passe par son evenement (reserve), un avertissement le dit.
    let mut screens = screen_hours(&[h0()]);
    screens.remove(&(PUB45, h0()));
    let plan = reserved(generator(7, screens.clone()));
    let integrated: Vec<_> = plan.integrated.iter().map(|x| x.code.as_str()).collect();
    assert_eq!(integrated, ["PUB15"]);
    assert!(plan.entries.iter().all(|e| e.screen_list_id != Some(PUB45)));
    let still: Vec<_> = plan.screens.iter().map(|s| s.code.as_str()).collect();
    assert_eq!(
        still,
        ["PUB45"],
        "l'ecran non integre garde sa reservation : son evenement l'inserera"
    );
    assert_eq!(plan.screens_ms(), 80_000);
    let missing = |severity, texts: [&'static str; 2]| {
        move |c: &ScheduleConflictDto| {
            c.kind == ScheduleConflictKind::ScreenMissing && c.severity == severity && texts.iter().all(|t| c.message.contains(t))
        }
    };
    let not_generated = missing(ConflictSeverity::Warning, ["Ecran pub H45", "n'est pas généré"]);
    assert!(has_conflict(&plan, not_generated), "{:#?}", plan.conflicts);
    assert!(
        plan.entries.iter().all(|e| e.fixed_time_utc != Some(minute(45))),
        "aucune heure fixe a 45:00 sans ecran : pas de repere orphelin"
    );
    assert!(in_window(plan.delta_ms), "{}", plan.delta_ms);

    // Heure d'ecran vide : information, pas d'avertissement.
    screens.insert((PUB45, h0()), Arc::new(screen_hour(PUB45, 45, &[])));
    let empty = generate(&mut generator(7, screens), h0(), &staging_clock(HARD));
    assert!(
        has_conflict(&empty, missing(ConflictSeverity::Info, ["est vide", ""])),
        "{:#?}",
        empty.conflicts
    );
    let label = |severity| schedule_conflict_text::label(ScheduleConflictKind::ScreenMissing, severity);
    assert_eq!(label(ConflictSeverity::Warning), "Écran non généré");
    assert_eq!(label(ConflictSeverity::Info), "Écran vide");
}

#[test]
fn a_screen_already_on_air_through_its_event_is_not_copied_again() {
    let mut screens = screen_hours(&[h0()]);
    Arc::make_mut(screens.get_mut(&(PUB15, h0())).unwrap()).state = 1;
    let plan = generate(&mut generator(3, screens), h0(), &staging_clock(HARD));
    assert!(plan.entries.iter().all(|e| e.screen_list_id != Some(PUB15)));
    let missing = ScheduleConflictKind::ScreenMissing;
    assert!(!has_conflict(&plan, |c| c.kind == missing && c.message.contains("H15")));
}

/// L'horloge du staging avant conversion : creneaux AdBreak de liste principale a 15:00 et 45:00 en heure fixe, sans campagne.
fn ad_break_clock(until: [Option<i32>; 2]) -> Arc<Clock> {
    let hard = |pos, offset| timed(ad_break(pos, None, None), HARD, offset);
    flux_clock(hard(2, 900_000), hard(5, 2_700_000), until)
}

#[test]
fn an_empty_ad_break_at_a_hard_time_leaves_no_orphan_marker() {
    // Ce qui avait ete pose : AdBreak de liste principale a 15:00 / 45:00 heure fixe, aucune campagne (toutes terminees).
    for until in [UNTIL, [None, None]] {
        let plan = generate(&mut generator(9, Screens::new()), h0(), &ad_break_clock(until));
        let empty: Vec<_> = plan
            .conflicts
            .iter()
            .filter(|c| c.kind == ScheduleConflictKind::EmptySource)
            .collect();
        let info = empty.iter().filter(|c| c.severity == ConflictSeverity::Info).count();
        assert_eq!(info, 2, "{until:?} : chaque ecran vide est ecrit");
        let orphan = |e: &PlannedEntry| e.timing != EntryTiming::Normal && [Some(minute(15)), Some(minute(45))].contains(&e.fixed_time_utc);
        assert!(
            !plan.entries.iter().any(orphan),
            "{until:?} : aucune ligne ne recoit l'heure fixe d'un ecran vide : rien ne coupe le titre en cours au milieu de l'heure"
        );
        use ScheduleConflictKind::{MarkerGap, MarkerOverrun};
        assert!(!has_conflict(&plan, |c| matches!(c.kind, MarkerGap | MarkerOverrun)));
        assert!(
            in_window(plan.delta_ms),
            "{until:?} : les blocs gardent leur structure (un remplissage sans borne vise l'heure de l'ecran vide, comme avant) et l'heure fait 60:00"
        );
        assert!(
            empty[0].advice.as_ref().unwrap().contains("Écran (liste séparée)"),
            "le conseil dit quoi utiliser a la place"
        );
    }
}

#[test]
fn a_booked_ad_break_at_a_hard_time_gives_its_hour_to_the_first_spot_only() {
    // Trois spots reserves dans un ecran de la liste principale a 15:00 : le premier part a 15:00, les suivants enchainent (avant : tous a 15:00, chacun coupait le
    // precedent).
    let local = h0().in_zone(paris());
    let spots = library(7).into_iter().filter(|c| c.kind == ItemKind::Jingle).take(3);
    let booking = |(c, i): (_, i32)| {
        let c: radio_server_core::scheduling::catalog::Candidate = c;
        CampaignBooking {
            campaign_id: i + 1,
            name: format!("Campagne {}", i + 1),
            media_item_id: c.id,
            priority: 10 - i,
            start_date: local.date() - Days::new(1),
            end_date: local.date() + Days::new(1),
            day_of_week: local.day_of_week(),
            hour: local.hour() as i32,
            log_list_id: 0,
            count: 1,
        }
    };
    let campaigns = spots.zip(0..).map(booking).collect();
    let mut generator = LogGenerator::new(with(scenario_context(4), |c| c.campaigns = campaigns));
    let plan = generate(&mut generator, h0(), &ad_break_clock(UNTIL));
    let is_spot = |e: &&PlannedEntry| e.source_label.as_ref().is_some_and(|l| l.starts_with("PUB · "));
    let pubs: Vec<_> = plan.entries.iter().filter(is_spot).collect();
    assert_eq!(pubs.len(), 6, "trois spots dans chacun des deux ecrans");
    assert_eq!((pubs[0].timing, pubs[0].scheduled_at_utc), (EntryTiming::Hard, minute(15)));
    assert_eq!((pubs[1].timing, pubs[2].timing), (EntryTiming::Normal, EntryTiming::Normal));
    let end = pubs[0].scheduled_at_utc.add_ms(pubs[0].air_length_ms.into());
    assert_eq!(pubs[1].scheduled_at_utc, end, "le deuxieme spot suit le premier");
    assert_eq!(pubs[3].scheduled_at_utc, minute(45));
    assert!(
        !has_conflict(&plan, |c| c.kind == ScheduleConflictKind::MarkerOverrun),
        "plus aucun spot ne deborde sur l'heure fixe du precedent"
    );
}

#[test]
fn screen_plan_does_not_reserve_or_report_an_integrated_screen() {
    let orphan = ScreenList {
        id: 3,
        code: "PUB50".into(),
        name: "Ecran pub H50".into(),
        target_ms: Some(30_000),
    };
    let plan = ScreenPlan {
        by_hour: HashMap::from([(h0(), event_reservations().to_vec())]),
        not_inserted: HashMap::from([(h0(), vec![orphan])]),
    };
    let codes = |integrated: &[i32]| -> Vec<String> {
        let screens = plan.for_hour(h0(), integrated);
        screens.into_iter().map(|s| s.code).collect()
    };
    assert_eq!(codes(&[]), ["PUB15", "PUB45"]);
    assert_eq!(codes(&[PUB15]), ["PUB45"]);
    assert_eq!(plan.conflicts(h0(), paris(), &[]).len(), 1);
    assert_eq!(
        plan.conflicts(h0(), paris(), &[3]),
        [],
        "un ecran sans evenement mais integre par un creneau Écran passe bien a l'antenne"
    );
}

#[test]
fn refreshing_the_copies_follows_the_screen_and_never_leaves_an_orphan_hard_time() {
    let mut lines = generate(&mut generator(2, screen_hours(&[h0()])), h0(), &staging_clock(HARD)).entries;
    let count = lines.len();
    let fresh = screen_hour(PUB15, 15, &[1_000, 60_000, 3_000]);
    assert!(screen_integration::refresh(&mut lines, PUB15, Some(&fresh)));
    let copies: Vec<_> = lines.iter().filter(|e| e.screen_list_id == Some(PUB15)).collect();
    assert_eq!(copies.len(), 3);
    assert_eq!(
        (copies[0].timing, copies[0].fixed_time_utc),
        (EntryTiming::Hard, Some(minute(15))),
        "la copie reprend l'heure fixe du creneau"
    );
    assert_eq!(lines.len(), count - 7 + 3);
    assert!(!screen_integration::refresh(&mut lines, PUB15, Some(&fresh)), "deja a jour");

    assert!(
        screen_integration::refresh(&mut lines, PUB15, None),
        "ecran disparu : copies retirees"
    );
    assert!(lines.iter().all(|e| e.screen_list_id != Some(PUB15)));
    assert!(
        lines.iter().all(|e| e.fixed_time_utc != Some(minute(15))),
        "l'heure fixe de l'ecran ne passe pas a la ligne suivante"
    );
}

// ------------------------------------------------------------------ rejeu d'antenne : ecran integre a heure fixe

#[test]
fn on_air_a_hard_screen_slot_starts_the_screen_at_15_00_and_the_next_top_on_the_hour() {
    let top = h0() + TimeDelta::hours(1);
    for seed in [11, 29] {
        let mut generator = generator(seed, screen_hours(&[h0(), top]));
        let plan = generate(&mut generator, h0(), &staging_clock(HARD));
        let next = generate(&mut generator, top, &staging_clock(HARD));
        let mut sim = AirSimulation::new(h0());
        let lines = sim.playlist.insert_hour(h0(), to_playlist(&plan));
        let mut top_line = 0;
        sim.engine.play_next();
        sim.run_with(top + TimeDelta::seconds(20), |s| {
            if top_line == 0 && s.now() >= top - TimeDelta::minutes(15) {
                top_line = s.playlist.insert_hour(top, to_playlist(&next))[0].id();
            }
        });

        let (first15, _) = block_of(&plan, PUB15);
        let (first45, _) = block_of(&plan, PUB45);
        let opening = &lines[first15];
        assert_eq!(
            opening.timing(),
            EntryTiming::Hard,
            "la ligne de playlist garde l'heure fixe de l'ecran"
        );
        assert_eq!(opening.screen().as_deref(), Some("Ecran pub H15"), "la playlist connait le groupe");
        assert_starts(&sim, opening.id(), minute(15), 50);
        assert_starts(&sim, lines[first45].id(), minute(45), 50);
        let during = minute(15).add_ms(100)..minute(15).add_ms(95_000 - 100);
        for (line, planned) in lines.iter().zip(&plan.entries) {
            let start = sim.start_of(line.id());
            if planned.screen_list_id.is_some() {
                assert!(start.is_some(), "graine {seed} : toutes les lignes des ecrans passent a l'antenne");
            } else {
                assert!(
                    start.is_none_or(|s| !during.contains(&s)),
                    "graine {seed} : rien d'autre pendant l'ecran : la suite part a sa fin ({})",
                    line.title()
                );
            }
        }
        assert_starts(&sim, top_line, top, 50);
        assert!(sim.incidents().iter().all(|i| !i.message.contains("depassee")));
    }
}
