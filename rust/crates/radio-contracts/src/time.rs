//! Dates, heures et durées du contrat. Pas d'équivalent dans `src/` : ce module tient lieu du `DateTime` de .NET, avec `chrono` dessous.
//!
//! - `DateTime` (C#) → [`DateTime`] : un instant à 100 ns près, et son genre : UTC (écrit avec « Z ») ou non précisé (écrit sans rien) ;
//! - `DateOnly` → [`NaiveDate`] ; `TimeSpan` → [`TimeDelta`] ; `TimeZoneInfo` → [`TimeZone`] (noms IANA).

use std::cmp::Ordering;
use std::fmt;
use std::ops::{Add, Sub};

use chrono::{DateTime as ChronoDateTime, Datelike, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike, Utc, Weekday};

use crate::json::Wire;

/// Fuseau horaire d'une station.
pub type TimeZone = chrono_tz::Tz;

/// Unités de 100 ns, le pas du `DateTime` et du `TimeSpan` de .NET.
pub const TICKS_PER_SECOND: i64 = 10_000_000;
pub const TICKS_PER_MINUTE: i64 = 60 * TICKS_PER_SECOND;
const TICKS_PER_DAY: i64 = 24 * 60 * TICKS_PER_MINUTE;

/// Genre d'un [`DateTime`] : le `DateTimeKind` de .NET, sans `Local` (une date lue avec un décalage est ramenée en UTC).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DateTimeKind {
    /// Heure locale de la station, ou date sans fuseau.
    #[default]
    Unspecified,
    Utc,
}

/// Date et heure, comme le `DateTime` de .NET : l'égalité et l'ordre ne regardent que la date et l'heure, jamais le genre.
#[derive(Debug, Clone, Copy)]
pub struct DateTime {
    value: NaiveDateTime,
    kind: DateTimeKind,
}

impl DateTime {
    /// `default(DateTime)` : le 1er janvier de l'an 1, genre non précisé.
    pub const MIN: DateTime = DateTime {
        value: NaiveDateTime::new(NaiveDate::from_ymd_opt(1, 1, 1).unwrap(), NaiveTime::MIN),
        kind: DateTimeKind::Unspecified,
    };

    /// Tronqué à 100 ns.
    pub fn new(value: NaiveDateTime, kind: DateTimeKind) -> Self {
        let value = value.with_nanosecond(value.nanosecond() / 100 * 100).unwrap_or(value);
        Self { value, kind }
    }

    /// Instant UTC. Panique si la date n'existe pas, comme le constructeur de .NET.
    pub fn utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> Self {
        Self {
            kind: DateTimeKind::Utc,
            ..Self::local(year, month, day, hour, minute, second)
        }
    }

