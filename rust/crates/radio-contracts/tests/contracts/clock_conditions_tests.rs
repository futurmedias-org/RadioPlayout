//! Regle des creneaux Condition (contrat 1.30, complement ADR-0011 du 2026-11-11) : instant juge, cas retenu, forme enregistree,
//! refus, mots. Le serveur (generation, validation) et le poste (editeur, apercu) appellent ce meme code.

use radio_contracts::clock_conditions::{self as cc, ALL_DAYS, DAY_MINUTES, HOUR_MS};
use radio_contracts::*;

use crate::utc;

const WEEK_DAYS: i32 = 0b0111110; // lundi a vendredi
const MONDAY: i32 = 1 << 1;
const FRIDAY: i32 = 1 << 5;
const SATURDAY: i32 = 1 << 6;
const SUNDAY: i32 = 1;
const PARIS: TimeZone = TimeZone::Europe__Paris;

fn category7() -> PickSourceDto {
    PickSourceDto {
        category_id: Some(7),
        ..Default::default()
    }
}

fn local(month: u32, day: u32, h: u32, m: u32, s: u32, ms: i64) -> DateTime {
    DateTime::local(2026, month, day, h, m, s).add_ms(ms)
}

// Semaine du lundi 9 novembre 2026.
fn monday(h: u32, m: u32) -> DateTime {
    local(11, 9, h, m, 0, 0)
}

fn monday_ms(h: u32, m: u32, s: u32, ms: i64) -> DateTime {
    local(11, 9, h, m, s, ms)
}

fn friday_at(h: u32, m: u32) -> DateTime {
    local(11, 13, h, m, 0, 0)
}

fn saturday_at(h: u32, m: u32) -> DateTime {
    local(11, 14, h, m, 0, 0)
}

fn case_item(days: i32, from: i32, to: i32, item: i64) -> ClockSlotBranchDto {
    content(days, from, to, Some(ClockSlotKind::Item), Some(item), None)
}

fn case(days: i32, from: i32, to: i32) -> ClockSlotBranchDto {
    case_item(days, from, to, 100)
}

fn content(
    days_mask: i32,
    from_minute: i32,
    to_minute: i32,
    kind: Option<ClockSlotKind>,
    media_item_id: Option<i64>,
    source: Option<PickSourceDto>,
) -> ClockSlotBranchDto {
    ClockSlotBranchDto {
        days_mask,
        from_minute,
        to_minute,
        kind,
        media_item_id,
        source,
        label: None,
    }
}

fn labelled(branch: ClockSlotBranchDto, label: &str) -> ClockSlotBranchDto {
    ClockSlotBranchDto {
        label: Some(label.to_owned()),
        ..branch
    }
}

fn otherwise() -> ClockSlotBranchDto {
    cc::otherwise(None, None, None, None)
}

fn slot(kind: ClockSlotKind, offset_ms: i32, timing: i32) -> ClockSlotDto {
    ClockSlotDto {
        kind,
        offset_ms,
        timing,
        ..Default::default()
    }
}

fn fill() -> ClockSlotDto {
    slot(ClockSlotKind::Fill, 0, 0)
}

fn fill_until(offset_ms: i32, timing: i32, until: i32) -> ClockSlotDto {
    ClockSlotDto {
        fill_until_ms: Some(until),
        ..slot(ClockSlotKind::Fill, offset_ms, timing)
    }
}

fn condition(offset_ms: i32, timing: i32, branches: &[ClockSlotBranchDto]) -> ClockSlotDto {
    ClockSlotDto {
        label: Some("Selon l'heure".to_owned()),
        branches: Some(branches.to_vec()),
        ..slot(ClockSlotKind::Condition, offset_ms, timing)
    }
}

fn bare() -> ClockSlotDto {
    condition(0, 0, &[])
}

fn min(minutes: i32) -> i32 {
    minutes * 60_000
}

fn judged(slots: &[ClockSlotDto]) -> Vec<i32> {
    cc::judged_offsets_ms(slots, HOUR_MS)
}

