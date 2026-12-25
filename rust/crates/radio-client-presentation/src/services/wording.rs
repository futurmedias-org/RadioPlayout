//! Vocabulaire de l'interface (regle T1, docs/ux/vocabulaire.md) : le nom francais, unique, de chaque nature que le code connait sous un nom anglais.

use radio_audio::AudioApi;
use radio_contracts::{ClockSlotKind, ItemKind};

use crate::{
    shortcuts::shortcut_catalog::display,
    view_models::{ItemType, PlayoutMode},
};

/// Nom d'une nature d'element.
pub fn type_name(item: ItemType) -> &'static str {
    match item {
        ItemType::Music => "Musique",
        ItemType::Jingle => "Jingle",
        ItemType::Ad => "Pub",
        ItemType::News => "Info",
        ItemType::Voicetrack => "Voice track",
        ItemType::Bed => "Tapis",
        ItemType::Hook => "Extraits à venir",
        ItemType::Stream => "Flux",
        ItemType::Command => "Commande",
    }
}

/// Le meme au pluriel, pour un filtre ou un compte.
pub fn type_plural(item: ItemType) -> &'static str {
    match item {
        ItemType::Music => "Musique",
        ItemType::Jingle => "Jingles",
        ItemType::Ad => "Pubs",
        ItemType::News => "Infos",
        ItemType::Voicetrack => "Voice tracks",
        ItemType::Bed => "Tapis",
        ItemType::Hook => "Extraits à venir",
        ItemType::Stream => "Flux",
        ItemType::Command => "Commandes",
    }
}

/// Code court de la pastille de type, toujours accompagne de la couleur de la nature.
pub fn type_code(item: ItemType) -> &'static str {
    match item {
        ItemType::Music => "MUS",
        ItemType::Jingle => "JIN",
        ItemType::Ad => "PUB",
        ItemType::News => "INFO",
        ItemType::Voicetrack => "VT",
        ItemType::Bed => "TAPIS",
        ItemType::Hook => "EXTR",
        ItemType::Stream => "FLUX",
        ItemType::Command => "CMD",
    }
}

/// Nature d'un element de la mediatheque.
pub fn kind_name(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Music => "Musique",
        ItemKind::Jingle => "Jingle",
        ItemKind::Id => "Identifiant",
        ItemKind::Sweeper => "Virgule sonore",
        ItemKind::Ad => "Pub",
        ItemKind::News => "Info",
        ItemKind::Voicetrack => "Voice track",
        ItemKind::Bed => "Tapis",
        ItemKind::Hook => "Extraits à venir",
        ItemKind::Stream => "Flux",
        ItemKind::Command => "Commande",
        _ => "Autre",
    }
}

pub fn kind_plural(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Music => "Musique",
        ItemKind::Jingle => "Jingles",
        ItemKind::Id => "Identifiants",
        ItemKind::Sweeper => "Virgules sonores",
        ItemKind::Ad => "Pubs",
        ItemKind::News => "Infos",
        ItemKind::Voicetrack => "Voice tracks",
        ItemKind::Bed => "Tapis",
        ItemKind::Hook => "Extraits à venir",
        ItemKind::Stream => "Flux",
        ItemKind::Command => "Commandes",
        _ => "Autres",
    }
}

/// Nom d'une nature de creneau d'horloge, sans collision.
pub fn slot_kind_name(kind: ClockSlotKind) -> &'static str {
    match kind {
        ClockSlotKind::Pick => "Titre tiré",
        ClockSlotKind::Item => "Élément fixe",
        ClockSlotKind::Template => "Bloc de séquence",
        ClockSlotKind::Marker => "Repère horaire",
        ClockSlotKind::Fill => "Remplissage",
        ClockSlotKind::AdBreak => "Spots (bloc pub)",
        ClockSlotKind::AutoHook => "Extraits à venir",
        ClockSlotKind::ListInsert => "Écran (liste séparée)",
        ClockSlotKind::VoiceTrack => "Voice track",
        ClockSlotKind::Condition => "Condition",
        ClockSlotKind::Unknown(_) => "Créneau",
    }
}

/// Libelle court du bouton « + … » d'ajout de creneau.
pub fn slot_kind_short(kind: ClockSlotKind) -> &'static str {
    match kind {
        ClockSlotKind::Pick => "Titre",
        ClockSlotKind::Item => "Fixe",
        ClockSlotKind::Template => "Séquence",
        ClockSlotKind::Marker => "Repère",
        ClockSlotKind::Fill => "Remplissage",
        ClockSlotKind::AdBreak => "Spots",
        ClockSlotKind::AutoHook => "Extraits",
        ClockSlotKind::ListInsert => "Écran",
        ClockSlotKind::VoiceTrack => "Voix",
        ClockSlotKind::Condition => "Condition",
        ClockSlotKind::Unknown(_) => "Créneau",
    }
}

/// Pilote audio.
pub fn audio_api_name(api: AudioApi) -> &'static str {
    match api {
        AudioApi::WasapiShared => "WASAPI partagé",
        AudioApi::WasapiExclusive => "WASAPI exclusif",
        AudioApi::Asio => "ASIO",
        AudioApi::CoreAudio => "Core Audio",
        AudioApi::Null => "Aucun (sortie logicielle)",
    }
}

