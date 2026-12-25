//! Les cases de la grille, ses exceptions de date et sa palette d'horloges.

use std::rc::Rc;

use chrono::{Datelike, NaiveDate};
use radio_contracts::{GridExceptionDto, text};
use radio_ui::{bindable, model::Observable};

use super::super::{ClockItem, time_text};

/// Jours dans l'ordre des colonnes, lundi d'abord (0 : dimanche).
pub const DISPLAY_DAYS: [i32; 7] = [1, 2, 3, 4, 5, 6, 0];

const DAY_NAMES: [&str; 7] = ["Dimanche", "Lundi", "Mardi", "Mercredi", "Jeudi", "Vendredi", "Samedi"];

/// « Lundi » ; 0 : dimanche.
pub fn day_name(day_of_week: i32) -> &'static str {
    DAY_NAMES[day_of_week.clamp(0, 6) as usize]
}

/// « LUN ».
pub fn day_short(day_of_week: i32) -> String {
    text::upper(&day_name(day_of_week)[..3])
}

/// « 08:00 ».
pub fn hour_label(hour: i32) -> String {
    format!("{hour:02}:00")
}

/// Texte clair sur une couleur d'horloge « #RRGGBB » quand il y contraste mieux que le texte sombre (regle WCAG).
pub fn is_light_on(hex: Option<&str>) -> bool {
    let digits = hex
        .and_then(|hex| hex.strip_prefix('#'))
        .filter(|digits| digits.len() == 6 && !digits.starts_with('+'));
    let Some(rgb) = digits.and_then(|digits| u32::from_str_radix(digits, 16).ok()) else {
        return false;
    };
    let linear = |shift: u32| {
        let s = f64::from(rgb >> shift & 0xFF) / 255.0;
        if s <= 0.03928 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    let luminance = 0.2126 * linear(16) + 0.7152 * linear(8) + 0.0722 * linear(0);
    // Text.OnAccent (#0B0D10) et Text.OnDark (blanc).
    const DARK: f64 = 0.0039;
    const LIGHT: f64 = 1.0;
    (LIGHT + 0.05) / (luminance + 0.05) > (luminance + 0.05) / (DARK + 0.05)
}

/// Une case jour × heure, pour la rotation affichee : le code de l'horloge sur sa couleur, la sequence en petit seulement quand elle differe de l'habitude ; le
/// reste est dans l'infobulle.
#[derive(Debug)]
pub struct GridCellViewModel {
    pub day_of_week: i32,
    pub hour: i32,
    /// 0 : lundi … 6 : dimanche.
    pub column: usize,
    /// 0 : case vide.
    pub clock_id: Observable<i32>,
    pub clock_name: Observable<String>,
    /// Code de l'horloge ; « — » pour une case vide.
    pub clock_code: Observable<String>,
    pub clock_color: Observable<Option<String>>,
    pub is_light_text: Observable<bool>,
    /// Aucune : l'horloge doit porter ses propres sources.
    pub sequence_id: Observable<Option<i32>>,
    pub sequence_code: Observable<String>,
    /// Sequence ecrite dans la case : vide quand c'est l'habituelle de l'horloge.
    pub sequence_badge: Observable<String>,
    pub clock_summary: Observable<String>,
    pub is_selected: Observable<bool>,
    /// Case courante du clavier.
    pub is_cursor: Observable<bool>,
    /// Sans valeur pour la rotation affichee : elle montre celle de « toutes les semaines ».
    pub is_inherited: Observable<bool>,
    pub is_dirty: Observable<bool>,
}

bindable!(GridCellViewModel {
    day_of_week,
    hour,
    column,
    clock_id,
    clock_name,
    clock_code,
    clock_color,
    is_light_text,
    sequence_id,
    sequence_code,
    sequence_badge,
    clock_summary,
    is_selected,
    is_cursor,
    is_inherited,
    is_dirty,
    fn has_clock,
    fn has_sequence,
    fn has_sequence_badge,
    fn hour_text,
    fn tooltip
});

impl GridCellViewModel {
    pub fn new(column: usize, hour: i32) -> Rc<Self> {
        Rc::new(Self {
            day_of_week: DISPLAY_DAYS[column],
            hour,
            column,
            clock_id: Observable::default(),
            clock_name: Observable::default(),
            clock_code: Observable::default(),
            clock_color: Observable::default(),
            is_light_text: Observable::default(),
            sequence_id: Observable::default(),
            sequence_code: Observable::default(),
            sequence_badge: Observable::default(),
            clock_summary: Observable::default(),
            is_selected: Observable::default(),
            is_cursor: Observable::default(),
            is_inherited: Observable::default(),
            is_dirty: Observable::default(),
        })
    }

    pub fn has_clock(&self) -> bool {
        self.clock_id.get() != 0
    }

    pub fn has_sequence(&self) -> bool {
        self.sequence_id.get().is_some()
    }

    pub fn has_sequence_badge(&self) -> bool {
        self.sequence_badge.with(|badge| !badge.is_empty())
    }

    pub fn hour_text(&self) -> String {
        hour_label(self.hour)
    }

    pub fn tooltip(&self) -> String {
        let clock = if self.has_clock() {
            format!("{} · {}", self.clock_code.get(), self.clock_name.get())
        } else {
            "aucune horloge".to_owned()
        };
        let sequence = match (self.has_sequence(), self.has_clock()) {
            (true, _) => format!(" · séquence {}", self.sequence_code.get()),
            (false, true) => " · sans séquence".to_owned(),
            (false, false) => String::new(),
        };
        let inherited = if self.is_inherited.get() { " (toutes les semaines)" } else { "" };
        let head = format!("{} {} : {clock}{sequence}{inherited}", day_name(self.day_of_week), self.hour_text());
        self.clock_summary.with(|summary| {
            if summary.is_empty() {
                head.clone()
            } else {
                format!("{head}\n{summary}")
            }
        })
    }
}

/// Une ligne d'heure : 7 cases, lundi en premier.
#[derive(Debug)]
pub struct GridRowViewModel {
    pub hour: i32,
    pub cells: Vec<Rc<GridCellViewModel>>,
}

bindable!(GridRowViewModel { hour, fn label, cells });

impl GridRowViewModel {
    pub fn new(hour: i32) -> Rc<Self> {
        Rc::new(Self {
            hour,
            cells: (0..7).map(|column| GridCellViewModel::new(column, hour)).collect(),
        })
    }

    pub fn label(&self) -> String {
        hour_label(self.hour)
    }
}

/// Une exception de date : l'horloge et la sequence qui remplacent la grille ce jour-la.
#[derive(Debug)]
pub struct GridExceptionRowViewModel {
    pub dto: GridExceptionDto,
    /// « ven. 25/12 » ; l'annee seulement si ce n'est pas l'annee en cours.
    pub date_text: String,
    /// « 08:00 » ou « toute la journée ».
    pub hour_text: String,
    pub clock_name: String,
    /// Vide : aucune sequence, l'horloge doit porter ses sources.
    pub sequence_name: String,
}

bindable!(GridExceptionRowViewModel { date_text, hour_text, clock_name, sequence_name, fn sequence_text, fn what_text, fn note });

impl GridExceptionRowViewModel {
    pub fn new(dto: GridExceptionDto, clock_name: &str, sequence_name: &str, today: NaiveDate) -> Rc<Self> {
        let year = if dto.date.year() == today.year() {
            String::new()
        } else {
            format!(" {}", dto.date.year())
        };
        Rc::new(Self {
            date_text: time_text::day(dto.date) + &year,
            hour_text: dto.hour.map_or_else(|| "toute la journée".to_owned(), hour_label),
            clock_name: clock_name.to_owned(),
            sequence_name: sequence_name.to_owned(),
            dto,
        })
    }

    pub fn sequence_text(&self) -> String {
        if self.sequence_name.is_empty() {
            String::new()
        } else {
            format!("· {}", self.sequence_name)
        }
    }

    /// Ce qui passe a la place de la grille : « Week-end (mix long) · Week-end ».
    pub fn what_text(&self) -> String {
        if self.sequence_name.is_empty() {
            self.clock_name.clone()
        } else {
            format!("{} · {}", self.clock_name, self.sequence_name)
        }
    }

    pub fn note(&self) -> &str {
        self.dto.note.as_deref().unwrap_or_default()
    }
}

/// Une couche de la grille.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RotationChoice {
    pub key: String,
    pub label: String,
}

