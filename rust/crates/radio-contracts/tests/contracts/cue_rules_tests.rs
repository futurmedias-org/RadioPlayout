//! Marqueurs etendus et regles de coherence : la partie contrat de `CueRulesExtendedTests` et de `MediaCueServiceTests`. Le depart avance par l'ancre et la
//! boucle (`PlaylistEntry`) se testent avec le moteur.

use radio_contracts::cue_rules::*;
use radio_contracts::*;

use crate::{has_error, single_error};

fn base() -> CuePointsDto {
    CuePointsDto {
        cue_in_ms: 1000,
        cue_out_ms: Some(180_000),
        intro_end_ms: Some(8000),
        outro_start_ms: Some(170_000),
        segue_ms: Some(175_000),
        ..Default::default()
    }
}

#[test]
fn extended_markers_are_optional_and_validate_in_order() {
    let check = |c: CuePointsDto| validate(&c, 185_000);
    assert!(check(base()).is_empty());
    let ok = CuePointsDto {
        intro2_ms: Some(12_000),
        intro3_ms: Some(16_000),
        hook_in_ms: Some(60_000),
        hook_out_ms: Some(70_000),
        hook_fade_ms: Some(1500),
        loop_in_ms: Some(20_000),
        loop_out_ms: Some(28_000),
        anchor_ms: Some(1500),
        ..base()
    };
    assert!(check(ok).is_empty());

    single_error(
        &check(CuePointsDto {
            intro2_ms: Some(5000),
            ..base()
        }),
        "Intro 2",
    );
    single_error(
        &check(CuePointsDto {
            intro2_ms: Some(12_000),
            intro3_ms: Some(11_000),
            ..base()
        }),
        "Intro 3",
    );
    has_error(
        &check(CuePointsDto {
            hook_in_ms: Some(60_000),
            ..base()
        }),
        "hook demande",
    );
    has_error(
        &check(CuePointsDto {
            hook_in_ms: Some(60_000),
            hook_out_ms: Some(59_000),
            ..base()
        }),
        "fin du hook",
    );
    has_error(
        &check(CuePointsDto {
            loop_in_ms: Some(20_000),
            loop_out_ms: Some(20_050),
            ..base()
        }),
        "100 ms",
    );
    single_error(
        &check(CuePointsDto {
            anchor_ms: Some(500),
            ..base()
        }),
        "ancre",
    );
    single_error(
        &check(CuePointsDto {
            anchor_ms: Some(181_000),
            ..base()
        }),
        "ancre",
    );
}

#[test]
fn effective_prefers_manual_extended_markers_and_old_clients_still_compile() {
    let auto = CuePointsDto {
        hook_in_ms: Some(60_000),
        hook_out_ms: Some(70_000),
        ..base()
    };
    let manual = ManualCuesDto {
        hook_in_ms: Some(90_000),
        hook_out_ms: Some(100_000),
        anchor_ms: Some(2000),
        ..ManualCuesDto::empty()
    };
    let e = effective(&auto, &manual, 185_000);
    assert_eq!(
        (e.hook_in_ms, e.hook_out_ms, e.anchor_ms, e.intro2_ms),
        (Some(90_000), Some(100_000), Some(2000), None)
    );
    // Un client 1.0 n'envoie que les 8 premiers champs : les nouveaux restent null.
    let old: CuePointsDto = json::from_str(r#"{"cueInMs":0,"cueOutMs":1000,"gainDb":0}"#).unwrap();
    assert_eq!(old.anchor_ms, None);
    assert_eq!(contract_version::full(), "1.39");
}

#[test]
fn intro_points_are_relative_to_cue_in_sorted_and_deduplicated() {
    let c = CuePointsDto {
        intro3_ms: Some(16_000),
        intro2_ms: Some(12_000),
        ..base()
    };
    assert_eq!(intro_points_from_cue_in(&c), [7000, 11_000, 15_000]);
    assert!(
        intro_points_from_cue_in(&CuePointsDto {
            intro_end_ms: None,
            ..base()
        })
        .is_empty()
    );
    assert_eq!(
        intro_points_from_cue_in(&CuePointsDto {
            intro2_ms: Some(8000),
            ..base()
        }),
        [7000],
        "un doublon ne compte qu'une fois"
    );
}

#[test]
fn anchor_offset_is_zero_without_anchor_and_measured_from_cue_in() {
    assert_eq!(anchor_offset_ms(&base()), 0);
    assert_eq!(
        anchor_offset_ms(&CuePointsDto {
            anchor_ms: Some(3500),
            ..base()
        }),
        2500
    );
    assert_eq!(
        anchor_offset_ms(&CuePointsDto {
            anchor_ms: Some(500),
            ..base()
        }),
        0,
        "une ancre avant le cue-in est ignoree"
    );
}

#[test]
fn rules_validate_order_and_bounds() {
    let cues = |cue_in_ms, cue_out| CuePointsDto {
        cue_in_ms,
        cue_out_ms: Some(cue_out),
        ..Default::default()
    };
    let full = CuePointsDto {
        intro_end_ms: Some(500),
        outro_start_ms: Some(800),
        segue_ms: Some(900),
        fade_in_ms: Some(0),
        fade_out_ms: Some(3000),
        ..cues(0, 1000)
    };
    assert!(validate(&full, 1000).is_empty());
    single_error(
        &validate(
            &CuePointsDto {
                intro_end_ms: Some(950),
                segue_ms: Some(900),
                ..cues(0, 1000)
            },
            1000,
        ),
        "intro",
    );
    single_error(&validate(&cues(-5, 1000), 1000), "negatif");
    single_error(&validate(&cues(0, 5000), 1000), "fin du fichier");
    single_error(
        &validate(
            &CuePointsDto {
                fade_in_ms: Some(40_000),
                ..cues(0, 1000)
            },
            1000,
        ),
        "fondu d'entree",
    );
}
