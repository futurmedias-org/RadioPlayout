//! Raccourcis : affichage en francais, table unique du sens d'une touche, inventaire des touches de chaque fenetre.

use std::collections::{HashMap, HashSet};

use radio_client_presentation::{
    services::wording,
    shortcuts::{
        KeyUse, ShortcutScope,
        shortcut_catalog::{
            ALL, MEANINGS, USES, canonical, contradictions, display, meaning_of, parse_keys, same_gesture, scope_name, uses_in,
        },
    },
};

// ---- affichage

#[test]
fn gestures_are_written_in_french() {
    for (gesture, expected) in [
        ("Ctrl+D1", "Ctrl+1"),
        ("Ctrl+Return", "Ctrl+Entrée"),
        ("Space", "Espace"),
        ("Delete", "Suppr"),
        ("Escape", "Échap"),
        ("Insert", "Inser"),
        ("Ctrl+Up", "Ctrl+↑"),
        ("Alt+Left", "Alt+←"),
        ("Ctrl+OemComma", "Ctrl+,"),
        ("Ctrl+Shift+G", "Ctrl+Maj+G"),
        ("Ctrl+Alt+G", "Ctrl+Alt+G"),
        ("Shift+F1", "Maj+F1"),
        ("Shift+Return", "Maj+Entrée"),
        ("Home", "Origine"),
        ("Back", "Retour arrière"),
        ("D0", "0"),
        ("P", "P"),
        ("1", "1"),
        ("Add", "+"),
        ("+", "+"),
        ("NumPad3", "Pavé 3"),
        ("ctrl+entrée", "Ctrl+Entrée"),
        ("F1 à F9, F11", "F1 à F9, F11"),
    ] {
        assert_eq!(display(gesture), expected);
    }
}

#[test]
fn no_shortcut_label_leaks_a_wpf_key_name() {
    let shown = ALL.iter().map(|d| format!("{} {}", display(d.default_gesture), d.label));
    let shown = shown.chain(USES.iter().map(|u| format!("{} {}", u.display(), u.action)));
    for text in shown.chain(MEANINGS.iter().map(|m| format!("{} {}", m.display(), m.meaning))) {
        assert!(wording::find_banned(&text).is_empty(), "« {text} » est ecrit a l'ecran");
    }
}

#[test]
fn same_gesture_compares_written_forms() {
    assert!(same_gesture("Ctrl+Return", "ctrl+entrée"));
    assert!(same_gesture("Ctrl+Enter", "Ctrl+Return"));
    assert!(same_gesture("Shift+Ctrl+G", "Ctrl+Maj+G"));
    assert!(same_gesture("Ctrl+D1", "Ctrl+1"));
    assert!(!same_gesture("Ctrl+G", "Ctrl+Shift+G"));
    assert!(!same_gesture("Bidule", "Bidule"), "un geste illisible n'egale rien");
}

// ---- sens d'une touche et inventaire

#[test]
fn the_meaning_table_has_one_line_per_gesture() {
    let gestures: HashSet<_> = MEANINGS.iter().map(|m| canonical(m.gesture).unwrap()).collect();
    assert_eq!(gestures.len(), MEANINGS.len(), "une touche, un sens");
    assert!(meaning_of("ctrl+entrée").unwrap().meaning.starts_with("Maintenant"));
    assert_eq!(
        meaning_of("Q"),
        None,
        "une lettre propre a une fenetre d'edition n'a pas de sens global"
    );
}

#[test]
fn every_remappable_default_and_every_gesture_shared_by_two_windows_has_a_meaning() {
    for definition in ALL {
        assert!(
            meaning_of(definition.default_gesture).is_some(),
            "{} ({})",
            definition.label,
            definition.default_gesture
        );
    }
    let mut scopes: HashMap<String, HashSet<ShortcutScope>> = HashMap::new();
    for used in USES {
        scopes.entry(canonical(used.gesture).unwrap()).or_default().insert(used.scope);
    }
    for (gesture, scopes) in scopes
        .iter()
        .filter(|(gesture, scopes)| scopes.len() > 1 && !["R", "S", "Down"].contains(&gesture.as_str()))
    {
        let windows: Vec<_> = scopes.iter().map(|scope| scope_name(*scope)).collect();
        assert!(meaning_of(gesture).is_some(), "« {} » sert dans {windows:?}", display(gesture));
    }
}

