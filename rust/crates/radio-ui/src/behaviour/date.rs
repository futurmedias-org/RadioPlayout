//! Dates telles que le poste les ecrit et les lit : `DateTime` de .NET en francais. Dans les proprietes, une date est un texte ISO (`2026-12-25`).

use chrono::{Datelike, Months, NaiveDate};

use crate::value::Value;

/// Annee a deux chiffres a partir de laquelle le siecle est le precedent (`Calendar.TwoDigitYearMax`).
const LAST_CENTURY: i32 = 50;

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
pub(super) const SHORT_MONTHS: [&str; 12] = [
    "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc.",
];
/// Jours a partir du dimanche, comme `DayOfWeek`.
const DAYS: [&str; 7] = ["dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"];
const SHORT_DAYS: [&str; 7] = ["dim.", "lun.", "mar.", "mer.", "jeu.", "ven.", "sam."];
pub(super) const SHORTEST_DAYS: [&str; 7] = ["di", "lu", "ma", "me", "je", "ve", "sa"];

/// Date d'une propriete. L'heure qui la suit est laissee de cote.
pub(crate) fn from_value(value: &Value) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(value.as_text()?.get(..10)?, "%Y-%m-%d").ok()
}

pub(super) fn to_value(date: Option<NaiveDate>) -> Value {
    date.map_or(Value::Null, |date| Value::text(&date.format("%Y-%m-%d").to_string()))
}

pub(super) fn first_of_month(date: NaiveDate) -> NaiveDate {
    date.with_day(1).unwrap_or(date)
}

/// Mois entre deux dates, sans tenir compte du jour.
pub(super) fn months_between(from: NaiveDate, to: NaiveDate) -> i32 {
    (to.year() - from.year()) * 12 + to.month() as i32 - from.month() as i32
}

pub(super) fn add_months(date: NaiveDate, months: i32) -> Option<NaiveDate> {
    let step = Months::new(months.unsigned_abs());
    let moved = if months < 0 {
        date.checked_sub_months(step)
    } else {
        date.checked_add_months(step)
    };
    moved.filter(|date| (1..=9999).contains(&date.year()))
}

/// Mois et annee, au-dessus d'un calendrier (`Y`).
pub(super) fn month_title(date: NaiveDate) -> String {
    format!("{} {}", MONTHS[date.month0() as usize], date.year())
}

/// Ecrit une date dans un format de .NET.
pub(super) fn format(date: NaiveDate, pattern: &str) -> String {
    let mut text = String::new();
    let mut rest = pattern;
    while let Some(first) = rest.chars().next() {
        let length = rest.chars().take_while(|c| *c == first).count();
        let (day, month, year) = (date.day() as i32, date.month() as i32, date.year());
        let weekday = date.weekday().num_days_from_sunday() as usize;
        let written = match (first, length) {
            ('d', 1) => day.to_string(),
            ('d', 2) => format!("{day:02}"),
            ('d', 3) => SHORT_DAYS[weekday].to_owned(),
            ('d', _) => DAYS[weekday].to_owned(),
            ('M', 1) => month.to_string(),
            ('M', 2) => format!("{month:02}"),
            ('M', 3) => SHORT_MONTHS[month as usize - 1].to_owned(),
            ('M', _) => MONTHS[month as usize - 1].to_owned(),
            ('y', 1) => (year % 100).to_string(),
            ('y', 2) => format!("{:02}", year % 100),
            ('y', width) => format!("{year:0width$}"),
            _ => first.to_string().repeat(length),
        };
        text.push_str(&written);
        rest = &rest[first.len_utf8() * length..];
    }
    text
}

