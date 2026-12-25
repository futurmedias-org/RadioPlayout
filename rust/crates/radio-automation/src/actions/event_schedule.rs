//! Porte de `EventSchedule.cs`.

use std::collections::BTreeSet;
use std::fmt;

use chrono::{Days, LocalResult, NaiveDate, NaiveDateTime, TimeZone as _};
use radio_contracts::text::{eq_ignore_case, is_blank, parse_int};
use radio_contracts::time::day_of_week;
use radio_contracts::{ArgumentError, DateTime, DateTimeKind, EventScheduleDto, ScheduleKind, TimeZone, TriggerKind};

use crate::actions::action_model::{ActionList, parse_i32};

/// Planification d'un evenement en heure locale de la station : une fois, tous les jours ou certains jours, aux heures du masque (0 = toutes) et aux minutes de la liste, a la
/// seconde donnee. Le calcul de la prochaine occurrence se fait en UTC : une heure locale inexistante (passage a l'heure d'ete) est sautee, une heure ambigue (retour a
/// l'heure d'hiver) n'a lieu qu'une fois, a sa premiere occurrence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventSchedule {
    pub kind: ScheduleKind,
    pub once_local: Option<DateTime>,
    pub days_mask: i32,
    pub hours_mask: i32,
    pub minutes: String,
    pub second: i32,
    pub from_date: Option<NaiveDate>,
    pub to_date: Option<NaiveDate>,
    pub lead_seconds: i32,
}

const EVERY_DAY: i32 = 0x7F;
/// Jours abreges de la culture fr-FR, dimanche d'abord.
const DAYS: [&str; 7] = ["dim.", "lun.", "mar.", "mer.", "jeu.", "ven.", "sam."];

impl EventSchedule {
    /// Toutes les heures a la minute 0, chaque jour.
    pub fn new(kind: ScheduleKind) -> Self {
        EventSchedule {
            kind,
            once_local: None,
            days_mask: 0,
            hours_mask: 0,
            minutes: "0".to_owned(),
            second: 0,
            from_date: None,
            to_date: None,
            lead_seconds: 0,
        }
    }

    pub fn once(local: DateTime, lead_seconds: i32) -> Self {
        EventSchedule {
            once_local: Some(local),
            lead_seconds,
            ..Self::new(ScheduleKind::Once)
        }
    }

    pub fn daily_at(hour: i32, minute: i32, second: i32, lead_seconds: i32) -> Self {
        EventSchedule {
            hours_mask: Self::hours_mask_of(&[hour]),
            minutes: minute.to_string(),
            second,
            lead_seconds,
            ..Self::new(ScheduleKind::Daily)
        }
    }

    pub fn hourly(minutes: &str, second: i32, lead_seconds: i32) -> Self {
        EventSchedule {
            minutes: minutes.to_owned(),
            second,
            lead_seconds,
            ..Self::new(ScheduleKind::Daily)
        }
    }

    pub fn minute_list(&self) -> Result<Vec<i32>, ArgumentError> {
        let mut list = BTreeSet::new();
        for part in self.minutes.split([',', ';', ' ']).filter(|p| !p.is_empty()) {
            let minute = parse_int(part).filter(|m| (0..=59).contains(m));
            list.insert(minute.ok_or_else(|| ArgumentError(format!("Minute invalide : {part}")))?);
        }
        if list.is_empty() {
            list.insert(0);
        }
        Ok(list.into_iter().collect())
    }

    pub fn hours_mask_of(hours: &[i32]) -> i32 {
        hours.iter().fold(0, |mask, h| mask | 1i32.wrapping_shl(*h as u32))
    }

    /// Jours numerotes comme `System.DayOfWeek` : 0 = dimanche.
    pub fn days_mask_of(days: &[i32]) -> i32 {
        Self::hours_mask_of(days)
    }