fn resolve(slots: &[ClockSlotDto], at: DateTime) -> Vec<Option<JudgedCondition>> {
    cc::resolve(slots, at, PARIS, HOUR_MS)
}

fn branches(resolved: &[Option<JudgedCondition>]) -> Vec<Option<i32>> {
    resolved.iter().map(|r| r.map(|r| r.branch)).collect()
}

// ------------------------------------------------------------------ cas retenu

#[test]
fn a_range_includes_its_start_and_excludes_its_end_to_the_millisecond() {
    let morning = case(WEEK_DAYS, 6 * 60 + 30, 9 * 60 + 15);
    assert!(!cc::covers(&morning, monday_ms(6, 29, 59, 999)), "06:29:59 est avant le début");
    assert!(cc::covers(&morning, monday(6, 30)), "le début est inclus");
    assert!(cc::covers(&morning, monday_ms(9, 14, 59, 999)), "09:14:59 est encore dans la plage");
    assert!(!cc::covers(&morning, monday(9, 15)), "la fin est exclue");
    assert!(!cc::covers(&morning, saturday_at(7, 0)), "le samedi n'est pas coché");
    assert!(!cc::covers(
        &ClockSlotBranchDto {
            days_mask: 0,
            ..morning.clone()
        },
        monday(7, 0)
    ));
    assert!(
        !cc::covers(
            &ClockSlotBranchDto {
                to_minute: morning.from_minute,
                ..morning
            },
            monday(6, 30)
        ),
        "une plage vide ne couvre rien"
    );
}

#[test]
fn a_whole_day_and_an_end_at_midnight_cover_until_the_last_instant_of_the_day() {
    let all_day = case(WEEK_DAYS, 0, DAY_MINUTES);
    assert!(cc::covers(&all_day, monday(0, 0)));
    assert!(cc::covers(&all_day, monday_ms(23, 59, 59, 999)));
    assert!(!cc::covers(&all_day, saturday_at(12, 0)));

    let evening = case(WEEK_DAYS, 22 * 60, DAY_MINUTES);
    assert!(!cc::covers(&evening, monday_ms(21, 59, 59, 999)));
    assert!(cc::covers(&evening, monday(22, 0)));
    assert!(
        cc::covers(&evening, monday_ms(23, 59, 59, 999)),
        "1440 : jusqu'à minuit, sans passer au lendemain"
    );
    assert!(
        !cc::covers(&evening, local(11, 10, 0, 0, 0, 0)),
        "mardi 00:00 n'est plus le lundi soir"
    );

    assert!(cc::is_always(&otherwise()));
    assert!(!cc::is_always(&all_day), "tous les jours seulement");
    for day in 0..7 {
        assert!(cc::covers(&otherwise(), local(11, 8 + day, 3, 17, 0, 0)));
    }
}

#[test]
fn a_range_over_midnight_belongs_to_the_day_it_starts() {
    let friday_night = case(FRIDAY, 23 * 60, 2 * 60);
    assert!(cc::covers(&friday_night, friday_at(23, 0)), "vendredi 23:00 : le début");
    assert!(
        cc::covers(&friday_night, saturday_at(1, 59)),
        "samedi 01:59 : la nuit de vendredi continue"
    );
    assert!(!cc::covers(&friday_night, saturday_at(2, 0)), "samedi 02:00 : la fin est exclue");
    assert!(
        !cc::covers(&friday_night, friday_at(1, 0)),
        "vendredi 01:00 appartient à la nuit de jeudi, pas cochée"
    );
    assert!(!cc::covers(&friday_night, friday_at(22, 59)));
    assert!(!cc::covers(&friday_night, saturday_at(23, 30)), "samedi soir n'est pas coché");
    // Samedi a dimanche : le bit 6 (samedi) puis le bit 0 (dimanche), la veille du dimanche est le samedi.
    let saturday_night = case(SATURDAY, 23 * 60, 2 * 60);
    assert!(
        cc::covers(&saturday_night, local(11, 15, 1, 0, 0, 0)),
        "dimanche 01:00 : la nuit de samedi"
    );
    assert!(
        !cc::covers(&saturday_night, local(11, 9, 1, 0, 0, 0)),
        "lundi 01:00 : la nuit de dimanche"
    );
}

