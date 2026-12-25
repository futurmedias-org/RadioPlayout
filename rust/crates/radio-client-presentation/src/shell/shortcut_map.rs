//! Clavier global de l'antenne, construit depuis le catalogue : raccourcis remappables, puis touches fixes du cartoucheur.

use std::collections::HashSet;

use radio_ui::{
    bindable,
    model::{Command, ToValue},
    value::Value,
};

use crate::{
    shortcuts::{
        KeyChord,
        shortcut_catalog::{self as catalog, Gestures},
    },
    view_models::MainViewModel,
};

pub const SECTION_TRANSPORT: &str = "Antenne";
pub const SECTION_PLAYLIST: &str = "Playlist";
pub const SECTION_MODES: &str = "Modes";
pub const SECTION_WINDOWS: &str = "Écrans et outils";
pub const SECTION_CARTS: &str = "Cartoucheur";

/// Un raccourci branche.
#[derive(Debug, Clone)]
pub struct ShortcutBinding {
    /// Cle du catalogue ; vide pour une touche fixe du cartoucheur.
    pub key: &'static str,
    pub chord: KeyChord,
    pub gesture: String,
    pub label: String,
    pub command: Command,
    pub parameter: Value,
    /// Range l'action dans la palette.
    pub section: &'static str,
    /// PLAY NEXT, FADE, STOP et ON : le verrou AUTO.
    pub is_transport: bool,
    /// Touche valable sur tous les ecrans ; les autres n'agissent que sur ceux dont les touches de l'antenne sont actives.
    pub is_global: bool,
}

bindable!(ShortcutBinding { gesture, label, command, parameter, section, is_transport, is_global, fn display });

impl ShortcutBinding {
    pub fn display(&self) -> String {
        catalog::display(&self.gesture)
    }

    pub fn execute(&self) -> bool {
        self.command.execute(&self.parameter)
    }
}

fn section_of(key: &str) -> &'static str {
    match key {
        "PlayNext" | "Fade" | "Stop" | "PlaySelectedNow" | "Pfl" | "Microphone" => SECTION_TRANSPORT,
        "ModeAuto" | "ModeAssist" | "ModeLive" => SECTION_MODES,
        "PlaySelectedNext" | "Recycle" | "Remove" | "AddItem" | "MoveUp" | "MoveDown" => SECTION_PLAYLIST,
        _ => SECTION_WINDOWS,
    }
}

fn is_global(key: &str) -> bool {
    const GLOBAL: [&str; 11] = [
        "Fade",
        "Stop",
        "ModeAuto",
        "ModeAssist",
        "ModeLive",
        "Microphone",
        "LogEditor",
        "MediaBrowser",
        "Airchecks",
        "Settings",
        "Cartwall",
    ];
    GLOBAL.contains(&key)
}

/// Raccourcis de l'antenne pour ce poste. Un geste illisible retombe sur celui par defaut ; un geste deja pris est ignore. `with_theme_cycle` : faux quand le
/// poste n'a qu'un theme, le geste de « Thème suivant » est alors libre.
pub fn for_antenna(main: &MainViewModel, gestures: Option<&Gestures>, with_theme_cycle: bool) -> Vec<ShortcutBinding> {
    let defaults;
    let gestures = match gestures {
        Some(gestures) => gestures,
        None => {
            defaults = catalog::resolve(None);
            &defaults
        }
    };
    let mut list = Vec::new();
    let mut taken = HashSet::new();
    for def in catalog::ALL.iter().filter(|def| def.key != "CycleSkin" || with_theme_cycle) {
        let Some((command, parameter)) = catalog::bind(main, def.key) else {
            continue;
        };
        let own = gestures.get(def.key).filter(|g| catalog::is_valid_gesture(g));
        let gesture = own.map_or(def.default_gesture, String::as_str);
        let Some(chord) = catalog::parse_applicable(gesture) else {
            continue;
        };
        if taken.insert(catalog::canonical(gesture)) {
            list.push(ShortcutBinding {
                key: def.key,
                chord,
                gesture: gesture.to_owned(),
                label: def.label.to_owned(),
                command,
                parameter,
                section: section_of(def.key),
                is_transport: matches!(def.key, "PlayNext" | "Fade" | "Stop" | "PlaySelectedNow"),
                is_global: is_global(def.key),
            });
        }
    }
    for (gesture, index) in cart_gestures() {
        let Some(chord) = catalog::parse_keys(&gesture) else { continue };
        if taken.insert(catalog::canonical(&gesture)) {
            list.push(ShortcutBinding {
                key: "",
                chord,
                gesture,
                label: cart_label(index, main.cartwall.has_two_panes()),
                command: main.trigger_cart_key_command.clone(),
                parameter: index.to_string().to_value(),
                section: SECTION_CARTS,
                is_transport: false,
                is_global: false,
            });
        }
    }
    list
}

/// Touches fixes du cartoucheur (1 a 24) : F1 a F9 et F11, puis Maj+F1 a Maj+F12 ; F10 et F12 restent FADE et STOP.
pub fn cart_gestures() -> impl Iterator<Item = (String, i32)> {
    let row = (1..=9).chain([11]).map(|i| (format!("F{i}"), i));
    row.chain((1..=12).map(|i| (format!("Shift+F{i}"), 12 + i)))
}

/// « Cart 3 à gauche », « Cart 3 à droite » (deux volets), « Cart 15 » (un seul).
pub fn cart_label(key: i32, two_panes: bool) -> String {
    match (two_panes, key <= 12) {
        (false, _) => format!("Cart {key}"),
        (true, true) => format!("Cart {key} à gauche"),
        (true, false) => format!("Cart {} à droite", key - 12),
    }
}

/// Raccourci d'une touche pressee.
pub fn find<'a>(bindings: &'a [ShortcutBinding], pressed: &KeyChord) -> Option<&'a ShortcutBinding> {
    let is_pressed = |b: &&ShortcutBinding| {
        b.chord.modifiers == pressed.modifiers && normalize(&b.chord.key).eq_ignore_ascii_case(normalize(&pressed.key))
    };
    bindings.iter().find(is_pressed)
}

/// Un seul nom pour les alias d'une meme touche.
pub fn normalize(key: &str) -> &str {
    match key {
        "Enter" => "Return",
        "Prior" => "PageUp",
        "Next" => "PageDown",
        "Capital" => "CapsLock",
        "PrintScreen" => "Snapshot",
        key => key,
    }
}
