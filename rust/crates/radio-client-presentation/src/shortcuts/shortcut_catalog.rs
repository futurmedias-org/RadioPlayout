//! Catalogue des raccourcis du poste : clavier global de la coquille, palette de commandes, aide et Parametres › Raccourcis.
//!
//! - [`ALL`] : raccourcis remappables de l'antenne ; [`resolve`], [`conflicts`] et [`bind`] les appliquent. Les touches du cartoucheur restent fixes.
//! - [`display`] : un geste ecrit en francais (« Ctrl+Entrée ») ou, sous macOS, selon les conventions d'Apple (« ⌘↩ ») ; [`display_text`] recrit les gestes
//!   d'une phrase. Le format du fichier de reglages (« Ctrl+Return ») ne change pas.
//! - [`MEANINGS`] : une touche, un sens (regle T6) ; [`USES`] : l'inventaire par fenetre.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops::{BitOr, BitOrAssign},
    rc::Rc,
};

use indexmap::IndexMap;
use radio_contracts::text;
use radio_ui::{
    bindable, bindable_enum,
    model::{Command, ToValue},
    value::Value,
};

pub use super::tables::{ALL, FIXED_ANTENNA_GESTURES, MEANINGS, USES};
use crate::view_models::{MainViewModel, PlayoutMode};

/// Un raccourci remappable : cle stable du fichier de configuration, libelle, geste par defaut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortcutDefinition {
    pub key: &'static str,
    pub label: &'static str,
    pub default_gesture: &'static str,
}

bindable_enum! {
    /// Fenetre, ou partie de fenetre, ou une touche agit.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum ShortcutScope {
        Everywhere,
        Antenna,
        Log,
        Grid,
        Clocks,
        Generate,
        MediaLibrary,
        MediaDetail,
        CueEditor,
        MixEditor,
        VoiceTrack,
        VoiceOver,
        Airchecks,
        Settings,
        Dialog,
        Sequences,
        Rules,
        Campaigns,
        Programming,
        AircheckScreen,
        PosteSettings,
        Help,
        VoiceTracks,
    }
}

/// Ce que fait une touche dans une fenetre. `deviation` : pourquoi elle contredit son sens unique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyUse {
    pub gesture: &'static str,
    pub scope: ShortcutScope,
    pub action: &'static str,
    pub deviation: Option<&'static str>,
}

bindable!(record KeyUse { fn display, fn action_text });

impl KeyUse {
    pub fn display(&self) -> String {
        display(self.gesture)
    }

    /// L'action, ou les gestes cites suivent la plateforme.
    pub fn action_text(&self) -> String {
        display_text(self.action)
    }

    pub fn is_contradiction(&self) -> bool {
        self.deviation.is_some()
    }
}

/// Sens unique d'une touche dans tout le poste.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyMeaning {
    pub gesture: &'static str,
    pub meaning: &'static str,
}

impl KeyMeaning {
    pub fn display(&self) -> String {
        display(self.gesture)
    }

    pub fn meaning_text(&self) -> String {
        display_text(self.meaning)
    }
}

/// Conventions d'ecriture des gestes a l'ecran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShortcutPlatform {
    #[default]
    Windows,
    /// La touche Commande tient le role de Ctrl.
    MacOS,
}

/// Modificateurs d'un geste.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct KeyModifiers(u8);

impl KeyModifiers {
    pub const NONE: Self = Self(0);
    pub const CONTROL: Self = Self(1);
    pub const SHIFT: Self = Self(2);
    pub const ALT: Self = Self(4);
    pub const WINDOWS: Self = Self(8);