    /// Masque d'heures depuis `6-9,12,18` ; `all` ou vide = toutes.
    pub fn parse_hours_mask(text: Option<&str>) -> Result<i32, ArgumentError> {
        let Some(text) = text.filter(|t| !is_blank(Some(t)) && !eq_ignore_case(t, "all")) else {
            return Ok(0);
        };
        let mut mask = 0;
        for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            let mut range = part.split('-');
            let first = parse_i32(range.next().unwrap_or(""))?;
            let last = range.next().map_or(Ok(first), parse_i32)?;
            if !(0..=23).contains(&first) || !(0..=23).contains(&last) || last < first {
                return Err(ArgumentError(format!("Plage d'heures invalide : {part}")));
            }
            mask |= (first..=last).fold(0, |m, h| m | 1 << h);
        }
        Ok(mask)
    }

    /// Masque de jours depuis `lun,mar,ven` / `mon,tue` / `1,2,5` ; `all` ou vide = tous.
    pub fn parse_days_mask(text: Option<&str>) -> Result<i32, ArgumentError> {
        let Some(text) = text.filter(|t| !is_blank(Some(t)) && !eq_ignore_case(t, "all")) else {
            return Ok(EVERY_DAY);
        };
        let mut mask = 0;
        for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            mask |= match part.to_lowercase().as_str() {
                "0" | "dim" | "sun" => 1 << 0,
                "1" | "lun" | "mon" => 1 << 1,
                "2" | "mar" | "tue" => 1 << 2,
                "3" | "mer" | "wed" => 1 << 3,
                "4" | "jeu" | "thu" => 1 << 4,
                "5" | "ven" | "fri" => 1 << 5,
                "6" | "sam" | "sat" => 1 << 6,
                "we" | "weekend" => 0b100_0001,
                "semaine" | "weekdays" => 0b011_1110,
                _ => return Err(ArgumentError(format!("Jour inconnu : {part}"))),
            };
        }
        Ok(mask)
    }

    /// Prochaine heure nominale strictement apres `after_utc`, ou `None` (evenement unique passe, plage terminee).
    pub fn next_nominal_utc(&self, after_utc: DateTime, zone: TimeZone) -> Result<Option<DateTime>, ArgumentError> {
        let after = after_utc.with_kind(DateTimeKind::Utc);
        if self.kind == ScheduleKind::Once {
            let utc = self.once_local.and_then(|once| to_utc(once.naive(), zone));
            return Ok(utc.filter(|u| *u > after));
        }
        let minutes = self.minute_list()?;
        let days = if self.kind == ScheduleKind::Weekly && self.days_mask != 0 {
            self.days_mask
        } else {
            EVERY_DAY
        };
        let today = after.in_zone(zone).date();
        let first = self.from_date.map_or(today, |from| from.max(today));
        // Au plus 8 jours de recherche (une semaine + le jour courant) : au-dela, aucun jour du masque n'existe.
        for day in (0..8).map_while(|d| first.checked_add_days(Days::new(d))) {
            if self.to_date.is_some_and(|to| day > to) {
                break;
            }
            if days & 1 << day_of_week(day) == 0 {
                continue;
            }
            for hour in (0..24).filter(|h| self.hours_mask == 0 || self.hours_mask & 1 << h != 0) {
                for minute in &minutes {
                    let local = day
                        .and_hms_opt(hour, *minute as u32, self.second.clamp(0, 59) as u32)
                        .expect("heure valide");
                    if let Some(utc) = to_utc(local, zone).filter(|u| *u > after) {
                        return Ok(Some(utc));
                    }
                }
            }
        }
        Ok(None)
    }

    /// Instant de depart des actions : heure nominale moins l'avance.
    pub fn fire_time_utc(&self, nominal_utc: DateTime) -> DateTime {
        nominal_utc.add_ms(-1000 * i64::from(self.lead_seconds.max(0)))
    }

    pub fn to_dto(&self) -> EventScheduleDto {
        let s = self.clone();
        EventScheduleDto {
            kind: s.kind,
            once_local: s.once_local,
            days_mask: s.days_mask,
            hours_mask: s.hours_mask,
            minutes: s.minutes,
            second: s.second,
            from_date: s.from_date,
            to_date: s.to_date,
            lead_seconds: s.lead_seconds,
        }
    }

    pub fn describe(&self) -> Result<String, ArgumentError> {
        let lead = if self.lead_seconds > 0 {
            format!(" (avance {} s)", self.lead_seconds)
        } else {
            String::new()
        };
        let when = match self.kind {
            ScheduleKind::Once => {
                let at = self.once_local.map(|o| o.naive().format("%d/%m/%Y %H:%M:%S").to_string());
                return Ok(format!("une fois le {}{lead}", at.unwrap_or_default()));
            }
            ScheduleKind::Weekly => format!("les {}", bits(self.days_mask, 7, |d| DAYS[d].to_owned())),
            _ => "tous les jours".to_owned(),
        };
        let hours = if self.hours_mask == 0 {
            "chaque heure".to_owned()
        } else {
            format!("à {}", bits(self.hours_mask, 24, |h| format!("{h}h")))
        };
        let minutes: Vec<String> = self.minute_list()?.iter().map(|m| format!("{m:02}")).collect();
        let second = if self.second > 0 {
            format!(" +{} s", self.second)
        } else {
            String::new()
        };
        let date = |d: NaiveDate| d.format("%d/%m/%Y");
        let range = match (self.from_date, self.to_date) {
            (None, None) => String::new(),
            (Some(from), None) => format!(" à partir du {}", date(from)),
            (None, Some(to)) => format!(" jusqu'au {}", date(to)),
            (Some(from), Some(to)) => format!(" du {} au {}", date(from), date(to)),
        };
        Ok(format!("{when}, {hours}, minute(s) {}{second}{range}{lead}", minutes.join(",")))
    }
}

