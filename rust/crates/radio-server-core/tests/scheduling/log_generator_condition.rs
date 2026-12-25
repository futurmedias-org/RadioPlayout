//! Creneau d'horloge « Condition » dans le generateur (contrat 1.30, complement ADR-0011 du 2026-11-11) : le cas est juge a la position prevue du creneau dans
//! l'horloge, en heure locale de la station, avant de derouler l'heure ; le creneau se comporte alors comme un element fixe ou un titre tire ordinaire ; un cas
//! « rien » ne place rien et ne pose aucune heure ; une condition abimee est ecrite en erreur ; une horloge sans condition tire exactement ce qu'elle tirait.

use std::fmt::Write as _;
use std::sync::Arc;

use chrono::{NaiveDate, TimeDelta};
use radio_automation::EntryTiming;
use radio_contracts::{ClockSlotKind, ConflictSeverity, DateTime, ItemKind, ScheduleConflictDto, ScheduleConflictKind, clock_conditions};
use radio_server_core::scheduling::catalog::Candidate;
use radio_server_core::scheduling::grid_resolver::local_hour_to_utc;
use radio_server_core::scheduling::log_generator::{HOUR_MS, HourPlan, HourRequest, LogGenerator, PlannedEntry, ResumePoint};
use radio_server_core::scheduling::{DotnetRandom, scheduling_mapping as mapping};
use radio_server_data::{Clock, ClockSlot, ClockSlotBranch};

use super::data::*;

const JINGLE_A: i64 = 9000;
const JINGLE_B: i64 = 9001;
const FLASH: i64 = 9100;
const TWO_MINUTES: i64 = 9200;
const FIVE_MINUTES: i64 = 9201;
const LINERS: i32 = 6;
const FRIDAY: i32 = 1 << 5;
const SUNDAY: i32 = 1;

fn station(titles: i32) -> Vec<Candidate> {
    let item = |id, artist: &str, title: &str, seconds, category, item| {
        with(cand(id, artist, title, seconds), |c| {
            c.category_id = Some(category);
            kind(c, item);
        })
    };
    let mut list = library(titles, 40);
    list.extend([
        jingle(JINGLE_A, "Jingle A", 8),
        jingle(JINGLE_B, "Jingle B", 6),
        item(FLASH, "", "Flash info", 60, 5, ItemKind::News),
    ]);
    list.extend((0..10).map(|i| {
        let title = format!("Liner {i}");
        item(9300 + i64::from(i), "", &title, 12 + i, LINERS, ItemKind::Sweeper)
    }));
    list.extend([
        item(TWO_MINUTES, "Invité", "Deux minutes", 120, 7, ItemKind::Music),
        item(FIVE_MINUTES, "Invité", "Cinq minutes", 300, 7, ItemKind::Music),
    ]);
    list
}

/// Debut (UTC) de l'heure locale de Paris donnee, en septembre 2026 (lundi 21, vendredi 25, samedi 26).
fn hour(day: u32, local_hour: i32) -> DateTime {
    local_hour_to_utc(NaiveDate::from_ymd_opt(2026, 9, day).unwrap(), local_hour, paris())
}

/// Minutes et secondes en millisecondes.
const fn ms(minutes: i32, seconds: i32) -> i32 {
    minutes * 60_000 + seconds * 1000
}

/// Minute du jour.
const fn at(hour: i32, minute: i32) -> i32 {
    hour * 60 + minute
}

/// En semaine de 06:30 a 09:15.
fn morning(content: Case) -> ClockSlotBranch {
    when(WEEK_DAYS, at(6, 30), at(9, 15), content)
}

/// Jingle A le matin en semaine, sinon jingle B.
fn a_or_b() -> [ClockSlotBranch; 2] {
    [morning(Case::Item(JINGLE_A)), otherwise(Case::Item(JINGLE_B))]
}

fn top() -> ClockSlot {
    marker(0, 0, 1)
}

fn music(pos: i32) -> ClockSlot {
    fill(pos, src(1))
}

fn run_with(
    items: impl IntoIterator<Item: Into<Arc<Candidate>>>,
    seed: i32,
    slots: &[ClockSlot],
    hour: DateTime,
    resume: Option<ResumePoint>,
) -> HourPlan {
    let ctx = with(context(items, rules()), |c| c.rng = DotnetRandom::new(seed));
    LogGenerator::new(ctx).generate_hour(HourRequest {
        hour_start_utc: hour,
        clock: Some(clock("COND", slots.to_vec())),
        resume,
        ..Default::default()
    })
}

fn run(slots: &[ClockSlot], hour: DateTime) -> HourPlan {
    run_with(station(300), 42, slots, hour, None)
}

