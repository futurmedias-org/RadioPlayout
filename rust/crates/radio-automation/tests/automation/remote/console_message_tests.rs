//! Decodage des messages du RM2200D (capture du 2026-09-24) : mesureurs (paires 12 bits, echappements deja leves), touches (table des touches ON des 16 faders et son inverse), etat de
//! tranche (bits ON / a l'antenne), valeur de fader C8, type inconnu, phrases francaises.

use radio_automation::remote::*;
use radio_contracts::DateTime;

use super::{block, hex};

fn parse(text: &str) -> ConsoleMessage {
    ConsoleMessage::parse(&hex(text)).unwrap()
}

fn meters(text: &str) -> ConsoleMeters {
    match parse(text) {
        ConsoleMessage::Meters(m) => m,
        other => panic!("mesureurs attendus : {other:?}"),
    }
}

fn key(text: &str) -> ConsoleKey {
    match parse(text) {
        ConsoleMessage::Key(k) => k,
        other => panic!("touche attendue : {other:?}"),
    }
}

fn state(text: &str) -> ConsoleFaderState {
    match parse(text) {
        ConsoleMessage::FaderState(s) => s,
        other => panic!("etat de fader attendu : {other:?}"),
    }
}

fn is_unknown(text: &str) -> bool {
    matches!(parse(text), ConsoleMessage::Unknown { .. })
}

#[test]
fn meters_decode_three_left_right_pairs_of_twelve_bits_with_or_without_the_frame_prefix() {
    let prefixed = "FD 0E 50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6";
    let with_prefix = meters(prefixed);
    assert_eq!(with_prefix.pairs, [(0xBDD, 0xBDD), (0xBA6, 0xBA6), (0xBA6, 0xBA6)]);
    assert_eq!(parse(prefixed).describe(), "Mesureurs : BDD/BDD · BA6/BA6 · BA6/BA6");
    assert_eq!(meters(&prefixed[6..]), with_prefix, "charge utile seule");
    // Charges utiles deja desechappees par le lecteur (exemples reels) ; paires asymetriques : gauche = 12 bits hauts, droite = 12 bits bas.
    for (bytes, pair) in [
        ("D1 FD 1F", (0xD1F, 0xD1F)),
        ("CF FC FF", (0xCFF, 0xCFF)),
        ("CF 9C F9", (0xCF9, 0xCF9)),
        ("CF 8C F8", (0xCF8, 0xCF8)),
        ("CF 0C F0", (0xCF0, 0xCF0)),
        ("12 34 56", (0x123, 0x456)),
    ] {
        assert_eq!(
            meters(&format!("50 00 80 {bytes} 80 BA 6B A6 80 BA 6B A6")).pairs[0],
            pair,
            "{bytes}"
        );
    }
    assert_eq!(ConsoleMeters::percent(0xBA6), 0.0);
    assert_eq!(ConsoleMeters::percent(0xE00), 100.0);
    assert_eq!(ConsoleMeters::percent(0x100), 0.0, "borne basse");
    assert_eq!(ConsoleMeters::percent(0xFFF), 100.0, "borne haute");
    assert_close!(ConsoleMeters::percent((0xBA6 + 0xE00) / 2), 50.0, 0.5, "au milieu");
}

#[test]
fn key_messages_carry_a_16_bit_identifier_and_the_pressed_state() {
    let place = |k: &ConsoleKey| (k.fader(), k.key_offset(), k.is_on_key());
    let pressed = key("FD 04 47 00 0F 01");
    assert_eq!((pressed.id, pressed.pressed), (0x000F, true));
    assert_eq!(place(&pressed), (Some(2), Some(5), true));
    assert_eq!(parse("FD 04 47 00 0F 01").describe(), "Touche ON du fader 2 appuyée");
    assert!(!key("FD 04 47 00 0F 00").pressed);
    assert_eq!(parse("FD 04 47 00 0F 00").describe(), "Touche ON du fader 2 relâchée");
    assert_eq!(place(&key("47 00 0D 01")), (Some(2), Some(3), false));
    assert_eq!(parse("47 00 0D 01").describe(), "Touche 3 du fader 2 appuyée");
    assert_eq!(place(&key("47 01 23 01")), (None, None, false));
    assert_eq!(parse("47 01 23 01").describe(), "Touche 0x0123 appuyée");
}

