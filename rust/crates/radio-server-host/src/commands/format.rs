//! Lire les arguments et mettre en forme les resultats comme la version C#.

use std::fmt;
use std::io::ErrorKind;
use std::str::FromStr;

use chrono::{DateTime as ChronoDateTime, Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta};
use radio_contracts::text::eq_ignore_case;
use radio_contracts::{DateTime, PickSourceDto, TimeZone, clock_conditions};
use radio_server_core::scheduling::grid_resolver::local_hour_to_utc;

use crate::error::{HostError, Result};

/// `mm:ss` ; les heures ne se voient pas.
pub fn mm_ss(ms: i64) -> String {
    let seconds = ms.unsigned_abs() / 1000;
    format!("{:02}:{:02}", seconds / 60 % 60, seconds % 60)
}

/// `d.hh:mm:ss`.
pub fn days_hms(ms: i64) -> String {
    let seconds = ms.unsigned_abs() / 1000;
    format!(
        "{}.{:02}:{:02}:{:02}",
        seconds / 86_400,
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// `+m:ss`.
pub fn signed(ms: i32) -> String {
    let seconds = ms.unsigned_abs() / 1000;
    format!("{}{}:{:02}", if ms < 0 { '-' } else { '+' }, seconds / 60 % 60, seconds % 60)
}

/// Heure de la station, au format de chrono.
pub fn zoned(utc: DateTime, zone: TimeZone, format: &str) -> String {
    utc.in_zone(zone).naive().format(format).to_string()
}

/// Heure de la machine, au format de chrono.
pub fn machine(utc: DateTime, format: &str) -> String {
    ChronoDateTime::<Local>::from(utc.to_utc()).format(format).to_string()
}

/// Valeur absente d'une ligne du journal.
pub fn or_null<T: fmt::Display>(value: Option<T>) -> String {
    value.map_or_else(|| "null".to_owned(), |value| value.to_string())
}

pub fn or_dash<T: fmt::Display>(value: Option<T>) -> String {
    value.map_or_else(|| "-".to_owned(), |value| value.to_string())
}

pub fn number<T: FromStr>(text: &str) -> Result<T> {
    let parsed = text.trim().parse().ok();
    parsed.ok_or_else(|| {
        HostError::Other(
            "System.FormatException",
            format!("The input string '{text}' was not in a correct format."),
        )
    })
}

/// `yyyy-MM-dd`.
pub fn date(text: &str) -> Result<NaiveDate> {
    let shaped = text.len() == 10
        && text
            .bytes()
            .enumerate()
            .all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() });
    let parsed = if shaped {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()
    } else {
        None
    };
    parsed.ok_or_else(|| {
        HostError::Other(
            "System.FormatException",
            format!("String '{text}' was not recognized as a valid DateOnly."),
        )
    })
}

/// Date d'une ligne du journal.
pub fn log_date(date: NaiveDate) -> String {
    date.format("%m/%d/%Y").to_string()
}

/// `HH:mm` ou `HH:mm:ss`.
pub fn time(text: &str) -> Option<NaiveTime> {
    ["%H:%M", "%H:%M:%S"]
        .iter()
        .find_map(|format| NaiveTime::parse_from_str(text.trim(), format).ok())
}

/// `yyyy-MM-ddTHH:mm`, avec ou sans secondes.
pub fn date_time(text: &str) -> Result<NaiveDateTime> {
    let shaped = text.trim().replace(' ', "T");
    let found = ["%Y-%m-%dT%H:%M", "%Y-%m-%dT%H:%M:%S%.f"]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(&shaped, format).ok());
    let found = found.or_else(|| date(&shaped).ok().map(|day| day.and_time(NaiveTime::MIN)));
    found.ok_or_else(|| {
        HostError::Other(
            "System.FormatException",
            format!("String '{text}' was not recognized as a valid DateTime."),
        )
    })
}

/// 0 dimanche … 6 samedi.
pub fn day(text: &str) -> Result<i32> {
    const NAMES: [[&str; 3]; 7] = [
        ["0", "dim", "sun"],
        ["1", "lun", "mon"],
        ["2", "mar", "tue"],
        ["3", "mer", "wed"],
        ["4", "jeu", "thu"],
        ["5", "ven", "fri"],
        ["6", "sam", "sat"],
    ];
    let wanted = text.to_lowercase();
    let found = (0..).zip(NAMES).find(|(_, names)| names.contains(&wanted.as_str()));
    found
        .map(|(day, _)| day)
        .ok_or_else(|| HostError::argument(format!("Jour inconnu : {text} (0-6, lun..dim, all)")))
}

/// Un jour, ou `all`.
pub fn day_or_all(text: &str) -> Result<Vec<i32>> {
    if is_all(text) { Ok((0..7).collect()) } else { Ok(vec![day(text)?]) }
}

/// `lun,mar`, ou `all`.
pub fn days(text: &str) -> Result<Vec<i32>> {
    if is_all(text) {
        Ok((0..7).collect())
    } else {
        parts(text).map(day).collect()
    }
}

/// « 6 », « 6-9 », « 6,12,18 », ou `all`.
pub fn hours(text: &str) -> Result<Vec<i32>> {
    if is_all(text) {
        return Ok((0..24).collect());
    }
    let mut hours = Vec::new();
    for part in text.split(',').filter(|part| !part.is_empty()) {
        match part.split_once('-').filter(|(from, _)| !from.is_empty()) {
            Some((from, to)) => hours.extend(number::<i32>(from)?..=number(to)?),
            None => hours.push(number(part)?),
        }
    }
    Ok(hours)
}

