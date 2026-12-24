//! Vocabulaire des conflits (contrat partage) : chaque nature a un libelle, une explication et un conseil ; gravites en mots ; resumes.

use std::collections::BTreeSet;

use radio_contracts::json::DEFAULT;
use radio_contracts::schedule_conflict_text::*;
use radio_contracts::*;

use crate::utc;

#[test]
fn catalogue_covers_every_conflict_kind_and_severity() {
    for kind in ScheduleConflictKind::ALL {
        assert!(
            catalogue().iter().any(|e| e.kind == *kind),
            "la nature {kind} doit etre expliquee a l'operateur"
        );
        for severity in ConflictSeverity::ALL {
            let label = label(*kind, *severity);
            assert!(
                !label.trim().is_empty() && label != kind.to_string(),
                "un libelle en francais, jamais le nom technique"
            );
            assert!(explanation(*kind, Some(*severity)).ends_with('.'));
            assert!(default_advice(*kind, Some(*severity)).ends_with('.'));
        }
    }
    let kinds: BTreeSet<_> = catalogue().iter().map(|e| (e.kind, e.severity)).collect();
    assert_eq!(kinds.len(), catalogue().len());
    let labels: BTreeSet<_> = catalogue().iter().map(|e| &e.label).collect();
    assert_eq!(labels.len(), catalogue().len(), "deux entrees ne portent pas le meme nom");
}

#[test]
fn labels_follow_the_operator_vocabulary() {
    use ConflictSeverity::{Error, Info, Warning};
    use ScheduleConflictKind::*;
    for (kind, severity, expected) in [
        (NoClock, Error, "Aucune horloge"),
        (EmptySource, Error, "Catégorie vide"),
        (EmptySource, Info, "Écran sans campagne"),
        (NoCandidate, Error, "Aucun titre possible"),
        (RuleRelaxed, Warning, "Rotation assouplie"),
        (RuleRelaxed, Error, "Règles ignorées"),
        (RuleRelaxed, Info, "Écart accepté"),
        (HourOverrun, Warning, "Heure trop longue"),
        // A defaut de variante, la premiere entree de la nature.
        (HourOverrun, Info, "Heure trop longue"),
        (HourUnderrun, Error, "Heure trop courte"),
        (HourUnderrun, Warning, "Écran incomplet"),
        (MarkerOverrun, Warning, "Débordement sur un repère"),
        (MarkerGap, Error, "Trou avant un repère"),
        (MissingFile, Error, "Fichier manquant"),
        (ItemUnavailable, Error, "Élément indisponible"),
        (HourLocked, Warning, "Heure déjà à l'antenne"),
        (HourLocked, Info, "Heure conservée"),
        (ManualEdit, Info, "Modifiée à la main"),
        (ScreenFull, Warning, "Écran plein"),
    ] {
        assert_eq!(label(kind, severity), expected);
    }
    assert_eq!([Error, Warning, Info].map(severity_label), ["À CORRIGER", "À VÉRIFIER", "INFO"]);
    assert!(default_advice(NoClock, None).contains("GRILLE"));
    assert_eq!(default_advice(RuleRelaxed, Some(Info)), "Rien à faire.");
    assert!(explanation(MarkerGap, None).contains("silence"));
}

#[test]
fn counts_summary_and_describe_never_say_errors_or_warnings() {
    assert_eq!(counts(0, 0), "");
    assert_eq!(counts(2, 0), "2 à corriger");
    assert_eq!(counts(0, 1), "1 à vérifier");
    assert_eq!(counts(2, 5), "2 à corriger · 5 à vérifier");
    assert_eq!(summary(0, 0), "rien à corriger");
    assert_eq!(summary(1, 1), "1 problème à corriger · 1 point à vérifier");
    assert_eq!(summary(2, 5), "2 problèmes à corriger · 5 points à vérifier");

    let t = utc(2026, 9, 21, 0, 0, 0);
    let conflict = |kind, severity| ScheduleConflictDto {
        kind,
        severity,
        hour_start_utc: t,
        message: "x".into(),
        ..Default::default()
    };
    let mut conflicts = vec![conflict(ScheduleConflictKind::HourUnderrun, ConflictSeverity::Error); 2];
    conflicts.extend(vec![conflict(ScheduleConflictKind::RuleRelaxed, ConflictSeverity::Warning); 5]);
    conflicts.push(conflict(ScheduleConflictKind::RuleRelaxed, ConflictSeverity::Info));
    let said = |hours_generated, hours_skipped, entries, conflicts, elapsed_seconds| {
        describe(&GenerationReportDto {
            station_id: 1,
            from_utc: t,
            hours_generated,
            hours_skipped,
            entries,
            conflicts,
            elapsed_seconds,
            ..Default::default()
        })
    };
    assert_eq!(
        said(24, 0, 933, conflicts, 1.234),
        "24 heures générées, 933 éléments · 2 problèmes à corriger · 5 points à vérifier · 1,2 s"
    );
    assert_eq!(
        said(1, 1, 12, vec![], 0.31),
        "1 heure générée, 12 éléments · rien à corriger · 1 heure ignorée · 0,3 s"
    );
    assert_eq!(
        said(0, 2, 0, vec![], 0.05),
        "Aucune heure générée, 0 éléments · rien à corriger · 2 heures ignorées · 0,1 s"
    );
}

#[test]
fn conflict_dto_keeps_json_compatibility_with_older_peers() {
    let dto = ScheduleConflictDto {
        kind: ScheduleConflictKind::MarkerGap,
        severity: ConflictSeverity::Error,
        hour_start_utc: utc(2026, 9, 21, 10, 0, 0),
        position: Some(3),
        message: "phrase".into(),
        advice: Some("conseil".into()),
        detail: Some("détail".into()),
    };
    let json = DEFAULT.to_string(&dto).unwrap();
    assert!(json.contains(r#""Advice":"conseil""#) && json.contains(r#""Detail":"#));
    let read = |json: &str| DEFAULT.from_str::<ScheduleConflictDto>(json).unwrap();
    assert_eq!(read(&json), dto, "aller-retour complet, accents compris");
    // Un ancien serveur n'ecrit ni Advice ni Detail : le client lit quand meme et le catalogue fournit le conseil.
    let old = read(r#"{"Kind":7,"Severity":2,"HourStartUtc":"2026-09-21T10:00:00Z","Position":3,"Message":"phrase"}"#);
    assert_eq!((old.advice, old.detail, old.kind), (None, None, ScheduleConflictKind::MarkerGap));
    // Un ancien client recoit une nature qu'il ne connait pas (valeur numerique) sans casser la lecture.
    let newer =
        r#"{"Kind":12,"Severity":1,"HourStartUtc":"2026-09-21T10:00:00Z","Position":null,"Message":"m","Advice":null,"Detail":null}"#;
    assert_eq!(read(newer).kind, ScheduleConflictKind::ScreenFull);
    assert_eq!(read(&newer.replace("12", "99")).kind, ScheduleConflictKind::Unknown(99));
}