/// L'unique jingle de l'heure.
#[track_caller]
fn only_jingle(plan: &HourPlan) -> i64 {
    only(plan, |e| e.kind == ItemKind::Jingle).media_item_id.unwrap()
}

#[track_caller]
fn only(plan: &HourPlan, test: impl Fn(&PlannedEntry) -> bool) -> &PlannedEntry {
    let found: Vec<_> = plan.entries.iter().filter(|e| test(e)).collect();
    assert_eq!(found.len(), 1, "{found:#?}");
    found[0]
}

fn first_id(plan: &HourPlan) -> Option<i64> {
    plan.entries[0].media_item_id
}

fn has(plan: &HourPlan, id: i64) -> bool {
    plan.entries.iter().any(|e| e.media_item_id == Some(id))
}

fn only_music(plan: &HourPlan) -> bool {
    plan.entries.iter().all(|e| e.kind == ItemKind::Music)
}

// ------------------------------------------------------------------ cas retenu selon l'heure

#[test]
fn the_case_is_chosen_by_the_local_day_and_time_of_the_hour() {
    let noon = when(clock_conditions::ALL_DAYS, at(12, 0), at(14, 0), Case::Pick(src(LINERS)));
    let cases = [
        morning(Case::Item(JINGLE_A)),
        with(noon, |c| c.label = Some("Liner de midi".into())),
        otherwise(Case::Item(JINGLE_B)),
    ];
    let slots = [top(), labelled(condition(1, cases), "Selon l'heure"), music(2)];

    // Lundi 07:00 : le matin en semaine, l'element fixe du premier cas, au top (heure fixe du repere).
    let seven = run(&slots, hour(21, 7));
    assert_full(&seven);
    let first = &seven.entries[0];
    assert_eq!((first.media_item_id, first.clock_slot_id), (Some(JINGLE_A), Some(101)));
    assert_eq!((first.timing, first.fixed_time_utc), (EntryTiming::Hard, Some(hour(21, 7))));
    assert_eq!(first.source_label.as_deref(), Some("Selon l'heure"));
    assert!(seven.entries[1..].iter().all(|e| e.kind == ItemKind::Music));

    // Lundi 12:00 : le deuxieme cas, un titre tire dans sa source, avec le libelle du cas.
    let noon = run(&slots, hour(21, 12));
    assert_full(&noon);
    let first = &noon.entries[0];
    assert_eq!((first.kind, first.category_id), (ItemKind::Sweeper, Some(LINERS)));
    assert_eq!((first.timing, first.clock_slot_id), (EntryTiming::Hard, Some(101)));
    assert_eq!(first.source_label.as_deref(), Some("Liner de midi"));
    only(&noon, |e| e.category_id == Some(LINERS)); // un seul titre tiré, comme un créneau « titre »

    // Lundi 18:00 : aucun cas ne correspond, « Sinon ».
    let evening = run(&slots, hour(21, 18));
    assert_full(&evening);
    assert_eq!(first_id(&evening), Some(JINGLE_B));
    // Samedi 07:00 : le matin n'est coche qu'en semaine.
    assert_eq!(first_id(&run(&slots, hour(26, 7))), Some(JINGLE_B));
}

#[test]
fn a_slot_is_judged_where_the_clock_places_it_at_the_top_or_after_a_soft_marker() {
    // La meme horloge a 06:00 et a 09:00 : au top il est 06:00 puis 09:00 ; apres le repere souple de 30:00 il est 06:30 puis 09:30.
    let slots = [
        top(),
        condition(1, a_or_b()),
        music(2),
        marker(3, ms(30, 0), 2),
        condition(4, a_or_b()),
        music(5),
    ];
    let six = run(&slots, hour(21, 6));
    assert_full(&six);
    assert_eq!(first_id(&six), Some(JINGLE_B), "06:00 est avant 06:30");
    let half = only(&six, |e| e.timing == EntryTiming::Soft);
    assert_eq!(half.media_item_id, Some(JINGLE_A), "06:30 ouvre la plage");
    assert_eq!(half.fixed_time_utc, Some(hour(21, 6) + TimeDelta::minutes(30)));

    let nine = run(&slots, hour(21, 9));
    assert_full(&nine);
    assert_eq!(first_id(&nine), Some(JINGLE_A), "09:00 est avant 09:15");
    let half = only(&nine, |e| e.timing == EntryTiming::Soft);
    assert_eq!(half.media_item_id, Some(JINGLE_B), "09:30 est après 09:15");
}