bindable!(record RotationChoice { key, label });

/// Une horloge de la palette, avec ce qu'elle occupe sur la couche affichee. Un clic en fait le pinceau.
#[derive(Debug)]
pub struct ClockLegendItem {
    pub clock: Rc<ClockItem>,
    pub cell_count: usize,
    pub summary: String,
    pub is_brush: bool,
    /// Code de la sequence que l'horloge recoit le plus souvent ; vide : aucune.
    pub usual_sequence: String,
    pub is_light_text: bool,
}

bindable!(ClockLegendItem {
    clock,
    fn code,
    fn name,
    fn color,
    cell_count,
    fn count_text,
    summary,
    is_brush,
    usual_sequence,
    fn detail_text,
    is_light_text,
    fn tooltip
});

impl ClockLegendItem {
    pub fn code(&self) -> &str {
        self.clock.code()
    }

    pub fn name(&self) -> &str {
        self.clock.name()
    }

    pub fn color(&self) -> Option<&str> {
        self.clock.color()
    }

    pub fn count_text(&self) -> String {
        match self.cell_count {
            0 => "aucune case".to_owned(),
            count => cases(count),
        }
    }

    /// « 70 cases · séquence JOURNEE · à l'heure ».
    pub fn detail_text(&self) -> String {
        let sequence = if self.usual_sequence.is_empty() {
            String::new()
        } else {
            format!(" · séquence {}", self.usual_sequence)
        };
        format!("{}{sequence} · {}", self.count_text(), self.summary)
    }

    pub fn tooltip(&self) -> String {
        format!(
            "{} · {}\n{}\nClic : prendre comme pinceau (et l'affecter aux cases sélectionnées)",
            self.code(),
            self.name(),
            self.detail_text()
        )
    }
}

pub(super) fn plural(count: usize) -> &'static str {
    if count > 1 { "s" } else { "" }
}

/// « 3 cases ».
pub(super) fn cases(count: usize) -> String {
    format!("{count} case{}", plural(count))
}