    /// Heure de station (genre non précisé). Panique si la date n'existe pas.
    pub fn local(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> Self {
        let value = NaiveDate::from_ymd_opt(year, month, day)
            .and_then(|d| d.and_hms_opt(hour, minute, second))
            .expect("date inexistante");
        Self {
            value,
            kind: DateTimeKind::Unspecified,
        }
    }

    pub fn utc_now() -> Self {
        Utc::now().into()
    }

    pub fn kind(self) -> DateTimeKind {
        self.kind
    }

    /// `DateTime.SpecifyKind` : la même date et heure, sous un autre genre.
    pub fn with_kind(self, kind: DateTimeKind) -> Self {
        Self { kind, ..self }
    }

    pub fn naive(self) -> NaiveDateTime {
        self.value
    }

    /// L'instant, la date et l'heure étant lues en UTC quel que soit le genre.
    pub fn to_utc(self) -> ChronoDateTime<Utc> {
        self.value.and_utc()
    }

    pub fn date(self) -> NaiveDate {
        self.value.date()
    }

    pub fn hour(self) -> u32 {
        self.value.hour()
    }

    /// `(int)DayOfWeek` : 0 dimanche … 6 samedi.
    pub fn day_of_week(self) -> i32 {
        self.value.weekday().num_days_from_sunday() as i32
    }

    /// `TimeOfDay.Ticks` : temps écoulé depuis minuit, en unités de 100 ns.
    pub fn time_of_day_ticks(self) -> i64 {
        i64::from(self.value.num_seconds_from_midnight()) * TICKS_PER_SECOND + i64::from(self.value.nanosecond() / 100)
    }

    /// Unités de 100 ns depuis le 1er janvier de l'an 1.
    pub fn ticks(self) -> i64 {
        (self.value.date() - Self::MIN.value.date()).num_days() * TICKS_PER_DAY + self.time_of_day_ticks()
    }

    pub fn from_ticks(ticks: i64, kind: DateTimeKind) -> Self {
        Self {
            value: Self::MIN.value + span_from_ticks(ticks),
            kind,
        }
    }

    pub fn add_ms(self, ms: i64) -> Self {
        self + TimeDelta::milliseconds(ms)
    }

    /// `TimeZoneInfo.ConvertTimeFromUtc` : l'heure de la station à cet instant, lu en UTC quel que soit son genre. Comme .NET, une station à l'heure « UTC » garde le genre UTC.
    pub fn in_zone(self, zone: TimeZone) -> Self {
        Self {
            value: self.to_utc().with_timezone(&zone).naive_local(),
            kind: if zone == TimeZone::UTC {
                DateTimeKind::Utc
            } else {
                DateTimeKind::Unspecified
            },
        }
    }

    /// Forme lue par `System.Text.Json` : ISO 8601 étendu, date seule acceptée, 1 à 16 décimales (7 gardées), « Z » ou décalage facultatif.
    pub fn parse(text: &str) -> Option<Self> {
        let (date, rest) = text.split_at_checked(10)?;
        let date = parse_date(date)?;
        if rest.is_empty() {
            return Some(Self {
                value: date.and_time(NaiveTime::MIN),
                kind: DateTimeKind::Unspecified,
            });
        }
        let mut rest = rest.strip_prefix('T')?;
        let hour = two_digits(&mut rest)?;
        rest = rest.strip_prefix(':')?;
        let minute = two_digits(&mut rest)?;
        let (mut second, mut ticks) = (0, 0);
        if let Some(r) = rest.strip_prefix(':') {
            rest = r;
            second = two_digits(&mut rest)?;
            if let Some(r) = rest.strip_prefix('.') {
                let n = r.bytes().take_while(u8::is_ascii_digit).count();
                if n > 16 {
                    return None;
                }
                ticks = r[..n]
                    .bytes()
                    .chain(std::iter::repeat(b'0'))
                    .take(7)
                    .fold(0, |v, b| v * 10 + u32::from(b - b'0'));
                rest = &r[n..];
            }
        }
        let value = date.and_time(NaiveTime::from_hms_nano_opt(hour, minute, second, ticks * 100)?);
        if rest.is_empty() {
            return Some(Self {
                value,
                kind: DateTimeKind::Unspecified,
            });
        }
        if rest == "Z" {
            return Some(Self {
                value,
                kind: DateTimeKind::Utc,
            });
        }
        let sign = if rest.starts_with('+') { 1 } else { -1 };
        rest = rest.strip_prefix(['+', '-'])?;
        let mut offset = i64::from(two_digits(&mut rest)?) * 60;
        if let Some(r) = rest.strip_prefix(':') {
            rest = r;
            let minutes = two_digits(&mut rest)?;
            if minutes > 59 {
                return None;
            }
            offset += i64::from(minutes);
        }
        if !rest.is_empty() || offset > 14 * 60 {
            return None;
        }
        Some(Self {
            value: value.checked_sub_signed(TimeDelta::minutes(sign * offset))?,
            kind: DateTimeKind::Utc,
        })
    }
}

fn two_digits(text: &mut &str) -> Option<u32> {
    let (head, rest) = text.split_at_checked(2)?;
    *text = rest;
    if head.bytes().all(|b| b.is_ascii_digit()) {
        head.parse().ok()
    } else {
        None
    }
}

impl Default for DateTime {
    fn default() -> Self {
        Self::MIN
    }
}

impl PartialEq for DateTime {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

impl Eq for DateTime {}

impl PartialOrd for DateTime {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for DateTime {
    fn cmp(&self, other: &Self) -> Ordering {
        self.value.cmp(&other.value)
    }
}

impl std::hash::Hash for DateTime {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.value.hash(state);
    }
}

impl Add<TimeDelta> for DateTime {
    type Output = DateTime;
    fn add(self, span: TimeDelta) -> DateTime {
        DateTime::new(self.value + span, self.kind)
    }
}

impl Sub<TimeDelta> for DateTime {
    type Output = DateTime;
    fn sub(self, span: TimeDelta) -> DateTime {
        DateTime::new(self.value - span, self.kind)
    }
}

impl Sub for DateTime {
    type Output = TimeDelta;
    fn sub(self, other: DateTime) -> TimeDelta {
        self.value - other.value
    }
}

impl From<ChronoDateTime<Utc>> for DateTime {
    fn from(value: ChronoDateTime<Utc>) -> Self {
        Self::new(value.naive_utc(), DateTimeKind::Utc)
    }
}

/// Forme du contrat : « 2026-01-31T12:00:00.5Z », fraction sans zéros de fin, « Z » seulement en UTC.
impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.value.format("%Y-%m-%dT%H:%M:%S"))?;
        let ticks = self.value.nanosecond() / 100;
        if ticks > 0 {
            write!(f, ".{}", format!("{ticks:07}").trim_end_matches('0'))?;
        }
        if self.kind == DateTimeKind::Utc { f.write_str("Z") } else { Ok(()) }
    }
}

