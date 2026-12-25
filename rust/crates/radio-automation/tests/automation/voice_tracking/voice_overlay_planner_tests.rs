//! Voix posee pendant un element (complement ADR-0014 du 2026-10-01) : plan, bornes, reglages de son, modele de playlist.

use radio_automation::voice_tracking::voice_overlay_planner::{build, from_file, offset_range, revise, with_sound};
use radio_automation::voice_tracking::*;
use radio_automation::*;
use radio_contracts::{DateTime, ItemKind, VoiceDuckDto, VoiceOverlayDto, voice_overlay_rules};

use super::fakes::*;

fn plan(
    host: &PlaylistEntry,
    recording: &RecordingResult,
    position: Option<i32>,
    fallback: i32,
    sound: VoiceOverlaySound,
) -> VoiceOverlayPlanResult {
    build(host, recording, position, fallback, &sound, &VoiceTrackOptions::default())
}

fn sound(duck_db: f64, duck_down_ms: i32, duck_up_ms: i32, gain_db: f64) -> VoiceOverlaySound {
    VoiceOverlaySound {
        duck_db,
        duck_down_ms,
        duck_up_ms,
        gain_db,
    }
}

fn duck(duck_db: f64, down_ms: i32, up_ms: i32) -> VoiceDuckDto {
    VoiceDuckDto { duck_db, down_ms, up_ms }
}

fn title() -> PlaylistEntry {
    entry(1, "Titre", 200_000, 197_000)
}

fn short() -> PlaylistEntry {
    entry(1, "Court", 30_000, 28_000)
}

#[test]
fn offset_is_the_host_position_at_record_start_plus_the_trimmed_head() {
    let plan = plan(
        &title(),
        &recording(12_000, 1_000, 2_000),
        Some(89_000),
        0,
        VoiceOverlaySound::default(),
    );

    let o = plan.overlay;
    assert_eq!(o.cue_in_ms, 850, "1 s de silence moins 150 ms de marge");
    assert_eq!(o.cue_out_ms, 10_250, "12 s moins 2 s de silence plus 250 ms de marge");
    assert_eq!(o.offset_ms, 89_850, "la voix devient audible 850 ms apres le debut de la prise");
    assert_eq!(o.title, "VT : pendant Titre");
    assert_eq!((o.duck_db, o.duck_down_ms, o.duck_up_ms, o.gain_db), (-12.0, 400, 800, 0.0));
    assert!(plan.warnings.is_empty());
}

#[test]
fn offset_is_clamped_to_the_host_and_an_overflowing_voice_is_explained() {
    let host = short();
    let plan = plan(&host, &recording(10_000, 0, 0), Some(25_000), 0, VoiceOverlaySound::default());
    assert_eq!(plan.overlay.offset_ms, 25_000);
    assert_eq!(
        plan.warnings,
        ["La voix dépasse la fin de « Court » de 7,0 s : elle continue seule sur le suivant, qui n'est pas baissé."]
    );

    assert_eq!(
        revise(&plan, &host, 99_000).overlay.offset_ms,
        28_000,
        "jamais apres le depart du suivant"
    );
    let early = revise(&plan, &host, -5_000);
    assert_eq!(early.overlay.offset_ms, 0);
    assert!(
        early.warnings.is_empty(),
        "la voix tient maintenant dans l'hote : l'avertissement de placement est recalcule"
    );
    assert_eq!(offset_range(&host), (0, 28_000));
}

#[test]
fn revise_keeps_trim_warnings_and_recomputes_placement_warnings() {
    let host = short();
    let head = |plan: &VoiceOverlayPlanResult| plan.warnings.iter().filter(|w| w.starts_with("Silence de tête")).count();
    let plan = plan(&host, &recording(10_000, 6_000, 0), Some(20_000), 0, VoiceOverlaySound::default());
    assert_eq!(head(&plan), 1);
    let moved = revise(&plan, &host, 1_000);
    assert_eq!(head(&moved), 1);
    assert!(!moved.warnings.iter().any(|w| w.starts_with("La voix dépasse")));
}

