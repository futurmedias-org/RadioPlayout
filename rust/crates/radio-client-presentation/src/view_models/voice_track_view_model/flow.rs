//! Regles du deroule guide : etapes du bandeau, action de la barre d'espace, phrase « ce que fera la prochaine touche », bouton principal.

use std::rc::Rc;

use radio_automation::voice_tracking::VoiceTrackState;
use radio_ui::{
    bindable, bindable_enum,
    model::{Observable, ToValue},
    value::Value,
};

use crate::{shortcuts::shortcut_catalog, view_models::time_text};

bindable_enum! {
    /// Ou se pose la voix : entre deux elements, apres le precedent seul, avant le suivant seul.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum VoiceTrackPlacement {
        #[default]
        Between,
        AfterPrevious,
        BeforeNext,
    }
}

bindable_enum! {
    /// Etapes du bandeau, dans l'ordre ; les deux dernieres viennent apres le STOP.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum VoiceTrackStepKind { Start, Talk, Launch, Stop, Listen, Commit }
}

bindable_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum VoiceTrackStepState {
        #[default]
        Todo,
        Current,
        Done,
    }
}

/// Ce que fait la barre d'espace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceAction {
    None,
    StartPreview,
    StartRecording,
    StartNext,
    Stop,
    ToggleReplay,
}

bindable_enum! {
    /// Ton du gros compteur : ambre sous 3 s, rouge quand on parle sur le chant.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum VoiceTrackCounterTone {
        #[default]
        Normal,
        Warning,
        Critical,
    }
}

bindable_enum! {
    /// Ton du bouton principal : ca part, le micro s'ouvre, tout s'arrete.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum VoiceTrackPrimaryTone {
        #[default]
        Go,
        Record,
        Stop,
    }
}

/// Etat d'une prise tel que les vues le lisent (`VoiceTrackState`) : son nom C#.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TakeState(pub VoiceTrackState);

impl ToValue for TakeState {
    fn to_value(&self) -> Value {
        Value::text(match self.0 {
            VoiceTrackState::Idle => "Idle",
            VoiceTrackState::Previewing => "Previewing",
            VoiceTrackState::Recording => "Recording",
            VoiceTrackState::RecordingWithNext => "RecordingWithNext",
            VoiceTrackState::Done => "Done",
            VoiceTrackState::Cancelled => "Cancelled",
        })
    }
}

/// Une etape du bandeau. ÉCOUTER et VALIDER n'ont pas de numero.
#[derive(Debug)]
pub struct VoiceTrackStepViewModel {
    pub kind: VoiceTrackStepKind,
    pub number: String,
    pub label: &'static str,
    pub state: Observable<VoiceTrackStepState>,
}

bindable!(VoiceTrackStepViewModel { kind, number, label, state, fn is_current, fn is_done, fn mark });

impl VoiceTrackStepViewModel {
    pub fn is_current(&self) -> bool {
        self.state.get() == VoiceTrackStepState::Current
    }

    pub fn is_done(&self) -> bool {
        self.state.get() == VoiceTrackStepState::Done
    }

    /// Coche ecrite quand l'etape est faite : la couleur ne porte jamais seule l'information.
    pub fn mark(&self) -> String {
        if self.is_done() { "✓".to_owned() } else { self.number.clone() }
    }
}

pub fn placement_of(has_previous: bool, has_next: bool) -> VoiceTrackPlacement {
    match (has_previous, has_next) {
        (true, true) => VoiceTrackPlacement::Between,
        (true, false) => VoiceTrackPlacement::AfterPrevious,
        _ => VoiceTrackPlacement::BeforeNext,
    }
}

/// Etapes du placement. ÉCOUTER n'y est que si le poste sait reecouter.
pub fn steps(placement: VoiceTrackPlacement, include_listen: bool) -> Vec<Rc<VoiceTrackStepViewModel>> {
    use VoiceTrackStepKind::{Commit, Launch, Listen, Start, Stop, Talk};
    let numbered: &[_] = match placement {
        VoiceTrackPlacement::Between => &[Start, Talk, Launch, Stop],
        VoiceTrackPlacement::AfterPrevious => &[Start, Talk, Stop],
        VoiceTrackPlacement::BeforeNext => &[Talk, Launch, Stop],
    };
    let step = |kind, number| {
        Rc::new(VoiceTrackStepViewModel {
            kind,
            number,
            label: step_label(kind),
            state: Observable::default(),
        })
    };
    numbered
        .iter()
        .zip(1..)
        .map(|(kind, number): (_, i32)| step(*kind, number.to_string()))
        .chain(include_listen.then(|| step(Listen, String::new())))
        .chain([step(Commit, String::new())])
        .collect()
}

fn step_label(kind: VoiceTrackStepKind) -> &'static str {
    match kind {
        VoiceTrackStepKind::Start => "DÉPART",
        VoiceTrackStepKind::Talk => "PARLER",
        VoiceTrackStepKind::Launch => "LANCER",
        VoiceTrackStepKind::Stop => "STOP",
        VoiceTrackStepKind::Listen => "ÉCOUTER",
        VoiceTrackStepKind::Commit => "VALIDER",
    }
}