#[test]
fn a_chained_slot_is_judged_at_the_time_that_opens_its_block_whatever_the_titles_before_it_last() {
    // Le creneau suit un titre de 2:00 ou de 5:00 : il part a 12:02 ou a 12:05, de part et d'autre de la borne 12:03. Juge au top (12:00) dans les deux cas : le cas ne
    // depend pas du tirage, et le remplissage a reserve la bonne duree.
    let cases = || {
        [
            when(WEEK_DAYS, at(12, 0), at(12, 3), Case::Item(JINGLE_A)),
            otherwise(Case::Item(FLASH)),
        ]
    };
    for (first, minutes) in [(TWO_MINUTES, 2), (FIVE_MINUTES, 5)] {
        let plan = run(&[top(), item_slot(1, first, None), condition(2, cases()), music(3)], hour(21, 12));
        assert_full(&plan);
        let second = &plan.entries[1];
        assert_eq!(second.media_item_id, Some(JINGLE_A), "titre de {minutes} min");
        assert_eq!(second.scheduled_at_utc, hour(21, 12) + TimeDelta::minutes(minutes));
    }
    // Pour le juger a sa propre minute : une heure souple. A 12:05 souple, la plage 12:00–12:03 est passee.
    let slots = [
        top(),
        item_slot(1, TWO_MINUTES, None),
        fill_until(2, src(1), ms(5, 0)),
        timed(condition(3, cases()), 2, ms(5, 0)),
        music(4),
    ];
    let soft = run(&slots, hour(21, 12));
    assert_eq!(only(&soft, |e| e.timing == EntryTiming::Soft).media_item_id, Some(FLASH));
}

#[test]
fn after_a_fill_until_a_given_minute_the_slot_is_judged_at_that_minute() {
    // « jusqu'à 14:30 » : juge a 12:14:30.
    let ranges = [
        (at(12, 14), at(12, 15), JINGLE_A, "dans la plage"),
        (at(12, 15), at(12, 16), JINGLE_B, "12:14:30 est avant 12:15"),
        (at(12, 0), at(12, 14), JINGLE_B, "la fin 12:14 est exclue"),
    ];
    for (from, to, expected, because) in ranges {
        let cases = [when(WEEK_DAYS, from, to, Case::Item(JINGLE_A)), otherwise(Case::Item(JINGLE_B))];
        let slots = [top(), fill_until(1, src(1), ms(14, 30)), condition(2, cases), music(3)];
        let plan = run(&slots, hour(21, 12));
        assert_full(&plan);
        assert_eq!(only_jingle(&plan), expected, "{because}");
    }
}

#[test]
fn after_a_fill_to_the_end_of_the_hour_the_slot_belongs_to_the_hour_that_ends_and_its_time_is_reserved() {
    let closing = |from, to| {
        let cases = [when(WEEK_DAYS, from, to, Case::Item(FLASH)), otherwise(Case::Nothing)];
        let plan = run(&[top(), music(1), condition(2, cases)], hour(21, 7));
        assert_full(&plan);
        plan
    };
    // Juge a 07:59:59,999 : dans 07:00–08:00, le flash d'une minute est place ; le remplissage lui a garde sa minute, l'heure finit dans la fenetre.
    let seven = closing(at(7, 0), at(8, 0));
    let last = seven.entries.last().unwrap();
    assert_eq!(last.media_item_id, Some(FLASH));
    let start = (last.scheduled_at_utc - hour(21, 7)).num_milliseconds() as i32;
    assert!(in_window(start - ms(59, 0)), "le flash finit l'heure : {start}");
    // 08:00–09:00 : la plage commence a l'heure suivante, le creneau de fin d'heure n'y est pas ; rien n'est place, le remplissage va au bout.
    assert!(only_music(&closing(at(8, 0), at(9, 0))));
    // Devant un repere : juge 1 ms avant lui.
    let cases = [
        when(WEEK_DAYS, at(7, 29), at(7, 30), Case::Item(JINGLE_A)),
        otherwise(Case::Item(JINGLE_B)),
    ];
    let slots = [top(), music(1), condition(2, cases), marker(3, ms(30, 0), 2), music(4)];
    let before = run(&slots, hour(21, 7));
    assert_full(&before);
    assert_eq!(only_jingle(&before), JINGLE_A, "07:29:59,999 : avant le repère de 07:30");
}

