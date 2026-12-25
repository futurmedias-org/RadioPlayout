use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::{Rc, Weak},
};

use indexmap::IndexMap;
use radio_contracts::{
    ConflictSeverity, DateTime, LogEntryDto, LogHourDto, ScheduleConflictDto, ScheduleConflictKind, TimeZone, free_hour_rules,
    loaded_hour_reload, schedule_conflict_text as conflicts, text,
};
use radio_ui::{bindable, model::Observable};

use super::LogEntryViewModel;
use crate::{support::count, view_models::time_text};

/// Conflits des ecrans pour une heure, par liste ; `None` : l'heure de l'ecran n'a pas pu etre lue.
pub type ScreenConflicts = HashMap<i32, Option<Vec<ScheduleConflictDto>>>;

/// Une heure de la journee : generee ou non, planifiee ou deja chargee, ses conflits, son ecart de duree, et ses lignes (un bloc repliable de la liste du jour).
#[derive(Debug)]
pub struct LogHourViewModel {
    this: Weak<Self>,
    zone: TimeZone,
    pub hour_start_utc: DateTime,
    pub label: String,
    dto: Observable<Option<Rc<LogHourDto>>>,
    /// Dans l'ordre ; vide si l'heure n'est pas generee. Refaites a chaque [`apply`](Self::apply).
    lines: Observable<Vec<Rc<LogEntryViewModel>>>,
    /// Ceux de l'heure, puis ceux a corriger ou a verifier de ses ecrans : le serveur ecrit le conflit d'un ecran dans l'heure de l'ecran.
    conflicts: Observable<Rc<Vec<ScheduleConflictDto>>>,
    screen_conflicts: RefCell<Rc<ScreenConflicts>>,
    pub clock_name: Observable<String>,
    /// -1 non generee, 0 planifiee, 1 chargee dans la playlist, 2 heure d'ecran integree a l'heure principale.
    pub state: Observable<i32>,
    pub errors: Observable<i32>,
    pub warnings: Observable<i32>,
    pub delta_ms: Observable<i32>,
    pub count: Observable<usize>,
    /// « modifiée par julie (10.0.0.12) le mar. 22/09 à 14:05 », « générée le jeu. 01/10 à 03:30 ».
    pub audit_text: Observable<String>,
    pub is_expanded: Observable<bool>,
    /// Heure choisie.
    pub is_current: Observable<bool>,
    /// L'horloge change a cette heure : le rail ecrit son nom au-dessus.
    pub show_clock_name: Observable<bool>,
    /// Temps d'antenne total des lignes : « 1:01:20 ».
    pub total_text: Observable<String>,
    /// Le log d'une heure chargee se modifie (contrat 1.35) ; pose par l'editeur. Les voix et l'import restent sur [`is_editable`](Self::is_editable).
    pub loaded_editable: Observable<bool>,
    /// Le log a change depuis son chargement, la playlist d'antenne ne le suit pas encore.
    pub is_log_changed: Observable<bool>,
    /// Heure libre (contrat 1.29) : elle passe en entier ; son debordement n'est pas un defaut.
    pub is_free: Observable<bool>,
    /// Emplacements voice track encore vides.
    pub voices_to_record: Observable<usize>,
}

bindable!(LogHourViewModel {
    label,
    clock_name,
    state,
    fn state_label,
    errors,
    warnings,
    fn delta_text,
    fn count_text,
    audit_text,
    is_expanded,
    is_current,
    show_clock_name,
    fn is_generated,
    is_log_changed,
    fn has_errors,
    fn has_warnings,
    fn is_short,
    is_free,
    fn is_long,
    fn conflict_text,
    fn badge_text,
    fn summary_text
});

impl LogHourViewModel {
    /// En dessous de −5 s l'heure laisse un trou, au-dela de +10 s le dernier titre est coupe.
    pub const SHORT_TOLERANCE_MS: i32 = 5_000;
    pub const LONG_TOLERANCE_MS: i32 = 10_000;
    pub const LOG_CHANGED_LABEL: &str = loaded_hour_reload::CHANGED_CHIP;
    /// Detail du conflit que le poste ajoute quand l'heure d'un ecran integre n'a pas pu etre lue (libelle « Écran non lu »).
    pub const UNREAD_SCREEN_DETAIL: &str = "heure de l'écran non lue par le poste";

