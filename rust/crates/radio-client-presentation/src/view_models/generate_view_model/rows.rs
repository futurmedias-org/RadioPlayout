//! Lignes de l'apercu et du rapport du dialogue « Régénérer… ».

use std::rc::Rc;

use indexmap::IndexSet;
use radio_contracts::{
    ConflictSeverity, GenerationPreviewHourDto, ScheduleConflictDto, ScheduleConflictKind, TimeZone, schedule_conflict_text as conflicts,
};
use radio_ui::{bindable, bindable_enum, model::Observable};

use crate::view_models::{ConflictRow, time_text};

bindable_enum! {
    /// Ce que la generation fera d'une heure.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum GenerateAction {
        /// Elle n'existe pas encore.
        Generate,
        /// Ses lignes seront remplacees.
        Overwrite,
        Keep,
        /// Chargee dans la playlist : intouchable ici.
        Locked,
    }
}

impl GenerateAction {
    pub fn name(self) -> &'static str {
        match self {
            Self::Generate => "à générer",
            Self::Overwrite => "à régénérer",
            Self::Keep => "conservée",
            Self::Locked => "déjà dans la playlist",
        }
    }

    pub fn is_written(self) -> bool {
        matches!(self, Self::Generate | Self::Overwrite)
    }
}

/// Une heure de l'apercu.
#[derive(Debug, Clone, PartialEq)]
pub struct GeneratePreviewRowViewModel {
    pub dto: GenerationPreviewHourDto,
    /// « 13:00 », ou « jeu. 01/10 13:00 » sur plusieurs jours.
    pub hour_text: String,
    pub clock_name: String,
    pub has_no_clock: bool,
    pub status_text: &'static str,
    pub action: GenerateAction,
}

bindable!(record GeneratePreviewRowViewModel {
    hour_text,
    clock_name,
    has_no_clock,
    status_text,
    action,
    fn exception_tip
});

impl GeneratePreviewRowViewModel {
    pub fn new(dto: GenerationPreviewHourDto, zone: TimeZone, overwrite: bool, keep_manual: bool, show_day: bool) -> Self {
        let action = if !dto.exists {
            GenerateAction::Generate
        } else if dto.state == 1 {
            GenerateAction::Locked
        } else if !overwrite || (keep_manual && dto.is_manually_edited) {
            GenerateAction::Keep
        } else {
            GenerateAction::Overwrite
        };
        let status_text = match dto.state {
            _ if !dto.exists => "non générée",
            1 => "chargée dans la playlist",
            _ if dto.is_manually_edited => "planifiée, modifiée à la main",
            2 => "intégrée à l'heure principale",
            _ => "planifiée",
        };
        let local = dto.hour_start_utc.in_zone(zone).naive();
        let hour = time_text::hour_minute(local);
        Self {
            hour_text: if show_day {
                format!("{} {hour}", time_text::day(local.date()))
            } else {
                hour
            },
            clock_name: dto.clock_name.as_deref().unwrap_or("Aucune horloge dans la grille").to_owned(),
            has_no_clock: dto.clock_id.is_none(),
            status_text,
            action,
            dto,
        }
    }

    /// La note d'exception de date ; `None` : pas d'infobulle vide.
    pub fn exception_tip(&self) -> Option<&str> {
        self.dto.exception_note.as_deref().filter(|note| !note.is_empty())
    }
}

/// Les heures de l'apercu qui auront le meme sort ; celles qui ne seront pas ecrites restent repliees.
#[derive(Debug)]
pub struct GeneratePreviewGroupViewModel {
    pub action: GenerateAction,
    pub rows: Vec<Rc<GeneratePreviewRowViewModel>>,
    pub title: String,
    pub detail: &'static str,
    pub is_expanded: Observable<bool>,
}

bindable!(GeneratePreviewGroupViewModel {
    action,
    rows,
    title,
    detail,
    is_expanded
});

