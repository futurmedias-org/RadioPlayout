use std::{
    fmt,
    rc::{Rc, Weak},
};

use radio_contracts::{ClockDto, ClockSlotKind, ConflictSeverity, schedule_conflict_text};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList},
};

use crate::{
    shortcuts::shortcut_catalog,
    view_models::{
        ConflictTone, DISPLAY_DAYS, GridCellViewModel, GridEditorViewModel,
        clock_planner::{self, NoFacts, Plan},
        day_name, day_short, hour_label,
    },
};

type CellRow = Rc<GridCellViewModel>;

/// Un point releve par la verification de la grille ; un clic selectionne ses cases.
#[derive(Debug)]
pub struct GridIssue {
    tone: ConflictTone,
    pub text: String,
    pub advice: String,
    pub cells: Vec<CellRow>,
}

bindable!(GridIssue { fn severity, fn severity_label, fn is_error, fn is_warning, text, advice, fn has_advice });

impl GridIssue {
    fn new(severity: ConflictSeverity, text: String, advice: impl Into<String>, cells: Vec<CellRow>) -> Rc<Self> {
        Rc::new(Self {
            tone: ConflictTone(severity),
            text,
            advice: advice.into(),
            cells,
        })
    }

    pub fn severity(&self) -> &'static str {
        self.tone.severity()
    }

    /// « À CORRIGER », « À VÉRIFIER » : jamais la couleur seule.
    pub fn severity_label(&self) -> &'static str {
        schedule_conflict_text::severity_label(self.tone.0)
    }

    pub fn is_error(&self) -> bool {
        self.tone.0 == ConflictSeverity::Error
    }

    pub fn is_warning(&self) -> bool {
        self.tone.0 == ConflictSeverity::Warning
    }

    pub fn has_advice(&self) -> bool {
        !self.advice.is_empty()
    }
}

/// En-tete d'un jour (« LUN ») : un clic choisit, ou laisse, la journee.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridDayHeader {
    pub day_of_week: i32,
    pub label: String,
}

bindable!(record GridDayHeader { day_of_week, label, fn tooltip });

impl GridDayHeader {
    pub fn tooltip(&self) -> String {
        format!("{} : choisir (ou laisser) les 24 heures", day_name(self.day_of_week))
    }
}

/// Heure d'une exception de date ; aucune : toute la journee.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExceptionHourChoice {
    pub hour: Option<i32>,
    pub label: String,
}

bindable!(record ExceptionHourChoice { hour, label });

/// Onglet GRILLE : l'editeur de grille et sa verification (heures sans horloge, horloges qui ne tombent pas a l'heure, sequences manquantes), refaite a chaque
/// rendu de la couche affichee.
pub struct GridPageViewModel {
    pub grid: Rc<GridEditorViewModel>,
    /// Lundi en premier.
    pub day_buttons: Vec<Rc<GridDayHeader>>,
    pub issues: ObservableList<Rc<GridIssue>>,
    pub validation_text: Observable<String>,
    pub is_valid: Observable<bool>,
    pub hour_choices: Vec<Rc<ExceptionHourChoice>>,
    hour: Observable<Rc<ExceptionHourChoice>>,
    pub select_issue_command: Command,
}

bindable!(GridPageViewModel {
    grid,
    day_buttons,
    issues,
    validation_text,
    is_valid,
    hour_choices,
    fn exception_hour = set_exception_hour,
    select_issue_command
});

impl fmt::Debug for GridPageViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GridPageViewModel({})", self.validation_text.get())
    }
}

impl GridPageViewModel {
    pub fn new(grid: Rc<GridEditorViewModel>) -> Rc<Self> {
        let day = |hour: Option<i32>| {
            Rc::new(ExceptionHourChoice {
                hour,
                label: hour.map_or_else(|| "Toute la journée".to_owned(), hour_label),
            })
        };
        let hour_choices: Vec<_> = std::iter::once(None).chain((0..24).map(Some)).map(day).collect();
        let page = Rc::new_cyclic(|this: &Weak<Self>| Self {
            day_buttons: DISPLAY_DAYS
                .iter()
                .map(|day| {
                    Rc::new(GridDayHeader {
                        day_of_week: *day,
                        label: day_short(*day),
                    })
                })
                .collect(),
            issues: ObservableList::new(),
            validation_text: Observable::default(),
            is_valid: Observable::new(true),
            hour: Observable::new(hour_choices[0].clone()),
            hour_choices,
            select_issue_command: Command::with(this, |page: &Self, issue: Option<Rc<GridIssue>>| {
                if let Some(issue) = issue {
                    page.select_issue(&issue);
                }
            }),
            grid,
        });
        page.grid.rendered.on(&Rc::downgrade(&page), |page, ()| page.validate());
        page
    }

    pub fn exception_hour(&self) -> Rc<ExceptionHourChoice> {
        self.hour.get()
    }

    /// Un null venu de la liste est ignore.
    pub fn set_exception_hour(&self, value: Option<Rc<ExceptionHourChoice>>) {
        if let Some(value) = value {
            self.grid.new_exception_hour.set(value.hour);
            self.hour.set(value);
        }
    }

