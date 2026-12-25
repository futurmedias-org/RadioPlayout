//! Du vocabulaire de `winit` a celui d'Avalonia : touches, texte, boutons, molette et curseurs. Rien ici ne touche au systeme.

use winit::{
    dpi::PhysicalPosition,
    event::{MouseButton, MouseScrollDelta},
    keyboard::{Key as Logical, KeyCode, KeyLocation, ModifiersState, NamedKey},
    window::{CursorIcon, ResizeDirection},
};

use crate::{
    input::{DragEffects, Key, Modifiers, PointerButton},
    value::{Point, Size},
};

/// Bord d'une fenetre sans cadre, par lequel on la tire.
const EDGE: f64 = 4.0;
/// Longueur d'un bord ou l'on tire un coin.
const CORNER: f64 = 12.0;
/// Une page de pixels d'un pave tactile vaut un cran de molette (`AvnView` d'Avalonia).
const PIXELS_PER_NOTCH: f64 = 50.0;

/// Touche d'Avalonia. Les touches nommees viennent de la disposition, les chiffres de leur place : sur un clavier francais, la touche `&` est `D1`, comme sous
/// Windows. `logical` est la touche sans ses modificateurs.
pub fn key(logical: &Logical, code: Option<KeyCode>, location: KeyLocation) -> Key {
    if location == KeyLocation::Numpad
        && let Some(key) = code.and_then(numpad).filter(|_| !matches!(logical, Logical::Named(_)))
    {
        return key;
    }
    match logical {
        Logical::Named(named) => named_key(*named, location).unwrap_or_default(),
        Logical::Character(text) => {
            let mut letters = text.chars();
            let letter = letters.next().filter(|_| letters.next().is_none());
            code.and_then(digit)
                .or_else(|| letter.and_then(letter_key))
                .or_else(|| code.and_then(physical))
                .unwrap_or_default()
        }
        _ => code.and_then(|code| digit(code).or_else(|| physical(code))).unwrap_or_default(),
    }
}

fn letter_key(letter: char) -> Option<Key> {
    let name = match letter {
        '+' | '=' => return Some(Key::OemPlus),
        '-' => return Some(Key::OemMinus),
        ',' => return Some(Key::OemComma),
        '.' => return Some(Key::OemPeriod),
        _ => letter.to_ascii_uppercase(),
    };
    name.is_ascii_uppercase().then(|| Key::from_name(&name.to_string())).flatten()
}

fn digit(code: KeyCode) -> Option<Key> {
    use KeyCode as C;
    Some(match code {
        C::Digit0 => Key::D0,
        C::Digit1 => Key::D1,
        C::Digit2 => Key::D2,
        C::Digit3 => Key::D3,
        C::Digit4 => Key::D4,
        C::Digit5 => Key::D5,
        C::Digit6 => Key::D6,
        C::Digit7 => Key::D7,
        C::Digit8 => Key::D8,
        C::Digit9 => Key::D9,
        _ => return None,
    })
}

fn numpad(code: KeyCode) -> Option<Key> {
    use KeyCode as C;
    Some(match code {
        C::Numpad0 => Key::NumPad0,
        C::Numpad1 => Key::NumPad1,
        C::Numpad2 => Key::NumPad2,
        C::Numpad3 => Key::NumPad3,
        C::Numpad4 => Key::NumPad4,
        C::Numpad5 => Key::NumPad5,
        C::Numpad6 => Key::NumPad6,
        C::Numpad7 => Key::NumPad7,
        C::Numpad8 => Key::NumPad8,
        C::Numpad9 => Key::NumPad9,
        C::NumpadAdd => Key::Add,
        C::NumpadSubtract => Key::Subtract,
        C::NumpadMultiply => Key::Multiply,
        C::NumpadDivide => Key::Divide,
        C::NumpadDecimal => Key::Decimal,
        C::NumpadComma => Key::Separator,
        _ => return None,
    })
}

