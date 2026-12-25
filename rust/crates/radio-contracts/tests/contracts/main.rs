//! Tests du contrat, portés du C# avec les mêmes noms : un module par classe de tests.

mod aircheck_tests;
mod clock_conditions_tests;
mod conflict_text_tests;
mod connect_second_factor_tests;
mod cue_none_rules_tests;
mod cue_rules_tests;
mod free_hour_rules_tests;
mod grid_rotation_tests;
mod log_bulk_removal_tests;
mod media_rules_tests;
mod permission_catalog_tests;
mod reading_tests;
mod screen_group_text_tests;
mod session_rules_tests;
mod theme_manifest_tests;
mod voice_overlay_rules_tests;

use radio_contracts::DateTime;

fn utc(y: i32, m: u32, d: u32, h: u32, min: u32, s: u32) -> DateTime {
    DateTime::utc(y, m, d, h, min, s)
}

/// Une seule erreur, et elle contient ce texte.
#[track_caller]
fn single_error(errors: &[String], part: &str) {
    assert!(
        errors.len() == 1 && errors[0].contains(part),
        "« {part} » attendu seul : {errors:?}"
    );
}

#[track_caller]
fn has_error(errors: &[String], part: &str) {
    assert!(errors.iter().any(|e| e.contains(part)), "« {part} » attendu : {errors:?}");
}
