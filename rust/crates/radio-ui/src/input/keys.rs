//! Touches, modificateurs et gestes du clavier, avec les noms d'Avalonia.

use std::{fmt, ops};

/// Declare les touches et leur nom.
macro_rules! keys {
    ($($name:ident,)*) => {
        /// Une touche du clavier (`Avalonia.Input.Key`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
        pub enum Key {
            #[default]
            None,
            $($name,)*
        }

        impl Key {
            const ALL: &[(&str, Self)] = &[$((stringify!($name), Self::$name),)*];

            /// Nom de la touche, celui qu'emploient les vues et le catalogue des raccourcis.
            pub fn name(self) -> &'static str {
                match self {
                    Self::None => "None",
                    $(Self::$name => stringify!($name),)*
                }
            }
        }
    };
}

keys! {
    A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    D0, D1, D2, D3, D4, D5, D6, D7, D8, D9,
    NumPad0, NumPad1, NumPad2, NumPad3, NumPad4, NumPad5, NumPad6, NumPad7, NumPad8, NumPad9,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24,
    Enter, Escape, Space, Tab, Back, Delete, Insert, Home, End, PageUp, PageDown, Left, Up, Right, Down,
    LeftCtrl, RightCtrl, LeftShift, RightShift, LeftAlt, RightAlt, LWin, RWin, Apps,
    CapsLock, NumLock, Scroll, Pause, PrintScreen, Help, Clear,
    Multiply, Add, Subtract, Divide, Decimal, Separator,
    OemPlus, OemMinus, OemComma, OemPeriod, OemQuestion, OemTilde, OemOpenBrackets, OemCloseBrackets, OemPipe, OemSemicolon, OemQuotes, OemBackslash, Oem8,
    MediaPlayPause, MediaStop, MediaNextTrack, MediaPreviousTrack, VolumeMute, VolumeDown, VolumeUp,
}

/// Autres noms d'une meme touche.
const ALIASES: &[(&str, Key)] = &[
    ("Return", Key::Enter),
    ("Esc", Key::Escape),
    ("Del", Key::Delete),
    ("Backspace", Key::Back),
    ("Prior", Key::PageUp),
    ("Next", Key::PageDown),
    ("Capital", Key::CapsLock),
    ("Snapshot", Key::PrintScreen),
    ("Cancel", Key::Pause),
    ("+", Key::OemPlus),
    ("-", Key::OemMinus),
    (".", Key::OemPeriod),
    (",", Key::OemComma),
];

impl Key {
    /// Touche d'un nom, sans egard a la casse.
    pub fn from_name(name: &str) -> Option<Self> {
        let is_named = |(other, _): &&(&str, Self)| other.eq_ignore_ascii_case(name);
        (Self::ALL.iter().find(is_named))
            .or_else(|| ALIASES.iter().find(is_named))
            .map(|(_, key)| *key)
    }

    /// Lettre ou chiffre d'une touche, en majuscule.
    pub fn letter(self) -> Option<char> {
        let name = self.name();
        let name = name
            .strip_prefix('D')
            .filter(|digit| digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit())
            .unwrap_or(name);
        let mut letters = name.chars();
        letters.next().filter(|_| letters.next().is_none())
    }

    /// Vrai pour Ctrl, Maj, Alt et la touche du systeme.
    pub fn is_modifier(self) -> bool {
        matches!(
            self,
            Self::LeftCtrl
                | Self::RightCtrl
                | Self::LeftShift
                | Self::RightShift
                | Self::LeftAlt
                | Self::RightAlt
                | Self::LWin
                | Self::RWin
        )
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Modificateurs tenus (`KeyModifiers`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Modifiers(u8);

impl Modifiers {
    pub const NONE: Self = Self(0);
    pub const ALT: Self = Self(1);
    pub const CONTROL: Self = Self(2);
    pub const SHIFT: Self = Self(4);
    /// Windows, ou la touche de commande de macOS.
    pub const META: Self = Self(8);

    /// Modificateur des raccourcis d'edition : Ctrl, ou la touche de commande sous macOS.
    pub const COMMAND: Self = if cfg!(target_os = "macos") { Self::META } else { Self::CONTROL };

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => Self::CONTROL,
            "shift" => Self::SHIFT,
            "alt" => Self::ALT,
            "cmd" | "win" | "meta" | "super" | "⌘" => Self::META,
            _ => return None,
        })
    }
}

impl ops::BitOr for Modifiers {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl ops::Sub for Modifiers {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

/// Une touche et ses modificateurs (`KeyGesture`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Gesture {
    pub key: Key,
    pub modifiers: Modifiers,
}

impl Gesture {
    pub const fn new(key: Key, modifiers: Modifiers) -> Self {
        Self { key, modifiers }
    }

    /// Lit un geste : `Ctrl+Shift+S`, `F5`, `Ctrl++`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        // La touche « plus » s'ecrit comme le separateur.
        let (modifiers, key) = match text.strip_suffix('+') {
            Some(before) => (before.trim_end_matches('+'), "+"),
            None => text.rsplit_once('+').unwrap_or(("", text)),
        };
        let modifiers = modifiers
            .split('+')
            .filter(|part| !part.is_empty())
            .try_fold(Modifiers::NONE, |all, part| Some(all | Modifiers::from_name(part.trim())?))?;
        Some(Self::new(Key::from_name(key.trim())?, modifiers))
    }

    /// Vrai si une touche enfoncee fait ce geste. Le pave numerique y vaut le clavier.
    pub fn matches(self, key: Key, modifiers: Modifiers) -> bool {
        let main = |key| match key {
            Key::Add => Key::OemPlus,
            Key::Subtract => Key::OemMinus,
            Key::Decimal => Key::OemPeriod,
            key => key,
        };
        self.modifiers == modifiers && main(self.key) == main(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gestures_are_read_like_avalonia() {
        let read = |text| Gesture::parse(text).unwrap();
        assert_eq!(read("Ctrl+Shift+S"), Gesture::new(Key::S, Modifiers::CONTROL | Modifiers::SHIFT));
        assert_eq!(read("f5"), Gesture::new(Key::F5, Modifiers::NONE));
        assert_eq!(read("Ctrl++"), Gesture::new(Key::OemPlus, Modifiers::CONTROL));
        assert_eq!(read("Alt+Return"), Gesture::new(Key::Enter, Modifiers::ALT));
        assert!(Gesture::parse("Ctrl+Truc").is_none());
        assert!(read("Ctrl++").matches(Key::Add, Modifiers::CONTROL));
        assert!(!read("F5").matches(Key::F5, Modifiers::SHIFT));
    }
}
