//! Fichier console.json : aller-retour, validation en francais, libelles, comparaison de liaison.

use radio_automation::remote::*;

use super::block;
use crate::common::assert_contains;

fn rule(id: &str, label: &str, trigger: ConsoleTriggerKind, action: ConsoleActionKind) -> ConsoleRule {
    ConsoleRule {
        id: id.to_owned(),
        label: label.to_owned(),
        trigger,
        action,
        ..Default::default()
    }
}

fn mapping(host: &str, rules: Vec<ConsoleRule>) -> ConsoleMapping {
    ConsoleMapping {
        file: ConsoleMappingFile {
            driver: ConsoleDriver::DhdRm2200d,
            host: host.to_owned(),
            rules,
            ..Default::default()
        },
        storage_path: None,
    }
}

/// Regles apprises par l'exemple (ancien mecanisme), decoupage en blocs de 16 garde tel quel par un fichier de version 2.
fn sample() -> ConsoleMapping {
    use ConsoleTriggerKind::Learned;
    let mut learned = ConsoleRule {
        release: ConsoleReleaseAction::Fade,
        channel: Some(1),
        ..rule("aaaa0001", "Fader 1 ouvert", Learned, ConsoleActionKind::DeckAPlay)
    };
    let signature = |state| ConsoleSignature::new(&block(2, 0x110E_0001, &[1, state]), None).unwrap();
    learned.set_on(Some(&signature(1)));
    learned.set_off(Some(&signature(0).ignoring(7)));
    let jingle = ConsoleRule {
        cart_index: 3,
        mode: ConsoleRuleMode::Pulse,
        ..rule("aaaa0002", "Jingle 3", Learned, ConsoleActionKind::Cartwall)
    };
    let microphone = ConsoleRule {
        server_key: Some("micro".to_owned()),
        is_enabled: false,
        on_hex: Some("0100110F000701000000000000000000".to_owned()),
        ..rule("aaaa0003", "Micro", Learned, ConsoleActionKind::ServerTrigger)
    };
    let mut m = mapping("192.168.1.50", vec![learned, jingle, microphone]);
    m.framing = ConsoleFraming::Blocks16;
    m.capture_enabled = true;
    m
}

/// Regles a declencheur type (protocole decode) : fader a l'antenne, voie ON, touche identifiee, touche encore a ecouter.
fn typed_sample() -> ConsoleMapping {
    use ConsoleTriggerKind::*;
    let on_air = ConsoleRule {
        channel: Some(1),
        ..rule("bbbb0001", "Fader 1 ouvert", FaderOnAir, ConsoleActionKind::DeckAPlay)
    };
    let on = ConsoleRule {
        release: ConsoleReleaseAction::Fade,
        channel: Some(2),
        ..rule("bbbb0002", "Fader 2 ON", FaderOn, ConsoleActionKind::DeckBPlay)
    };
    let key = ConsoleRule {
        key_id: Some(0x0123),
        ..rule("bbbb0003", "Touche centrale", Key, ConsoleActionKind::PlayNext)
    };
    let unheard = ConsoleRule {
        cart_index: 2,
        mode: ConsoleRuleMode::Pulse,
        ..rule("bbbb0004", "Touche à écouter", Key, ConsoleActionKind::Cartwall)
    };
    mapping("192.168.10.2", vec![on_air, on, key, unheard])
}

#[track_caller]
fn assert_json(json: &str, parts: &[&str]) {
    for part in parts {
        assert!(json.contains(part), "{part} attendu dans {json}");
    }
}