#[test]
fn the_first_case_that_covers_the_instant_wins_and_otherwise_is_the_last() {
    let list = [
        case_item(WEEK_DAYS, 6 * 60, 10 * 60, 1),
        case_item(WEEK_DAYS, 7 * 60, 8 * 60, 2),
        case_item(ALL_DAYS, 20 * 60, 22 * 60, 3),
        otherwise(),
    ];
    assert_eq!(
        cc::match_branch(Some(&list), monday(7, 30)),
        0,
        "le cas 2 est couvert par le cas 1, placé avant"
    );
    assert_eq!(cc::match_branch(Some(&list), monday(20, 0)), 2);
    assert_eq!(cc::match_branch(Some(&list), saturday_at(7, 30)), 3, "sinon");
    assert_eq!(
        cc::match_branch(Some(&list[..3]), saturday_at(7, 30)),
        -1,
        "sans « Sinon » : aucun cas, jamais un cas au hasard"
    );
    assert_eq!(cc::match_branch(Some(&[]), monday(7, 30)), -1);
    assert_eq!(cc::match_branch(None, monday(7, 30)), -1);
}

// ------------------------------------------------------------------ instant juge

#[test]
fn a_slot_is_judged_at_its_own_time_else_at_the_last_reference_before_it_else_at_the_top() {
    // Rien avant lui : le top.
    assert_eq!(judged(&[bare()]), [0]);
    // Son heure fixe ou souple, quoi qu'il y ait avant.
    assert_eq!(
        judged(&[slot(ClockSlotKind::Marker, 0, 1), fill(), condition(min(30), 2, &[])]),
        [0, 0, min(30)]
    );
    assert_eq!(judged(&[fill(), condition(min(10), 1, &[])])[1], min(10));
    // Le repere qui precede, sans compter la duree des elements places entre les deux.
    let clock = [
        slot(ClockSlotKind::Marker, min(20), 2),
        slot(ClockSlotKind::Item, 0, 0),
        slot(ClockSlotKind::Pick, 0, 0),
        bare(),
    ];
    assert_eq!(judged(&clock), [min(20); 4]);
    // Le creneau a heure dite qui precede.
    assert_eq!(judged(&[slot(ClockSlotKind::Item, min(15), 1), bare()]), [min(15); 2]);
}

#[test]
fn after_a_fill_a_slot_is_judged_at_the_end_of_the_fill() {
    // « jusqu'à 14:30 ».
    assert_eq!(judged(&[fill_until(0, 0, min(14) + 30_000), bare()]), [0, min(14) + 30_000]);
    // Sans borne : le prochain repere, moins 1 ms (le creneau joue juste avant lui).
    assert_eq!(
        judged(&[fill(), bare(), slot(ClockSlotKind::Marker, min(30), 2)]),
        [0, min(30) - 1, min(30)]
    );
    // Sans borne, en fin d'heure : hh:59:59,999, encore dans l'heure.
    assert_eq!(judged(&[slot(ClockSlotKind::Marker, 0, 1), fill(), bare()]), [0, 0, min(60) - 1]);
    // Sans borne, devant un creneau a heure dite (pas seulement un repere).
    assert_eq!(judged(&[fill(), bare(), slot(ClockSlotKind::Item, min(45), 1)])[1], min(45) - 1);
    // Un remplissage a heure dite : juge a son heure, puis sa fin sert de repere a la suite.
    assert_eq!(judged(&[fill_until(min(10), 2, min(25)), bare()]), [min(10), min(25)]);
}

#[test]
fn the_last_reference_before_the_slot_counts_whatever_comes_earlier() {
    let judged = judged(&[
        slot(ClockSlotKind::Marker, 0, 1),
        fill_until(0, 0, min(10)),
        slot(ClockSlotKind::Marker, min(20), 2),
        slot(ClockSlotKind::Item, 0, 0),
        fill(),
        bare(),
        slot(ClockSlotKind::Marker, min(40), 2),
        bare(),
        fill(),
        bare(),
    ]);
    assert_eq!(judged[5], min(40) - 1, "après le remplissage qui vise le repère de 40:00");
    assert_eq!(judged[7], min(40), "juste après le repère de 40:00");
    assert_eq!(judged[9], min(60) - 1, "après le dernier remplissage de l'heure");
}

