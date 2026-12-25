//! Gestes ecrits des ecrans d'edition : une touche du catalogue devient le geste texte de leurs ViewModels (« I », « Ctrl+S », « Shift+Left », « + »).

use radio_ui::{model::Command, value::Value};

use crate::{
    shell::shortcut_map::normalize,
    shortcuts::{KeyChord, KeyModifiers},
};

/// Geste d'un ecran d'edition ; `None` pour une touche qu'aucun n'utilise.
pub fn gesture(chord: &KeyChord) -> Option<String> {
    if chord.has(KeyModifiers::ALT) || chord.has(KeyModifiers::WINDOWS) {
        return None;
    }
    let digit = |prefix: &str| {
        chord
            .key
            .strip_prefix(prefix)
            .filter(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit())
    };
    let name = match chord.key.as_str() {
        key @ ("Space" | "Escape" | "Return" | "Left" | "Right" | "Up" | "Down" | "Home" | "End" | "Delete" | "Back") => key,
        "Enter" => "Return",
        "Add" | "OemPlus" => "+",
        "Subtract" | "OemMinus" => "-",
        key if key.len() == 1 && key.as_bytes()[0].is_ascii_uppercase() => key,
        _ => digit("D").or_else(|| digit("NumPad"))?,
    };
    let control = if chord.has(KeyModifiers::CONTROL) { "Ctrl+" } else { "" };
    // AZERTY : « + » demande Maj, qui n'est donc jamais distingue sur le zoom.
    let shift = if chord.has(KeyModifiers::SHIFT) && !matches!(name, "+" | "-") {
        "Shift+"
    } else {
        ""
    };
    Some(format!("{control}{shift}{name}"))
}

/// Pas des fleches de calage, signe compris (0,1 s ; Maj ×10 ; Ctrl ÷10).
pub fn nudge_ms(chord: &KeyChord, step_ms: i32) -> Option<i32> {
    let step = match chord.modifiers {
        KeyModifiers::NONE => step_ms,
        KeyModifiers::SHIFT => step_ms * 10,
        KeyModifiers::CONTROL => step_ms / 10,
        _ => return None,
    };
    match chord.key.as_str() {
        "Left" => Some(-step),
        "Right" => Some(step),
        _ => None,
    }
}

/// La touche demandee, avec ces modificateurs seulement.
pub fn is(chord: &KeyChord, key: &str, modifiers: KeyModifiers) -> bool {
    chord.modifiers == modifiers && normalize(&chord.key) == normalize(key)
}

/// Execute une action si elle est possible. La touche est prise dans tous les cas.
pub(crate) fn press(command: &Command) -> bool {
    command.execute(&Value::Null);
    true
}