impl serde::Serialize for DateTime {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Wire::write(self, serializer)
    }
}

impl<'de> serde::Deserialize<'de> for DateTime {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Wire::read(deserializer)
    }
}

/// `(int)DayOfWeek` d'une date : 0 dimanche … 6 samedi.
pub fn day_of_week(date: NaiveDate) -> i32 {
    date.weekday().num_days_from_sunday() as i32
}

/// Jour de la semaine d'un numéro `DayOfWeek` (0 dimanche … 6 samedi).
pub fn weekday(day_of_week: i32) -> Option<Weekday> {
    u8::try_from(day_of_week)
        .ok()
        .filter(|d| *d < 7)
        .and_then(|d| Weekday::try_from((d + 6) % 7).ok())
}

/// Date « aaaa-mm-jj », rien d'autre.
pub fn parse_date(text: &str) -> Option<NaiveDate> {
    let b = text.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) {
        return None;
    }
    let year = text[..4].parse().ok().filter(|y| *y > 0)?;
    NaiveDate::from_ymd_opt(year, text[5..7].parse().ok()?, text[8..].parse().ok()?)
}

/// `TimeSpan.Ticks`, tronqué à 100 ns.
pub fn span_ticks(span: TimeDelta) -> i64 {
    span.num_seconds() * TICKS_PER_SECOND + i64::from(span.subsec_nanos()) / 100
}

pub fn span_from_ticks(ticks: i64) -> TimeDelta {
    TimeDelta::seconds(ticks / TICKS_PER_SECOND) + TimeDelta::nanoseconds(ticks % TICKS_PER_SECOND * 100)
}

/// Forme « c » de `TimeSpan` : « hh:mm:ss », avec les jours devant et sept décimales derrière s'il y en a.
pub fn format_span(span: TimeDelta) -> String {
    let ticks = span_ticks(span);
    let sign = if ticks < 0 { "-" } else { "" };
    let ticks = ticks.unsigned_abs();
    let second = TICKS_PER_SECOND as u64;
    let (seconds, fraction) = (ticks / second, ticks % second);
    let days = seconds / 86_400;
    let mut text = String::from(sign);
    if days > 0 {
        text += &format!("{days}.");
    }
    text += &format!("{:02}:{:02}:{:02}", seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    if fraction > 0 {
        text += &format!(".{fraction:07}");
    }
    text
}

/// Lit la forme de [`format_span`] ; une à sept décimales.
pub fn parse_span(text: &str) -> Option<TimeDelta> {
    let (negative, text) = text.strip_prefix('-').map_or((false, text), |t| (true, t));
    let colon = text.find(':')?;
    let (days, mut rest) = match text[..colon].split_once('.') {
        Some((d, _)) if !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()) => {
            (d.parse::<i64>().ok().filter(|d| *d <= 10_675_199)?, &text[d.len() + 1..])
        }
        Some(_) => return None,
        None => (0, text),
    };
    let hours = two_digits(&mut rest)?;
    rest = rest.strip_prefix(':')?;
    let minutes = two_digits(&mut rest)?;
    rest = rest.strip_prefix(':')?;
    let seconds = two_digits(&mut rest)?;
    let mut ticks = 0;
    if let Some(fraction) = rest.strip_prefix('.') {
        if fraction.is_empty() || fraction.len() > 7 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        ticks = fraction
            .bytes()
            .chain(std::iter::repeat(b'0'))
            .take(7)
            .fold(0, |v, b| v * 10 + i64::from(b - b'0'));
    } else if !rest.is_empty() {
        return None;
    }
    if hours > 23 || minutes > 59 || seconds > 59 {
        return None;
    }
    let total = i128::from(days) * i128::from(TICKS_PER_DAY)
        + i128::from(hours * 3600 + minutes * 60 + seconds) * i128::from(TICKS_PER_SECOND)
        + i128::from(ticks);
    i64::try_from(if negative { -total } else { total }).ok().map(span_from_ticks)
}
