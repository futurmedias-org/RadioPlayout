//! Rangees de la liste du jour : heure, ecran pub, ligne.

use std::rc::Rc;

use radio_ui::{
    bindable,
    model::{Data, FromValue, Observable, ToValue},
    value::Value,
};

use crate::view_models::{Entry, Hour, LogEntryViewModel};

/// En-tete d'un bloc horaire repliable.
#[derive(Debug)]
pub struct LogHourRow {
    pub hour: Hour,
}

bindable!(LogHourRow { hour });

/// En-tete d'un ecran pub integre a l'heure (« ÉCRAN PUB H15 · 1:35 »).
#[derive(Debug)]
pub struct LogScreenRow {
    pub text: String,
    /// Premiere ligne de l'ecran.
    pub first: Entry,
    /// Ce que fera « Retirer de l'heure… », ou pourquoi il est grise.
    pub remove_hint: String,
}

bindable!(LogScreenRow { text, first, remove_hint });

#[derive(Debug)]
pub struct LogLineRow {
    pub entry: Entry,
    /// Ligne choisie : les actions portent sur elle.
    pub is_selected: Observable<bool>,
    /// Ligne de la selection, quand elle en compte plusieurs.
    pub is_marked: Observable<bool>,
}

bindable!(LogLineRow { entry, is_selected, is_marked, fn is_in_screen, fn has_timing });

impl LogLineRow {
    pub(super) fn new(entry: Entry) -> Rc<Self> {
        Rc::new(Self {
            entry,
            is_selected: Observable::default(),
            is_marked: Observable::default(),
        })
    }

    pub fn is_in_screen(&self) -> bool {
        self.entry.is_in_screen()
    }

    /// Heure fixe ou souple.
    pub fn has_timing(&self) -> bool {
        !self.entry.timing_label().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum LogRow {
    Hour(Rc<LogHourRow>),
    Screen(Rc<LogScreenRow>),
    Line(Rc<LogLineRow>),
}

impl LogRow {
    pub fn as_line(&self) -> Option<&Rc<LogLineRow>> {
        match self {
            Self::Line(line) => Some(line),
            _ => None,
        }
    }

    pub fn as_screen(&self) -> Option<&Rc<LogScreenRow>> {
        match self {
            Self::Screen(screen) => Some(screen),
            _ => None,
        }
    }

    pub fn as_hour(&self) -> Option<&Rc<LogHourRow>> {
        match self {
            Self::Hour(hour) => Some(hour),
            _ => None,
        }
    }

    /// Ce qu'elle designe pour un glisser : une ligne, ou un ecran par son en-tete (vrai).
    pub fn unit(&self) -> Option<(&Entry, bool)> {
        match self {
            Self::Hour(_) => None,
            Self::Screen(screen) => Some((&screen.first, true)),
            Self::Line(line) => Some((&line.entry, false)),
        }
    }

    pub(super) fn is_line_of(&self, entry: &LogEntryViewModel) -> bool {
        self.as_line().is_some_and(|line| std::ptr::eq(&*line.entry, entry))
    }
}

impl ToValue for LogRow {
    fn to_value(&self) -> Value {
        Value::Data(match self {
            Self::Hour(row) => Data::new(row.clone()),
            Self::Screen(row) => Data::new(row.clone()),
            Self::Line(row) => Data::new(row.clone()),
        })
    }
}

impl FromValue for LogRow {
    fn from_value(value: &Value) -> Option<Self> {
        let data = value.as_data()?;
        let line = data.downcast().map(Self::Line);
        line.or_else(|| data.downcast().map(Self::Hour))
            .or_else(|| data.downcast().map(Self::Screen))
    }
}