#[test]
fn a_timed_slot_stays_a_reference_even_when_it_places_nothing() {
    // Ecran pub a heure dite (vide ou non), condition a heure dite dont le cas serait « rien » : la structure seule compte.
    assert_eq!(judged(&[slot(ClockSlotKind::AdBreak, min(15), 1), bare()]), [min(15); 2]);
    assert_eq!(
        judged(&[slot(ClockSlotKind::ListInsert, min(45), 2), slot(ClockSlotKind::Item, 0, 0), bare()])[2],
        min(45)
    );
    assert_eq!(judged(&[condition(min(10), 2, &[otherwise()]), bare()]), [min(10); 2]);
    // Un remplissage vise le creneau a heure dite, meme vide.
    assert_eq!(judged(&[fill(), bare(), slot(ClockSlotKind::AdBreak, min(15), 1)])[1], min(15) - 1);
}

#[test]
fn a_screen_clock_is_judged_on_its_target_and_a_slot_at_sixty_minutes_at_sixty_minutes() {
    // Horloge d'un ecran de 2 minutes : la fin du remplissage est la cible de la liste, pas l'heure.
    assert_eq!(cc::judged_offsets_ms(&[fill(), bare()], 120_000), [0, 119_999]);
    assert_eq!(judged(&[fill(), bare()]), [0, min(60) - 1]);
    // Un creneau a 60:00 est juge a 60:00 : le debut de l'heure suivante.
    assert_eq!(cc::judged_offsets_ms(&[fill(), condition(min(60), 1, &[])], 120_000), [0, min(60)]);
    // Horloge degeneree (repere a 0 apres un remplissage) : jamais de position negative.
    assert_eq!(judged(&[fill(), bare(), slot(ClockSlotKind::Marker, 0, 1)])[1], 0);
}

#[test]
fn resolving_an_hour_converts_the_judged_instant_from_utc_to_the_station_time() {
    let morning = case(WEEK_DAYS, 6 * 60 + 30, 9 * 60 + 15);
    let both = [morning, otherwise()];
    let clock = [
        condition(0, 0, &both),
        slot(ClockSlotKind::Marker, min(30), 2),
        slot(ClockSlotKind::Item, 0, 0),
        condition(0, 0, &both),
        fill(),
    ];

    // Lundi 9 novembre 2026, 06:00 a Paris (05:00 UTC, heure d'hiver) : au top il est 06:00 (sinon), a +30:00 il est 06:30 (le matin).
    let six = resolve(&clock, utc(2026, 11, 9, 5, 0, 0));
    assert_eq!(branches(&six), [Some(1), None, None, Some(0), None]);
    assert_eq!(six[0].unwrap().local, monday(6, 0));
    assert_eq!((six[3].unwrap().offset_ms, six[3].unwrap().local), (min(30), monday(6, 30)));

    // 09:00 a Paris : au top 09:00 (le matin), a +30:00 il est 09:30 (sinon).
    assert_eq!(
        branches(&resolve(&clock, utc(2026, 11, 9, 8, 0, 0))),
        [Some(0), None, None, Some(1), None]
    );
    // Un samedi : sinon partout. Une horloge sans condition : rien a juger.
    assert_eq!(
        branches(&resolve(&clock, utc(2026, 11, 14, 6, 0, 0))),
        [Some(1), None, None, Some(1), None]
    );
    let plain = [slot(ClockSlotKind::Marker, 0, 0), fill()];
    assert!(resolve(&plain, utc(2026, 11, 9, 5, 0, 0)).iter().all(Option::is_none));
    // Sans cas (donnee abimee) : -1, jamais un cas invente.
    assert_eq!(resolve(&[bare()], utc(2026, 11, 9, 5, 0, 0))[0].unwrap().branch, -1);
    // Une heure dont le genre n'est pas precise est lue en UTC.
    assert_eq!(cc::local_at(monday(5, 0), min(30), PARIS), monday(6, 30));
}

