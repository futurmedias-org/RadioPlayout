//! Porte de `GridResolver.cs` ; le fuseau d'une station et le debut d'une heure sont dans [`crate::grid_time`].

use std::collections::HashMap;

use chrono::{LocalResult, NaiveDate, TimeDelta, TimeZone as _};
use radio_contracts::{DateTime, DateTimeKind, TimeZone, grid_rotation, text};
use radio_server_data::{GridAssignment, GridException};

use crate::grid_time::floor_hour;

/// Ce que la grille ou une exception affecte a une heure.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GridCell {
    pub clock_id: Option<i32>,
    pub music_template_id: Option<i32>,
}

/// Une heure resolue : son affectation, l'heure locale, et la note de l'exception de date appliquee (`None` si la grille a repondu).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedHour {
    pub cell: GridCell,
    pub local: DateTime,
    pub exception_note: Option<String>,
}

#[derive(Debug, Clone)]
struct RotatedCell {
    rotation: String,
    specificity: i32,
    cell: GridCell,
}

#[derive(Debug, Clone)]
struct ExceptionCell {
    cell: GridCell,
    note: String,
}

/// Resout l'horloge d'une heure donnee pour une liste de log : exception de date pour l'heure precise, sinon exception pour la journee, sinon la case de
/// grille dont la rotation s'applique a la date (la plus specifique gagne : mensuelle, puis cycle de semaines, puis « default »). Les heures sont
/// parcourues en UTC et converties dans le fuseau de la station : le jour du changement d'heure compte naturellement 23 ou 25 heures.
#[derive(Debug, Clone)]
pub struct GridResolver {
    tz: TimeZone,
    grid: HashMap<(i32, i32), Vec<RotatedCell>>,
    exceptions: HashMap<(NaiveDate, Option<i32>), ExceptionCell>,
}

impl GridResolver {
    /// Grille et exceptions d'une seule liste (filtrer par `log_list_id` avant l'appel).
    pub fn new<'a>(
        tz: TimeZone,
        grid: impl IntoIterator<Item = &'a GridAssignment>,
        exceptions: impl IntoIterator<Item = &'a GridException>,
    ) -> Self {
        let mut cells: HashMap<(i32, i32), Vec<RotatedCell>> = HashMap::new();
        for g in grid {
            let rotation = if g.rotation.is_empty() {
                grid_rotation::DEFAULT
            } else {
                &g.rotation
            };
            let list = cells.entry((g.day_of_week, g.hour)).or_default();
            list.retain(|x| !text::eq_ignore_case(&x.rotation, rotation));
            list.push(RotatedCell {
                rotation: rotation.to_owned(),
                specificity: grid_rotation::specificity(rotation),
                cell: GridCell {
                    clock_id: Some(g.clock_id),
                    music_template_id: g.music_template_id,
                },
            });
        }
        for list in cells.values_mut() {
            list.sort_by_key(|c| std::cmp::Reverse(c.specificity));
        }
        let exceptions = exceptions
            .into_iter()
            .map(|e| {
                let cell = GridCell {
                    clock_id: Some(e.clock_id),
                    music_template_id: e.music_template_id,
                };
                let note = e.note.clone().unwrap_or_else(|| "exception".to_owned());
                ((e.date, e.hour), ExceptionCell { cell, note })
            })
            .collect();
        GridResolver {
            tz,
            grid: cells,
            exceptions,
        }
    }

    pub fn time_zone(&self) -> TimeZone {
        self.tz
    }

    pub fn to_local(&self, utc: DateTime) -> DateTime {
        utc.in_zone(self.tz)
    }

    /// Horloge et sequence musicale de l'heure UTC donnee (sans horloge : trou de grille) : l'exception d'heure, puis de journee, puis la case de grille.
    pub fn resolve(&self, hour_start_utc: DateTime) -> ResolvedHour {
        let local = self.to_local(hour_start_utc);
        let (date, hour) = (local.date(), local.hour() as i32);
        match self
            .exceptions
            .get(&(date, Some(hour)))
            .or_else(|| self.exceptions.get(&(date, None)))
        {
            Some(x) => ResolvedHour {
                cell: x.cell,
                local,
                exception_note: Some(x.note.clone()),
            },
            None => ResolvedHour {
                cell: self.resolve_grid(date, local.day_of_week(), hour),
                local,
                exception_note: None,
            },
        }
    }

    /// Case de grille effective pour un jour de semaine et une heure a une date donnee (rotations), sans les exceptions.
    pub fn resolve_grid(&self, date: NaiveDate, day_of_week: i32, hour: i32) -> GridCell {
        let list = self.grid.get(&(day_of_week, hour)).map_or(&[][..], Vec::as_slice);
        list.iter()
            .find(|c| grid_rotation::matches(&c.rotation, date))
            .map(|c| c.cell)
            .unwrap_or_default()
    }
}

/// Debuts d'heure UTC de [from, to[ (`from` est arrondi a l'heure inferieure).
pub fn hour_starts(from_utc: DateTime, to_utc: DateTime) -> impl Iterator<Item = DateTime> {
    std::iter::successors(Some(floor_hour(from_utc)), |t| Some(*t + TimeDelta::hours(1))).take_while(move |t| *t < to_utc)
}

/// Debut UTC d'une heure locale de la station (heure inexistante au passage a l'heure d'ete : heure suivante ; heure ambigue : premiere occurrence).
pub fn local_hour_to_utc(date: NaiveDate, hour: i32, tz: TimeZone) -> DateTime {
    let mut local = DateTime::new(date.into(), DateTimeKind::Unspecified) + TimeDelta::hours(hour.into());
    if matches!(tz.from_local_datetime(&local.naive()), LocalResult::None) {
        local = local + TimeDelta::hours(1);
    }
    let utc = match tz.from_local_datetime(&local.naive()) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => t.naive_utc(),
        // Trou de plus d'une heure (un fuseau qui saute un jour) : lu en UTC.
        LocalResult::None => local.naive(),
    };
    DateTime::new(utc, DateTimeKind::Utc)
}