    pub const fn has(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

impl BitOr for KeyModifiers {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for KeyModifiers {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

/// Un geste lu. `key` est le nom canonique de la touche, celui d'Avalonia (« Space », « Return », « D1 », « F10 », « OemComma »).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyChord {
    pub key: String,
    pub modifiers: KeyModifiers,
}

impl KeyChord {
    pub fn new(key: impl Into<String>, modifiers: KeyModifiers) -> Self {
        Self {
            key: key.into(),
            modifiers,
        }
    }

    pub fn has(&self, modifiers: KeyModifiers) -> bool {
        self.modifiers.has(modifiers)
    }
}

/// Gestes effectifs par cle, dans l'ordre du catalogue.
pub type Gestures = IndexMap<String, String>;

/// Gestes par defaut, puis surcharges du fichier de configuration (cles inconnues ignorees).
pub fn resolve(overrides: Option<&IndexMap<String, String>>) -> Gestures {
    let mut map: Gestures = ALL.iter().map(|d| (d.key.to_owned(), d.default_gesture.to_owned())).collect();
    for (key, gesture) in overrides.into_iter().flatten() {
        let known = ALL.iter().find(|d| text::eq_ignore_case(d.key, key));
        if let Some(known) = known.filter(|_| !gesture.trim().is_empty()) {
            map.insert(known.key.to_owned(), gesture.trim().to_owned());
        }
    }
    map
}

/// Un geste applicable se lit et porte une touche ; une lettre ou un chiffre seul, ou avec Maj, serait de la saisie de texte.
pub fn is_valid_gesture(gesture: &str) -> bool {
    parse_applicable(gesture).is_some()
}

pub fn parse_applicable(gesture: &str) -> Option<KeyChord> {
    let chord = parse_keys(gesture)?;
    let key = chord.key.as_str();
    if is_modifier_key(key) {
        return None;
    }
    let is_free = function_key(key).is_some()
        || key.starts_with("NumPad")
        || matches!(key, "Multiply" | "Add" | "Separator" | "Subtract" | "Decimal" | "Divide");
    let is_held = [KeyModifiers::CONTROL, KeyModifiers::ALT, KeyModifiers::WINDOWS]
        .into_iter()
        .any(|m| chord.has(m));
    (is_free || is_held || !is_letter_or_digit(key)).then_some(chord)
}

/// Gestes en double : la premiere commande l'emporte, les autres sont listees.
pub fn conflicts(gestures: &Gestures) -> Vec<String> {
    let mut seen: HashMap<String, &str> = HashMap::new();
    let mut conflicts = Vec::new();
    for def in ALL {
        let Some(gesture) = gestures.get(def.key) else { continue };
        let norm = text::upper(&canonical(gesture).unwrap_or_else(|| gesture.trim().to_owned()));
        if let Some(other) = seen.get(&norm) {
            conflicts.push(format!("{} et {other} partagent {}", def.label, display(gesture)));
        } else {
            seen.insert(norm, def.label);
        }
    }
    conflicts
}

/// Commande et parametre d'une cle du catalogue. Les touches de transport passent par les commandes de touche : en AUTO elles ecrivent la phrase du verrou.
pub fn bind(vm: &MainViewModel, key: &str) -> Option<(Command, Value)> {
    let command = match key {
        "PlayNext" => &vm.play_next_key_command,
        "Fade" => &vm.fade_key_command,
        "Stop" => &vm.stop_key_command,
        "ModeAuto" => return Some((vm.set_mode_command.clone(), PlayoutMode::Auto.to_value())),
        "ModeAssist" => return Some((vm.set_mode_command.clone(), PlayoutMode::Assist.to_value())),
        "ModeLive" => return Some((vm.set_mode_command.clone(), PlayoutMode::Live.to_value())),
        "Microphone" => &vm.toggle_mic_key_command,
        "PlaySelectedNext" => &vm.play_selected_next_command,
        "PlaySelectedNow" => &vm.play_selected_now_key_command,
        "Pfl" => &vm.pfl_selected_command,
        "Recycle" => &vm.recycle_selected_command,
        "Remove" => &vm.remove_selected_command,
        "AddItem" => &vm.open_add_item_command,
        "MoveUp" => &vm.move_selected_up_command,
        "MoveDown" => &vm.move_selected_down_command,
        "CueEditor" => &vm.open_cue_editor_command,
        "LogEditor" => &vm.open_log_editor_command,
        "VoiceTrack" => &vm.open_voice_track_command,
        "MixEditor" => &vm.open_mix_editor_command,
        "MediaBrowser" => &vm.open_media_browser_command,
        "Airchecks" => &vm.open_airchecks_command,
        "Settings" => &vm.open_settings_command,
        "Cartwall" => &vm.open_cartwall_command,
        "CycleSkin" => &vm.cycle_skin_command,
        _ => return None,
    };
    Some((command.clone(), Value::Null))
}

type OemCharResolver = Rc<dyn Fn(&str) -> Option<String>>;

thread_local! {
    static PLATFORM: Cell<ShortcutPlatform> = Cell::default();
    static OEM_CHAR: RefCell<Option<OemCharResolver>> = RefCell::default();
}

/// Conventions d'ecriture, posees par le poste au lancement sur le fil de l'interface.
pub fn set_platform(platform: ShortcutPlatform) {
    PLATFORM.set(platform);
}

pub fn is_macos() -> bool {
    PLATFORM.get() == ShortcutPlatform::MacOS
}

/// Caractere d'une touche de ponctuation dans la disposition du clavier du poste (AZERTY : « $ », « ù »). Sans lui, le nom de la touche sans « Oem ».
pub fn set_oem_char_resolver(resolve: Option<OemCharResolver>) {
    OEM_CHAR.replace(resolve);
}

/// Nom du modificateur de commande : « Ctrl », ou « ⌘ » sous macOS.
pub fn command_key_name() -> String {
    modifier_name(KeyModifiers::CONTROL)
}

/// Nom d'un modificateur seul, pour une phrase comme « Maj ×10, Ctrl ÷10 ».
pub fn modifier_name(modifier: KeyModifiers) -> String {
    display_chord("None", modifier)
}

/// Geste ecrit pour l'ecran. Un texte illisible est rendu tel quel.
pub fn display(gesture: &str) -> String {
    parse_keys(gesture).map_or_else(|| gesture.to_owned(), |chord| display_chord(&chord.key, chord.modifiers))
}

/// « Ctrl+Maj+Alt+Windows+touche », ou les symboles d'Apple sans « + ». Sans touche (« None ») : les modificateurs seuls.
pub fn display_chord(key: &str, modifiers: KeyModifiers) -> String {
    let has_key = !key.is_empty() && key != "None";
    let names: [(KeyModifiers, &str); 4] = if is_macos() {
        [
            (KeyModifiers::WINDOWS, "⌃"),
            (KeyModifiers::ALT, "⌥"),
            (KeyModifiers::SHIFT, "⇧"),
            (KeyModifiers::CONTROL, "⌘"),
        ]
    } else {
        [
            (KeyModifiers::CONTROL, "Ctrl"),
            (KeyModifiers::SHIFT, "Maj"),
            (KeyModifiers::ALT, "Alt"),
            (KeyModifiers::WINDOWS, "Windows"),
        ]
    };
    let mut parts: Vec<String> = names
        .iter()
        .filter(|(m, _)| modifiers.has(*m))
        .map(|(_, name)| (*name).to_owned())
        .collect();
    if has_key {
        parts.push(key_name(key));
    }
    parts.join(if is_macos() { "" } else { "+" })
}

/// Une phrase dont les gestes sont recrits pour l'ecran : « Jour précédent (Alt+←) » devient « Jour précédent (⌥←) » sous macOS. Rendue telle quelle ailleurs.
pub fn display_text(phrase: &str) -> String {
    if !is_macos() {
        return phrase.to_owned();
    }
    let mut result = String::with_capacity(phrase.len());
    let mut rest = phrase;
    let mut before: Option<char> = None;
    while let Some(c) = rest.chars().next() {
        let found = if before.is_some_and(is_word) { None } else { gesture_at(rest) };
        let taken = if let Some((length, written)) = found {
            result.push_str(&written);
            length
        } else {
            result.push(c);
            c.len_utf8()
        };
        before = rest[..taken].chars().next_back();
        rest = &rest[taken..];
    }
    result
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

/// Geste au debut d'une phrase : sa longueur, et comment l'ecrire.
fn gesture_at(phrase: &str) -> Option<(usize, String)> {
    const MODIFIERS: [&str; 7] = ["Ctrl+", "Control+", "Maj+", "Shift+", "Alt+", "Windows+", "Win+"];
    let mut ends = vec![0];
    while let Some(m) = MODIFIERS.iter().find(|m| phrase[ends[ends.len() - 1]..].starts_with(**m)) {
        ends.push(ends[ends.len() - 1] + m.len());
    }
    for end in ends.into_iter().skip(1).rev() {
        let (held, rest) = phrase.split_at(end);
        if let Some(key) = key_in_text(rest) {
            let length = end + key.len();
            if let Some(chord) = parse_keys(&phrase[..length]) {
                return Some((length, display_chord(&chord.key, chord.modifiers)));
            }
            // Un geste de souris (« clic », « molette »), ou « … » a la place de la touche.
            let symbols = parse_keys(&format!("{held}A")).map(|chord| display_chord("None", chord.modifiers));
            let written = symbols.map_or_else(
                || phrase[..length].to_owned(),
                |symbols| if key.is_empty() { symbols } else { format!("{symbols}-{key}") },
            );
            return Some((length, written));
        }
    }
    // Un pas : « Maj ×10 ».
    for (name, modifier) in [
        ("Ctrl", KeyModifiers::CONTROL),
        ("Maj", KeyModifiers::SHIFT),
        ("Alt", KeyModifiers::ALT),
    ] {
        if phrase
            .strip_prefix(name)
            .is_some_and(|rest| rest.starts_with(" ×") || rest.starts_with(" ÷"))
        {
            return Some((name.len(), modifier_name(modifier)));
        }
    }
    let bare = ["Entrée", "Échap", "Suppr", "Retour arrière"].into_iter().find(|key| {
        let rest = phrase.strip_prefix(key);
        rest.is_some_and(|rest| !rest.chars().next().is_some_and(is_word))
    })?;
    Some((bare.len(), key_name(&key_from_token(bare)?)))
}

/// Touche, ou mot, apres des modificateurs ; vide devant « … ».
fn key_in_text(rest: &str) -> Option<&str> {
    if let Some(name) = ["Retour arrière", "Page préc.", "Page suiv."]
        .into_iter()
        .find(|name| rest.starts_with(name))
    {
        return Some(&rest[..name.len()]);
    }
    if let Some(pad) = rest.strip_prefix("Pavé ")
        && pad.starts_with(|c: char| c.is_ascii_digit())
    {
        return Some(&rest[..="Pavé ".len()]);
    }
    let word = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
    if word > 0 {
        return Some(&rest[..word]);
    }
    let sign = rest.chars().next().filter(|c| "←→↑↓,.=+-−".contains(*c));
    match sign {
        Some(sign) => Some(&rest[..sign.len_utf8()]),
        None => rest.starts_with('…').then_some(""),
    }
}

/// Nom d'une touche comme sur un clavier francais, ou son symbole sous macOS.
pub fn key_name(key: &str) -> String {
    let symbol = match key {
        "Return" | "Enter" => "↩",
        "Back" => "⌫",
        "Delete" => "⌦",
        "Escape" => "⎋",
        "Tab" => "⇥",
        "Home" => "↖",
        "End" => "↘",
        "PageUp" | "Prior" => "⇞",
        "PageDown" | "Next" => "⇟",
        "CapsLock" | "Capital" => "⇪",
        "LeftCtrl" | "RightCtrl" => "⌃",
        "LeftShift" | "RightShift" => "⇧",
        "LeftAlt" | "RightAlt" => "⌥",
        "LWin" | "RWin" => "⌘",
        _ => "",
    };
    if is_macos() && !symbol.is_empty() {
        return symbol.to_owned();
    }
    let name = match key {
        "Return" | "Enter" => "Entrée",
        "Space" => "Espace",
        "Escape" => "Échap",
        "Delete" => "Suppr",
        "Insert" => "Inser",
        "Back" => "Retour arrière",
        "Home" => "Origine",
        "End" => "Fin",
        "PageUp" | "Prior" => "Page préc.",
        "PageDown" | "Next" => "Page suiv.",
        "Up" => "↑",
        "Down" => "↓",
        "Left" => "←",
        "Right" => "→",
        "Add" => "+",
        "Subtract" => "−",
        "Multiply" => "×",
        "Divide" => "÷",
        "Decimal" => "Pavé ,",
        "OemComma" => ",",
        "OemPeriod" => ".",
        "OemMinus" => "-",
        "OemPlus" => "=",
        "Snapshot" | "PrintScreen" => "Impr. écran",
        "CapsLock" | "Capital" => "Verr. maj",
        "Apps" => "Menu",
        "LeftCtrl" | "RightCtrl" => "Ctrl",
        "LeftShift" | "RightShift" => "Maj",
        "LeftAlt" | "RightAlt" => "Alt",
        "LWin" | "RWin" => "Windows",
        _ => return other_key_name(key),
    };
    name.to_owned()
}

fn other_key_name(key: &str) -> String {
    if let Some(digit) = digit_of(key, "D") {
        return digit.to_string();
    }
    if let Some(digit) = digit_of(key, "NumPad") {
        return format!("Pavé {digit}");
    }
    match key.strip_prefix("Oem") {
        Some(name) => {
            let resolve = OEM_CHAR.with_borrow(Clone::clone);
            resolve.and_then(|resolve| resolve(key)).unwrap_or_else(|| name.to_owned())
        }
        None => key.to_owned(),
    }
}

/// Chiffre d'une touche « D1 » ou « NumPad1 ».
fn digit_of(key: &str, prefix: &str) -> Option<char> {
    let mut rest = key.strip_prefix(prefix)?.chars();
    rest.next().filter(char::is_ascii_digit).filter(|_| rest.next().is_none())
}

/// Lit un geste ecrit : format du fichier de reglages, noms francais, touche seule. Accepte aussi ceux qu'un raccourci refuse (« P », « Shift+Left »).
pub fn parse_keys(gesture: &str) -> Option<KeyChord> {
    let g = gesture.trim();
    if g.is_empty() {
        return None;
    }
    let (held, key) = if g == "+" {
        ("", "+")
    } else if let Some(held) = g.strip_suffix("++") {
        (held, "+")
    } else {
        if g.split('+').any(|token| token.trim().is_empty()) {
            return None;
        }
        g.rsplit_once('+').map_or(("", g), |(held, key)| (held, key.trim()))
    };
    let mut modifiers = KeyModifiers::NONE;
    for token in held.split('+').filter(|token| !token.is_empty()) {
        modifiers |= match token.trim().to_lowercase().as_str() {
            "ctrl" | "control" | "ctl" => KeyModifiers::CONTROL,
            "shift" | "maj" => KeyModifiers::SHIFT,
            "alt" => KeyModifiers::ALT,
            "win" | "windows" | "meta" => KeyModifiers::WINDOWS,
            _ => return None,
        };
    }
    key_from_token(key).map(|key| KeyChord { key, modifiers })
}

/// Touches reconnues par leur nom, en plus des lettres, chiffres, F1 a F24 et pave.
const NAMED_KEYS: &[&str] = &[
    "Back",
    "Tab",
    "Clear",
    "Return",
    "Pause",
    "Capital",
    "CapsLock",
    "Escape",
    "Space",
    "Prior",
    "PageUp",
    "Next",
    "PageDown",
    "End",
    "Home",
    "Left",
    "Up",
    "Right",
    "Down",
    "Select",
    "Print",
    "Execute",
    "Snapshot",
    "PrintScreen",
    "Insert",
    "Delete",
    "Help",
    "LWin",
    "RWin",
    "Apps",
    "Sleep",
    "Multiply",
    "Add",
    "Separator",
    "Subtract",
    "Decimal",
    "Divide",
    "NumLock",
    "Scroll",
    "LeftShift",
    "RightShift",
    "LeftCtrl",
    "RightCtrl",
    "LeftAlt",
    "RightAlt",
    "OemSemicolon",
    "Oem1",
    "OemPlus",
    "OemComma",
    "OemMinus",
    "OemPeriod",
    "OemQuestion",
    "Oem2",
    "OemTilde",
    "Oem3",
    "OemOpenBrackets",
    "Oem4",
    "OemPipe",
    "Oem5",
    "OemCloseBrackets",
    "Oem6",
    "OemQuotes",
    "Oem7",
    "Oem8",
    "OemBackslash",
    "Oem102",
    "VolumeMute",
    "VolumeDown",
    "VolumeUp",
    "MediaNextTrack",
    "MediaPreviousTrack",
    "MediaStop",
    "MediaPlayPause",
];

fn key_from_token(token: &str) -> Option<String> {
    let mut chars = token.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_digit() {
            return Some(format!("D{c}"));
        }
        if c.is_ascii_alphabetic() {
            return Some(c.to_ascii_uppercase().to_string());
        }
    }
    let alias = match token.to_lowercase().as_str() {
        "entrée" | "entree" | "enter" => "Return",
        "espace" => "Space",
        "échap" | "echap" | "esc" => "Escape",
        "suppr" | "del" => "Delete",
        "inser" | "ins" => "Insert",
        "retour arrière" | "backspace" => "Back",
        "origine" => "Home",
        "fin" => "End",
        "↑" => "Up",
        "↓" => "Down",
        "←" => "Left",
        "→" => "Right",
        "+" => "Add",
        "-" | "−" => "Subtract",
        "," => "OemComma",
        "." => "OemPeriod",
        _ => "",
    };
    if !alias.is_empty() {
        return Some(alias.to_owned());
    }
    let upper = token.to_ascii_uppercase();
    if digit_of(&upper, "D").is_some() {
        return Some(upper);
    }
    if let Some(number) = function_key(&upper) {
        return Some(format!("F{number}"));
    }
    if let Some(digit) = digit_of(&upper, "NUMPAD") {
        return Some(format!("NumPad{digit}"));
    }
    let name = NAMED_KEYS.iter().find(|name| name.eq_ignore_ascii_case(token))?;
    let canonical = match *name {
        "Prior" => "PageUp",
        "Next" => "PageDown",
        "Capital" => "CapsLock",
        "PrintScreen" => "Snapshot",
        name => name,
    };
    Some(canonical.to_owned())
}

fn is_modifier_key(key: &str) -> bool {
    matches!(
        key,
        "LeftCtrl" | "RightCtrl" | "LeftShift" | "RightShift" | "LeftAlt" | "RightAlt" | "LWin" | "RWin"
    )
}

fn function_key(key: &str) -> Option<u8> {
    key.strip_prefix('F')?.parse().ok().filter(|n| (1..=24).contains(n))
}

fn is_letter_or_digit(key: &str) -> bool {
    digit_of(key, "D").is_some() || (key.len() == 1 && key.as_bytes()[0].is_ascii_uppercase())
}

/// Forme canonique d'un geste, pour comparer (« Ctrl+Shift+G », « Space », « D1 »).
pub fn canonical(gesture: &str) -> Option<String> {
    let chord = parse_keys(gesture)?;
    let names = [
        (KeyModifiers::CONTROL, "Ctrl+"),
        (KeyModifiers::SHIFT, "Shift+"),
        (KeyModifiers::ALT, "Alt+"),
        (KeyModifiers::WINDOWS, "Windows+"),
    ];
    let held: String = names.iter().filter(|(m, _)| chord.has(*m)).map(|(_, name)| *name).collect();
    Some(held + &chord.key)
}

/// Deux gestes designent la meme combinaison (« Ctrl+Return » et « ctrl+entrée »).
pub fn same_gesture(a: &str, b: &str) -> bool {
    canonical(a).is_some_and(|a| Some(a) == canonical(b))
}

/// Nom d'une fenetre dans l'aide et les Parametres.
pub fn scope_name(scope: ShortcutScope) -> &'static str {
    match scope {
        ShortcutScope::Everywhere => "Partout",
        ShortcutScope::Antenna => "Antenne",
        ShortcutScope::Log => "Programmation · LOG",
        ShortcutScope::Grid => "Programmation · GRILLE",
        ShortcutScope::Clocks => "Programmation · HORLOGES",
        ShortcutScope::Generate => "Régénérer",
        ShortcutScope::Sequences => "Programmation · SÉQUENCES",
        ShortcutScope::Rules => "Programmation · RÈGLES",
        ShortcutScope::Campaigns => "Programmation · CAMPAGNES",
        ShortcutScope::VoiceTracks => "Programmation · VOICE TRACK",
        ShortcutScope::Programming => "Programmation (tous les onglets)",
        ShortcutScope::MediaLibrary => "Médiathèque",
        ShortcutScope::MediaDetail => "Fiche élément",
        ShortcutScope::CueEditor => "Éditeur de cue",
        ShortcutScope::MixEditor => "Éditeur de mix",
        ShortcutScope::VoiceTrack => "Voice track",
        ShortcutScope::VoiceOver => "Voice track pendant un élément",
        ShortcutScope::Airchecks => "Piges",
        ShortcutScope::Settings => "Paramètres",
        ShortcutScope::Dialog => "Dialogues",
        ShortcutScope::AircheckScreen => "Piges (nouveau poste)",
        ShortcutScope::PosteSettings => "Paramètres du poste (nouveau poste)",
        ShortcutScope::Help => "Aide (nouveau poste)",
    }
}

/// Sens unique d'un geste, ou `None` si la table ne le fixe pas.
pub fn meaning_of(gesture: &str) -> Option<&'static KeyMeaning> {
    MEANINGS.iter().find(|m| same_gesture(m.gesture, gesture))
}

/// Touches d'une fenetre, dans l'ordre de l'inventaire.
pub fn uses_in(scope: ShortcutScope) -> Vec<&'static KeyUse> {
    USES.iter().filter(|u| u.scope == scope).collect()
}

/// Les memes, pour une vue.
pub fn keys_in(scope: ShortcutScope) -> Vec<Rc<KeyUse>> {
    uses_in(scope).into_iter().copied().map(Rc::new).collect()
}

/// Touches qui contredisent leur sens unique.
pub fn contradictions() -> Vec<&'static KeyUse> {
    USES.iter().filter(|u| u.is_contradiction()).collect()
}