#[test]
fn without_host_playback_the_fallback_offset_is_used() {
    let o = plan(&title(), &recording(5_000, 0, 0), None, 90_000, sound(-6.0, 100, 1_000, 3.0)).overlay;
    assert_eq!((o.offset_ms, o.duck_db, o.gain_db), (90_000, -6.0, 3.0));
}

#[test]
fn sound_settings_are_clamped_to_their_bounds() {
    let o = plan(&title(), &recording(5_000, 0, 0), Some(1_000), 0, sound(-60.0, -5, 99_000, 40.0)).overlay;
    assert_eq!((o.duck_db, o.duck_down_ms, o.duck_up_ms, o.gain_db), (-30.0, 0, 5_000, 12.0));
    let flat = with_sound(&o, &sound(0.0, 400, 800, -3.0));
    assert_eq!(flat.duck_db, 0.0, "0 dB : la voix passe sans baisser l'element");
}

#[test]
fn imported_file_plays_entirely_at_the_given_offset() {
    let sound = VoiceOverlaySound::default();
    let o = from_file(&title(), r"C:\vt\liner.wav", 7_500, 60_000, &sound, Some("Liner été"))
        .unwrap()
        .overlay;
    assert_eq!((o.cue_in_ms, o.cue_out_ms, o.offset_ms, o.voice_ms()), (0, 7_500, 60_000, 7_500));
    assert_eq!(o.title, "Liner été");
}

fn overlay(media_item_id: i64, cue_in_ms: i32, cue_out_ms: i32, offset_ms: i32) -> VoiceOverlayDto {
    VoiceOverlayDto {
        media_item_id: Some(media_item_id),
        file_path: "/srv/vt/a.wav".to_owned(),
        title: "VT".to_owned(),
        duration_ms: 10_000,
        cue_in_ms,
        cue_out_ms,
        offset_ms,
        ..Default::default()
    }
}

#[test]
fn rules_validate_files_offsets_and_settings() {
    let ok = overlay(5, 100, 9_000, 30_000);
    let errors = |change: &dyn Fn(&mut VoiceOverlayDto)| {
        let mut o = ok.clone();
        change(&mut o);
        voice_overlay_rules::validate(Some(&o), 180_000)
    };
    let contains = |errors: Vec<String>, text: &str| assert!(errors.iter().any(|e| e == text), "{errors:?}");
    let single = |errors: Vec<String>, start: &str| assert!(errors.len() == 1 && errors[0].starts_with(start), "{errors:?}");
    assert!(errors(&|_| ()).is_empty());
    contains(errors(&|o| o.offset_ms = 200_000), "La voix commence après la fin de l'élément.");
    contains(errors(&|o| o.cue_out_ms = 50), "Le début et la fin de la voix sont incohérents.");
    single(errors(&|o| o.duck_db = -40.0), "La baisse");
    single(errors(&|o| o.gain_db = 20.0), "Le gain");
    contains(
        errors(&|o| (o.file_path, o.media_item_id) = (String::new(), None)),
        "La voix n'a pas de fichier.",
    );
    assert!(voice_overlay_rules::can_host(ItemKind::Music, Some("a.mp3")));
    assert!(!voice_overlay_rules::can_host(ItemKind::Voicetrack, Some("a.wav")));
    assert!(!voice_overlay_rules::can_host(ItemKind::Other, Some("command:PlayNext")));
    assert!(!duck(0.0, 400, 800).is_active());
    assert!(VoiceDuckDto::default().is_active());
}