#[test]
fn on_key_identifiers_follow_the_module_and_strip_formula_and_invert_back() {
    let expected = [
        0x0005, 0x000F, 0x0019, 0x0023, 0x012D, 0x0137, 0x0141, 0x014B, 0x0255, 0x025F, 0x0269, 0x0273, 0x037D, 0x0387, 0x0391, 0x039B,
    ];
    for (fader, id) in (1..).zip(expected) {
        assert_eq!(ConsoleKey::on_key_id(fader), Ok(id), "fader {fader}");
        for k in 0..10 {
            assert_eq!(
                ConsoleKey::strip_of(id - 5 + k),
                Some((fader, i32::from(k))),
                "touche {k} du fader {fader}"
            );
        }
    }
    assert_eq!(
        ConsoleKey::strip_of(0x0028),
        None,
        "apres la 4e tranche du module 1 (0x0000..0x0027)"
    );
    assert_eq!(ConsoleKey::strip_of(0x0123), None, "section centrale");
    assert_eq!(ConsoleKey::strip_of(0x0128), Some((5, 0)), "debut du module 2 (296 = 0x128)");
    assert_eq!(ConsoleKey::strip_of(0x03A0), None, "au-dela des 16 faders");
    assert!(ConsoleKey::on_key_id(0).is_err());
    assert!(ConsoleKey::on_key_id(17).is_err());
}

#[test]
fn fader_state_exposes_the_on_and_on_air_bits_and_describes_them() {
    let on_air = state("FD 06 C9 02 60 28 00 0C");
    assert_eq!((on_air.fader, on_air.state, on_air.flags), (2, 0x6028, 0x000C));
    assert_eq!(on_air.short_state_text(), "à l'antenne");
    assert_eq!(state("FD 06 C9 10 60 20 00 0F").flags, 0x000F);
    for (text, on, air, described) in [
        ("FD 06 C9 02 60 28 00 0C", true, true, "Fader 2 : à l'antenne (ON, ouvert)"),
        ("FD 06 C9 02 20 28 00 0C", true, false, "Fader 2 : ON, fermé"),
        ("FD 06 C9 02 00 28 00 0C", false, false, "Fader 2 : OFF"),
        ("FD 06 C9 10 60 20 00 0F", true, true, "Fader 16 : à l'antenne (ON, ouvert)"),
    ] {
        let s = state(text);
        assert_eq!((s.is_on(), s.is_on_air()), (on, air), "{text}");
        assert_eq!(parse(text).describe(), described);
    }
}

#[test]
fn fader_value_and_unknown_types_are_kept_informative() {
    let value = parse("FD 06 C8 02 03 44 00 12");
    let expected = ConsoleFaderValue {
        fader: 2,
        value: 0x344,
        extra: 0x12,
    };
    assert_eq!(value, ConsoleMessage::FaderValue(expected));
    assert_eq!(value.describe(), "Fader 2 : valeur 0x344 (message C8)");
    let unknown = parse("FD 03 7A 01 02");
    let expected = ConsoleMessage::Unknown {
        kind: 0x7A,
        payload: vec![0x7A, 0x01, 0x02],
    };
    assert_eq!(unknown, expected);
    assert_eq!(unknown.describe(), "Message 0x7A (3 octets) : 7A 01 02");
    assert!(is_unknown("50 00 80 BD"), "mesureurs tronques");
    assert!(is_unknown("47 00 0F"), "touche tronquee");
    assert!(is_unknown("C9 00 60 28 00 0C"), "fader 0 n'existe pas");
    assert_eq!(ConsoleMessage::parse(&[]), None);
    let old = block(2, 0x110E_0001, &[1, 1]);
    match ConsoleMessage::parse(&old).unwrap() {
        ConsoleMessage::Unknown { payload, .. } => assert_eq!(payload, old),
        other => panic!("un bloc de 16 de l'ancien decoupage n'est pas un message DHD : {other:?}"),
    }
    // Le prefixe FD LEN n'est reconnu que si LEN correspond : sinon la trame est lue telle quelle.
    let short = parse("FD 06 C9 02 60 28 00");
    assert!(is_unknown("FD 06 C9 02 60 28 00") && short.kind() == 0xFD);
    let frame = ConsoleFrame {
        utc: DateTime::utc_now(),
        bytes: hex("FD 04 47 00 05 01"),
        framing: ConsoleFraming::Dhd,
    };
    assert!(matches!(ConsoleMessage::parse_frame(&frame), Some(ConsoleMessage::Key(k)) if k.fader() == Some(1)));
}
