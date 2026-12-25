//! Gestes ecrits a l'ecran, a droite des entrees de menu et dans les infobulles : portage de `ShortcutCatalog.Display` et de `MenuGestures`.

use crate::input::{Gesture, Key, Modifiers};

/// Ecrit un geste comme sur un clavier francais : « Ctrl+Maj+X », ou « ⇧⌘X » sous macOS. Un texte qui n'est pas un geste reste tel quel.
pub(crate) fn display(text: &str) -> String {
    Gesture::parse(text).map_or_else(|| text.to_owned(), |gesture| write(gesture, cfg!(target_os = "macos")))
}

fn write(gesture: Gesture, is_mac: bool) -> String {
    let held = |modifier| gesture.modifiers.contains(modifier);
    let key = key_name(gesture.key, is_mac);
    if is_mac {
        let symbols = [
            (Modifiers::META, "⌃"),
            (Modifiers::ALT, "⌥"),
            (Modifiers::SHIFT, "⇧"),
            (Modifiers::CONTROL, "⌘"),
        ];
        let symbols: String = symbols
            .iter()
            .filter(|(modifier, _)| held(*modifier))
            .map(|(_, symbol)| *symbol)
            .collect();
        return symbols + &key;
    }
    let names = [
        (Modifiers::CONTROL, "Ctrl+"),
        (Modifiers::SHIFT, "Maj+"),
        (Modifiers::ALT, "Alt+"),
        (Modifiers::META, "Windows+"),
    ];
    let names: String = names
        .iter()
        .filter(|(modifier, _)| held(*modifier))
        .map(|(_, name)| *name)
        .collect();
    names + &key
}

fn key_name(key: Key, is_mac: bool) -> String {
    let symbol = match key {
        Key::Enter => "↩",
        Key::Back => "⌫",
        Key::Delete => "⌦",
        Key::Escape => "⎋",
        Key::Tab => "⇥",
        Key::Home => "↖",
        Key::End => "↘",
        Key::PageUp => "⇞",
        Key::PageDown => "⇟",
        _ => "",
    };
    if is_mac && !symbol.is_empty() {
        return symbol.to_owned();
    }
    let name = match key {
        Key::Enter => "Entrée",
        Key::Space => "Espace",
        Key::Escape => "Échap",
        Key::Delete => "Suppr",
        Key::Insert => "Inser",
        Key::Back => "Retour arrière",
        Key::Home => "Origine",
        Key::End => "Fin",
        Key::PageUp => "Page préc.",
        Key::PageDown => "Page suiv.",
        Key::Up => "↑",
        Key::Down => "↓",
        Key::Left => "←",
        Key::Right => "→",
        Key::Add => "+",
        Key::Subtract => "−",
        Key::Multiply => "×",
        Key::Divide => "÷",
        Key::Decimal => "Pavé ,",
        Key::OemComma => ",",
        Key::OemPeriod => ".",
        Key::OemMinus => "-",
        Key::OemPlus => "=",
        Key::Apps => "Menu",
        _ => "",
    };
    if !name.is_empty() {
        return name.to_owned();
    }
    let name = key.to_string();
    if let Some(letter) = key.letter() {
        return letter.to_string();
    }
    match name.strip_prefix("NumPad") {
        Some(digit) => format!("Pavé {digit}"),
        None => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gestures_are_written_for_a_french_keyboard() {
        let write = |text, is_mac| super::write(Gesture::parse(text).unwrap(), is_mac);
        assert_eq!(write("Ctrl+Shift+E", false), "Ctrl+Maj+E");
        assert_eq!(write("Ctrl+Return", false), "Ctrl+Entrée");
        assert_eq!(write("Ctrl+D1", false), "Ctrl+1");
        assert_eq!(write("Shift+F1", false), "Maj+F1");
        assert_eq!(write("Ctrl+Shift+E", true), "⇧⌘E");
        assert_eq!(write("Delete", true), "⌦");
        assert_eq!(display("Jour précédent"), "Jour précédent");
    }
}
