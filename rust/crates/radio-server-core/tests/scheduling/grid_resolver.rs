//! Resolution de la grille : heure locale de la station, exceptions de date, changements d'heure, sequence de la case.

use std::collections::HashSet;

use chrono::NaiveDate;
use radio_contracts::{DateTime, TimeZone};
use radio_server_core::grid_time::find_time_zone;
use radio_server_core::scheduling::grid_resolver::{GridCell, GridResolver, hour_starts, local_hour_to_utc};
use radio_server_data::{GridAssignment, GridException};

use super::data::paris;

fn date(year: i32, month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(year, month, day).unwrap()
}

/// Toutes les cases de la semaine, chacune changee par `fill(jour, heure, case)`.
fn week(fill: impl Fn(i32, i32, &mut GridAssignment)) -> Vec<GridAssignment> {
    let cell = |day_of_week, hour| {
        let mut cell = GridAssignment {
            station_id: 1,
            day_of_week,
            hour,
            clock_id: 1,
            ..Default::default()
        };
        fill(day_of_week, hour, &mut cell);
        cell
    };
    (0..7).flat_map(|d| (0..24).map(move |h| (d, h))).map(|(d, h)| cell(d, h)).collect()
}

fn exception(date: NaiveDate, hour: Option<i32>, clock_id: i32, music_template_id: Option<i32>) -> GridException {
    GridException {
        station_id: 1,
        date,
        hour,
        clock_id,
        music_template_id,
        ..Default::default()
    }
}

/// Week-end : horloge 2 ; nuit (avant 6 h) : 3 ; journee : 1.
fn resolver(exceptions: &[GridException]) -> GridResolver {
    let grid = week(|day, hour, cell| {
        cell.clock_id = match (day, hour) {
            (0 | 6, _) => 2,
            (_, 0..6) => 3,
            _ => 1,
        }
    });
    GridResolver::new(paris(), &grid, exceptions)
}

fn clock_at(r: &GridResolver, utc: DateTime) -> Option<i32> {
    r.resolve(utc).cell.clock_id
}

/// Les heures UTC d'une journee locale.
fn local_day(day: NaiveDate) -> Vec<DateTime> {
    let start = |d| local_hour_to_utc(d, 0, paris());
    hour_starts(start(day), start(day.succ_opt().unwrap())).collect()
}

#[test]
fn weekly_grid_uses_local_day_and_hour_of_the_station() {
    let r = resolver(&[]);
    // Dimanche 20/09/2026 23:00 UTC = lundi 21/09 01:00 Paris -> lundi, 1 h -> horloge nuit (3)
    let night = r.resolve(DateTime::utc(2026, 9, 20, 23, 0, 0));
    assert_eq!(night.cell.clock_id, Some(3));
    assert_eq!((night.local.day_of_week(), night.local.hour()), (1, 1));
    // Samedi 26/09 10:00 UTC = 12:00 Paris -> week-end (2)
    assert_eq!(clock_at(&r, DateTime::utc(2026, 9, 26, 10, 0, 0)), Some(2));
    // Lundi 12:00 Paris -> semaine journee (1)
    assert_eq!(clock_at(&r, DateTime::utc(2026, 9, 21, 10, 0, 0)), Some(1));
}

#[test]
fn exceptions_take_precedence_hour_over_day_over_grid() {
    let xmas = date(2026, 12, 25);
    let r = resolver(&[exception(xmas, None, 20, None), exception(xmas, Some(12), 21, None)]);
    let at = |day, hour| clock_at(&r, local_hour_to_utc(day, hour, paris()));
    assert_eq!(at(xmas, 11), Some(20), "journee entiere");
    assert_eq!(at(xmas, 12), Some(21), "heure precise prioritaire");
    assert_eq!(at(date(2026, 12, 26), 12), Some(2), "le lendemain est un samedi ordinaire");
}

#[test]
fn autumn_dst_day_has_25_hours_and_the_repeated_2am_uses_the_same_clock() {
    // 25/10/2026 : 03:00 CEST -> 02:00 CET. Journee locale = 25 heures UTC.
    let hours = local_day(date(2026, 10, 25));
    assert_eq!(hours.len(), 25);
    let r = resolver(&[]);
    let two_am: Vec<_> = hours.iter().map(|h| r.resolve(*h)).filter(|x| x.local.hour() == 2).collect();
    assert_eq!(two_am.len(), 2, "02:00 existe deux fois");
    let clocks: HashSet<_> = two_am.iter().map(|x| x.cell.clock_id).collect();
    assert_eq!(clocks.len(), 1);
}

#[test]
fn spring_dst_day_has_23_hours_and_no_2am() {
    // 29/03/2026 : 02:00 CET -> 03:00 CEST.
    let day = date(2026, 3, 29);
    let hours = local_day(day);
    assert_eq!(hours.len(), 23);
    let r = resolver(&[]);
    assert!(hours.iter().all(|h| r.resolve(*h).local.hour() != 2));
    // Demander 02:00 (inexistante) donne 03:00
    assert_eq!(local_hour_to_utc(day, 2, paris()).in_zone(paris()).hour(), 3);
}

#[test]
fn missing_grid_cell_yields_no_clock() {
    let only = GridAssignment {
        day_of_week: 1,
        hour: 12,
        clock_id: 1,
        ..Default::default()
    };
    let r = GridResolver::new(paris(), &[only], &[]);
    assert_eq!(clock_at(&r, DateTime::utc(2026, 9, 21, 10, 0, 0)), Some(1));
    assert_eq!(clock_at(&r, DateTime::utc(2026, 9, 21, 11, 0, 0)), None);
}

#[test]
fn unknown_time_zone_falls_back_to_utc() {
    assert_eq!(find_time_zone(Some("Mars/Olympus")), TimeZone::UTC);
    let winter = DateTime::utc(2026, 1, 15, 12, 0, 0);
    assert_eq!(winter.in_zone(find_time_zone(Some("Europe/Paris"))).hour(), 13);
}

#[test]
fn sequence_follows_the_same_precedence_as_the_clock() {
    let grid = week(|_, hour, cell| cell.music_template_id = Some(if (6..20).contains(&hour) { 18 } else { 19 }));
    let xmas = date(2026, 12, 25);
    let exceptions = [exception(xmas, None, 20, Some(30)), exception(xmas, Some(12), 21, None)];
    let r = GridResolver::new(paris(), &grid, &exceptions);
    let cases = [
        (DateTime::utc(2026, 9, 21, 10, 0, 0), 1, Some(18), "journee"),
        (DateTime::utc(2026, 9, 21, 22, 0, 0), 1, Some(19), "nuit (minuit a Paris)"),
        (
            DateTime::utc(2026, 12, 25, 8, 0, 0),
            20,
            Some(30),
            "exception de journee : horloge et sequence",
        ),
        (
            DateTime::utc(2026, 12, 25, 11, 0, 0),
            21,
            None,
            "exception d'heure sans sequence : aucune, pas celle de la grille",
        ),
    ];
    for (at, clock_id, music_template_id, because) in cases {
        let expected = GridCell {
            clock_id: Some(clock_id),
            music_template_id,
        };
        assert_eq!(r.resolve(at).cell, expected, "{because}");
    }
}