    pub fn new(hour_start_utc: DateTime, zone: TimeZone) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            this: this.clone(),
            zone,
            hour_start_utc,
            label: time_text::hour_minute(hour_start_utc.in_zone(zone).naive()),
            dto: Observable::default(),
            lines: Observable::default(),
            conflicts: Observable::default(),
            screen_conflicts: RefCell::default(),
            clock_name: Observable::new("—".to_owned()),
            state: Observable::new(-1),
            errors: Observable::default(),
            warnings: Observable::default(),
            delta_ms: Observable::default(),
            count: Observable::default(),
            audit_text: Observable::default(),
            is_expanded: Observable::default(),
            is_current: Observable::default(),
            show_clock_name: Observable::default(),
            total_text: Observable::default(),
            loaded_editable: Observable::default(),
            is_log_changed: Observable::default(),
            is_free: Observable::default(),
            voices_to_record: Observable::default(),
        })
    }

    pub fn dto(&self) -> Option<Rc<LogHourDto>> {
        self.dto.get()
    }

    pub fn lines(&self) -> Vec<Rc<LogEntryViewModel>> {
        self.lines.get()
    }

    pub fn line_count(&self) -> usize {
        self.lines.with(Vec::len)
    }

    pub fn conflicts(&self) -> Rc<Vec<ScheduleConflictDto>> {
        self.conflicts.get()
    }

    /// « HEURE LIBRE ».
    pub fn free_label() -> String {
        text::upper(free_hour_rules::LABEL)
    }

    pub fn state_label(&self) -> &'static str {
        match self.state.get() {
            ..0 => "NON GÉNÉRÉE",
            0 => "PLANIFIÉE",
            2 => "INTÉGRÉE",
            _ => "CHARGÉE",
        }
    }

    pub fn is_generated(&self) -> bool {
        self.state.get() >= 0
    }

    pub fn is_loaded(&self) -> bool {
        self.state.get() == 1
    }

    pub fn is_editable(&self) -> bool {
        matches!(self.state.get(), 0 | 2)
    }

    /// Les lignes se modifient ici : heure planifiee, ou chargee et modifiable.
    pub fn is_log_editable(&self) -> bool {
        self.is_editable() || (self.is_loaded() && self.loaded_editable.get())
    }

    pub fn has_errors(&self) -> bool {
        self.errors.get() > 0
    }

    pub fn has_warnings(&self) -> bool {
        self.errors.get() == 0 && self.warnings.get() > 0
    }

    pub fn is_short(&self) -> bool {
        self.is_generated() && self.delta_ms.get() < -Self::SHORT_TOLERANCE_MS
    }

    pub fn is_long(&self) -> bool {
        self.is_generated() && !self.is_free.get() && self.delta_ms.get() > Self::LONG_TOLERANCE_MS
    }

    /// « +1:20 », « −0:24 » ; vide quand l'heure n'est pas generee.
    pub fn delta_text(&self) -> String {
        if self.is_generated() {
            time_text::signed_ms(self.delta_ms.get().into())
        } else {
            String::new()
        }
    }

    pub fn count_text(&self) -> String {
        match self.count.get() {
            _ if !self.is_generated() => String::new(),
            1 => "1 élément".to_owned(),
            n => format!("{n} éléments"),
        }
    }

    /// « 2 à corriger · 1 à vérifier » ; vide quand l'heure est propre.
    pub fn conflict_text(&self) -> String {
        conflicts::counts(self.errors.get(), self.warnings.get())
    }

    /// Pastille du rail, une seule gravite.
    pub fn badge_text(&self) -> String {
        match self.errors.get() {
            0 => conflicts::counts(0, self.warnings.get()),
            errors => conflicts::counts(errors, 0),
        }
    }

    /// « PLANIFIÉE · 30 éléments · 1:01:20 · écart +1:20 · 2 voix à enregistrer ».
    pub fn summary_text(&self) -> String {
        let state = self.state_label();
        if !self.is_generated() {
            return state.to_owned();
        }
        let free = if self.is_free.get() {
            format!(" · {}", Self::free_label())
        } else {
            String::new()
        };
        let voices = match self.voices_to_record.get() {
            0 => String::new(),
            n => format!(" · {n} voix à enregistrer"),
        };
        format!(
            "{state}{free} · {} · {} · écart {}{voices}",
            self.count_text(),
            self.total_text.get(),
            self.delta_text()
        )
    }

    /// Applique le contenu du serveur (`None` : heure non generee) et refait les lignes. `screens` : les conflits des ecrans de cette heure ; `None` : ceux
    /// deja connus.
    pub fn apply(&self, dto: Option<Rc<LogHourDto>>, now: Option<DateTime>, screens: Option<Rc<ScreenConflicts>>) {
        if let Some(screens) = screens {
            self.screen_conflicts.replace(screens);
        }
        let Some(dto) = dto else {
            self.dto.set(None);
            self.conflicts.set(Rc::default());
            self.lines.set(Vec::new());
            self.state.set(-1);
            self.clock_name.set("—");
            self.errors.set(0);
            self.warnings.set(0);
            self.delta_ms.set(0);
            self.count.set(0usize);
            self.audit_text.set("");
            self.total_text.set("");
            self.voices_to_record.set(0usize);
            self.is_free.set(false);
            self.is_log_changed.set(false);
            return;
        };
        let mut shown = dto.conflicts.clone();
        shown.extend(self.screen_conflicts_of(&dto));
        let of = |severity| count(shown.iter().filter(|c| c.severity == severity).count());
        let (errors, warnings) = (of(ConflictSeverity::Error), of(ConflictSeverity::Warning));

        let relaxed: HashSet<i32> = dto
            .conflicts
            .iter()
            .filter(|c| c.kind == ScheduleConflictKind::RuleRelaxed)
            .filter_map(|c| c.position)
            .collect();
        let mut ordered = dto.entries.clone();
        ordered.sort_by_key(|e| e.position);
        let headers = LogEntryViewModel::screen_headers(&ordered);
        let total = ordered.iter().map(|e| i64::from(e.air_length_ms)).sum();
        let line = |(entry, header): (LogEntryDto, Option<String>)| {
            let is_relaxed = relaxed.contains(&entry.position);
            LogEntryViewModel::new(entry, self.zone, is_relaxed, header, self.this.clone(), now)
        };
        let lines = ordered.into_iter().zip(headers).map(line).collect::<Vec<_>>();

        self.audit_text.set(Self::audit(&dto, self.zone));
        self.is_free.set(dto.is_free);
        self.is_log_changed.set(loaded_hour_reload::changed_since_load(&dto));
        self.clock_name.set(dto.clock_name.as_deref().unwrap_or("—"));
        self.errors.set(errors);
        self.warnings.set(warnings);
        self.delta_ms.set(dto.delta_ms);
        self.count.set(dto.entries.len());
        self.voices_to_record
            .set(dto.entries.iter().filter(|e| e.is_empty_voice_slot()).count());
        self.total_text.set(time_text::duration_ms(total));
        self.conflicts.set(Rc::new(shown));
        self.lines.set(lines);
        self.state.set(dto.state);
        self.dto.set(Some(dto));
    }

    /// Conflits des ecrans presents dans l'heure : « Écran « Écran pub H15 » : … ». Ils n'ont pas de position dans cette heure.
    fn screen_conflicts_of(&self, dto: &LogHourDto) -> Vec<ScheduleConflictDto> {
        let known = self.screen_conflicts.borrow().clone();
        let mut screens: IndexMap<i32, &LogEntryDto> = IndexMap::new();
        for entry in &dto.entries {
            if let Some(id) = entry.screen_list_id {
                screens.entry(id).or_insert(entry);
            }
        }
        let mut found = Vec::new();
        for (id, first) in screens {
            let Some(of_screen) = known.get(&id) else { continue };
            let name = match first.screen_name.as_deref() {
                Some(name) if !name.is_empty() => name.to_owned(),
                _ => format!("liste #{id}"),
            };
            let Some(of_screen) = of_screen else {
                // Jamais « rien à corriger » en silence.
                found.push(ScheduleConflictDto {
                    kind: ScheduleConflictKind::ScreenMissing,
                    severity: ConflictSeverity::Warning,
                    hour_start_utc: dto.hour_start_utc,
                    position: None,
                    message: format!(
                        "Écran « {name} » : ses conflits n'ont pas pu être lus ; cette heure peut avoir des problèmes que le poste ne voit pas."
                    ),
                    advice: Some("Rechargez la journée, ou ouvrez la liste de l'écran pour voir ses conflits.".to_owned()),
                    detail: Some(Self::UNREAD_SCREEN_DETAIL.to_owned()),
                });
                continue;
            };
            found.extend(
                of_screen
                    .iter()
                    .filter(|c| c.severity != ConflictSeverity::Info)
                    .map(|c| ScheduleConflictDto {
                        message: format!("Écran « {name} » : {}", c.message),
                        position: None,
                        ..c.clone()
                    }),
            );
        }
        found
    }

    pub fn audit(dto: &LogHourDto, zone: TimeZone) -> String {
        let when = |utc: DateTime| {
            let local = utc.in_zone(zone).naive();
            format!("le {} à {}", time_text::day(local.date()), time_text::hour_minute(local))
        };
        let Some(by) = dto.edited_by.as_deref().filter(|by| !by.is_empty()) else {
            return dto.generated_at_utc.map_or(String::new(), |at| format!("générée {}", when(at)));
        };
        let from = match dto.edited_from.as_deref() {
            Some(from) if !from.is_empty() => format!(" ({from})"),
            _ => String::new(),
        };
        let at = dto.edited_at_utc.map_or(String::new(), |at| format!(" {}", when(at)));
        format!("modifiée par {by}{from}{at}")
    }
}