#[test]
fn playlist_overlay_survives_ids_mapping_and_cue_revisions_but_not_recycling() {
    let p = Playlist::new();
    let host = p.append(entry(0, "Hôte", 180_000, 177_000)).id();
    let voice = overlay(9, 0, 10_000, 90_000);
    assert!(p.set_overlay(host, Some(&voice)));
    assert_eq!(p.snapshot()[0].overlay.as_ref(), Some(&voice));

    let dto = playlist_dto_mapping::to_dto(&p.snapshot()[0]);
    assert_eq!(dto.overlay.as_ref(), Some(&voice));
    assert_eq!(playlist_dto_mapping::from_dto(&dto).overlay.as_ref(), Some(&voice));

    // Un VT pose apres l'hote revise ses marqueurs : la voix posee, l'origine et l'heure de log restent.
    let hour = DateTime::utc(2026, 10, 1, 14, 0, 0);
    p.mutate(|list| list[0].update(|e| (e.origin, e.log_hour_utc) = (EntryOrigin::Log, Some(hour))));
    let next = p.append(entry(0, "Suivant", 200_000, 197_000)).id();
    let lines = p.snapshot();
    let options = VoiceTrackOptions::default();
    let take = recording(8_000, 0, 0);
    let plan = voice_track_planner::build(Some(&lines[0]), Some(&lines[1]), &take, timeline(170_000, 4_000, 8_000), &options);
    let voice_track = insert_voice_track(&p, host, &plan.unwrap()).unwrap();
    let revised = &p.snapshot()[0];
    assert_eq!(revised.cues.segue_ms, Some(170_000));
    assert_eq!(revised.overlay.as_ref(), Some(&voice));
    assert_eq!((revised.origin, revised.log_hour_utc), (EntryOrigin::Log, Some(hour)));
    assert_eq!(p.snapshot()[1].origin, EntryOrigin::Manual, "le VT est pose par l'animateur");

    // Termine puis recycle : la copie part sans la voix (propre a cette diffusion).
    p.mutate(|list| list[0].set_status(EntryStatus::Played));
    assert_eq!(p.recycle(host).unwrap().overlay(), None);
    assert!(!p.set_overlay(host, Some(&voice)), "une ligne jouee ne porte plus de voix");
    assert!(
        !p.set_overlay(voice_track.id(), Some(&voice)),
        "pas de voix posee sur un voice track"
    );
    assert!(p.set_overlay(next, None));
}

#[test]
fn voice_track_sound_settings_set_the_voice_gain_and_the_duck() {
    let (a, b) = (entry(1, "A", 180_000, 177_000), entry(2, "B", 200_000, 197_000));
    let options = VoiceTrackOptions::default();
    let take = recording(8_000, 0, 0);
    let plan = voice_track_planner::build(Some(&a), Some(&b), &take, timeline(170_000, 4_000, 8_000), &options).unwrap();
    let sounded = voice_track_planner::with_sound(&plan, 4.5, Some(&duck(-40.0, 300, 900)));
    let set = Some(duck(-30.0, 300, 900));
    assert_eq!(sounded.voice_track.cues.gain_db, 4.5);
    assert_eq!(sounded.voice_track.duck, set);
    assert_eq!(
        sounded.voice_track.cues.segue_ms, plan.voice_track.cues.segue_ms,
        "le placement ne bouge pas"
    );
    assert_eq!(sounded.previous_cues, plan.previous_cues);
    assert_eq!(voice_track_planner::with_sound(&plan, 0.0, None).voice_track.duck, None);

    // Le reglage suit l'insertion en playlist et le recalage.
    let p = Playlist::new();
    let first = p.append(entry(0, "A", 180_000, 177_000)).id();
    p.append(entry(0, "B", 200_000, 197_000));
    assert_eq!(insert_voice_track(&p, first, &sounded).unwrap().duck(), set);
    let revised = voice_track_planner::revise(&sounded, Some(&a), Some(&b), timeline(171_000, 3_000, 8_000), &options);
    assert_eq!(revised.unwrap().voice_track.duck, set);
}
