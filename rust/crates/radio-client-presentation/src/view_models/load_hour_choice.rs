use std::{collections::HashMap, rc::Rc};

use chrono::{TimeDelta, Timelike};
use radio_contracts::{DateTime, LogHourDto, LogListDto, TimeZone};
use radio_ui::{bindable, model::Command};

use crate::local_time::{in_zone, zone_to_utc};

/// Une heure proposee par « Charger une heure » : ce qu'elle contient, et comment elle se charge (calee sur l'heure en cours, ou en entier).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadHourSpec {
    pub hour_start_utc: DateTime,
    pub hour: String,
    pub label: String,
    pub detail: String,
    pub at_current_time: bool,
    pub is_available: bool,
    pub is_current: bool,
}

/// Ligne du menu « Charger une heure ».
#[derive(Debug)]
pub struct LoadHourChoice {
    pub spec: LoadHourSpec,
    pub load: Command,
}

bindable!(LoadHourChoice { load, fn header, fn is_current });

impl LoadHourChoice {
    pub fn new(spec: LoadHourSpec, load: Command) -> Rc<Self> {
        Rc::new(Self { spec, load })
    }

    pub fn header(&self) -> String {
        if self.spec.detail.is_empty() {
            self.spec.label.clone()
        } else {
            format!("{} — {}", self.spec.label, self.spec.detail)
        }
    }

    pub fn is_current(&self) -> bool {
        self.spec.is_current
    }
}

/// Construction des heures proposees, sans horloge ni reseau.
pub mod load_hour_choices {
    use super::{DateTime, HashMap, LoadHourSpec, LogHourDto, LogListDto, TimeDelta, TimeZone, Timelike, in_zone, zone_to_utc};

    /// Fenetre lue au serveur : le jour de la station, et l'heure suivante quand elle tombe le lendemain.
    pub fn window(now_utc: DateTime, zone: TimeZone) -> (DateTime, DateTime) {
        let midnight = in_zone(now_utc, zone).date().and_time(chrono::NaiveTime::MIN);
        let from = zone_to_utc(midnight, zone);
        let to = zone_to_utc(midnight + TimeDelta::days(1), zone);
        (from, to.max(floor_hour(now_utc) + TimeDelta::hours(2)))
    }

    /// Heures dans l'ordre ; l'heure en cours deux fois, calee sur l'heure puis en entier. Une heure non generee est proposee grisee ; une heure vide reste
    /// proposee : le serveur la regenere, ou dit pourquoi.
    pub fn build(hours: &[LogHourDto], now_utc: DateTime, zone: TimeZone) -> Vec<LoadHourSpec> {
        let (from, to) = window(now_utc, zone);
        let current = floor_hour(now_utc);
        let mut by_hour = HashMap::new();
        for hour in hours.iter().filter(|h| h.log_list_id == LogListDto::MAIN_ID) {
            by_hour.entry(hour.hour_start_utc).or_insert(hour);
        }
        let mut list = Vec::new();
        let mut at = from;
        while at < to {
            let hour = format!("{:02}h", in_zone(at, zone).hour());
            let log = by_hour.get(&at).copied();
            let spec = |label: String, at_current_time: bool| LoadHourSpec {
                hour_start_utc: at,
                hour: hour.clone(),
                label,
                detail: describe(log),
                at_current_time,
                is_available: log.is_some(),
                is_current: at == current,
            };
            if at == current {
                list.push(spec(format!("{hour} · calée sur l'heure, remplace ce qui est à venir"), true));
                list.push(spec(format!("{hour} · en entier, remplace ce qui est à venir"), false));
            } else {
                list.push(spec(hour.clone(), false));
            }
            at = at + TimeDelta::hours(1);
        }
        list
    }

    fn describe(log: Option<&LogHourDto>) -> String {
        let Some(log) = log else {
            return "non générée".to_owned();
        };
        let state = if log.state == 0 { "à charger" } else { "déjà chargée" };
        let content = if log.entries.is_empty() {
            "vide".to_owned()
        } else {
            format!("{} élément(s)", log.entries.len())
        };
        format!("{} · {content} · {state}", log.clock_name.as_deref().unwrap_or("sans horloge"))
    }

    pub(crate) fn floor_hour(utc: DateTime) -> DateTime {
        let at = utc.naive();
        DateTime::new(
            at.date().and_hms_opt(at.hour(), 0, 0).unwrap_or(at),
            radio_contracts::DateTimeKind::Utc,
        )
    }
}
