use std::{fmt, rc::Rc};

use radio_automation::remote::{
    ConsoleActionKind, ConsoleRule, ConsoleRuleMode, ConsoleSignature, ConsoleTriggerKind, console_labels as labels,
};
use radio_ui::{bindable, model::Observable};

use super::options::{ConsoleActionOption, ConsoleModeOption, ConsoleReleaseOption, ConsoleTriggerOption};

/// Une regle de console telle qu'editee ; les trames apprises restent des objets, le reste est texte ou liste.
#[derive(Debug)]
pub struct ConsoleRuleViewModel {
    pub id: String,
    pub label: Observable<String>,
    pub is_enabled: Observable<bool>,
    /// Fader a l'antenne, voie ON, touche ecoutee, ou trame apprise (ancien).
    pub trigger: Observable<Rc<ConsoleTriggerOption>>,
    pub action: Observable<Rc<ConsoleActionOption>>,
    pub mode: Observable<Rc<ConsoleModeOption>>,
    pub release: Observable<Rc<ConsoleReleaseOption>>,
    pub cart_index_text: Observable<String>,
    pub server_key: Observable<String>,
    pub channel_text: Observable<String>,
    /// Identifiant de la touche en hexadecimal (« 0x000F »), rempli par « Écouter la touche ».
    pub key_id_text: Observable<String>,
    /// Trame de l'etat actif ; `None` tant que la regle n'est pas apprise.
    pub on: Observable<Option<ConsoleSignature>>,
    pub off: Observable<Option<ConsoleSignature>>,
    /// Trames nouvelles vues pendant le geste ; la premiere est retenue.
    pub on_candidates: Observable<Vec<ConsoleSignature>>,
    pub off_candidates: Observable<Vec<ConsoleSignature>>,
}

bindable!(ConsoleRuleViewModel {
    label, is_enabled, trigger, action, mode, release, cart_index_text, server_key, channel_text, key_id_text, fn title, fn is_learned, fn is_typed,
    fn has_off, fn has_many_on_candidates, fn trigger_text, fn on_hex_text, fn off_hex_text, fn action_text, fn show_mode, fn show_release,
    fn show_release_test, fn show_cart, fn show_server_key, fn show_learned, fn show_key,
});

impl ConsoleRuleViewModel {
    pub fn new(rule: &ConsoleRule) -> Rc<Self> {
        let (on, off) = (rule.on_signature(), rule.off_signature());
        Rc::new(Self {
            id: rule.id.clone(),
            label: Observable::new(rule.label.clone()),
            is_enabled: Observable::new(rule.is_enabled),
            trigger: Observable::new(ConsoleTriggerOption::of(rule.trigger)),
            action: Observable::new(ConsoleActionOption::of(rule.action)),
            mode: Observable::new(ConsoleModeOption::of(rule.mode)),
            release: Observable::new(ConsoleReleaseOption::of(rule.release)),
            cart_index_text: Observable::new(rule.cart_index.to_string()),
            server_key: Observable::new(rule.server_key.clone().unwrap_or_default()),
            channel_text: Observable::new(text_of(rule.channel)),
            key_id_text: Observable::new(rule.key_id.map(labels::key_id).unwrap_or_default()),
            on_candidates: Observable::new(on.iter().cloned().collect::<Vec<_>>()),
            off_candidates: Observable::new(off.iter().cloned().collect::<Vec<_>>()),
            on: Observable::new(on),
            off: Observable::new(off),
        })
    }

    pub fn title(&self) -> String {
        let label = self.label.get();
        if label.trim().is_empty() {
            "Règle sans libellé".to_owned()
        } else {
            format!("Règle « {label} »")
        }
    }

    /// Le declencheur est complet : fader choisi, touche identifiee ou trame apprise.
    pub fn is_learned(&self) -> bool {
        self.to_rule().is_learned()
    }

    pub fn is_typed(&self) -> bool {
        self.kind() != ConsoleTriggerKind::Learned
    }

    pub fn has_off(&self) -> bool {
        self.off.with(Option::is_some)
    }

    pub fn has_many_on_candidates(&self) -> bool {
        self.on_candidates.with(|candidates| candidates.len() > 1)
    }

