use std::rc::Rc;

use radio_contracts::{
    ConflictSeverity, ScheduleConflictDto, ScheduleConflictHelp, ScheduleConflictKind, schedule_conflict_text as conflicts, text,
};
use radio_ui::{bindable, model::Observable};

/// La gravite d'un conflit, seul membre de `Dto` et de `Help` que les vues lisent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConflictTone(pub ConflictSeverity);

bindable!(record ConflictTone { fn severity });

impl ConflictTone {
    /// Le nom de la valeur, que les convertisseurs des vues traduisent en ton.
    pub fn severity(&self) -> &'static str {
        match self.0 {
            ConflictSeverity::Error => "Error",
            ConflictSeverity::Warning => "Warning",
            _ => "Info",
        }
    }
}

/// Un conflit tel qu'on le montre : gravite en mots, libelle court du catalogue, phrase du serveur, conseil (le sien, sinon celui du catalogue), et le detail
/// technique pour l'infobulle.
#[derive(Debug, Clone)]
pub struct ConflictRow {
    pub dto: ScheduleConflictDto,
    /// « À CORRIGER », « À VÉRIFIER », « INFO ».
    pub severity_label: &'static str,
    /// Libelle court : « Rotation assouplie », « Trou avant un repère »…
    pub label: String,
    /// « #12 » : position dans l'heure ; vide quand le conflit porte sur l'heure entiere.
    pub position_text: String,
    pub advice: String,
    pub detail: String,
}

bindable!(ConflictRow {
    fn dto,
    severity_label,
    label,
    position_text,
    fn message,
    advice,
    fn has_advice,
    detail,
    fn tool_tip_text,
    fn is_error,
    fn is_warning,
    fn is_info
});

impl ConflictRow {
    pub fn new(dto: ScheduleConflictDto) -> Self {
        let advice = match dto.advice.as_deref() {
            Some(advice) if !text::is_blank(Some(advice)) => advice.trim().to_owned(),
            _ => conflicts::default_advice(dto.kind, Some(dto.severity)),
        };
        Self {
            severity_label: conflicts::severity_label(dto.severity),
            label: conflicts::label(dto.kind, dto.severity),
            position_text: dto.position.map_or(String::new(), |p| format!("#{}", p + 1)),
            advice,
            detail: dto.detail.as_deref().unwrap_or_default().trim().to_owned(),
            dto,
        }
    }

    pub fn dto(&self) -> Rc<ConflictTone> {
        Rc::new(ConflictTone(self.dto.severity))
    }

    /// Ce qui s'est passe, en heure locale de la station.
    pub fn message(&self) -> &str {
        &self.dto.message
    }

    pub fn has_advice(&self) -> bool {
        !self.advice.is_empty()
    }

    /// Le detail technique ; `None` quand le serveur n'en donne pas : pas d'infobulle vide.
    pub fn tool_tip_text(&self) -> Option<&str> {
        (!self.detail.is_empty()).then_some(self.detail.as_str())
    }

    pub fn is_error(&self) -> bool {
        self.dto.severity == ConflictSeverity::Error
    }

    pub fn is_warning(&self) -> bool {
        self.dto.severity == ConflictSeverity::Warning
    }

    pub fn is_info(&self) -> bool {
        self.dto.severity == ConflictSeverity::Info
    }

    pub fn position(&self) -> Option<i32> {
        self.dto.position
    }
}

/// Une entree du vocabulaire des conflits, pour l'aide « ? ».
#[derive(Debug)]
pub struct ConflictHelpRowViewModel {
    pub help: ScheduleConflictHelp,
    /// Entree du conflit sur lequel l'aide a ete ouverte.
    pub is_focused: Observable<bool>,
}

bindable!(ConflictHelpRowViewModel {
    fn help,
    fn severity_label,
    fn label,
    fn explanation,
    fn advice,
    fn is_error,
    fn is_warning,
    is_focused
});

impl ConflictHelpRowViewModel {
    fn new(help: ScheduleConflictHelp) -> Self {
        Self {
            help,
            is_focused: Observable::default(),
        }
    }

    pub fn help(&self) -> Rc<ConflictTone> {
        Rc::new(ConflictTone(self.help.severity))
    }

    pub fn severity_label(&self) -> &'static str {
        conflicts::severity_label(self.help.severity)
    }

    pub fn label(&self) -> &str {
        &self.help.label
    }

    pub fn explanation(&self) -> &str {
        &self.help.explanation
    }

    pub fn advice(&self) -> &str {
        &self.help.advice
    }

    pub fn is_error(&self) -> bool {
        self.help.severity == ConflictSeverity::Error
    }

    pub fn is_warning(&self) -> bool {
        self.help.severity == ConflictSeverity::Warning
    }

    /// Tout le catalogue, dans l'ordre de l'aide.
    pub fn all() -> Vec<Rc<Self>> {
        let catalogue = conflicts::catalogue().iter().cloned();
        catalogue.map(|help| Rc::new(Self::new(help))).collect()
    }

    /// L'entree d'un conflit : sa nature et sa gravite, a defaut la premiere de sa nature.
    pub fn find(rows: &[Rc<Self>], kind: ScheduleConflictKind, severity: ConflictSeverity) -> Option<Rc<Self>> {
        let entry = conflicts::entry(kind, severity);
        let exact = rows.iter().find(|row| row.help == entry);
        exact.or_else(|| rows.iter().find(|row| row.help.kind == kind)).cloned()
    }
}