#[test]
fn clock_change_nights_judge_the_doubled_hour_twice_and_never_the_missing_hour() {
    let night = [case(SUNDAY, 2 * 60, 3 * 60), otherwise()]; // dimanche 02:00–03:00
    let clock = [condition(0, 0, &night)];
    let branch = |at| resolve(&clock, at)[0].unwrap().branch;

    // Nuit du 25 octobre 2026 : 02:00 a 03:00 passe deux fois (00:00 UTC en heure d'ete, 01:00 UTC en heure d'hiver).
    assert_eq!(branch(utc(2026, 10, 24, 23, 0, 0)), 1, "01:00, avant la plage");
    assert_eq!(branch(utc(2026, 10, 25, 0, 0, 0)), 0, "02:00, heure d'été");
    assert_eq!(branch(utc(2026, 10, 25, 1, 0, 0)), 0, "02:00 une seconde fois, heure d'hiver");
    assert_eq!(branch(utc(2026, 10, 25, 2, 0, 0)), 1, "03:00");

    // Un creneau a 60:00 de l'heure de 00:00 UTC est juge a 01:00 UTC, soit 02:00 (heure d'hiver) : jamais « 02:00 heure locale + 60 minutes = 03:00 ».
    let at_sixty = resolve(&[condition(min(60), 1, &night)], utc(2026, 10, 25, 0, 0, 0))[0].unwrap();
    assert_eq!((at_sixty.branch, at_sixty.local), (0, local(10, 25, 2, 0, 0, 0)));

    // Nuit du 28 mars 2027 : 02:00 a 03:00 n'existe pas (01:00 puis 03:00) ; aucun instant ne porte la plage, aucune exception.
    let march = |h, m, s| DateTime::local(2027, 3, 28, h, m, s);
    let judged = |local| JudgedCondition {
        branch: 1,
        offset_ms: 0,
        local,
    };
    assert_eq!(resolve(&clock, utc(2027, 3, 28, 0, 0, 0))[0], Some(judged(march(1, 0, 0))));
    assert_eq!(resolve(&clock, utc(2027, 3, 28, 1, 0, 0))[0], Some(judged(march(3, 0, 0))));
    let end = resolve(&[fill(), condition(0, 0, &night)], utc(2027, 3, 28, 0, 0, 0))[1].unwrap();
    assert_eq!(
        (end.branch, end.local),
        (1, march(1, 59, 59).add_ms(999)),
        "la fin de l'heure de 01:00 reste à 01:59"
    );
}

#[test]
fn hits_count_the_hours_of_the_week_each_case_takes_at_the_judged_position() {
    let hits = |slots: &[ClockSlotDto], index| cc::hits(slots, index, HOUR_MS);
    let morning = [case_item(WEEK_DAYS, 6 * 60 + 30, 9 * 60 + 15, 1), otherwise()];
    let half_hour = [case_item(WEEK_DAYS, 6 * 60 + 30, 7 * 60, 2), otherwise()];
    // Au top : 07:00, 08:00 et 09:00 du lundi au vendredi ; la demi-heure 06:30–07:00 ne contient jamais une heure pleine.
    assert_eq!(hits(&[condition(0, 0, &morning)], 0), [15, 153]);
    assert_eq!(hits(&[condition(0, 0, &half_hour)], 0), [0, 168]);
    // Apres un repere a 30:00 : 06:30, 07:30 et 08:30 ; la demi-heure est atteinte a 06:30.
    let half = [
        slot(ClockSlotKind::Marker, min(30), 2),
        condition(0, 0, &morning),
        condition(0, 0, &half_hour),
    ];
    assert_eq!(hits(&half, 1), [15, 153]);
    assert_eq!(hits(&half, 2), [5, 163]);
    // Un cas entierement couvert par celui du dessus n'est jamais atteint ; la somme fait toujours 168 avec « Sinon ».
    let shadowed = [
        case_item(WEEK_DAYS, 0, DAY_MINUTES, 1),
        case_item(MONDAY, 6 * 60, 10 * 60, 2),
        otherwise(),
    ];
    assert_eq!(hits(&[condition(0, 0, &shadowed)], 0), [120, 0, 48]);
    // Une plage qui passe minuit : vendredi 23:00, samedi 00:00 et 01:00.
    assert_eq!(hits(&[condition(0, 0, &[case(FRIDAY, 23 * 60, 2 * 60), otherwise()])], 0), [3, 165]);
    // Creneau sans cas, ou d'une autre nature : rien a compter.
    assert!(hits(&[bare()], 0).is_empty());
    assert!(hits(&[fill()], 0).is_empty());
}