    pub fn trigger_text(&self) -> String {
        labels::trigger_text(&self.to_rule())
    }

    pub fn on_hex_text(&self) -> String {
        self.on
            .with(|on| on.as_ref().map_or_else(|| "non appris".to_owned(), ConsoleSignature::hex))
    }

    pub fn off_hex_text(&self) -> String {
        self.off.with(|off| off.as_ref().map(ConsoleSignature::hex)).unwrap_or_default()
    }

    pub fn action_text(&self) -> String {
        labels::describe(&self.to_rule())
    }

    pub fn show_mode(&self) -> bool {
        ConsoleRule::uses_mode(self.action_kind())
    }

    pub fn show_release(&self) -> bool {
        ConsoleRule::uses_release(self.action_kind()) && self.is_tally()
    }

    /// « Tester le relâchement » a un sens pour une regle suivie.
    pub fn show_release_test(&self) -> bool {
        self.show_mode() && self.is_tally()
    }

    pub fn show_cart(&self) -> bool {
        self.action_kind() == ConsoleActionKind::Cartwall
    }

    pub fn show_server_key(&self) -> bool {
        self.action_kind() == ConsoleActionKind::ServerTrigger
    }

    /// Regles apprises, et touches : une touche non identifiee s'apprend encore par l'exemple.
    pub fn show_learned(&self) -> bool {
        matches!(self.kind(), ConsoleTriggerKind::Learned | ConsoleTriggerKind::Key)
    }

    pub fn show_key(&self) -> bool {
        self.kind() == ConsoleTriggerKind::Key
    }

    pub fn kind(&self) -> ConsoleTriggerKind {
        self.trigger.with(|trigger| trigger.kind)
    }

    pub fn action_kind(&self) -> ConsoleActionKind {
        self.action.with(|action| action.action)
    }

    fn is_tally(&self) -> bool {
        self.mode.with(|mode| mode.mode == ConsoleRuleMode::Tally)
    }

    /// Numero de fader ; `None` si le texte est vide ou illisible.
    pub fn channel(&self) -> Option<i32> {
        self.channel_text.with(|text| text.trim().parse().ok())
    }

    pub fn key_id(&self) -> Option<i32> {
        self.key_id_text.with(|text| Self::parse_key_id(text))
    }

    /// « 0x000F », « 000F » ou « f ».
    pub fn parse_key_id(text: &str) -> Option<i32> {
        let text = text.trim();
        let digits = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")).unwrap_or(text);
        let is_hex = (1..=4).contains(&digits.len()) && digits.bytes().all(|digit| digit.is_ascii_hexdigit());
        if is_hex { i32::from_str_radix(digits, 16).ok() } else { None }
    }

    pub fn set_key_id(&self, id: i32) {
        self.key_id_text.set(labels::key_id(id));
    }

    pub fn set_learned_on(&self, candidates: Vec<ConsoleSignature>) {
        self.on.set(candidates.first().cloned());
        self.on_candidates.set(candidates);
    }

    pub fn set_learned_off(&self, candidates: Vec<ConsoleSignature>) {
        self.off.set(candidates.first().cloned());
        self.off_candidates.set(candidates);
    }

    pub fn to_rule(&self) -> ConsoleRule {
        let server_key = self.server_key.get().trim().to_owned();
        let mut rule = ConsoleRule {
            id: self.id.clone(),
            label: self.label.get().trim().to_owned(),
            is_enabled: self.is_enabled.get(),
            trigger: self.kind(),
            action: self.action_kind(),
            mode: self.mode.with(|mode| mode.mode),
            release: self.release.with(|release| release.release),
            cart_index: self.cart_index_text.with(|text| text.trim().parse().unwrap_or(0)),
            server_key: Some(server_key).filter(|key| !key.is_empty()),
            // Un texte illisible est signale par la validation, pas ecrit.
            channel: self.channel(),
            key_id: self.key_id(),
            ..ConsoleRule::default()
        };
        self.on.with(|on| rule.set_on(on.as_ref()));
        self.off.with(|off| rule.set_off(off.as_ref()));
        rule
    }
}

fn text_of(number: Option<impl fmt::Display>) -> String {
    number.map(|number| number.to_string()).unwrap_or_default()
}