#[test]
fn a_range_over_midnight_belongs_to_the_day_it_starts() {
    let cases = [
        when(FRIDAY, at(23, 0), at(2, 0), Case::Item(JINGLE_A)),
        otherwise(Case::Item(JINGLE_B)),
    ];
    let slots = [top(), condition(1, cases), music(2)];
    let hours = [
        (25, 22, JINGLE_B, "vendredi 22:00"),
        (25, 23, JINGLE_A, "vendredi 23:00"),
        (26, 0, JINGLE_A, "samedi 00:00 : la nuit de vendredi"),
        (26, 1, JINGLE_A, "samedi 01:00"),
        (26, 2, JINGLE_B, "samedi 02:00 : la fin est exclue"),
        (25, 1, JINGLE_B, "vendredi 01:00 : la nuit de jeudi, pas cochée"),
        (26, 23, JINGLE_B, "samedi 23:00"),
    ];
    for (day, local, expected, because) in hours {
        assert_eq!(first_id(&run(&slots, hour(day, local))), Some(expected), "{because}");
    }
}

#[test]
fn clock_change_nights_are_generated_hour_by_hour_without_surprise() {
    let cases = [
        when(SUNDAY, at(2, 0), at(3, 0), Case::Item(JINGLE_A)),
        otherwise(Case::Item(JINGLE_B)),
    ];
    let clock = clock("NUIT", vec![top(), condition(1, cases), music(2)]);
    let mut generator = LogGenerator::new(context(station(600), rules()));
    let mut night = |from: DateTime, hours: i64| -> Vec<i64> {
        let first = |h| first_id(&generate(&mut generator, from + TimeDelta::hours(h), &clock)).unwrap();
        (0..hours).map(first).collect()
    };
    // Nuit du 25 octobre 2026 (Europe/Paris) : 00:00, 01:00, 02:00 (heure d'ete), 02:00 (heure d'hiver), 03:00. La plage 02:00–03:00 est jugee deux fois.
    assert_eq!(
        night(DateTime::utc(2026, 10, 24, 22, 0, 0), 5),
        [JINGLE_B, JINGLE_B, JINGLE_A, JINGLE_A, JINGLE_B]
    );
    // Nuit du 28 mars 2027 : 00:00, 01:00, 03:00, 04:00. Aucune heure ne porte 02:00–03:00.
    assert_eq!(night(DateTime::utc(2027, 3, 27, 23, 0, 0), 4), [JINGLE_B; 4]);
}

// ------------------------------------------------------------------ cas « rien », heure dite

/// Ce que l'antenne recoit d'une heure.
fn lines(plan: &HourPlan) -> Vec<(Option<i64>, DateTime, EntryTiming, Option<DateTime>)> {
    let line = |e: &PlannedEntry| (e.media_item_id, e.scheduled_at_utc, e.timing, e.fixed_time_utc);
    plan.entries.iter().map(line).collect()
}

#[test]
fn a_case_with_nothing_places_no_line_writes_no_conflict_and_changes_nothing_to_the_draw() {
    let half = |pos| [marker(pos, ms(30, 0), 2), item_slot(pos + 1, JINGLE_B, None), music(pos + 2)];
    let with_slot = [
        vec![
            top(),
            condition(1, [morning(Case::Item(JINGLE_A)), otherwise(Case::Nothing)]),
            music(2),
        ],
        half(3).to_vec(),
    ]
    .concat();
    let without = [vec![top(), music(1)], half(2).to_vec()].concat();

    let evening = run(&with_slot, hour(21, 18));
    assert_eq!(evening.conflicts, [], "« Sinon : rien » ne se signale pas");
    assert!(!has(&evening, JINGLE_A));
    let first = &evening.entries[0];
    assert_eq!(
        (first.kind, first.timing, first.fixed_time_utc),
        (ItemKind::Music, EntryTiming::Hard, Some(hour(21, 18))),
        "le repère du top passe au titre suivant, comme sans le créneau"
    );
    assert_full(&evening);

    // A graine egale, exactement le tirage de la meme horloge sans le creneau.
    let same = run(&without, hour(21, 18));
    assert_eq!(lines(&evening), lines(&same));
    assert_eq!((evening.planned_ms, evening.delta_ms), (same.planned_ms, same.delta_ms));
}

/// Un flash le matin en semaine a 30:00, heure fixe, sinon rien.
fn flash_clock() -> [ClockSlot; 4] {
    let cases = [morning(Case::Item(FLASH)), otherwise(Case::Nothing)];
    [
        top(),
        music(1),
        labelled(timed(condition(2, cases), 1, ms(30, 0)), "Flash"),
        music(3),
    ]
}

/// Fin d'une ligne depuis le debut de l'heure.
fn end_ms(plan: &HourPlan, e: &PlannedEntry) -> i32 {
    (e.scheduled_at_utc - plan.hour_start_utc).num_milliseconds() as i32 + e.air_length_ms
}