#[test]
fn typed_rules_round_trip_through_json_and_give_typed_triggers() {
    use ConsoleTriggerKind::*;
    let json = typed_sample().to_json();
    let parts = [
        "\"version\": 2",
        "\"framing\": \"Dhd\"",
        "\"trigger\": \"FaderOnAir\"",
        "\"trigger\": \"FaderOn\"",
        "\"keyId\": 291",
    ];
    assert_json(&json, &parts);
    let back = ConsoleMapping::parse(&json).unwrap();
    assert_eq!(back.version, 2);
    assert_eq!(back.framing, ConsoleFraming::Dhd, "le decoupage DHD est le defaut");
    assert_eq!(
        back.rules.iter().map(|r| r.trigger).collect::<Vec<_>>(),
        [FaderOnAir, FaderOn, Key, Key]
    );
    let why = "fader choisi, touche connue, touche pas encore ecoutee";
    assert_eq!([0, 2, 3].map(|i| back.rules[i].is_learned()), [true, true, false], "{why}");
    assert_eq!(back.rules[2].key_id, Some(0x0123));
    let triggers: Vec<_> = back.triggers().collect();
    assert_eq!(triggers.len(), 3, "la touche a ecouter n'a pas de declencheur");
    assert_eq!(triggers[0], ConsoleTrigger::for_fader("bbbb0001", 1, true, true));
    assert!(triggers[0].has_release(), "Deck A : PLAY en suivi");
    assert_eq!((triggers[1].kind, triggers[1].fader), (FaderOn, Some(2)));
    assert_eq!(triggers[2], ConsoleTrigger::for_key("bbbb0003", 0x0123, false));
    assert!(!triggers[2].has_release(), "PLAY NEXT n'a pas de relachement");
    let errors = back.validate();
    assert_eq!(errors.len(), 1);
    assert_contains(Some(&errors[0]), "Touche à écouter");
    assert_contains(Some(&errors[0]), "Écouter la touche");
    assert_eq!(back.to_json(), json);
    assert_eq!(
        ConsoleRule::default().trigger,
        FaderOnAir,
        "les nouvelles regles suivent le fader a l'antenne"
    );
}

#[test]
fn version_1_files_move_from_blocks16_to_dhd_and_keep_their_rules_as_learned_triggers() {
    let v1 = r#"
        {
          "version": 1,
          "driver": "DhdRm2200d",
          "host": "192.168.10.2",
          "port": 2200,
          "framing": "Blocks16",
          "captureEnabled": true,
          "rules": [
            { "id": "aaaa0001", "label": "Fader 1 ouvert", "isEnabled": true, "onHex": "02 00 11 0E 00 01 01 01 00 00 00 00 00 00 00 00", "offHex": "02 00 11 0E 00 01 01 00 00 00 00 00 00 00 00 00", "action": "DeckAPlay", "mode": "Tally", "release": "Stop", "cartIndex": 1, "channel": 1 },
            { "id": "aaaa0002", "label": "Règle 2", "isEnabled": true, "action": "DeckBPlay", "mode": "Tally", "release": "Stop", "cartIndex": 1 }
          ]
        }"#;
    let m = ConsoleMapping::parse(v1).unwrap();
    assert_eq!(m.version, 2);
    assert_eq!(m.framing, ConsoleFraming::Dhd, "les blocs de 16 etaient une hypothese fausse");
    assert!(m.capture_enabled);
    let why = "un fichier v1 ne connaissait que l'apprentissage par l'exemple";
    assert!(m.rules.iter().all(|r| r.trigger == ConsoleTriggerKind::Learned), "{why}");
    assert_eq!([m.rules[0].is_learned(), m.rules[1].is_learned()], [true, false]);
    assert_eq!(m.triggers().map(|t| t.kind).collect::<Vec<_>>(), [ConsoleTriggerKind::Learned]);
    assert!(m.validate().is_empty());

    let raw = ConsoleMapping::parse(&v1.replace("\"Blocks16\"", "\"Raw\"")).unwrap();
    assert_eq!(raw.framing, ConsoleFraming::Raw, "un flux brut choisi expres est garde");
    let v2 = ConsoleMapping::parse(&sample().to_json()).unwrap();
    assert_eq!(v2.framing, ConsoleFraming::Blocks16, "un fichier de version 2 garde son decoupage");
}

