//! Rotations multi-semaines et mensuelles : priorite de resolution. La correspondance par date (`grid_rotation`) est testee avec le contrat.

use chrono::{Days, NaiveDate};
use radio_contracts::grid_rotation;
use radio_server_core::scheduling::grid_resolver::{GridResolver, local_hour_to_utc};
use radio_server_data::{GridAssignment, GridException};

use super::data::paris;

#[test]
fn resolver_prefers_month_then_week_cycle_then_default_and_exceptions_still_win() {
    let cell = |hour, clock_id, rotation: &str| GridAssignment {
        station_id: 1,
        day_of_week: 1,
        hour,
        clock_id,
        rotation: rotation.into(),
        ..Default::default()
    };
    let mut grid: Vec<GridAssignment> = (0..24).map(|h| cell(h, 1, grid_rotation::DEFAULT)).collect();
    grid.extend([cell(8, 2, "w1of2"), cell(8, 3, "w2of2"), cell(8, 4, grid_rotation::MONTH_FIRST)]);
    let monday1 = NaiveDate::from_ymd_opt(2026, 9, 7).unwrap(); // 1er lundi de septembre
    let monday2 = monday1 + Days::new(7);
    let monday3 = monday1 + Days::new(14);
    let special = GridException {
        station_id: 1,
        date: monday3,
        hour: Some(8),
        clock_id: 9,
        note: Some("special".into()),
        ..Default::default()
    };
    let r = GridResolver::new(paris(), &grid, &[special]);
    let at = |day, hour| r.resolve(local_hour_to_utc(day, hour, paris()));

    assert_eq!(
        at(monday1, 8).cell.clock_id,
        Some(4),
        "le 1er lundi du mois bat les cycles de semaines"
    );
    let week2 = at(monday2, 8).cell.clock_id;
    assert!(matches!(week2, Some(2 | 3)), "{week2:?}");
    assert_eq!(
        at(monday2 + Days::new(14), 8).cell.clock_id,
        week2,
        "meme semaine du cycle deux semaines plus tard"
    );
    let exception = at(monday3, 8);
    assert_eq!(exception.cell.clock_id, Some(9), "exception de date");
    assert_eq!(exception.exception_note.as_deref(), Some("special"));
    assert_eq!(
        at(monday2, 9).cell.clock_id,
        Some(1),
        "pas de rotation posee a 9 h : valeur par defaut"
    );
    assert_ne!(r.resolve_grid(monday2, 1, 8).clock_id, Some(1));
}