#[test]
fn a_timed_slot_is_placed_at_its_time_when_its_case_has_content() {
    let plan = run(&flash_clock(), hour(21, 7));
    assert_full(&plan);
    let flash = only(&plan, |e| e.media_item_id == Some(FLASH));
    let half = hour(21, 7) + TimeDelta::minutes(30);
    assert_eq!((flash.timing, flash.fixed_time_utc), (EntryTiming::Hard, Some(half)));
    assert_eq!(flash.source_label.as_deref(), Some("Flash"));
    let late = (flash.scheduled_at_utc - half).num_milliseconds();
    assert!((0..=10_000).contains(&late), "{late}");
    let at = plan.entries.iter().position(|e| e.media_item_id == Some(FLASH)).unwrap();
    let end = end_ms(&plan, &plan.entries[at - 1]);
    assert!(in_window(end - ms(30, 0)), "le remplissage d'avant vise l'heure du créneau : {end}");
    let timed = plan.entries.iter().filter(|e| e.timing != EntryTiming::Normal).count();
    assert_eq!(timed, 2, "le top et le flash");
}

#[test]
fn a_timed_slot_whose_case_has_nothing_stays_the_target_of_the_fill_before_it_and_sets_no_time() {
    let plan = run(&flash_clock(), hour(21, 18));
    assert_eq!(plan.conflicts, []);
    assert_full(&plan);
    assert!(only_music(&plan));
    // Jamais de repere orphelin : aucune ligne ne recoit l'heure fixe de 30:00 (elle couperait le titre en cours au milieu de l'heure).
    let timed = only(&plan, |e| e.timing != EntryTiming::Normal);
    assert_eq!(timed.fixed_time_utc, Some(hour(21, 18)));
    // Le bloc d'avant garde sa structure : un titre finit a 30:00, dans la fenetre du remplissage.
    assert!(plan.entries.iter().any(|e| in_window(end_ms(&plan, e) - ms(30, 0))));
}

// ------------------------------------------------------------------ conflits : jamais de condition muette

#[track_caller]
fn conflict(plan: &HourPlan, kind: ScheduleConflictKind) -> &ScheduleConflictDto {
    let found: Vec<_> = plan.conflicts.iter().filter(|c| c.kind == kind).collect();
    assert_eq!(found.len(), 1, "{kind} : {:#?}", plan.conflicts);
    found[0]
}

#[test]
fn a_case_whose_content_fails_writes_the_usual_conflict_with_the_case_in_its_detail() {
    let mut list = station(300);
    list.push(with(jingle(9400, "Jingle du soir", 8), |c| c.week_mask = Some("0".repeat(168))));
    list.push(with(jingle(9401, "Jingle perdu", 8), |c| c.is_missing = true));
    let list = shared(list);
    let run = |cases: [ClockSlotBranch; 2], hour| {
        let slots = [top(), labelled(condition(1, cases), "Selon l'heure"), music(2)];
        run_with(list.clone(), 42, &slots, hour, None)
    };
    use ScheduleConflictKind as Kind;
    let contents = [
        (Case::Pick(src(42)), Kind::EmptySource, "source vide"),
        (
            Case::Item(9400),
            Kind::ItemUnavailable,
            "element hors de son masque de diffusion a l'heure du creneau",
        ),
        (Case::Item(987_654), Kind::ItemUnavailable, "element inconnu"),
        (Case::Item(9401), Kind::MissingFile, "fichier manquant"),
    ];
    let note = "condition : cas 1 (lun–ven 06:30–09:15), jugée lun. 21/09 à 07:00:00 (à +00:00 de l'heure)";
    for (content, kind, because) in contents {
        let masked = matches!(content, Case::Item(9400));
        let plan = run([morning(content), otherwise(Case::Nothing)], hour(21, 7));
        let c = conflict(&plan, kind);
        assert_eq!(c.severity, ConflictSeverity::Error, "{because}");
        assert!(c.detail.as_ref().unwrap().ends_with(note), "{because} : {c:?}");
        if masked {
            assert!(c.message.contains("n'est pas diffusable"), "{c:?}");
        }
        // Dans tous les cas l'heure est remplie par le reste de l'horloge, et le cas fautif ne place rien.
        assert!(only_music(&plan), "{because}");
        assert!(in_window(plan.delta_ms), "{because} : {}", plan.delta_ms);
    }
    // Le cas « Sinon » se nomme.
    let plan = run([morning(Case::Nothing), otherwise(Case::Pick(src(42)))], hour(21, 18));
    let detail = conflict(&plan, Kind::EmptySource).detail.as_ref().unwrap();
    assert!(
        detail.ends_with("condition : cas « Sinon », jugée lun. 21/09 à 18:00:00 (à +00:00 de l'heure)"),
        "{detail}"
    );
}