#[test]
fn typed_validation_and_trigger_texts_are_written_in_french() {
    use ConsoleTriggerKind::*;
    let any = ConsoleActionKind::default();
    let fader = |trigger, channel| ConsoleRule {
        channel,
        ..rule("b", "Fader 17", trigger, any)
    };
    let key = |key_id| ConsoleRule {
        key_id,
        ..rule("d", "Touche trop grande", Key, any)
    };
    let rules = vec![
        rule("a", "Sans fader", FaderOnAir, any),
        fader(FaderOn, Some(17)),
        rule("c", "Sans touche", Key, any),
        key(Some(0x10000)),
    ];
    let errors = mapping("192.168.10.2", rules).validate();
    assert_eq!(errors.len(), 4);
    assert_eq!(
        errors[0],
        "Console : « Sans fader » : le déclencheur « Fader à l'antenne (ouvert et ON) » demande un numéro de fader entre 1 et 16 (bouton Écouter)"
    );
    assert_contains(Some(&errors[1]), "« Touche ON du fader »");
    assert_contains(Some(&errors[1]), "entre 1 et 16");
    assert_eq!(
        errors[2],
        "Console : « Sans touche » : le déclencheur « Touche » demande l'identifiant de la touche (bouton Écouter la touche)"
    );
    assert_contains(Some(&errors[3]), "identifiant de touche entre 0x0000 et 0xFFFF");

    let text = |r: &ConsoleRule| console_labels::trigger_text(r);
    assert_eq!(text(&fader(FaderOnAir, Some(2))), "Fader 2 à l'antenne");
    assert_eq!(text(&fader(FaderOnAir, None)), "– fader à choisir");
    assert_eq!(text(&fader(FaderOn, Some(2))), "Fader 2 ON");
    assert_eq!(text(&fader(FaderOn, Some(0))), "– fader à choisir");
    assert_eq!(text(&key(Some(0x000F))), "Touche ON du fader 2");
    assert_eq!(text(&key(Some(0x0123))), "Touche 0x0123");
    assert_eq!(text(&key(None)), "– touche à écouter");
    let by_example = ConsoleRule {
        on_hex: Some("FD044701230100".to_owned()),
        ..key(None)
    };
    assert_eq!(text(&by_example), "✓ appris", "une touche apprise par l'exemple reste possible");
    let legacy: Vec<_> = sample().rules.iter().map(text).collect();
    assert_eq!(legacy, ["✓ appris (2 états)", "– à apprendre", "✓ appris"]);
    assert_eq!(
        [FaderOnAir, FaderOn, Key, Learned].map(console_labels::trigger),
        [
            "Fader à l'antenne (ouvert et ON)",
            "Touche ON du fader",
            "Touche (à écouter)",
            "Trame apprise (ancien)"
        ]
    );
    assert_eq!(console_labels::framing(ConsoleFraming::Dhd), "DHD (FD + longueur, recommandé)");
    assert_eq!(console_labels::framing(ConsoleFraming::Blocks16), "Blocs de 16 octets (ancien)");
    assert_eq!(console_labels::key_id(0x000F), "0x000F");
}

#[test]
fn json_round_trips_link_and_rules_with_readable_enums() {
    let m = sample();
    let json = m.to_json();
    let parts = [
        "\"driver\": \"DhdRm2200d\"",
        "\"action\": \"DeckAPlay\"",
        "\"release\": \"Fade\"",
        "\"onMaskHex\": null",
        "\"offMaskHex\": \"FFFFFFFFFFFFFF00FFFFFFFFFFFFFFFF\"",
        "\"trigger\": \"Learned\"",
    ];
    assert_json(&json, &parts);
    let back = ConsoleMapping::parse(&json).unwrap();
    assert_eq!(back.file, m.file);
    assert_eq!(back.rules[0].on_signature(), m.rules[0].on_signature());
    assert_eq!(back.rules[0].off_signature(), m.rules[0].off_signature());
    assert!(back.rules[0].on_signature().is_some());
    assert!(!back.rules[1].is_learned());
    assert!(!back.rules[2].is_enabled);
    assert!(back.is_configured());
    let keys: Vec<_> = back.triggers().map(|t| t.key).collect();
    assert_eq!(keys, ["aaaa0001"], "une seule regle est apprise et active");
    assert!(back.validate().is_empty());
    assert_eq!(back.clone().to_json(), json);
}