fn is_all(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("all")
}

/// Les morceaux d'une liste a virgules, sans espaces ni vides.
pub fn parts(text: &str) -> impl Iterator<Item = &str> {
    text.split(',').map(str::trim).filter(|part| !part.is_empty())
}

pub fn day_label(day: i32) -> &'static str {
    match day {
        1 => "lun",
        2 => "mar",
        3 => "mer",
        4 => "jeu",
        5 => "ven",
        6 => "sam",
        _ => "dim",
    }
}

pub fn timing_label(timing: i32) -> &'static str {
    match timing {
        1 => "H",
        2 => "S",
        _ => " ",
    }
}

pub fn pick_source(source: &PickSourceDto) -> String {
    if clock_conditions::is_empty(Some(source)) {
        return "toute la mediatheque".to_owned();
    }
    let range = |from: Option<i32>, to: Option<i32>| {
        let text = |value: Option<i32>| value.map(|v| v.to_string()).unwrap_or_default();
        (from.is_some() || to.is_some()).then(|| format!("{}-{}", text(from), text(to)))
    };
    let described = [
        source.category_id.map(|id| format!("categorie #{id}")),
        source.virtual_folder_id.map(|id| format!("dossier #{id}")),
        range(source.year_from, source.year_to).map(|years| format!("annees {years}")),
        range(source.energy_min, source.energy_max).map(|energy| format!("energie {energy}")),
        source.genre.clone(),
        source.mood.clone(),
    ];
    described.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// Lignes d'un fichier de texte UTF-8.
pub fn read_lines(path: &str) -> Result<Vec<String>> {
    Ok(read_text(path)?.lines().map(str::to_owned).collect())
}

pub fn read_file(path: &str) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|error| match error.kind() {
        ErrorKind::NotFound => HostError::Other("System.IO.FileNotFoundException", format!("Could not find file '{path}'.")),
        _ => HostError::Other("System.IO.IOException", format!("{path} : {error}")),
    })
}

pub fn read_text(path: &str) -> Result<String> {
    let bytes = read_file(path)?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

/// Lignes utiles d'un fichier d'import, avec leur numero ; `#` ouvre un commentaire.
pub fn import_lines(path: &str) -> Result<Vec<(usize, String)>> {
    let lines = read_lines(path)?;
    let useful = (1..).zip(lines).map(|(number, line)| (number, line.trim().to_owned()));
    Ok(useful.filter(|(_, line)| !line.is_empty() && !line.starts_with('#')).collect())
}

/// `None` : code vide ou `MAIN`, la liste principale.
pub fn wanted_list(code: Option<&str>) -> Option<&str> {
    code.filter(|code| !code.trim().is_empty() && !eq_ignore_case(code, "MAIN"))
}

/// `Path.GetFullPath` : chemin absolu, sans `.` ni `..`, qui n'a pas besoin d'exister.
pub fn full_path(path: &str) -> String {
    use std::path::Component;
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.into());
    let mut full = std::path::PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::ParentDir => _ = full.pop(),
            Component::CurDir => {}
            other => full.push(other),
        }
    }
    let mut full = full.to_string_lossy().into_owned();
    if path.ends_with('/') && !full.ends_with('/') {
        full.push('/');
    }
    full
}

/// Nom du compte du systeme, auteur des modifications faites a la ligne de commande.
pub fn user_name() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let effective = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:")?.split_whitespace().nth(1).map(str::to_owned));
    let accounts = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
    let named = accounts.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        (fields.nth(1) == effective.as_deref()).then(|| name.to_owned())
    });
    named
        .or_else(|| std::env::var("USER").or_else(|_| std::env::var("USERNAME")).ok())
        .unwrap_or_default()
}

fn out_of_range() -> HostError {
    HostError::Other(
        "System.ArgumentOutOfRangeException",
        "Hour, Minute, and Second parameters describe an un-representable DateTime.".to_owned(),
    )
}

/// Heure de la station, en UTC.
pub fn station_hour(date: NaiveDate, hour: i32, zone: TimeZone) -> Result<DateTime> {
    if (0..24).contains(&hour) {
        Ok(local_hour_to_utc(date, hour, zone))
    } else {
        Err(out_of_range())
    }
}

/// Minuit a la station, `days` jours apres cette date.
pub fn station_midnight(date: NaiveDate, days: i32, zone: TimeZone) -> Result<DateTime> {
    station_hour(add_days(date, days)?, 0, zone)
}

pub fn add_days(date: NaiveDate, days: i32) -> Result<NaiveDate> {
    let day = date
        .checked_add_signed(TimeDelta::days(days.into()))
        .filter(|day| (1..=9999).contains(&day.year()));
    day.ok_or_else(out_of_range)
}

pub fn add_hours(utc: DateTime, hours: i32) -> Result<DateTime> {
    let end = utc
        .naive()
        .checked_add_signed(TimeDelta::hours(hours.into()))
        .filter(|end| (1..=9999).contains(&end.year()));
    end.map(|end| DateTime::new(end, utc.kind())).ok_or_else(out_of_range)
}