#[track_caller]
fn single_error(plan: &HourPlan) -> &ScheduleConflictDto {
    let errors: Vec<_> = plan.conflicts.iter().filter(|c| c.severity == ConflictSeverity::Error).collect();
    assert_eq!(errors.len(), 1, "{errors:#?}");
    assert_eq!(
        (errors[0].kind, errors[0].position),
        (ScheduleConflictKind::ItemUnavailable, Some(0))
    );
    assert!(errors[0].advice.as_ref().unwrap().contains("HORLOGES"));
    errors[0]
}

#[test]
fn a_damaged_condition_is_written_as_an_error_never_silent() {
    let run = |condition: ClockSlot, hour| run(&[top(), condition, music(2)], hour);
    let matinal = || condition(1, [morning(Case::Item(JINGLE_A))]);
    // Un cas dont le contenu n'a pas pu etre ecrit par l'editeur.
    let odd = |content: Case, kind| {
        let case = when(WEEK_DAYS, 0, 1440, content);
        condition(1, [with(case, |c| c.kind = Some(kind)), otherwise(Case::Nothing)])
    };
    let unusable = "n'a pas de contenu utilisable";
    let damaged = [
        // Aucun cas en base (lignes perdues).
        (condition(1, []), 7, "n'a aucun cas"),
        (
            labelled(condition(1, []), "Selon l'heure"),
            7,
            "Le créneau « Selon l'heure » (condition) n'a aucun cas",
        ),
        // Des cas, mais plus de « Sinon », et aucun ne correspond a cette heure : jamais un cas pris au hasard.
        (matinal(), 18, "aucun cas ne correspond"),
        // Un cas « titre tiré » sans source : jamais un tirage dans toute la mediatheque.
        (odd(Case::Nothing, ClockSlotKind::Pick), 7, unusable),
        // Un contenu d'une nature que le serveur ne sait pas placer dans un cas.
        (odd(Case::Pick(src(1)), ClockSlotKind::Fill), 7, unusable),
    ];
    for (condition, local, reason) in damaged {
        let plan = run(condition, hour(21, local));
        let c = single_error(&plan);
        assert!(c.message.contains(reason), "{reason} : {c:?}");
        assert!(c.message.contains("rien n'a été programmé pour ce créneau"), "{c:?}");
        let detail = c.detail.as_ref().unwrap();
        assert!(detail.contains("créneau 2") && detail.contains("horloge COND"), "{detail}");
        assert!(only_music(&plan), "le reste de l'heure est programmé");
        assert!(in_window(plan.delta_ms), "{reason} : {}", plan.delta_ms);
    }
    // Tant qu'un cas correspond, la meme condition sans « Sinon » fonctionne.
    assert_eq!(first_id(&run(matinal(), hour(21, 7))), Some(JINGLE_A));
}

#[test]
fn a_condition_in_the_clock_of_a_screen_plays_nothing_and_is_written_as_an_error() {
    // Relecture : l'heure d'un ecran ne passe pas a son debut mais a la minute d'insertion de sa liste ; une condition y serait jugee au debut de l'heure (09:00, le cas
    // du matin) alors que l'ecran passe a 09:45 (« Sinon »). Refusee a l'enregistrement ; une base qui en contient deja une ne joue rien pour ce creneau et le dit en
    // erreur.
    let cases = [
        when(WEEK_DAYS, at(9, 0), at(9, 30), Case::Item(JINGLE_A)),
        otherwise(Case::Item(JINGLE_B)),
    ];
    let clock = Clock {
        log_list_id: 2,
        ..(*clock("ECRAN45", vec![condition(0, cases), music(1)])).clone()
    };
    let plan = LogGenerator::new(context(station(300), rules())).generate_hour(HourRequest {
        hour_start_utc: hour(21, 9),
        clock: Some(Arc::new(clock)),
        log_list_id: 2,
        target_ms: Some(180_000),
        ..Default::default()
    });
    assert!(
        only_music(&plan),
        "aucun cas n'est joué dans l'horloge d'un écran, le reste est programmé"
    );
    let c = single_error(&plan);
    assert!(c.message.starts_with(clock_conditions::MAIN_LIST_ONLY), "{c:?}");
    assert!(c.message.ends_with("Rien n'a été programmé pour ce créneau."), "{c:?}");
    let detail = c.detail.as_ref().unwrap();
    assert!(
        ["créneau 1", "horloge ECRAN45", "liste 2"].iter().all(|t| detail.contains(t)),
        "{detail}"
    );
    assert_eq!(
        plan.slots[0].kind,
        ClockSlotKind::Condition,
        "le créneau n'est pas remplacé par un cas"
    );
}

