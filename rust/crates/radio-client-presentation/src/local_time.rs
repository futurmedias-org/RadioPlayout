//! Heures locales : celles du poste, et celles d'une station dans son fuseau.

use chrono::{Local, LocalResult, NaiveDateTime, TimeDelta, TimeZone as _};
use radio_audio::TimeSpan;
use radio_contracts::{DateTime, DateTimeKind, TimeZone};

/// Heure de la station a un instant.
pub fn in_zone(utc: DateTime, zone: TimeZone) -> NaiveDateTime {
    utc.in_zone(zone).naive()
}

/// Instant d'une heure de la station. Une heure double (fin de l'heure d'ete) est celle de l'heure d'hiver ; une heure sautee, la suivante.
pub fn zone_to_utc(local: NaiveDateTime, zone: TimeZone) -> DateTime {
    let utc = (0..4).find_map(|step| match zone.from_local_datetime(&(local + TimeDelta::minutes(30 * step))) {
        LocalResult::Single(at) | LocalResult::Ambiguous(_, at) => Some(at.naive_utc()),
        LocalResult::None => None,
    });
    DateTime::new(utc.unwrap_or(local), DateTimeKind::Utc)
}

/// Heure du poste a un instant (`ToLocalTime`).
pub fn to_local(utc: DateTime) -> NaiveDateTime {
    utc.to_utc().with_timezone(&Local).naive_local()
}

pub fn plus(time: NaiveDateTime, span: TimeSpan) -> NaiveDateTime {
    let span = TimeDelta::microseconds(span.ticks() / 10) + TimeDelta::nanoseconds(span.ticks() % 10 * 100);
    time.checked_add_signed(span).unwrap_or(time)
}

/// Temps ecoule depuis `earlier`.
pub fn since(time: NaiveDateTime, earlier: NaiveDateTime) -> TimeSpan {
    TimeSpan::from_ticks(radio_contracts::time::span_ticks(time - earlier))
}

/// Fuseau du poste (`TimeZoneInfo.Local`) ; UTC quand le systeme ne le dit pas.
pub fn machine_zone() -> TimeZone {
    let name = std::env::var("TZ")
        .ok()
        .filter(|name| !name.is_empty())
        .or_else(|| iana_time_zone::get_timezone().ok());
    name.and_then(|name| name.trim_start_matches(':').parse().ok())
        .unwrap_or(TimeZone::UTC)
}