/// Touche d'un clavier americain a cette place, quand la disposition n'en dit rien : un clavier grec ou russe, une touche de ponctuation.
fn physical(code: KeyCode) -> Option<Key> {
    use KeyCode as C;
    let name = format!("{code:?}");
    if let Some(letter) = name.strip_prefix("Key") {
        return Key::from_name(letter);
    }
    Some(match code {
        C::Equal => Key::OemPlus,
        C::Minus => Key::OemMinus,
        C::Comma => Key::OemComma,
        C::Period => Key::OemPeriod,
        C::Slash => Key::OemQuestion,
        C::Backquote => Key::OemTilde,
        C::BracketLeft => Key::OemOpenBrackets,
        C::BracketRight => Key::OemCloseBrackets,
        C::Backslash => Key::OemPipe,
        C::Semicolon => Key::OemSemicolon,
        C::Quote => Key::OemQuotes,
        C::IntlBackslash => Key::OemBackslash,
        C::Space => Key::Space,
        _ => return None,
    })
}

fn named_key(named: NamedKey, location: KeyLocation) -> Option<Key> {
    use NamedKey as N;
    let sided = |left, right| if location == KeyLocation::Right { right } else { left };
    Some(match named {
        N::Enter => Key::Enter,
        N::Escape => Key::Escape,
        N::Space => Key::Space,
        N::Tab => Key::Tab,
        N::Backspace => Key::Back,
        N::Delete => Key::Delete,
        N::Insert => Key::Insert,
        N::Home => Key::Home,
        N::End => Key::End,
        N::PageUp => Key::PageUp,
        N::PageDown => Key::PageDown,
        N::ArrowLeft => Key::Left,
        N::ArrowUp => Key::Up,
        N::ArrowRight => Key::Right,
        N::ArrowDown => Key::Down,
        N::Control => sided(Key::LeftCtrl, Key::RightCtrl),
        N::Shift => sided(Key::LeftShift, Key::RightShift),
        N::Alt => sided(Key::LeftAlt, Key::RightAlt),
        N::AltGraph => Key::RightAlt,
        N::Super | N::Meta => sided(Key::LWin, Key::RWin),
        N::ContextMenu => Key::Apps,
        N::CapsLock => Key::CapsLock,
        N::NumLock => Key::NumLock,
        N::ScrollLock => Key::Scroll,
        N::Pause => Key::Pause,
        N::PrintScreen => Key::PrintScreen,
        N::Help => Key::Help,
        N::Clear => Key::Clear,
        N::MediaPlayPause => Key::MediaPlayPause,
        N::MediaStop => Key::MediaStop,
        N::MediaTrackNext => Key::MediaNextTrack,
        N::MediaTrackPrevious => Key::MediaPreviousTrack,
        N::AudioVolumeMute => Key::VolumeMute,
        N::AudioVolumeDown => Key::VolumeDown,
        N::AudioVolumeUp => Key::VolumeUp,
        // Les touches de fonction ont le meme nom des deux cotes.
        other => return Key::from_name(&format!("{other:?}")).filter(|key| key.name().starts_with('F')),
    })
}

pub fn modifiers(state: ModifiersState) -> Modifiers {
    let pairs = [
        (ModifiersState::SHIFT, Modifiers::SHIFT),
        (ModifiersState::CONTROL, Modifiers::CONTROL),
        (ModifiersState::ALT, Modifiers::ALT),
        (ModifiersState::SUPER, Modifiers::META),
    ];
    (pairs.into_iter().filter(|(flag, _)| state.contains(*flag))).fold(Modifiers::NONE, |all, (_, modifier)| all | modifier)
}

/// Modificateurs pendant l'evenement d'une touche : une touche Ctrl enfoncee compte deja, quel que soit l'ordre ou le systeme l'annonce.
pub fn modifiers_during(key: Key, is_down: bool, held: Modifiers) -> Modifiers {
    let own = match key {
        Key::LeftCtrl | Key::RightCtrl => Modifiers::CONTROL,
        Key::LeftShift | Key::RightShift => Modifiers::SHIFT,
        Key::LeftAlt | Key::RightAlt => Modifiers::ALT,
        Key::LWin | Key::RWin => Modifiers::META,
        _ => return held,
    };
    if is_down { held | own } else { held - own }
}