// ------------------------------------------------------------------ reprise d'une heure (« Régénérer la suite »)

#[test]
fn a_resumed_hour_judges_the_same_case_as_the_whole_hour_and_exposes_the_resolved_slots() {
    let cases = [morning(Case::Item(FLASH)), otherwise(Case::Item(JINGLE_B))];
    let slots = [
        top(),
        music(1),
        labelled(timed(condition(2, cases), 1, ms(10, 0)), "Flash"),
        music(3),
    ];
    let start = hour(21, 7);
    let ten = start + TimeDelta::minutes(10);
    let whole = run(&slots, start);
    let fixed = only(&whole, |e| e.timing == EntryTiming::Hard && e.fixed_time_utc == Some(ten));
    assert_eq!(fixed.media_item_id, Some(FLASH));

    // Quel que soit le point de reprise avant 10:00, le flash est replace par son creneau, a son heure.
    let resume = |at_ms| ResumePoint {
        at_ms,
        ..Default::default()
    };
    for at_ms in [0, ms(2, 13), ms(7, 41), ms(9, 30)] {
        let tail = run_with(station(300), 7, &slots, start, Some(resume(at_ms)));
        let flash = only(&tail, |e| e.media_item_id == Some(FLASH));
        assert_eq!(
            (flash.timing, flash.fixed_time_utc),
            (EntryTiming::Hard, Some(ten)),
            "reprise à {at_ms} ms"
        );
        assert!(!has(&tail, JINGLE_B), "le cas ne dépend pas du point de reprise");
    }
    // Reprise apres 10:00 : le flash est du passe (deroule a blanc), sauf s'il doit etre garde ; alors il ouvre la suite.
    let late = run_with(station(300), 42, &slots, start, Some(resume(ms(20, 0))));
    assert!(!has(&late, FLASH));
    let keep = with(resume(ms(20, 0)), |r| {
        r.must_keep = Some(Box::new(|e| e.media_item_id == Some(FLASH)));
    });
    let kept = run_with(station(300), 42, &slots, start, Some(keep));
    let first = &kept.entries[0];
    assert_eq!((first.media_item_id, first.timing), (Some(FLASH), EntryTiming::Normal));
    assert_eq!(first.scheduled_at_utc, start + TimeDelta::minutes(20));

    // Les creneaux tels que l'heure les a deroules : la condition y est l'element fixe de son cas (c'est ce que « Régénérer la suite » lit pour savoir ce que l'horloge
    // place a coup sur) ; une horloge sans condition rend ses creneaux tels quels.
    let shape = |s: &ClockSlot| (s.kind, s.media_item_id, s.position, s.timing, s.offset_ms);
    assert_eq!(
        whole.slots.iter().map(shape).collect::<Vec<_>>(),
        [
            (ClockSlotKind::Marker, None, 0, 1, 0),
            (ClockSlotKind::Fill, None, 1, 0, 0),
            (ClockSlotKind::Item, Some(FLASH), 2, 1, ms(10, 0)),
            (ClockSlotKind::Fill, None, 3, 0, 0)
        ]
    );
    assert_eq!(run(&slots, hour(21, 18)).slots[2].media_item_id, Some(JINGLE_B));
    let plain = standard_clock(JINGLE_A, &src(1));
    assert_eq!(run(&plain.slots, start).slots, plain.slots, "mêmes créneaux");
}

// ------------------------------------------------------------------ non-regression : meme tirage a graine egale

#[test]
fn a_condition_draws_exactly_what_the_ordinary_slot_of_its_case_draws() {
    // La meme horloge ecrite avec des creneaux ordinaires a la place des conditions : a graine egale, exactement les memes lignes.
    let seven = |content| when(WEEK_DAYS, at(7, 0), at(8, 0), content);
    let both = |opening, half, closing| {
        clock(
            "X",
            vec![top(), opening, music(2), marker(3, ms(30, 0), 2), half, music(5), closing],
        )
    };
    let conditional = both(
        labelled(condition(1, a_or_b()), "Habillage"),
        condition(4, [seven(Case::Pick(src(LINERS))), otherwise(Case::Item(JINGLE_B))]),
        condition(6, [seven(Case::Item(FLASH)), otherwise(Case::Nothing)]),
    );
    let ordinary = both(
        item_slot(1, JINGLE_A, Some("Habillage")),
        pick(4, src(LINERS), None),
        item_slot(6, FLASH, None),
    );
    let origins = |plan: &HourPlan| -> Vec<_> {
        let origin = |e: &PlannedEntry| (e.source_label.clone(), e.clock_slot_id, e.note.clone());
        plan.entries.iter().map(origin).collect()
    };
    for seed in [1, 42, 2026] {
        let generator = || LogGenerator::new(with(context(station(300), rules()), |c| c.rng = DotnetRandom::new(seed)));
        let (mut a, mut b) = (generator(), generator());
        // lundi puis mardi, 07:00
        for start in [hour(21, 7), hour(22, 7)] {
            let x = generate(&mut a, start, &conditional);
            let y = generate(&mut b, start, &ordinary);
            assert_eq!(lines(&x), lines(&y), "graine {seed}, {start}");
            assert_eq!(origins(&x), origins(&y), "graine {seed}, {start}");
            assert_eq!(
                (x.planned_ms, x.delta_ms, x.conflicts.len()),
                (y.planned_ms, y.delta_ms, y.conflicts.len())
            );
            assert!(has(&x, FLASH) && x.entries.iter().any(|e| e.category_id == Some(LINERS)));
        }
    }
}

