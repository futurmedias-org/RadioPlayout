//! Formats de temps et libelle d'un element (regles T2 et T7) : tout temps ou nom d'element ecrit a l'ecran passe par ici.
//!
//! Les chiffres d'horloge gardent deux-points et point decimal (« 3:01.0 ») ; les quantites en unites prennent la virgule (« 2,8 s »). Les durees et les
//! restes sont tronques a l'unite affichee ; le compte a rebours d'intro arrondit a la seconde superieure.

use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike};
use radio_audio::TimeSpan;

use crate::numbers;

/// Vrai signe moins, de la largeur d'un chiffre en police mono.
pub const MINUS: &str = "−";
/// Entre l'artiste et le titre.
pub const ITEM_SEPARATOR: &str = " — ";
/// Element sans artiste ni titre.
pub const UNTITLED: &str = "Sans titre";

const DAYS: [&str; 7] = ["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."];

/// « jeu. ».
pub fn short_day(date: NaiveDate) -> &'static str {
    DAYS[date.weekday().num_days_from_monday() as usize]
}

/// « 13:21:00 ».
pub fn time_of_day(time: NaiveDateTime) -> String {
    format!("{:02}:{:02}:{:02}", time.hour(), time.minute(), time.second())
}

/// Heure depuis minuit ; au-dela de 24 h, elle repart de 00.
pub fn time_since_midnight(since_midnight: TimeSpan) -> String {
    let s = (since_midnight.total_seconds().floor() as i64).rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// « 16:00 » : une heure de log, de grille, un top.
pub fn hour_minute(time: NaiveDateTime) -> String {
    format!("{:02}:{:02}", time.hour(), time.minute())
}

/// « jeu. 01/10 ».
pub fn day(date: NaiveDate) -> String {
    format!(
        "{} {:02}/{:02}",
        DAYS[date.weekday().num_days_from_monday() as usize],
        date.day(),
        date.month()
    )
}

/// « jeudi 1 octobre 2026 ».
pub fn long_day(date: NaiveDate) -> String {
    const DAYS: [&str; 7] = ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"];
    const MONTHS: [&str; 12] = [
        "janvier",
        "février",
        "mars",
        "avril",
        "mai",
        "juin",
        "juillet",
        "août",
        "septembre",
        "octobre",
        "novembre",
        "décembre",
    ];
    let day = DAYS[date.weekday().num_days_from_monday() as usize];
    format!("{day} {} {} {}", date.day(), MONTHS[date.month0() as usize], date.year())
}

/// « jeu. 1 oct. ».
pub fn short_date(date: NaiveDate) -> String {
    const MONTHS: [&str; 12] = [
        "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc.",
    ];
    format!("{} {} {}", short_day(date), date.day(), MONTHS[date.month0() as usize])
}

/// « jeu. 01/10/2026 13:21:00 ».
pub fn day_and_time(time: NaiveDateTime) -> String {
    format!("{}/{:04} {}", day(time.date()), time.year(), time_of_day(time))
}

/// « 3:14 », « 0:07 », « 1:02:50 », « −3:14 ».
pub fn duration(duration: TimeSpan) -> String {
    format!("{}{}", sign(duration), clock(whole_seconds(duration)))
}

pub fn duration_ms(milliseconds: i64) -> String {
    duration(TimeSpan::from_millis(milliseconds))
}

/// Duree estimee « ≈ 3:10 ».
pub fn approx(value: TimeSpan) -> String {
    format!("≈ {}", duration(value))
}

/// Ecart « +0:12 », « −1:30 » : toujours avec son signe.
pub fn signed(delta: TimeSpan) -> String {
    format!("{}{}", if delta.is_negative() { MINUS } else { "+" }, clock(whole_seconds(delta)))
}

pub fn signed_ms(milliseconds: i64) -> String {
    signed(TimeSpan::from_millis(milliseconds))
}

/// Reste d'un element a l'antenne : « −3:03 », puis « −7.9 » sous 10 s. Un reste negatif vaut zero.
pub fn remaining(remaining: TimeSpan) -> String {
    format!("{MINUS}{}", remaining_unsigned(remaining))
}

/// Le meme sans signe.
pub fn remaining_unsigned(remaining: TimeSpan) -> String {
    let remaining = remaining.max(TimeSpan::ZERO);
    let ms = numbers::round(remaining.total_milliseconds(), 3);
    if ms < 10_000.0 {
        let tenths = (ms / 100.0).floor() as i64;
        return format!("{}.{}", tenths / 10, tenths % 10);
    }
    clock(whole_seconds(remaining))
}

/// Compte a rebours a la seconde superieure : « 0:01 » tant qu'il reste du temps, « 0:00 » a la fin.
pub fn countdown(remaining: TimeSpan) -> String {
    let ms = numbers::round(remaining.max(TimeSpan::ZERO).total_milliseconds(), 3);
    clock((ms / 1000.0).ceil() as i64)
}

/// Temps precis du cue et du mix : « 3:01.0 », « 2:35.120 » (1 a 3 decimales, tronque).
pub fn precise(time: TimeSpan, decimals: usize) -> String {
    let decimals = decimals.clamp(1, 3);
    let unit = [100, 10, 1][decimals - 1];
    let ticks = (numbers::round(time.total_milliseconds(), 3).abs() / f64::from(unit)).floor() as i64;
    let per_second = i64::from(1000 / unit);
    format!("{}{}.{:0decimals$}", sign(time), clock(ticks / per_second), ticks % per_second)
}

pub fn precise_ms(milliseconds: i64, decimals: usize) -> String {
    precise(TimeSpan::from_millis(milliseconds), decimals)
}

/// « 3 s », « 2,8 s », « 0,25 s » : `decimals` au plus.
pub fn seconds(time: TimeSpan, decimals: usize) -> String {
    let decimals = decimals.min(3);
    let s = numbers::round_away(time.total_seconds(), decimals as i32);
    format!("{}{} s", if s < 0.0 { MINUS } else { "" }, numbers::french(s.abs(), decimals))
}

pub fn seconds_ms(milliseconds: i64, decimals: usize) -> String {
    seconds(TimeSpan::from_millis(milliseconds), decimals)
}

/// « 120 ms ».
pub fn milliseconds(milliseconds: i32) -> String {
    format!("{}{} ms", if milliseconds < 0 { MINUS } else { "" }, milliseconds.unsigned_abs())
}

/// « 34 min », tronque.
pub fn minutes(time: TimeSpan) -> String {
    format!("{}{} min", sign(time), (time.total_seconds().abs() / 60.0).floor() as i64)
}

/// « 12 s », « 4 min 05 s », « 1 h 05 min ».
pub fn words(time: TimeSpan) -> String {
    let (sign, s) = (sign(time), whole_seconds(time));
    if s >= 3600 {
        format!("{sign}{} h {:02} min", s / 3600, s / 60 % 60)
    } else if s >= 60 {
        format!("{sign}{} min {:02} s", s / 60, s % 60)
    } else {
        format!("{sign}{s} s")
    }
}

/// Nom d'un element, partout le meme : « Artiste — Titre », le titre seul, l'artiste seul, ou « Sans titre ».
pub fn item_label(artist: &str, title: &str) -> String {
    let (artist, title) = (clean(artist), clean(title));
    match (artist.is_empty(), title.is_empty()) {
        (false, false) => artist + ITEM_SEPARATOR + &title,
        (true, false) => title,
        (false, true) => artist,
        (true, true) => UNTITLED.to_owned(),
    }
}

/// Le meme entre guillemets francais, pour une phrase ou une confirmation.
pub fn item_quoted(artist: &str, title: &str) -> String {
    format!("« {} »", item_label(artist, title))
}

fn sign(time: TimeSpan) -> &'static str {
    if time.is_negative() { MINUS } else { "" }
}

/// Une erreur d'arrondi d'une milliseconde ne fait pas perdre une seconde.
fn whole_seconds(time: TimeSpan) -> i64 {
    (numbers::round(time.total_milliseconds().abs(), 3) / 1000.0).floor() as i64
}

fn clock(seconds: i64) -> String {
    if seconds >= 3600 {
        format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