/// Ce qu'une touche ecrit. Un raccourci n'ecrit rien ; sous macOS, Option sert aussi a ecrire.
pub fn text(text: Option<&str>, modifiers: Modifiers) -> Option<&str> {
    let silent = if cfg!(target_os = "macos") {
        Modifiers::CONTROL | Modifiers::META
    } else {
        Modifiers::CONTROL | Modifiers::META | Modifiers::ALT
    };
    text.filter(|text| !modifiers.intersects(silent) && !text.is_empty() && !text.chars().any(char::is_control))
}

pub fn button(button: MouseButton) -> Option<PointerButton> {
    Some(match button {
        MouseButton::Left => PointerButton::Left,
        MouseButton::Right => PointerButton::Right,
        MouseButton::Middle => PointerButton::Middle,
        MouseButton::Back => PointerButton::Back,
        MouseButton::Forward => PointerButton::Forward,
        MouseButton::Other(_) => return None,
    })
}

/// Crans de molette, positifs vers le haut et la gauche.
pub fn wheel(delta: MouseScrollDelta, scale: f64) -> Point {
    match delta {
        MouseScrollDelta::LineDelta(x, y) => Point::new(x.into(), y.into()),
        MouseScrollDelta::PixelDelta(pixels) => {
            let notches = |pixels: f64| pixels / scale / PIXELS_PER_NOTCH;
            Point::new(notches(pixels.x), notches(pixels.y))
        }
    }
}

pub fn point(position: PhysicalPosition<f64>, scale: f64) -> Point {
    Point::new(position.x / scale, position.y / scale)
}

/// Curseur du systeme pour un nom d'Avalonia (`StandardCursorType`). `None` : aucun curseur.
pub fn cursor(name: &str) -> Option<CursorIcon> {
    Some(match name {
        "None" => return None,
        "Ibeam" | "IBeam" => CursorIcon::Text,
        "Wait" => CursorIcon::Wait,
        "Cross" => CursorIcon::Crosshair,
        "UpArrow" => CursorIcon::NResize,
        "SizeWestEast" => CursorIcon::EwResize,
        "SizeNorthSouth" => CursorIcon::NsResize,
        "SizeAll" => CursorIcon::Move,
        "No" => CursorIcon::NotAllowed,
        "Hand" => CursorIcon::Pointer,
        "AppStarting" => CursorIcon::Progress,
        "Help" => CursorIcon::Help,
        "TopSide" | "BottomSide" => CursorIcon::NsResize,
        "LeftSide" | "RightSide" => CursorIcon::EwResize,
        "TopLeftCorner" | "BottomRightCorner" => CursorIcon::NwseResize,
        "TopRightCorner" | "BottomLeftCorner" => CursorIcon::NeswResize,
        "DragMove" => CursorIcon::Move,
        "DragCopy" => CursorIcon::Copy,
        "DragLink" => CursorIcon::Alias,
        _ => CursorIcon::Default,
    })
}

/// Curseur pendant un glisser (`DragSource`).
pub fn drag_cursor(effect: DragEffects) -> &'static str {
    match effect {
        _ if effect.contains(DragEffects::COPY) => "DragCopy",
        _ if effect.contains(DragEffects::MOVE) => "DragMove",
        _ if effect.contains(DragEffects::LINK) => "DragLink",
        _ => "No",
    }
}

