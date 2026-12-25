//! Porte de `ConsoleLabels` (`ConsoleMapping.cs`) : libelles francais des choix de la console (partages par la fenetre Parametres, le journal et la puce d'etat).

use crate::remote::console_framing::ConsoleFraming;
use crate::remote::console_mapping::{
    ConsoleActionKind, ConsoleDriver, ConsoleReleaseAction, ConsoleRule, ConsoleRuleMode, ConsoleTriggerKind,
};
use crate::remote::console_message::ConsoleKey;

pub fn driver(d: ConsoleDriver) -> &'static str {
    match d {
        ConsoleDriver::DhdRm2200d => "DHD RM2200D",
        _ => "Aucune",
    }
}

pub fn framing(f: ConsoleFraming) -> &'static str {
    match f {
        ConsoleFraming::Raw => "Flux brut (sans découpage)",
        ConsoleFraming::Blocks16 => "Blocs de 16 octets (ancien)",
        _ => "DHD (FD + longueur, recommandé)",
    }
}

pub fn mode(m: ConsoleRuleMode) -> &'static str {
    match m {
        ConsoleRuleMode::Tally => "Suivi",
        _ => "Impulsion",
    }
}

pub fn release(r: ConsoleReleaseAction) -> &'static str {
    match r {
        ConsoleReleaseAction::Fade => "FADE",
        _ => "STOP",
    }
}

pub fn trigger(k: ConsoleTriggerKind) -> &'static str {
    match k {
        ConsoleTriggerKind::FaderOnAir => "Fader à l'antenne (ouvert et ON)",
        ConsoleTriggerKind::FaderOn => "Touche ON du fader",
        ConsoleTriggerKind::Key => "Touche (à écouter)",
        _ => "Trame apprise (ancien)",
    }
}

/// « 0x000F ».
pub fn key_id(id: i32) -> String {
    format!("0x{id:04X}")
}

/// Colonne DÉCLENCHEUR d'une regle : « Fader 2 à l'antenne », « Fader 2 ON », « Touche ON du fader 2 », « Touche 0x0123 », « – fader à choisir », « – touche à écouter » ;
/// regles apprises : « ✓ appris (2 états) », « ✓ appris », « – à apprendre ».
pub fn trigger_text(r: &ConsoleRule) -> String {
    let fader = |state: &str| match r.channel.filter(|_| ConsoleRule::is_valid_fader(r.channel)) {
        Some(channel) => format!("Fader {channel} {state}"),
        None => "– fader à choisir".to_owned(),
    };
    let learned = || {
        let text = match (r.has_on_signature(), r.has_release()) {
            (false, _) => "– à apprendre",
            (true, true) => "✓ appris (2 états)",
            (true, false) => "✓ appris",
        };
        text.to_owned()
    };
    match r.trigger {
        ConsoleTriggerKind::FaderOnAir => fader("à l'antenne"),
        ConsoleTriggerKind::FaderOn => fader("ON"),
        ConsoleTriggerKind::Key => match r.key_id {
            Some(id) => match ConsoleKey::strip_of(id as u16) {
                Some((fader, ConsoleKey::ON_KEY_OFFSET)) => format!("Touche ON du fader {fader}"),
                _ => format!("Touche {}", key_id(id)),
            },
            None if r.has_on_signature() => learned(),
            None => "– touche à écouter".to_owned(),
        },
        _ => learned(),
    }
}

pub fn action(a: ConsoleActionKind) -> String {
    let text = match a {
        ConsoleActionKind::DeckAPlay => "Deck A : PLAY",
        ConsoleActionKind::DeckBPlay => "Deck B : PLAY",
        ConsoleActionKind::DeckAPfl => "Deck A : PFL",
        ConsoleActionKind::DeckBPfl => "Deck B : PFL",
        ConsoleActionKind::Cartwall => "Cartwall : case",
        ConsoleActionKind::PlayNext => "PLAY NEXT",
        ConsoleActionKind::Fade => "FADE",
        ConsoleActionKind::Stop => "STOP",
        ConsoleActionKind::ModeAuto => "Mode AUTO",
        ConsoleActionKind::ModeAssist => "Mode ASSIST",
        ConsoleActionKind::ModeLive => "Mode LIVE",
        ConsoleActionKind::ServerTrigger => "Déclencheur serveur",
        ConsoleActionKind::Unknown(n) => return n.to_string(),
    };
    text.to_owned()
}

/// Phrase complete d'une regle : « Deck A : PLAY (suivi, STOP à la fermeture) », « Cartwall : case 3 (impulsion) ».
pub fn describe(r: &ConsoleRule) -> String {
    let action = match r.action {
        ConsoleActionKind::Cartwall => format!("Cartwall : case {}", r.cart_index),
        ConsoleActionKind::ServerTrigger => format!("Déclencheur serveur « {} »", r.server_key.as_deref().unwrap_or("")),
        a => action(a),
    };
    if !ConsoleRule::uses_mode(r.action) {
        action
    } else if r.mode == ConsoleRuleMode::Pulse {
        format!("{action} (impulsion)")
    } else if ConsoleRule::uses_release(r.action) {
        format!("{action} (suivi, {} à la fermeture)", release(r.release))
    } else {
        format!("{action} (suivi)")
    }
}
