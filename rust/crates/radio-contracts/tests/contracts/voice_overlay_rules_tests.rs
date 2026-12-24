//! Voix posée pendant un élément : les règles du contrat (`VoiceOverlayPlannerTests` ; le planificateur se teste avec le moteur).

use radio_contracts::voice_overlay_rules::*;
use radio_contracts::*;

#[test]
fn rules_validate_files_offsets_and_settings() {
    let ok = VoiceOverlayDto {
        media_item_id: Some(5),
        file_path: "/srv/vt/a.wav".into(),
        title: "VT".into(),
        duration_ms: 10_000,
        cue_in_ms: 100,
        cue_out_ms: 9_000,
        offset_ms: 30_000,
        ..Default::default()
    };
    let check = |o: VoiceOverlayDto| validate(Some(&o), 180_000);
    let only = |o, start: &str| assert!(matches!(&check(o)[..], [e] if e.starts_with(start)), "{start}");
    assert!(check(ok.clone()).is_empty());
    let late = check(VoiceOverlayDto {
        offset_ms: 200_000,
        ..ok.clone()
    });
    assert!(late.iter().any(|e| e == "La voix commence après la fin de l'élément."));
    let reversed = check(VoiceOverlayDto {
        cue_out_ms: 50,
        ..ok.clone()
    });
    assert!(reversed.iter().any(|e| e == "Le début et la fin de la voix sont incohérents."));
    only(
        VoiceOverlayDto {
            duck_db: -40.0,
            ..ok.clone()
        },
        "La baisse",
    );
    only(
        VoiceOverlayDto {
            gain_db: 20.0,
            ..ok.clone()
        },
        "Le gain",
    );
    let missing = check(VoiceOverlayDto {
        file_path: String::new(),
        media_item_id: None,
        ..ok
    });
    assert!(missing.iter().any(|e| e == "La voix n'a pas de fichier."));
    assert!(can_host(ItemKind::Music, Some("a.mp3")));
    assert!(!can_host(ItemKind::Voicetrack, Some("a.wav")));
    assert!(!can_host(ItemKind::Other, Some("command:PlayNext")));
    assert!(
        !VoiceDuckDto {
            duck_db: 0.0,
            ..Default::default()
        }
        .is_active()
    );
    assert!(VoiceDuckDto::default().is_active());
}