// ------------------------------------------------------------------ forme enregistree, refus

#[test]
fn normalizing_keeps_the_order_closes_at_midnight_cleans_the_content_and_adds_otherwise() {
    let (item, pick) = (Some(ClockSlotKind::Item), Some(ClockSlotKind::Pick));
    let stored = cc::normalize(Some(&[
        labelled(content(WEEK_DAYS, 22 * 60, 0, item, Some(12), Some(category7())), "  Flash  "),
        labelled(content(SUNDAY, 0, 0, pick, Some(12), Some(category7())), " "),
        content(FRIDAY, 60, 120, None, Some(12), Some(category7())),
    ]));
    assert_eq!(stored.len(), 4, "« Sinon » est ajouté quand il manque");
    assert_eq!(
        stored[0],
        labelled(content(WEEK_DAYS, 22 * 60, 1440, item, Some(12), None), "Flash"),
        "une fin saisie 00:00 vaut minuit ; un élément fixe n'a pas de source"
    );
    assert_eq!(
        stored[1],
        content(SUNDAY, 0, 1440, pick, None, Some(category7())),
        "de 00:00 à 00:00 : toute la journée ; un titre tiré n'a pas d'élément"
    );
    assert_eq!(
        stored[2],
        content(FRIDAY, 60, 120, None, None, None),
        "« rien » ne garde ni élément ni source"
    );
    assert_eq!(stored[3], otherwise());

    // Deja en forme : rien ne change, rien ne s'ajoute.
    assert_eq!(cc::normalize(Some(&stored)), stored);
    let with_content = [
        case(WEEK_DAYS, 60, 120),
        cc::otherwise(pick, None, Some(category7()), Some("Fond".to_owned())),
    ];
    assert_eq!(cc::normalize(Some(&with_content)), with_content);
    // Sans aucun cas : rien n'est invente (un poste ancien renvoie le creneau ainsi : il sera refuse).
    assert!(cc::normalize(None).is_empty());
    assert!(cc::normalize(Some(&[])).is_empty());
}

fn problem(branches: &[ClockSlotBranchDto]) -> Option<String> {
    cc::problem(&condition(0, 0, branches))
}

#[test]
fn a_valid_condition_has_no_problem_and_other_kinds_are_not_judged() {
    let pick = Some(ClockSlotKind::Pick);
    assert_eq!(problem(&[case(WEEK_DAYS, 6 * 60 + 30, 9 * 60 + 15), otherwise()]), None);
    assert_eq!(problem(&[otherwise()]), None, "« Sinon » seul suffit");
    assert_eq!(
        problem(&[case(FRIDAY, 23 * 60, 2 * 60)]),
        None,
        "« Sinon » manquant : il sera ajouté"
    );
    assert_eq!(problem(&[case(WEEK_DAYS, 22 * 60, 0)]), None, "fin à 00:00 : minuit");
    let fixed = cc::otherwise(Some(ClockSlotKind::Item), Some(5), None, None);
    assert_eq!(problem(&[content(WEEK_DAYS, 60, 120, pick, None, Some(category7())), fixed]), None);
    let genre = PickSourceDto {
        genre: Some("Rock".to_owned()),
        ..Default::default()
    };
    assert_eq!(
        problem(&[content(WEEK_DAYS, 60, 120, pick, None, Some(genre))]),
        None,
        "un filtre seul est une source"
    );
    assert_eq!(cc::problem(&fill()), None);
    assert_eq!(
        cc::problem(&ClockSlotDto {
            branches: Some(Vec::new()),
            ..slot(ClockSlotKind::Item, 0, 0)
        }),
        None
    );
}

