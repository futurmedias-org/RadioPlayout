//! Marqueur « aucun » (contrat 1.37, complement ADR-0009 du 2026-12-01) : fin d'intro, debut d'outro et enchainement supprimes pour de bon,
//! lus par les memes regles au serveur, au poste et dans la demonstration ; compatibles avec un poste ou un serveur plus ancien.
//!
//! `Without_segue_the_engine_plays_to_the_cue_out_with_no_overlap` teste le moteur (`AirTime`, `MixTransition`) : il se porte avec `Radio.Automation`.

use radio_contracts::json;
use radio_contracts::*;

fn auto() -> CuePointsDto {
    CuePointsDto {
        cue_in_ms: 1000,
        cue_out_ms: Some(180_000),
        intro_end_ms: Some(8000),
        outro_start_ms: Some(170_000),
        segue_ms: Some(175_000),
        fade_in_ms: Some(200),
        gain_db: -2.0,
        ..Default::default()
    }
}

fn flags(none: bool) -> ManualCuesDto {
    ManualCuesDto {
        no_intro: Some(none),
        no_outro: Some(none),
        no_segue: Some(none),
        ..ManualCuesDto::empty()
    }
}

#[test]
fn none_hides_the_automatic_marker_and_a_manual_value_wins() {
    assert_eq!(cue_none_rules::FIRST_CONTRACT_MINOR, 37);
    const { assert!(contract_version::MINOR >= cue_none_rules::FIRST_CONTRACT_MINOR) };

    let none = cue_rules::effective(&auto(), &flags(true), 181_000);
    assert_eq!((none.intro_end_ms, none.outro_start_ms, none.segue_ms), (None, None, None));
    assert_eq!(
        (none.cue_in_ms, none.cue_out_ms),
        (1000, Some(180_000)),
        "le debut et la fin n'ont jamais « aucun »"
    );
    assert!(
        cue_rules::validate(&none, 181_000).is_empty(),
        "un titre sans intro, outro ni enchainement est coherent"
    );

    let automatic = cue_rules::effective(&auto(), &flags(false), 181_000);
    assert_eq!(automatic.outro_start_ms, Some(170_000), "faux : valeur automatique");
    assert_eq!(automatic.segue_ms, Some(175_000));
    assert_eq!(
        cue_rules::effective(&auto(), &ManualCuesDto::empty(), 181_000),
        automatic,
        "null (poste ou serveur plus ancien) : automatique, comme avant"
    );

    let manual = ManualCuesDto {
        outro_start_ms: Some(160_000),
        no_outro: Some(true),
        ..ManualCuesDto::empty()
    };
    assert_eq!(
        cue_rules::effective(&auto(), &manual, 181_000).outro_start_ms,
        Some(160_000),
        "une valeur manuelle l'emporte sur « aucun »"
    );
}

#[test]
fn saving_merges_the_flag_with_what_is_stored() {
    use cue_none_rules::merge;
    assert!(merge(None, Some(true), false));
    assert!(!merge(None, Some(false), true), "faux : retour a l'automatique");
    assert!(merge(None, None, true), "un poste plus ancien n'envoie rien : « aucun » reste");
    assert!(!merge(None, None, false));
    assert!(!merge(Some(5000), Some(true), true), "une valeur manuelle efface « aucun »");
    assert!(!merge(Some(5000), None, true));
}

#[test]
fn the_flags_are_optional_on_the_wire_in_both_directions() {
    // Requete d'un poste plus ancien : aucun drapeau, ils restent null (inchanges cote serveur).
    let older: ManualCuesDto = json::from_str(
        r#"{"cueInMs":500,"cueOutMs":null,"introEndMs":null,"outroStartMs":null,"segueMs":null,"fadeInMs":null,"fadeOutMs":null,"gainOverrideDb":null}"#,
    )
    .unwrap();
    assert_eq!((older.no_intro, older.no_outro, older.no_segue), (None, None, None));
    // Reponse d'un serveur 1.37 : les drapeaux sont des champs en plus, qu'un lecteur plus ancien ignore ; les valeurs effectives sont deja sans marqueur.
    let written = json::to_string(&ManualCuesDto {
        no_outro: Some(true),
        ..flags(false)
    })
    .unwrap();
    assert!(written.contains(r#""noOutro":true"#));
    assert!(
        written.contains(r#""outroStartMs":null"#),
        "aucune valeur inventee dans le champ que lit un poste plus ancien"
    );
}