/// Bord sous la souris, dans une fenetre qui n'a pas de cadre du systeme.
pub fn edge(position: Point, size: Size) -> Option<ResizeDirection> {
    use ResizeDirection as D;
    let near = |distance: f64, reach: f64| (0.0..reach).contains(&distance);
    let (right, bottom) = (size.width - position.x, size.height - position.y);
    let on_edge = near(position.x, EDGE) || near(position.y, EDGE) || near(right, EDGE) || near(bottom, EDGE);
    if !on_edge {
        return None;
    }
    let (west, east) = (near(position.x, CORNER), near(right, CORNER));
    let (north, south) = (near(position.y, CORNER), near(bottom, CORNER));
    Some(match (north, south, west, east) {
        (true, _, true, _) => D::NorthWest,
        (true, _, _, true) => D::NorthEast,
        (_, true, true, _) => D::SouthWest,
        (_, true, _, true) => D::SouthEast,
        (true, ..) => D::North,
        (_, true, ..) => D::South,
        (_, _, true, _) => D::West,
        _ => D::East,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str, code: KeyCode) -> Key {
        key(&Logical::Character(text.into()), Some(code), KeyLocation::Standard)
    }

    #[test]
    fn letters_follow_the_layout_and_digits_their_place() {
        // Clavier francais : la touche a la place du Q americain ecrit un A.
        assert_eq!(typed("a", KeyCode::KeyQ), Key::A);
        assert_eq!(typed("&", KeyCode::Digit1), Key::D1);
        assert_eq!(typed("à", KeyCode::Digit0), Key::D0);
        // Clavier russe : la place.
        assert_eq!(typed("ы", KeyCode::KeyS), Key::S);
        assert_eq!(typed(",", KeyCode::KeyM), Key::OemComma);
        assert_eq!(typed(";", KeyCode::Semicolon), Key::OemSemicolon);
    }

    #[test]
    fn named_and_numpad_keys_have_their_own_name() {
        let named = |named, location| key(&Logical::Named(named), None, location);
        assert_eq!(named(NamedKey::Enter, KeyLocation::Numpad), Key::Enter);
        assert_eq!(named(NamedKey::F12, KeyLocation::Standard), Key::F12);
        assert_eq!(named(NamedKey::Control, KeyLocation::Right), Key::RightCtrl);
        assert_eq!(named(NamedKey::Space, KeyLocation::Standard), Key::Space);
        assert_eq!(named(NamedKey::Fn, KeyLocation::Standard), Key::None);
        let five = key(&Logical::Character("5".into()), Some(KeyCode::Numpad5), KeyLocation::Numpad);
        assert_eq!(five, Key::NumPad5);
        // Sans verrouillage numerique, le 7 est « Debut ».
        assert_eq!(
            key(&Logical::Named(NamedKey::Home), Some(KeyCode::Numpad7), KeyLocation::Numpad),
            Key::Home
        );
    }

    #[test]
    fn a_modifier_counts_during_its_own_event() {
        assert_eq!(modifiers_during(Key::LeftCtrl, true, Modifiers::NONE), Modifiers::CONTROL);
        assert_eq!(modifiers_during(Key::LeftCtrl, false, Modifiers::CONTROL), Modifiers::NONE);
        assert_eq!(modifiers_during(Key::S, true, Modifiers::CONTROL), Modifiers::CONTROL);
        assert_eq!(
            modifiers(ModifiersState::SHIFT | ModifiersState::SUPER),
            Modifiers::SHIFT | Modifiers::META
        );
    }

    #[test]
    fn a_shortcut_writes_nothing() {
        assert_eq!(text(Some("é"), Modifiers::SHIFT), Some("é"));
        assert_eq!(text(Some("s"), Modifiers::CONTROL), None);
        assert_eq!(text(Some("\u{8}"), Modifiers::NONE), None);
        assert_eq!(text(None, Modifiers::NONE), None);
    }

    #[test]
    fn a_touchpad_scrolls_by_notches() {
        let pixels = MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -200.0));
        assert_eq!(wheel(pixels, 2.0), Point::new(0.0, -2.0));
        assert_eq!(wheel(MouseScrollDelta::LineDelta(0.0, 1.0), 2.0), Point::new(0.0, 1.0));
    }

    #[test]
    fn edges_and_corners_resize_the_window() {
        let size = Size::new(800.0, 600.0);
        let at = |x, y| edge(Point::new(x, y), size);
        assert_eq!(at(400.0, 300.0), None);
        assert_eq!(at(10.0, 10.0), None);
        assert_eq!(at(1.0, 300.0), Some(ResizeDirection::West));
        assert_eq!(at(799.0, 300.0), Some(ResizeDirection::East));
        assert_eq!(at(400.0, 0.0), Some(ResizeDirection::North));
        assert_eq!(at(8.0, 599.0), Some(ResizeDirection::SouthWest));
        assert_eq!(at(799.0, 5.0), Some(ResizeDirection::NorthEast));
    }

    #[test]
    fn cursors_have_an_avalonia_name() {
        assert_eq!(cursor("Hand"), Some(CursorIcon::Pointer));
        assert_eq!(cursor(""), Some(CursorIcon::Default));
        assert_eq!(cursor("None"), None);
        assert_eq!(cursor(drag_cursor(DragEffects::NONE)), Some(CursorIcon::NotAllowed));
    }
}