#[test]
fn the_effective_slot_of_the_contract_is_the_slot_the_generator_unrolls() {
    let liner = when(WEEK_DAYS, at(7, 0), at(8, 0), Case::Pick(src(LINERS)));
    let slots = [
        top(),
        labelled(timed(condition(1, a_or_b()), 2, ms(1, 0)), "Habillage"),
        music(2),
        condition(3, [with(liner, |c| c.label = Some("Liner".into())), otherwise(Case::Nothing)]),
        condition(4, [when(SUNDAY, 0, 60, Case::Item(FLASH)), otherwise(Case::Nothing)]),
    ];
    let dtos: Vec<_> = slots.iter().map(mapping::clock_slot_dto).collect();
    let judged = clock_conditions::resolve(&dtos, hour(21, 7), paris(), HOUR_MS);
    let unrolled = run(&slots, hour(21, 7)).slots;
    for (i, (dto, judged)) in dtos.iter().zip(judged).enumerate() {
        let expected = judged.map_or_else(|| dto.clone(), |j| clock_conditions::effective(dto, j.branch));
        let actual = mapping::clock_slot_dto(&unrolled[i]);
        assert_eq!(
            (actual.kind, actual.id, actual.position, actual.label, actual.source),
            (expected.kind, expected.id, expected.position, expected.label, expected.source),
            "créneau {}",
            i + 1
        );
        assert_eq!(
            (actual.offset_ms, actual.timing, actual.media_item_id),
            (expected.offset_ms, expected.timing, expected.media_item_id),
            "créneau {}",
            i + 1
        );
    }
    use ClockSlotKind::{Condition, Fill, Item, Marker, Pick};
    let kinds: Vec<_> = unrolled.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [Marker, Item, Fill, Pick, Condition]);
}

#[test]
fn a_clock_without_condition_draws_exactly_what_it_drew_before_condition_slots_existed() {
    // Empreinte du tirage de l'horloge standard (graine 42, trois heures), relevee sur le generateur d'avant le contrat 1.30 : identites, heures, heures fixes et notes de
    // chaque ligne, durees et conflits de chaque heure. Si elle change, le chemin d'une horloge sans condition a bouge.
    let mut list = library(300, 40);
    list.push(jingle(JINGLE_A, "Jingle station", 8));
    let mut generator = LogGenerator::new(context(list, rules()));
    let clock = standard_clock(JINGLE_A, &src(1));
    let mut text = String::new();
    for h in 0..3 {
        let plan = generate(&mut generator, t0() + TimeDelta::hours(h), &clock);
        for e in &plan.entries {
            let id = e.media_item_id.unwrap();
            let start = (e.scheduled_at_utc - t0()).num_milliseconds();
            let fixed = e.fixed_time_utc.map(|t| t.ticks().to_string()).unwrap_or_default();
            let note = e.note.as_deref().unwrap_or_default();
            write!(text, "{id}@{start}/{}/{fixed}/{note};", e.timing.value()).unwrap();
        }
        let position = |c: &ScheduleConflictDto| c.position.map(|p| p.to_string()).unwrap_or_default();
        let conflicts = plan.conflicts.iter().map(|c| format!("{}:{}:{}", c.kind, c.severity, position(c)));
        let conflicts = conflicts.collect::<Vec<_>>().join(",");
        writeln!(text, "{}|{}|{conflicts}", plan.planned_ms, plan.delta_ms).unwrap();
    }
    assert_eq!(
        fingerprint(&text),
        "E7EB902DC69A2C70C6BE0ED2CFC8625F4C2E14B557CE62C3232AEA03EDB15970",
        "{text}"
    );
}