#[test]
fn every_refusal_names_the_case_and_says_what_to_do() {
    let p = |branches: &[ClockSlotBranchDto]| problem(branches).unwrap();
    let (item, pick) = (Some(ClockSlotKind::Item), Some(ClockSlotKind::Pick));

    // Sans cas : ce qu'un poste de moins de 1.30 renverrait.
    assert!(p(&[]).contains("aucun cas") && p(&[]).contains("1.30"));
    assert!(
        cc::problem(&ClockSlotDto { branches: None, ..bare() })
            .unwrap()
            .contains("aucun cas")
    );
    // Jours.
    assert_eq!(p(&[case(0, 60, 120)]), "cas 1 : cochez au moins un jour");
    assert!(p(&[case(128, 60, 120)]).starts_with("cas 1 : jours invalides"));
    assert!(p(&[case(-1, 60, 120)]).starts_with("cas 1 : jours invalides"));
    // Plage.
    assert_eq!(
        p(&[case(WEEK_DAYS, 60, 120), case(WEEK_DAYS, 300, 300)]),
        "cas 2 : la fin doit différer du début"
    );
    for (from, to) in [(-1, 120), (1440, 120), (60, 1441), (60, -5)] {
        assert_eq!(p(&[case(WEEK_DAYS, from, to)]), "cas 1 : les heures vont de 00:00 à minuit");
    }
    // Un cas toujours vrai ailleurs qu'en dernier rendrait la suite inutile.
    assert!(p(&[otherwise(), case(WEEK_DAYS, 60, 120)]).starts_with("cas 1 : un cas valable tous les jours, toute la journée"));
    assert!(
        p(&[case(ALL_DAYS, 0, 0), case(WEEK_DAYS, 60, 120), otherwise()]).starts_with("cas 1 : un cas valable tous les jours"),
        "de 00:00 à 00:00 tous les jours, c'est toujours"
    );
    // Contenu.
    let with = |kind, id, source| p(&[content(WEEK_DAYS, 60, 120, kind, id, source)]);
    assert_eq!(with(item, None, None), "cas 1 : choisissez un élément");
    assert_eq!(with(item, Some(0), None), "cas 1 : choisissez un élément");
    assert_eq!(with(pick, None, None), "cas 1 : choisissez une catégorie");
    assert_eq!(with(pick, None, Some(PickSourceDto::default())), "cas 1 : choisissez une catégorie");
    assert!(with(Some(ClockSlotKind::Fill), None, Some(category7())).starts_with("cas 1 : contenu non pris en charge"));
    assert!(
        with(Some(ClockSlotKind::Condition), None, None).starts_with("cas 1 : contenu non pris en charge"),
        "pas de condition dans une condition"
    );
    assert_eq!(
        p(&[case(WEEK_DAYS, 60, 120), cc::otherwise(item, None, None, None)]),
        "cas « Sinon » : choisissez un élément"
    );
    assert_eq!(
        p(&[labelled(case(WEEK_DAYS, 60, 120), &"x".repeat(65))]),
        "cas 1 : libellé de 64 caractères au plus"
    );
    // Nombre de cas, « Sinon » compris.
    let mut list: Vec<_> = (0..11).map(|i| case(WEEK_DAYS, i * 60, i * 60 + 30)).collect();
    assert_eq!(problem(&list), None, "11 cas et « Sinon » : 12");
    list.push(case(WEEK_DAYS, 700, 710));
    assert!(p(&list).starts_with("12 cas au plus"));
}

// ------------------------------------------------------------------ en mots, contenu effectif, compatibilite