#[test]
fn inventory_lines_are_readable_and_contradictions_name_the_lot_that_fixes_them() {
    assert!(USES.iter().all(|u| parse_keys(u.gesture).is_some() && !u.action.is_empty()));
    let lines: HashSet<_> = USES.iter().map(|u| (canonical(u.gesture), u.scope)).collect();
    assert_eq!(lines.len(), USES.len(), "une touche apparait une fois par fenetre");
    assert_eq!(
        contradictions(),
        Vec::<&KeyUse>::new(),
        "plus aucune touche ne change de sens d'une fenetre a l'autre"
    );
    let log: Vec<_> = uses_in(ShortcutScope::Log).iter().map(|u| display(u.gesture)).collect();
    let has = |gesture: &&str| log.iter().any(|shown| shown == gesture);
    assert!(["Alt+Origine", "Ctrl+Maj+G", "Ctrl+Maj+E", "R"].iter().all(has), "{log:?}");
    assert!(
        !["Ctrl+T", "Ctrl+G", "Ctrl+E", "Ctrl+Alt+G"].iter().any(has),
        "plus de touche du LOG qui contredit son sens ailleurs : {log:?}"
    );
    assert!(
        uses_in(ShortcutScope::Antenna)
            .iter()
            .any(|u| u.gesture == "Space" && u.action == "PLAY NEXT (sans effet en AUTO)")
    );
}

/// Les fenetres medias et outils n'ont plus de touche contradictoire ; cue, mix et voice track ont les memes pas de fleche.
#[test]
fn media_and_tool_windows_follow_the_common_meaning_of_every_key() {
    use ShortcutScope::{CueEditor, MediaDetail, MediaLibrary, MixEditor, VoiceTrack};
    let tools = [MediaLibrary, MediaDetail, CueEditor, MixEditor, VoiceTrack];
    assert!(!contradictions().iter().any(|u| tools.contains(&u.scope)));
    let uses = |scope, gesture| uses_in(scope).iter().any(|u| same_gesture(u.gesture, gesture));
    assert!(!uses(MediaLibrary, "Space"));
    assert!(!uses(MediaLibrary, "Ctrl+Return"));
    assert!(uses(MediaLibrary, "Shift+Return"), "« en fin » = Maj+Entrée");
    assert!(uses(MediaLibrary, "Ctrl+P"), "la pré-écoute comme à l'antenne");
    for gesture in ["Ctrl+I", "Ctrl+O", "Ctrl+E"] {
        assert!(!uses(CueEditor, gesture), "{gesture}");
    }
    for gesture in ["R", "S", "Ctrl+R"] {
        assert!(!uses(VoiceTrack, gesture), "{gesture}");
    }
    for scope in [CueEditor, MixEditor, VoiceTrack] {
        let action = |gesture| {
            let lines: Vec<_> = uses_in(scope).into_iter().filter(|u| u.gesture == gesture).collect();
            assert_eq!(lines.len(), 1, "{gesture} dans {scope:?}");
            lines[0].action
        };
        let says = |action: &str, step: &str| {
            action.match_indices(step).any(|(at, _)| {
                let (before, after) = (action[..at].chars().next_back(), action[at + step.len()..].chars().next());
                !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
            })
        };
        assert!(says(action("Shift+Left"), "1 s"), "{scope:?} : Maj+← = grand pas (×10)");
        assert!(
            ["10 ms", "0,01 s"].iter().any(|step| says(action("Ctrl+Left"), step)),
            "{scope:?} : Ctrl+← = pas fin (÷10)"
        );
    }
    assert!(
        meaning_of("S").unwrap().meaning.starts_with("Enchaînement"),
        "S pose l'enchaînement dans le cue et dans le mix"
    );
}
