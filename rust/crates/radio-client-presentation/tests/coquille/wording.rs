//! Vocabulaire de l'interface : un nom francais par nature, sans doublon, sans mot du code. Les vues et les sources sont relues.

use std::{collections::HashSet, path::Path};

use radio_audio::AudioApi;
use radio_client_presentation::{services::wording, view_models::ItemType};
use radio_contracts::{ClockSlotKind, ItemKind};

use crate::sources;

#[track_caller]
fn unique<T>(values: &[T], name: impl Fn(T) -> &'static str)
where
    T: Copy,
{
    let names: HashSet<_> = values.iter().map(|value| name(*value)).collect();
    assert_eq!(names.len(), values.len(), "un nom par nature : {names:?}");
}

#[track_caller]
fn french(text: &str) {
    assert!(
        wording::find_banned(text).is_empty(),
        "« {text} » : {:?}",
        wording::find_banned(text)
    );
}

#[test]
fn every_item_type_has_a_french_name_a_plural_and_a_unique_code() {
    unique(ItemType::ALL, wording::type_name);
    unique(ItemType::ALL, wording::type_code);
    for item in ItemType::ALL.iter().copied() {
        let (name, plural, code) = (wording::type_name(item), wording::type_plural(item), wording::type_code(item));
        if item != ItemType::Jingle {
            assert_ne!(name, format!("{item:?}"), "un nom de code (« Jingle » est aussi le mot francais)");
        }
        assert!(
            (2..=5).contains(&code.chars().count()) && code.chars().all(|c| c.is_ascii_uppercase() || c == 'É'),
            "pastille courte en capitales : {code}"
        );
        assert!(!plural.trim().is_empty());
        french(&format!("{name} {plural} {code}"));
    }
    assert_eq!(wording::type_name(ItemType::Music), "Musique");
    assert_eq!(wording::type_name(ItemType::Bed), "Tapis");
    assert_eq!(wording::type_name(ItemType::Hook), "Extraits à venir");
    assert_eq!(wording::type_code(ItemType::Bed), "TAPIS");
}

#[test]
fn media_kinds_are_named_in_french() {
    unique(ItemKind::ALL, wording::kind_name);
    unique(ItemKind::ALL, wording::kind_plural);
    for kind in ItemKind::ALL.iter().copied() {
        french(&format!("{} {}", wording::kind_name(kind), wording::kind_plural(kind)));
    }
    assert_eq!(wording::kind_name(ItemKind::Music), "Musique", "jamais « Music » dans la fiche");
    assert_eq!(wording::kind_plural(ItemKind::Sweeper), "Virgules sonores");
}

#[test]
fn clock_slot_natures_do_not_collide() {
    unique(ClockSlotKind::ALL, wording::slot_kind_name);
    unique(ClockSlotKind::ALL, wording::slot_kind_short);
    assert_eq!(wording::slot_kind_name(ClockSlotKind::AdBreak), "Spots (bloc pub)");
    assert_eq!(wording::slot_kind_name(ClockSlotKind::ListInsert), "Écran (liste séparée)");
    assert_eq!(wording::slot_kind_name(ClockSlotKind::AutoHook), "Extraits à venir");
}

#[test]
fn audio_api_is_never_written_as_an_enum_value() {
    assert_eq!(wording::audio_api_name(AudioApi::WasapiShared), "WASAPI partagé");
    assert_eq!(wording::audio_api_name(AudioApi::WasapiExclusive), "WASAPI exclusif");
    assert_eq!(wording::audio_api_name(AudioApi::Asio), "ASIO");
    assert_eq!(wording::audio_api_name(AudioApi::CoreAudio), "Core Audio");
    assert_eq!(
        wording::audio_api_name_of(Some("wasapishared")),
        "WASAPI partagé",
        "valeur du fichier de reglages"
    );
    assert_eq!(wording::audio_api_name_of(Some("CoreAudio")), "Core Audio");
    assert_eq!(wording::audio_api_name_of(Some("Bidule")), "Bidule");
}

#[test]
fn banned_terms_are_found_as_whole_words() {
    for (text, term) in [
        ("Type : Music", "Music"),
        ("API WasapiShared", "WasapiShared"),
        ("Pilote : CoreAudio", "CoreAudio"),
        ("Ctrl+D1", "Ctrl+D1"),
        ("TIRAGE PAR PÉNALITÉS (ADR-0027)", "ADR-nnnn"),
        ("Enregistrer écrit le fichier client.json", "client.json"),
        ("Ce poste : version 0.2.12 · contrat 1.5", "contrat 1.5"),
        ("En-tête de l'heure v1", "vN"),
    ] {
        assert!(wording::find_banned(text).iter().any(|banned| banned.term == term), "{text}");
    }
}

#[test]
fn french_texts_are_not_flagged() {
    for text in [
        "Espace : jouer la suite",
        "Ctrl+Entrée · Suppr · Échap",
        "Musique · Tapis · Extraits à venir",
        "Ce poste : version 0.2.12",
        "Saisir un contrat publicitaire",
        "Pilote : Core Audio",
    ] {
        french(text);
    }
}

#[test]
fn every_banned_term_says_what_to_write_instead() {
    let banned = wording::banned_on_screen();
    assert!(banned.iter().all(|b| !b.term.is_empty() && !b.use_instead.is_empty()));
    let terms: HashSet<_> = banned.iter().map(|b| &b.term).collect();
    assert_eq!(terms.len(), banned.len());
}

// ---- relecture des vues et des sources

/// Attributs des vues dont la valeur s'affiche.
const SHOWN: [&str; 9] = [
    "Text",
    "Content",
    "Header",
    "Tip",
    "ToolTip.Tip",
    "Watermark",
    "PlaceholderText",
    "Title",
    "AutomationProperties.Name",
];

/// « {c:Key 'phrase (Ctrl+S)'} » rend sa phrase ; une autre extension n'est pas un texte.
fn shown(value: &str) -> &str {
    if !value.starts_with('{') || value.starts_with("{}") {
        return value.trim_start_matches("{}");
    }
    value
        .strip_prefix("{c:Key ")
        .map_or("", |key| key.trim_end_matches('}').trim_matches('\''))
}

#[test]
fn no_banned_term_is_written_in_the_views() {
    let (mut offenders, mut texts) = (Vec::new(), 0);
    for (file, source) in sources::files(&sources::desktop(), "axaml") {
        let document = roxmltree::Document::parse(&source).unwrap();
        for node in document.descendants() {
            let values = node
                .attributes()
                .filter(|a| SHOWN.contains(&a.name()))
                .map(|a| (a.value(), a.range().start));
            let text = node.text().filter(|_| node.is_text()).map(|text| (text, node.range().start));
            for (value, at) in values.chain(text) {
                texts += usize::from(!shown(value).trim().is_empty());
                offenders.extend(offence(&file, &source, at, shown(value)));
            }
        }
    }
    assert!(texts > 1000, "{texts} textes lus seulement");
    assert!(offenders.is_empty(), "{offenders:#?}");
}

fn offence(file: &Path, source: &str, at: usize, text: &str) -> Option<String> {
    let banned = wording::find_banned(text);
    (!banned.is_empty()).then(|| format!("{} « {text} » : {}", sources::place(file, source, at), banned[0].term))
}

/// Deux termes que le poste affiche encore, comme avant : infobulle du voyant TECHNIQUE, carton de la maquette.
const KEPT: [&str; 2] = ["Piges (logger d'antenne)", "Bed news"];

/// Une phrase, sans ses trous (« {name} ») : leur nom n'est pas a l'ecran.
fn without_holes(text: &str) -> String {
    let (mut clear, mut depth) = (String::with_capacity(text.len()), 0);
    for c in text.chars() {
        depth += i32::from(c == '{');
        if depth == 0 {
            clear.push(c);
        }
        depth -= i32::from(c == '}' && depth > 0);
    }
    clear
}

/// Une phrase, pas une cle ni un nom de code.
fn is_sentence(text: &str) -> bool {
    text.trim().contains(' ')
}

#[test]
fn no_banned_term_is_written_in_displayed_strings() {
    let (mut offenders, mut read) = (Vec::new(), [0; 2]);
    let (presentation, desktop, rust) = (sources::presentation(), sources::desktop(), sources::rust_sources());
    let csharp = [&presentation, &desktop].into_iter().flat_map(|dir| sources::files(dir, "cs"));
    let all = csharp
        .map(|file| (0, file))
        .chain(sources::files(&rust, "rs").into_iter().map(|file| (1, file)));
    for (language, (file, source)) in all {
        if file.file_stem().is_some_and(|name| name.eq_ignore_ascii_case("wording")) {
            continue;
        }
        let literals = if language == 0 {
            sources::csharp_literals(&source)
        } else {
            sources::rust_literals(&source)
        };
        for literal in literals.iter().filter(|literal| is_sentence(&literal.text)) {
            read[language] += 1;
            if !KEPT.iter().any(|kept| literal.text.starts_with(kept)) {
                offenders.extend(offence(&file, &source, literal.start, &without_holes(&literal.text)));
            }
        }
    }
    assert!(read[0] > 1000 && read[1] > 1000, "{read:?} phrases lues seulement");
    assert!(offenders.is_empty(), "{offenders:#?}");
}