#[test]
fn validation_reports_each_problem_in_french() {
    use ConsoleTriggerKind::*;
    let cart = ConsoleRule {
        cart_index: 0,
        ..rule("x", "Case", FaderOnAir, ConsoleActionKind::Cartwall)
    };
    let server = ConsoleRule {
        server_key: Some(" ".to_owned()),
        ..rule("x", "Serveur", FaderOnAir, ConsoleActionKind::ServerTrigger)
    };
    let frame = ConsoleRule {
        on_hex: Some("0G".to_owned()),
        channel: Some(99),
        ..rule("y", "Trame", Learned, ConsoleActionKind::default())
    };
    let mut m = mapping("", vec![cart, server, frame]);
    m.port = 0;
    let errors = m.validate();
    for part in [
        "adresse IP de la console est obligatoire",
        "port entre 1 et 65535",
        "numéro de case du cartwall",
        "clé du déclencheur serveur",
        "en double",
        "trame d'activation illisible",
        "numéro de fader entre 1 et 64",
    ] {
        assert!(errors.iter().any(|e| e.contains(part)), "« {part} » attendu : {errors:?}");
    }
    let unreadable = mapping("pas une adresse !", Vec::new()).validate();
    assert_eq!(unreadable.len(), 1);
    assert_contains(Some(&unreadable[0]), "illisible");
    assert!(ConsoleMapping::default().validate().is_empty(), "sans pilote, rien n'est exige");
}

#[test]
fn load_of_a_missing_or_corrupt_file_gives_an_empty_mapping_and_save_round_trips() {
    let dir = std::env::temp_dir().join(format!("radio-console-mapping-{}", std::process::id()));
    let path = dir.join("console.json");
    let empty = ConsoleMapping::load(Some(&path));
    assert!(!empty.is_configured() && empty.rules.is_empty());
    assert_eq!(empty.storage_path.as_ref(), Some(&path));

    let mut m = sample();
    m.storage_path = Some(path.clone());
    m.save(None).unwrap();
    assert!(path.exists());
    assert_eq!(ConsoleMapping::load(Some(&path)).to_json(), m.to_json());

    std::fs::write(&path, "{ pas du json").unwrap();
    let why = "fichier corrompu : configuration vide, jamais d'erreur au lancement";
    assert!(!ConsoleMapping::load(Some(&path)).is_configured(), "{why}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn same_link_compares_driver_host_port_and_framing_only() {
    let a = sample();
    let mut b = a.clone();
    assert!(a.same_link_as(&b));
    b.rules.clear();
    b.capture_enabled = false;
    assert!(a.same_link_as(&b), "les regles et la capture ne touchent pas la liaison");
    b.host = " 192.168.1.50 ".to_owned();
    assert!(a.same_link_as(&b), "espaces ignores");
    b.port = 2201;
    assert!(!a.same_link_as(&b));
    b.port = 2200;
    b.framing = ConsoleFraming::Raw;
    assert!(!a.same_link_as(&b));
}

#[test]
fn labels_describe_rules_in_plain_french() {
    let m = sample();
    let texts: Vec<_> = m.rules.iter().map(console_labels::describe).collect();
    assert_eq!(
        texts,
        [
            "Deck A : PLAY (suivi, FADE à la fermeture)",
            "Cartwall : case 3 (impulsion)",
            "Déclencheur serveur « micro » (suivi)"
        ]
    );
    let of = |action, mode| {
        console_labels::describe(&ConsoleRule {
            action,
            mode,
            ..Default::default()
        })
    };
    assert_eq!(of(ConsoleActionKind::ModeLive, ConsoleRuleMode::Tally), "Mode LIVE");
    assert_eq!(of(ConsoleActionKind::DeckBPfl, ConsoleRuleMode::Pulse), "Deck B : PFL (impulsion)");
    assert_eq!(console_labels::driver(ConsoleDriver::None), "Aucune");
    assert_contains(Some(console_labels::framing(ConsoleFraming::Raw)), "brut");
    assert!(!ConsoleRule::uses_mode(ConsoleActionKind::PlayNext));
    assert!(ConsoleRule::uses_release(ConsoleActionKind::DeckBPlay));
    assert!(m.rules[0].to_trigger().unwrap().off.is_some());
    assert_eq!(m.rules[1].to_trigger(), None, "non apprise");
    assert_eq!(ConsoleRule::new_id().len(), 8);
}