/// Pilote audio depuis la valeur du fichier de reglages ; une valeur inconnue est rendue telle quelle.
pub fn audio_api_name_of(config_value: Option<&str>) -> String {
    const NAMES: [(&str, AudioApi); 5] = [
        ("Null", AudioApi::Null),
        ("WasapiShared", AudioApi::WasapiShared),
        ("WasapiExclusive", AudioApi::WasapiExclusive),
        ("Asio", AudioApi::Asio),
        ("CoreAudio", AudioApi::CoreAudio),
    ];
    let value = config_value.unwrap_or_default();
    let trimmed = value.trim();
    let by_name = NAMES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(trimmed))
        .map(|(_, api)| *api);
    let api = by_name.or_else(|| {
        trimmed
            .parse::<usize>()
            .ok()
            .map(|n| NAMES.get(n).map_or(AudioApi::Null, |(_, api)| *api))
    });
    api.map_or_else(|| value.to_owned(), |api| audio_api_name(api).to_owned())
}

/// Mode d'antenne, en capitales : c'est un etat.
pub fn mode_name(mode: PlayoutMode) -> &'static str {
    match mode {
        PlayoutMode::Auto => "AUTO",
        PlayoutMode::Assist => "ASSIST",
        PlayoutMode::Live => "LIVE",
    }
}

/// Un terme du code qui ne doit pas apparaitre a l'ecran, et ce qu'on ecrit a la place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannedTerm {
    pub term: String,
    pub use_instead: String,
}

/// Termes du code a ne jamais ecrire a l'ecran (section « À bannir » du vocabulaire).
pub fn banned_on_screen() -> Vec<BannedTerm> {
    let fixed = [
        ("Music", "Musique"),
        ("Bed", "Tapis"),
        ("BED", "TAPIS"),
        ("Hook", "Extrait"),
        ("HOOKS", "Extraits à venir"),
        ("Voicetrack", "Voice track"),
        ("Sweepers", "Virgules sonores"),
        ("Beds", "Tapis"),
        ("WasapiShared", "WASAPI partagé"),
        ("WasapiExclusive", "WASAPI exclusif"),
        ("CoreAudio", "Core Audio"),
        ("Space", "Espace"),
        ("OemComma", ","),
        ("client.json", "les réglages de ce poste"),
        ("contrat 1.5", "(rien : la version du poste suffit)"),
        ("contrat 1.6", "(rien : la version du poste suffit)"),
        ("contrat 1.7", "(rien : la version du poste suffit)"),
        ("overlay", "voix posée (« Voice track pendant… »)"),
        ("ducking", "baisse sous la voix"),
        ("GRAINE", "numéro de tirage (sous « Avancé »)"),
        ("graine", "numéro de tirage (sous « Avancé »)"),
        ("liste de log", "liste"),
        ("Skin", "Thème"),
        ("skin", "thème"),
        ("aircheck", "pige"),
        ("logger", "piges"),
        ("LOUDNESS", "Sonie"),
        ("loudness", "sonie"),
    ];
    let gestures = ["Ctrl+D1", "Ctrl+Return", "Return", "Delete", "Escape", "Ctrl+Up", "Ctrl+Down"];
    let fixed = fixed.into_iter().map(|(term, instead)| (term, instead.to_owned()));
    fixed
        .chain(gestures.into_iter().map(|gesture| (gesture, display(gesture))))
        .map(|(term, use_instead)| BannedTerm {
            term: term.to_owned(),
            use_instead,
        })
        .collect()
}

/// Termes interdits presents dans un texte d'ecran, en mot entier et casse comprise ; « ADR-0027 » et « v1 » aussi.
pub fn find_banned(text: &str) -> Vec<BannedTerm> {
    let mut found: Vec<BannedTerm> = banned_on_screen().into_iter().filter(|b| has_word(text, &b.term)).collect();
    let mut add = |term: &str, instead: &str| {
        found.push(BannedTerm {
            term: term.to_owned(),
            use_instead: instead.to_owned(),
        });
    };
    if words_at(text, "ADR").any(|(before, rest)| !before.is_some_and(is_word) && is_reference(rest)) {
        add("ADR-nnnn", "(rien : jamais de référence de document à l'écran)");
    }
    if words_at(text, "v").any(|(before, rest)| !before.is_some_and(is_word_or_dot) && is_version(rest)) {
        add("vN", "« modifiée par … le … »");
    }
    found
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric()
}

fn is_word_or_dot(c: char) -> bool {
    is_word(c) || c == '.'
}

/// Endroits ou `term` apparait : le caractere d'avant et le texte d'apres.
fn words_at<'a>(text: &'a str, term: &'a str) -> impl Iterator<Item = (Option<char>, &'a str)> {
    text.match_indices(term)
        .map(move |(at, _)| (text[..at].chars().next_back(), &text[at + term.len()..]))
}

fn has_word(text: &str, term: &str) -> bool {
    words_at(text, term).any(|(before, rest)| !before.is_some_and(is_word) && !rest.chars().next().is_some_and(is_word))
}

/// « -0027 » ou « 0027 ».
fn is_reference(rest: &str) -> bool {
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    digits == 4 && !rest[4..].chars().next().is_some_and(|c| is_word(c) || c == '_')
}

fn is_version(rest: &str) -> bool {
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && !rest[digits..].chars().next().is_some_and(is_word_or_dot)
}
