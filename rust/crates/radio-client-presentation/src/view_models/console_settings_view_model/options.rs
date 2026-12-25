//! Ce que les listes de Paramètres › Console proposent.

use std::rc::Rc;

use radio_automation::remote::{
    ConsoleActionKind, ConsoleDriver, ConsoleFraming, ConsoleReleaseAction, ConsoleRuleMode, ConsoleTriggerKind, console_labels as labels,
};
use radio_ui::bindable;

macro_rules! options {
    ($($(#[$doc:meta])* $name:ident { $field:ident: $kind:ident = [$($value:ident),*], $label:expr })*) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $name {
            pub $field: $kind,
            pub label: String,
        }

        bindable!(record $name { label });

        impl $name {
            pub fn all() -> Vec<Rc<Self>> {
                [$($kind::$value),*].into_iter().map(Self::of).collect()
            }

            /// Une valeur ecrite par un poste plus recent, inconnue ici, devient la premiere de la liste.
            pub fn of(value: $kind) -> Rc<Self> {
                let known = [$($kind::$value),*];
                let value = if known.contains(&value) { value } else { known[0] };
                Rc::new(Self { $field: value, label: String::from($label(value)) })
            }
        }
    )*};
}

options! {
    ConsoleDriverOption { driver: ConsoleDriver = [None, DhdRm2200d], labels::driver }
    ConsoleFramingOption { framing: ConsoleFraming = [Dhd, Blocks16, Raw], labels::framing }
    ConsoleTriggerOption { kind: ConsoleTriggerKind = [FaderOnAir, FaderOn, Key, Learned], labels::trigger }
    ConsoleActionOption {
        action: ConsoleActionKind = [
            DeckAPlay, DeckBPlay, DeckAPfl, DeckBPfl, Cartwall, PlayNext, Fade, Stop, ModeAuto, ModeAssist, ModeLive, ServerTrigger
        ],
        labels::action
    }
    ConsoleModeOption { mode: ConsoleRuleMode = [Tally, Pulse], mode_label }
    ConsoleReleaseOption { release: ConsoleReleaseAction = [Stop, Fade], labels::release }
}

fn mode_label(mode: ConsoleRuleMode) -> &'static str {
    match mode {
        ConsoleRuleMode::Pulse => "Impulsion : l'appui agit, comme un clic",
        _ => "Suivi : l'ouverture démarre, la fermeture arrête",
    }
}

/// Une adresse vue sur le port de decouverte : « 192.168.1.50 · vue il y a 3 s · 12 annonce(s) ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleDiscoveryRow {
    pub address: String,
    pub text: String,
}

bindable!(record ConsoleDiscoveryRow { address, text });
