//! Morceaux de `Scheduling/GridResolver.cs` dont ce crate a besoin sans la programmation : fuseau d'une station et debut d'heure.

use radio_contracts::time::TICKS_PER_MINUTE;
use radio_contracts::{DateTime, DateTimeKind, TimeZone, text};

/// Fuseau par son nom IANA ; UTC s'il est vide ou inconnu.
pub fn find_time_zone(id: Option<&str>) -> TimeZone {
    match id {
        Some(id) if !text::is_blank(Some(id)) => id.parse().unwrap_or(TimeZone::UTC),
        _ => TimeZone::UTC,
    }
}

/// Debut de l'heure d'un instant UTC.
pub fn floor_hour(utc: DateTime) -> DateTime {
    let ticks = utc.ticks();
    DateTime::from_ticks(ticks - ticks.rem_euclid(60 * TICKS_PER_MINUTE), DateTimeKind::Utc)
}