impl GeneratePreviewGroupViewModel {
    pub fn new(action: GenerateAction, rows: Vec<Rc<GeneratePreviewRowViewModel>>) -> Rc<Self> {
        let n = rows.len();
        let s = if n > 1 { "s" } else { "" };
        let title = match action {
            GenerateAction::Keep => format!("{n} heure{s} conservée{s}"),
            _ => format!("{n} heure{s} {}", action.name()),
        };
        let detail = match action {
            GenerateAction::Generate if n > 1 => "elles n'existent pas encore",
            GenerateAction::Generate => "elle n'existe pas encore",
            GenerateAction::Overwrite if n > 1 => "leurs lignes actuelles seront remplacées",
            GenerateAction::Overwrite => "ses lignes actuelles seront remplacées",
            GenerateAction::Keep if rows.iter().all(|r| r.dto.is_manually_edited) => "modifiées à la main : gardées telles quelles",
            GenerateAction::Keep => "déjà planifiées : cochez « Écraser les heures planifiées » pour les régénérer",
            GenerateAction::Locked => "intouchables : elles se modifient dans la playlist d'antenne",
        };
        Rc::new(Self {
            action,
            rows,
            title,
            detail,
            is_expanded: Observable::new(action.is_written()),
        })
    }
}

/// Un conflit du rapport, avec son heure.
#[derive(Debug)]
pub struct GenerateConflictRowViewModel {
    pub row: ConflictRow,
    /// « lun. 21/09 04:00 ».
    pub hour_text: String,
}

bindable!(GenerateConflictRowViewModel { hour_text, ..row });

impl GenerateConflictRowViewModel {
    pub fn new(dto: ScheduleConflictDto, zone: TimeZone) -> Rc<Self> {
        let local = dto.hour_start_utc.in_zone(zone).naive();
        Rc::new(Self {
            hour_text: format!("{} {}", time_text::day(local.date()), time_text::hour_minute(local)),
            row: ConflictRow::new(dto),
        })
    }
}

/// Les conflits d'une meme nature : un rapport de 150 lignes se lit en quelques groupes.
#[derive(Debug)]
pub struct GenerateConflictGroupViewModel {
    pub severity: ConflictSeverity,
    pub rows: Vec<Rc<GenerateConflictRowViewModel>>,
    pub label: String,
    pub severity_label: &'static str,
    /// Ce que ce conflit veut dire.
    pub explanation: String,
    /// Les heures touchees, ou leur nombre au-dela de trois.
    pub scope_text: String,
    pub is_expanded: Observable<bool>,
}

bindable!(GenerateConflictGroupViewModel {
    fn severity,
    rows,
    label,
    severity_label,
    fn header_text,
    scope_text,
    explanation,
    is_expanded
});

impl GenerateConflictGroupViewModel {
    pub fn new(
        kind: ScheduleConflictKind,
        severity: ConflictSeverity,
        rows: Vec<Rc<GenerateConflictRowViewModel>>,
        is_expanded: bool,
    ) -> Rc<Self> {
        let hours: IndexSet<&str> = rows.iter().map(|r| r.hour_text.as_str()).collect();
        let scope_text = if hours.len() <= 3 {
            hours.into_iter().collect::<Vec<_>>().join(" · ")
        } else {
            format!("{} heures", hours.len())
        };
        Rc::new(Self {
            severity,
            rows,
            label: conflicts::label(kind, severity),
            severity_label: conflicts::severity_label(severity),
            explanation: conflicts::explanation(kind, Some(severity)),
            scope_text,
            is_expanded: Observable::new(is_expanded),
        })
    }

    pub fn severity(&self) -> &'static str {
        crate::view_models::ConflictTone(self.severity).severity()
    }

    /// « Rotation assouplie ×14 ».
    pub fn header_text(&self) -> String {
        format!("{} ×{}", self.label, self.rows.len())
    }
}