impl From<EventScheduleDto> for EventSchedule {
    fn from(d: EventScheduleDto) -> Self {
        EventSchedule {
            kind: d.kind,
            once_local: d.once_local,
            days_mask: d.days_mask,
            hours_mask: d.hours_mask,
            minutes: d.minutes,
            second: d.second,
            from_date: d.from_date,
            to_date: d.to_date,
            lead_seconds: d.lead_seconds,
        }
    }
}

fn bits(mask: i32, count: usize, text: impl Fn(usize) -> String) -> String {
    (0..count).filter(|b| mask & 1 << b != 0).map(text).collect::<Vec<_>>().join(", ")
}

/// `None` si l'heure locale n'existe pas ; premiere occurrence si elle existe deux fois.
fn to_utc(local: NaiveDateTime, zone: TimeZone) -> Option<DateTime> {
    match zone.from_local_datetime(&local) {
        LocalResult::Single(at) => Some(DateTime::new(at.naive_utc(), DateTimeKind::Utc)),
        LocalResult::Ambiguous(a, b) => Some(DateTime::new(a.naive_utc().min(b.naive_utc()), DateTimeKind::Utc)),
        LocalResult::None => None,
    }
}

/// Evenement horodate : planification + actions.
#[derive(Clone, Debug, PartialEq)]
pub struct ScheduledEvent {
    pub id: i64,
    pub name: String,
    pub is_enabled: bool,
    pub schedule: EventSchedule,
    pub actions: ActionList,
}

impl Default for ScheduledEvent {
    fn default() -> Self {
        ScheduledEvent {
            id: 0,
            name: String::new(),
            is_enabled: true,
            schedule: EventSchedule::daily_at(0, 0, 0, 0),
            actions: ActionList::default(),
        }
    }
}

/// Liaison declencheur -> actions. `key` : voir [`TriggerKind`] ; `*` = toutes les cles.
#[derive(Clone, Debug, PartialEq)]
pub struct TriggerBinding {
    pub id: i64,
    pub kind: TriggerKind,
    pub key: String,
    pub name: Option<String>,
    pub is_enabled: bool,
    pub actions: ActionList,
}

impl Default for TriggerBinding {
    fn default() -> Self {
        TriggerBinding {
            id: 0,
            kind: TriggerKind::default(),
            key: "*".to_owned(),
            name: None,
            is_enabled: true,
            actions: ActionList::default(),
        }
    }
}

impl TriggerBinding {
    /// Correspondance de cle : exacte (insensible a la casse) ou joker `*`.
    pub fn matches(&self, key: &str) -> bool {
        self.key == "*" || eq_ignore_case(&self.key, key)
    }
}

impl fmt::Display for TriggerBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{} -> {} action(s)", self.kind, self.key, self.actions.actions.len())
    }
}
