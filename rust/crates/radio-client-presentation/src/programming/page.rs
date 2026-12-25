use std::{fmt, rc::Rc};

use radio_contracts::{DateTime, TimeZone};
use radio_ui::{
    model::{Command, Data},
    value::Value,
};

use super::ProgrammingTab;
use crate::{
    abstractions::Answer,
    services::{DialogService, Domains, UiClock},
    session::StationSession,
    shell::shortcut_map::normalize,
    shortcuts::{KeyChord, KeyModifiers},
};

/// Une touche recue par une page, sous son nom unique (« Return », « PageDown »).
#[derive(Debug, Clone, Copy)]
pub struct PageKey<'a> {
    pub name: &'a str,
    pub modifiers: KeyModifiers,
    /// Le focus est dans un champ de saisie, qui garde ce qui lui revient.
    pub in_text_input: bool,
}

impl<'a> PageKey<'a> {
    pub fn new(chord: &'a KeyChord, in_text_input: bool) -> Self {
        Self {
            name: normalize(&chord.key),
            modifiers: chord.modifiers,
            in_text_input,
        }
    }

    pub fn is_plain(&self) -> bool {
        self.modifiers == KeyModifiers::NONE
    }

    pub fn is_control(&self) -> bool {
        self.modifiers == KeyModifiers::CONTROL
    }

    pub fn is_shift(&self) -> bool {
        self.modifiers == KeyModifiers::SHIFT
    }

    pub fn is_alt(&self) -> bool {
        self.modifiers == KeyModifiers::ALT
    }

    pub fn is_control_shift(&self) -> bool {
        self.modifiers == KeyModifiers::CONTROL | KeyModifiers::SHIFT
    }
}

/// Fait l'action d'une touche. La touche est prise meme quand l'action est grisee : elle ne doit pas agir ailleurs.
pub fn press(command: &Command) -> bool {
    command.execute(&Value::Null);
    true
}

/// Ce que l'ecran donne a ses pages pour se construire.
pub struct PageSite {
    pub session: Rc<StationSession>,
    pub clock: Rc<dyn UiClock>,
    pub dialogs: Rc<dyn DialogService>,
    pub zone: TimeZone,
    pub utc_now: Rc<dyn Fn() -> DateTime>,
    /// Ouvre un autre onglet. Ne retient pas l'ecran.
    pub select_tab: Rc<dyn Fn(ProgrammingTab)>,
}

impl fmt::Debug for PageSite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PageSite({:?})", self.session)
    }
}

/// Un onglet qui edite une partie de la programmation.
pub trait ProgrammingPage {
    /// Le ViewModel que montre sa vue.
    fn data(&self) -> Data;

    /// L'onglet s'affiche. La premiere fois, la page se lit ; les suivantes, elle revoit ce qui a pu changer dans les autres onglets.
    fn shown(&self);

    /// Deja lue : elle se relit alors quand ses donnees changent ailleurs.
    fn is_loaded(&self) -> bool;

    /// Ce qui n'est pas enregistre, nomme : « la grille (3 cases) », « l'horloge MATIN », « les règles ». Une saisie en cours compte.
    fn unsaved_part(&self) -> Option<String>;

    /// Relit la version du serveur en gardant ce qui est choisi. `domains` : ce qui a change ailleurs.
    fn reload(&self, domains: &Domains) -> Answer<()>;

    /// L'operateur a accepte de perdre ses modifications : [`reload`](Self::reload) suit, et ne doit rien redemander.
    fn discard_edits(&self) {}

    /// Vrai : la touche est prise.
    fn handle_key(&self, _key: &PageKey<'_>) -> bool {
        false
    }

    /// Applique une saisie en cours avant la fermeture du poste. Rend la raison d'un refus.
    fn apply_pending_input(&self) -> Option<String> {
        None
    }
}