/// Lit une date tapee, comme `DateTime.Parse` en francais : jour, mois, annee, avec des chiffres ou le nom du mois. Une heure derriere la date est acceptee.
pub(super) fn parse(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let lower = text.to_lowercase();
    let mut words: Vec<&str> = lower
        .split([' ', '/', '-', ',', '\u{a0}', '\u{202f}'])
        .filter(|word| !word.is_empty())
        .collect();
    let is_time = |word: &str| {
        let parts: Vec<_> = word.split(':').map(str::parse::<u32>).collect();
        matches!(parts[..], [Ok(0..=23), Ok(0..=59)] | [Ok(0..=23), Ok(0..=59), Ok(0..=59)])
    };
    if words.last().is_some_and(|word| is_time(word)) {
        words.pop();
        if words.is_empty() {
            return Some(today);
        }
    }
    let mut weekday = None;
    if let Some(found) = words
        .first()
        .and_then(|word| DAYS.iter().chain(&SHORT_DAYS).position(|day| day == word))
    {
        weekday = Some(found % 7);
        words.remove(0);
    }
    let mut month = None;
    let mut numbers = Vec::new();
    for word in words {
        if let Some(found) = MONTHS.iter().chain(&SHORT_MONTHS).position(|name| *name == word) {
            if month.replace(found as i32 % 12 + 1).is_some() {
                return None;
            }
            continue;
        }
        for digits in word.split('.').filter(|digits| !digits.is_empty()) {
            if digits.len() > 4 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            numbers.push((digits.parse::<i32>().ok()?, digits.len()));
        }
    }
    let is_year = |number: &(i32, usize)| number.1 > 2;
    let year_of = |(year, digits): (i32, usize)| match digits {
        1 | 2 if year < LAST_CENTURY => 2000 + year,
        1 | 2 => 1900 + year,
        _ => year,
    };
    let (day, month, year) = match (month, &numbers[..]) {
        (Some(month), [year]) if is_year(year) => (1, month, year.0),
        (Some(month), [(day, _)]) => (*day, month, today.year()),
        (Some(month), [year, (day, _)]) if is_year(year) => (*day, month, year.0),
        (Some(month), [(day, _), year]) => (*day, month, year_of(*year)),
        (None, [year, (month, _)]) if is_year(year) => (1, *month, year.0),
        (None, [(month, _), year]) if is_year(year) => (1, *month, year.0),
        (None, [(day, _), (month, _)]) => (*day, *month, today.year()),
        (None, [year, (month, _), (day, _)]) if is_year(year) => (*day, *month, year.0),
        (None, [(day, _), (month, _), year]) => (*day, *month, year_of(*year)),
        _ => return None,
    };
    let date = NaiveDate::from_ymd_opt(year, month.try_into().ok()?, day.try_into().ok()?)?;
    weekday
        .is_none_or(|weekday| date.weekday().num_days_from_sunday() as usize == weekday)
        .then_some(date)
        .filter(|date| date.year() >= 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reponses de `DateTime.Parse` en `fr-FR`, relevees le 25 decembre 2026.
    #[test]
    fn typed_dates_are_read_like_dotnet() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
        let answers = "25/12/2026|2026-12-25 25/12/26|2026-12-25 1/2/49|2049-02-01 1/2/50|1950-02-01 25/12|2026-12-25 12/2026|2026-12-01 \
            25-12-2026|2026-12-25 25.12.2026|2026-12-25 25_12_2026|2026-12-25 2026-12-25|2026-12-25 2026/12/25|2026-12-25 25122026|- \
            25_décembre_2026|2026-12-25 25_décembre|2026-12-25 25_déc._2026|2026-12-25 25_déc_2026|- décembre_2026|2026-12-01 \
            vendredi_25_décembre_2026|2026-12-25 ven._25_déc._2026|2026-12-25 jeudi_25_décembre_2026|- 25/12/2026_10:30|2026-12-25 12:30|2026-12-25 \
            31/02/2026|- 32/01/2026|- 13/13/2026|- 5|- abc|- _25/12/2026_|2026-12-25 25/12/2026.|2026-12-25 1/1/1|2001-01-01 29/02/2028|2028-02-29 \
            25/12/126|0126-12-25 décembre_25_2026|2026-12-25 25_DÉCEMBRE_2026|2026-12-25 25_decembre_2026|- 25/déc./2026|2026-12-25 25-déc-26|- \
            2026_12_25|2026-12-25 12_25_2026|- 25,12,2026|2026-12-25 1er_janvier_2026|- 25_/_12_/_2026|2026-12-25 30/12/99|1999-12-30 2026-1-5|2026-01-05 \
            25/12/2026_10h30|-";
        for answer in answers.split_whitespace() {
            let (typed, wanted) = answer.split_once('|').unwrap();
            let read = parse(&typed.replace('_', " "), today).map_or_else(|| "-".to_owned(), |date| date.format("%Y-%m-%d").to_string());
            assert_eq!(read, wanted, "{typed}");
        }
    }

    #[test]
    fn dates_are_written_in_french() {
        let date = NaiveDate::from_ymd_opt(2026, 2, 3).unwrap();
        assert_eq!(format(date, "dd/MM/yyyy"), "03/02/2026");
        assert_eq!(format(date, "dddd d MMMM yyyy"), "mardi 3 février 2026");
        assert_eq!(month_title(date), "février 2026");
    }
}