#[test]
fn a_case_reads_in_a_few_words() {
    let said = |days, from, to| cc::describe_branch(&case(days, from, to));
    assert_eq!(said(WEEK_DAYS, 6 * 60 + 30, 9 * 60 + 15), "lun–ven 06:30–09:15");
    assert_eq!(said(SUNDAY | SATURDAY, 0, 1440), "sam, dim toute la journée");
    assert_eq!(said(FRIDAY, 23 * 60, 2 * 60), "ven 23:00–02:00");
    assert_eq!(said(WEEK_DAYS, 22 * 60, 1440), "lun–ven 22:00–00:00");
    assert_eq!(said(ALL_DAYS, 12 * 60, 14 * 60), "tous les jours 12:00–14:00");
    assert_eq!(cc::describe_branch(&otherwise()), "sinon");
    assert_eq!(cc::days(0b0101010), "lun, mer, ven");
    assert_eq!(cc::days(0b1111111), "tous les jours");
    assert_eq!(cc::days(0b1000011), "lun, sam, dim", "la semaine commence le lundi");
    assert_eq!(cc::days(0b1111110), "lun–sam");
    assert_eq!(cc::days(0), "aucun jour");
    assert_eq!(cc::time(0), "00:00");
    assert_eq!(cc::time(1439), "23:59");
    assert_eq!(cc::offset(min(30)), "+30:00");
    assert_eq!(cc::offset(min(60) - 1), "+59:59");
    assert_eq!(cc::offset(0), "+00:00");
}

#[test]
fn the_effective_slot_is_a_fixed_item_or_a_pick_at_the_same_place_and_time() {
    let list = [
        labelled(content(WEEK_DAYS, 60, 120, Some(ClockSlotKind::Item), Some(42), None), "Flash"),
        content(FRIDAY, 60, 120, Some(ClockSlotKind::Pick), None, Some(category7())),
        otherwise(),
    ];
    let slot = ClockSlotDto {
        id: 9,
        position: 3,
        ..condition(min(30), 2, &list)
    };

    let item = cc::effective(&slot, 0);
    assert_eq!(
        (item.kind, item.media_item_id, item.label.as_deref()),
        (ClockSlotKind::Item, Some(42), Some("Flash"))
    );
    assert_eq!((item.id, item.position, item.offset_ms, item.timing), (9, 3, min(30), 2));
    assert_eq!(item.branches, None, "le créneau effectif est un créneau ordinaire");
    let pick = cc::effective(&slot, 1);
    assert_eq!(
        (pick.kind, &pick.source, pick.label.as_deref()),
        (ClockSlotKind::Pick, &category7(), Some("Selon l'heure"))
    );
    assert_eq!((pick.offset_ms, pick.timing, pick.media_item_id), (min(30), 2, None));
    assert_eq!(
        cc::effective(&slot, 2),
        slot,
        "« rien » : le créneau reste une condition, qui ne place rien"
    );
    assert_eq!(cc::effective(&slot, -1), slot);
    assert_eq!(cc::effective(&slot, 7), slot);
    assert_eq!(cc::effective(&fill(), 0), fill());
}

#[test]
fn only_a_caller_announcing_1_30_knows_condition_slots() {
    for old in [None, Some(""), Some("1"), Some("1.abc"), Some("1.0"), Some("1.28"), Some("1.29")] {
        assert!(!cc::understands(old), "{old:?}");
    }
    for new in ["1.30", "1.31", " 1.30 ", "2.0"] {
        assert!(cc::understands(Some(new)), "{new}");
    }
    assert_eq!(cc::FIRST_CONTRACT_MINOR, 30);
    const { assert!(contract_version::MINOR >= cc::FIRST_CONTRACT_MINOR) };
}

#[test]
fn a_clock_has_a_condition_when_one_of_its_slots_is_one() {
    assert!(cc::has_condition(&[fill(), bare()]));
    assert!(!cc::has_condition(&[fill()]));
    assert!(!cc::has_condition(&[]));
    // Un poste de moins de 1.30 construit toujours ses creneaux sans cas.
    assert_eq!(slot(ClockSlotKind::Pick, 0, 0).branches, None);
    assert_eq!(ClockSlotKind::Condition.value(), 9);
}
