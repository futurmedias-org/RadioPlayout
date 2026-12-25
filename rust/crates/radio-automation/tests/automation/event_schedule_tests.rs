use chrono::NaiveDate;
use radio_automation::actions::EventSchedule;
use radio_contracts::{DateTime, DateTimeKind, ScheduleKind, TimeZone};

const PARIS: TimeZone = TimeZone::Europe__Paris;
const SATURDAY: i32 = 6;
const SUNDAY: i32 = 0;

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime {
    DateTime::utc(y, mo, d, h, mi, s)
}

#[track_caller]
fn assert_next(schedule: &EventSchedule, after: DateTime, expected: Option<DateTime>, why: &str) {
    assert_eq!(schedule.next_nominal_utc(after, PARIS).unwrap(), expected, "{why}");
}

#[test]
fn daily_at_six_local_gives_the_next_occurrence_today_or_tomorrow() {
    let s = EventSchedule::daily_at(6, 0, 0, 0);
    let six = utc(2026, 9, 21, 4, 0, 0);
    let tomorrow = Some(utc(2026, 9, 22, 4, 0, 0));
    assert_next(&s, utc(2026, 9, 21, 3, 0, 0), Some(six), "05:00 Paris : aujourd'hui 06:00 Paris");
    assert_next(&s, six, tomorrow, "strictement apres : demain");
    assert_next(&s, utc(2026, 9, 21, 4, 0, 1), tomorrow, "");
}

#[test]
fn hourly_minutes_list_and_hours_mask_are_honoured() {
    let s = EventSchedule {
        hours_mask: EventSchedule::hours_mask_of(&[6, 7, 8, 9]),
        minutes: "0,30".to_owned(),
        second: 5,
        ..EventSchedule::new(ScheduleKind::Daily)
    };
    assert_next(
        &s,
        utc(2026, 9, 21, 4, 10, 0),
        Some(utc(2026, 9, 21, 4, 30, 5)),
        "06:10 Paris : 06:30:05",
    );
    assert_next(
        &s,
        utc(2026, 9, 21, 7, 45, 0),
        Some(utc(2026, 9, 22, 4, 0, 5)),
        "09:45 Paris : plus rien aujourd'hui, demain 06:00:05",
    );
    assert_eq!(s.minute_list().unwrap(), [0, 30]);
    let every_twenty = EventSchedule::hourly("0,20,40", 0, 0);
    assert_next(&every_twenty, utc(2026, 9, 21, 10, 21, 0), Some(utc(2026, 9, 21, 10, 40, 0)), "");
}

#[test]
fn weekly_mask_skips_days_and_respects_the_date_range() {
    let s = EventSchedule {
        days_mask: EventSchedule::days_mask_of(&[SATURDAY, SUNDAY]),
        hours_mask: 1 << 10,
        from_date: NaiveDate::from_ymd_opt(2026, 10, 1),
        to_date: NaiveDate::from_ymd_opt(2026, 10, 4),
        ..EventSchedule::new(ScheduleKind::Weekly)
    };
    let saturday = utc(2026, 10, 3, 8, 0, 0);
    let sunday = utc(2026, 10, 4, 8, 0, 0);
    assert_next(
        &s,
        utc(2026, 9, 21, 12, 0, 0),
        Some(saturday),
        "premier week-end dans la plage : samedi 10:00 Paris",
    );
    assert_next(&s, saturday, Some(sunday), "");
    assert_next(&s, sunday, None, "plage terminee");
}

#[test]
fn once_fires_only_in_the_future_and_lead_moves_the_fire_time_not_the_nominal() {
    let noon = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(12, 0, 0).unwrap();
    let s = EventSchedule::once(DateTime::new(noon, DateTimeKind::Unspecified), 120);
    let nominal = utc(2026, 12, 25, 11, 0, 0);
    assert_next(&s, utc(2026, 12, 1, 0, 0, 0), Some(nominal), "");
    assert_eq!(s.fire_time_utc(nominal), utc(2026, 12, 25, 10, 58, 0));
    assert_next(&s, nominal, None, "");
}

#[test]
fn spring_forward_skips_the_missing_hour_and_autumn_fires_the_ambiguous_hour_once() {
    let s = EventSchedule::daily_at(2, 30, 0, 0);
    assert_next(
        &s,
        utc(2026, 3, 28, 12, 0, 0),
        Some(utc(2026, 3, 30, 0, 30, 0)),
        "29/03/2026 : 02:30 n'existe pas a Paris, donc 30/03 02:30 CEST",
    );
    let first = utc(2026, 10, 25, 0, 30, 0);
    assert_next(
        &s,
        utc(2026, 10, 24, 12, 0, 0),
        Some(first),
        "25/10/2026 : 02:30 existe deux fois, premiere occurrence (CEST)",
    );
    assert_next(&s, first, Some(utc(2026, 10, 26, 1, 30, 0)), "puis le lendemain (CET)");
}

#[test]
fn masks_parse_from_human_text_and_describe_in_french() {
    let hours = |text| EventSchedule::parse_hours_mask(Some(text));
    let days = |text| EventSchedule::parse_days_mask(Some(text)).unwrap();
    assert_eq!(hours("6-9,12").unwrap(), EventSchedule::hours_mask_of(&[6, 7, 8, 9, 12]));
    assert_eq!(hours("all").unwrap(), 0);
    assert_eq!(days("lun,mer,ven"), EventSchedule::days_mask_of(&[1, 3, 5]));
    assert_eq!(days("we"), EventSchedule::days_mask_of(&[SATURDAY, SUNDAY]));
    assert_eq!(days("semaine"), 0b011_1110);
    assert!(hours("25").is_err());
    let mondays = EventSchedule {
        days_mask: EventSchedule::days_mask_of(&[1]),
        hours_mask: 1 << 6,
        lead_seconds: 30,
        ..EventSchedule::new(ScheduleKind::Weekly)
    };
    assert_eq!(mondays.describe().unwrap(), "les lun., à 6h, minute(s) 00 (avance 30 s)");
    assert_eq!(
        EventSchedule::hourly("0,20,40", 0, 0).describe().unwrap(),
        "tous les jours, chaque heure, minute(s) 00,20,40"
    );
}