/// Etape en cours ; `None` quand la session est annulee. `listen_done` : reecoute faite, ou impossible sur ce poste.
pub fn current_step(state: VoiceTrackState, placement: VoiceTrackPlacement, listen_done: bool) -> Option<VoiceTrackStepKind> {
    Some(match state {
        VoiceTrackState::Idle if placement == VoiceTrackPlacement::BeforeNext => VoiceTrackStepKind::Talk,
        VoiceTrackState::Idle => VoiceTrackStepKind::Start,
        VoiceTrackState::Previewing => VoiceTrackStepKind::Talk,
        VoiceTrackState::Recording if placement == VoiceTrackPlacement::AfterPrevious => VoiceTrackStepKind::Stop,
        VoiceTrackState::Recording => VoiceTrackStepKind::Launch,
        VoiceTrackState::RecordingWithNext => VoiceTrackStepKind::Stop,
        VoiceTrackState::Done if listen_done => VoiceTrackStepKind::Commit,
        VoiceTrackState::Done => VoiceTrackStepKind::Listen,
        VoiceTrackState::Cancelled => return None,
    })
}

/// Faites avant la courante, a faire apres ; toutes a faire sans etape courante.
pub fn apply(steps: &[Rc<VoiceTrackStepViewModel>], current: Option<VoiceTrackStepKind>) {
    let mut is_passed = current.is_some();
    for step in steps {
        let state = if Some(step.kind) == current {
            is_passed = false;
            VoiceTrackStepState::Current
        } else if is_passed {
            VoiceTrackStepState::Done
        } else {
            VoiceTrackStepState::Todo
        };
        step.state.set(state);
    }
}

/// Le deroule avance d'une etape, puis reecoute une fois la prise finie.
pub fn space_action(state: VoiceTrackState, placement: VoiceTrackPlacement, can_replay: bool) -> SpaceAction {
    match state {
        VoiceTrackState::Idle if placement == VoiceTrackPlacement::BeforeNext => SpaceAction::StartRecording,
        VoiceTrackState::Idle => SpaceAction::StartPreview,
        VoiceTrackState::Previewing => SpaceAction::StartRecording,
        VoiceTrackState::Recording if placement == VoiceTrackPlacement::AfterPrevious => SpaceAction::Stop,
        VoiceTrackState::Recording => SpaceAction::StartNext,
        VoiceTrackState::RecordingWithNext => SpaceAction::Stop,
        VoiceTrackState::Done if can_replay => SpaceAction::ToggleReplay,
        VoiceTrackState::Done | VoiceTrackState::Cancelled => SpaceAction::None,
    }
}

/// Ce que les phrases du deroule citent.
#[derive(Debug, Clone, Copy)]
pub struct HintContext<'a> {
    pub previous_title: &'a str,
    pub next_title: &'a str,
    pub preroll_ms: i32,
    pub can_replay: bool,
    pub is_replaying: bool,
}

/// Exactement ce qui se passera a la prochaine touche.
pub fn hint(state: VoiceTrackState, placement: VoiceTrackPlacement, context: HintContext<'_>) -> String {
    let commit = || shortcut_catalog::display("Ctrl+S");
    match state {
        VoiceTrackState::Idle if placement == VoiceTrackPlacement::BeforeNext => "Espace : le micro s'ouvre, la prise démarre".to_owned(),
        VoiceTrackState::Idle => format!(
            "Espace : écoute la fin de « {} » depuis {} avant l'enchaînement",
            context.previous_title,
            seconds(context.preroll_ms)
        ),
        VoiceTrackState::Previewing => "Espace : le micro s'ouvre, la musique baisse".to_owned(),
        VoiceTrackState::Recording if placement != VoiceTrackPlacement::AfterPrevious => {
            format!("Espace : lance « {} » sous votre voix", context.next_title)
        }
        VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext => "Espace : fin de la prise".to_owned(),
        VoiceTrackState::Done if context.is_replaying => "Espace : arrête la réécoute".to_owned(),
        VoiceTrackState::Done if context.can_replay => {
            format!(
                "Espace : réécoute depuis 3 s avant la voix · {} : valide et insère dans la playlist",
                commit()
            )
        }
        VoiceTrackState::Done => format!(
            "{} : valide et insère dans la playlist · {} : nouvelle prise",
            commit(),
            shortcut_catalog::display("Back")
        ),
        VoiceTrackState::Cancelled => String::new(),
    }
}

/// Libelle et ton du bouton principal ; `None` une fois la prise finie, ou les boutons du resultat prennent le relais.
pub fn primary(state: VoiceTrackState, placement: VoiceTrackPlacement) -> Option<(&'static str, VoiceTrackPrimaryTone)> {
    match space_action(state, placement, false) {
        SpaceAction::StartPreview => Some(("▶ DÉPART", VoiceTrackPrimaryTone::Go)),
        SpaceAction::StartRecording => Some(("● PARLER", VoiceTrackPrimaryTone::Record)),
        SpaceAction::StartNext => Some(("▶▶ LANCER B", VoiceTrackPrimaryTone::Go)),
        SpaceAction::Stop => Some(("■ STOP", VoiceTrackPrimaryTone::Stop)),
        SpaceAction::ToggleReplay | SpaceAction::None => None,
    }
}

/// « 8 s », « 4,1 s », « 4,05 s » : jusqu'au centieme.
pub fn seconds(ms: i32) -> String {
    time_text::seconds_ms(ms.into(), 2)
}