    /// Releve les points de la couche affichee.
    pub fn validate(&self) {
        let (with_clock, empty): (Vec<_>, Vec<_>) = self.grid.all_cells().cloned().partition(|cell| cell.has_clock());
        let mut issues = Vec::new();
        if !empty.is_empty() {
            let count = empty.len();
            let hours = if count == 1 {
                "1 heure".to_owned()
            } else {
                format!("{count} heures")
            };
            issues.push(GridIssue::new(
                ConflictSeverity::Error,
                format!("{hours} sans horloge : {}", place(&empty)),
                format!(
                    "La génération laisserait ces heures vides : affectez une horloge (pinceau, ou {} sur la sélection).",
                    shortcut_catalog::display("Return")
                ),
                empty,
            ));
        }
        let mut groups: Vec<(i32, Vec<CellRow>)> = Vec::new();
        for cell in with_clock {
            let id = cell.clock_id.get();
            match groups.iter_mut().find(|(known, _)| *known == id) {
                Some((_, cells)) => cells.push(cell),
                None => groups.push((id, vec![cell])),
            }
        }
        for (clock_id, cells) in groups {
            let clock = self
                .grid
                .clocks
                .with(|clocks| clocks.iter().find(|clock| clock.id() == clock_id).cloned());
            if let Some(clock) = clock {
                self.check(&clock, cells, &mut issues);
            }
        }
        let errors = issues.iter().filter(|issue| issue.is_error()).count();
        self.is_valid.set(issues.is_empty());
        self.validation_text.set(if issues.is_empty() {
            "Grille complète : chaque heure a une horloge à l'heure et sa séquence.".to_owned()
        } else {
            format!("{errors} à corriger · {} à vérifier", issues.len() - errors)
        });
        self.issues.replace_all(issues);
    }

    fn plan_of(&self, clock: &ClockDto) -> Plan {
        let target_ms = self.grid.lists.with(|lists| {
            let list = lists.iter().find(|list| list.0.id == clock.log_list_id);
            clock_planner::target_for(list.map(|list| &list.0))
        });
        let mut slots = clock.slots.clone();
        slots.sort_by_key(|slot| slot.position);
        clock_planner::compute(&slots, target_ms, &NoFacts)
    }

    fn check(&self, clock: &ClockDto, cells: Vec<CellRow>, issues: &mut Vec<Rc<GridIssue>>) {
        let plan = self.plan_of(clock);
        let without_sequence: Vec<_> = cells.iter().filter(|cell| !cell.has_sequence()).cloned().collect();
        if plan.is_over() || plan.is_under() {
            issues.push(GridIssue::new(
                ConflictSeverity::Warning,
                format!(
                    "Horloge {} : {} sur {} ({})",
                    clock.code,
                    plan.state_text().to_lowercase(),
                    clock_planner::time(plan.target_ms),
                    cases(cells.len())
                ),
                "Ouvrez l'horloge (clic droit › Modifier l'horloge) : la durée prévue s'affiche contre la cible.",
                cells,
            ));
        }
        // Un bloc de sequence sans sequence imposee, ou un remplissage sans source propre, tire dans la sequence de la case.
        let needs_sequence = clock.slots.iter().any(|slot| {
            slot.music_template_id.is_none()
                && match slot.kind {
                    ClockSlotKind::Template => true,
                    ClockSlotKind::Fill => {
                        slot.source.category_id.is_none() && slot.source.virtual_folder_id.is_none() && slot.media_item_id.is_none()
                    }
                    _ => false,
                }
        });
        if needs_sequence && !without_sequence.is_empty() {
            issues.push(GridIssue::new(
                ConflictSeverity::Warning,
                format!("Horloge {} : {} sans séquence musicale", clock.code, cases(without_sequence.len())),
                "Ses blocs musicaux tirent dans la séquence de la case : choisissez une séquence et « Séquence seule » sur ces cases.",
                without_sequence,
            ));
        }
    }

    /// Les cases du point deviennent la selection, pour les corriger d'un geste.
    fn select_issue(&self, issue: &GridIssue) {
        let Some((first, others)) = issue.cells.split_first() else {
            return;
        };
        self.grid.select_only(first);
        for cell in others {
            self.grid.toggle_cell(cell);
        }
    }
}

fn cases(count: usize) -> String {
    if count == 1 {
        "1 case".to_owned()
    } else {
        format!("{count} cases")
    }
}

/// « lundi 00:00–05:00 · dimanche 23:00 » : par jour et par plage continue, trois jours ecrits au plus.
pub fn place(cells: &[CellRow]) -> String {
    let mut days = Vec::new();
    for (column, day) in DISPLAY_DAYS.iter().enumerate() {
        let mut hours: Vec<_> = cells.iter().filter(|cell| cell.column == column).map(|cell| cell.hour).collect();
        if hours.is_empty() {
            continue;
        }
        hours.sort_unstable();
        let ranges: Vec<_> = hours
            .chunk_by(|a, b| a + 1 == *b)
            .map(|range| match range {
                [first, .., last] => format!("{}–{}", hour_label(*first), hour_label(*last)),
                range => hour_label(range[0]),
            })
            .collect();
        days.push(format!("{} {}", day_name(*day).to_lowercase(), ranges.join(", ")));
    }
    let more = days.len().saturating_sub(3);
    days.truncate(3);
    let text = days.join(" · ");
    match more {
        0 => text,
        more => {
            let s = if more > 1 { "s" } else { "" };
            format!("{text} · et {more} autre{s} jour{s}")
        }
    }
}
