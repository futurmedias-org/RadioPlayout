use radio_audio::TimeSpan;
use radio_automation::voice_tracking::voice_track_planner::{next_start_range, previous_position_range};
use radio_automation::voice_tracking::*;
use radio_automation::*;
use radio_contracts::{ItemKind, cue_rules};

use super::fakes::*;

/// Precedent : 3 min, segue a 2:57.
fn previous() -> PlaylistEntry {
    entry(1, "Titre précédent", 180_000, 177_000)
}

/// Suivant : intro de 12 s.
fn next() -> PlaylistEntry {
    with_intro(entry(2, "Titre suivant", 200_000, 197_000), 12_000)
}

fn build(
    previous: Option<&PlaylistEntry>,
    next: Option<&PlaylistEntry>,
    take: RecordingResult,
    timeline: VoiceTrackTimeline,
) -> VoiceTrackPlanResult {
    voice_track_planner::build(previous, next, &take, timeline, &VoiceTrackOptions::default()).unwrap()
}

/// Entre le precedent et le suivant habituels.
fn between(take: RecordingResult, timeline: VoiceTrackTimeline) -> VoiceTrackPlanResult {
    build(Some(&previous()), Some(&next()), take, timeline)
}

fn revise(plan: &VoiceTrackPlanResult, timeline: VoiceTrackTimeline) -> VoiceTrackPlanResult {
    let options = VoiceTrackOptions::default();
    voice_track_planner::revise(plan, Some(&previous()), Some(&next()), timeline, &options).unwrap()
}

/// Cue-in, cue-out et segue du voice track.
fn vt_cues(plan: &VoiceTrackPlanResult) -> (i32, i32, i32) {
    let cues = &plan.voice_track.cues;
    (cues.cue_in_ms, cues.cue_out_ms.unwrap(), cues.segue_ms.unwrap())
}

fn previous_segue(plan: &VoiceTrackPlanResult) -> Option<i32> {
    plan.previous_cues.as_ref().unwrap().segue_ms
}

fn previous_fade(plan: &VoiceTrackPlanResult) -> Option<i32> {
    plan.previous_cues.as_ref().unwrap().fade_out_ms
}

#[track_caller]
fn assert_single_warning(plan: &VoiceTrackPlanResult, part: &str) {
    let count = plan.warnings.iter().filter(|w| w.contains(part)).count();
    assert_eq!(count, 1, "« {part} » attendu une fois : {:?}", plan.warnings);
}

#[track_caller]
fn assert_valid(plan: &VoiceTrackPlanResult, previous_duration_ms: i32) {
    let vt = &plan.voice_track;
    assert_eq!(cue_rules::validate(&vt.cues, vt.duration_ms), [""; 0]);
    if let Some(cues) = &plan.previous_cues {
        assert_eq!(cue_rules::validate(cues, previous_duration_ms), [""; 0]);
    }
}

#[test]
fn nominal_talk_over_intro_cuts_previous_and_segues_when_next_starts() {
    // Voix commencee alors que le precedent etait a 2:50 ; 200 ms de silence avant la voix ; suivant lance a 4 s ; 400 ms de silence de fin.
    let measured = timeline(170_000, 4000, 8000);
    let plan = between(recording(8000, 200, 400), measured);

    let vt = &plan.voice_track;
    assert_eq!(
        (vt.kind, vt.status, vt.timing),
        (ItemKind::Voicetrack, EntryStatus::Queued, EntryTiming::Normal)
    );
    assert_eq!(vt.title, "VT : Titre précédent -> Titre suivant");
    assert_eq!(vt.artist, "Voice track");
    assert_eq!((vt.file_path.as_str(), vt.duration_ms, vt.id), ("C:\\vt\\vt.wav", 8000, 0));
    let why = "au segue le moteur fond l'element courant : un fondu couperait la voix sous l'intro de B";
    assert_eq!((vt.fade_out_ms, vt.cues.fade_out_ms), (0, Some(0)), "{why}");
    // 200 - 150 de marge ; 8000 - 400 + 250 ; le suivant demarre a 4 s dans le VT
    assert_eq!(vt_cues(&plan), (50, 7850, 4000));

    // Le precedent enchaine la ou la voix devient audible : 170 000 + 50, avec fondu de 2 s (coupe avant son cue-out - 500).
    let mut expected = previous().cues;
    (expected.segue_ms, expected.fade_out_ms) = (Some(170_050), Some(2000));
    assert_eq!(plan.previous_cues.as_ref(), Some(&expected));
    assert_eq!(plan.timeline, measured);
    assert!(plan.warnings.is_empty());
}

#[test]
fn without_preview_previous_cues_are_unchanged() {
    let plan = between(recording(5000, 0, 0), timeline(None, 2000, 5000));
    assert_eq!(plan.previous_cues, Some(previous().cues));
    assert_eq!(vt_cues(&plan).2, 2000);
}

#[test]
fn voice_started_after_the_previous_segue_leaves_previous_cues_unchanged() {
    // Position au debut de la voix = 178 000 > segue courant 177 000 : la voix a commence apres l'enchainement.
    let plan = between(recording(5000, 0, 0), timeline(178_000, None, 5000));
    assert_eq!(plan.previous_cues, Some(previous().cues));
}

#[test]
fn next_not_started_means_segue_at_cue_out() {
    let plan = between(recording(6000, 0, 1000), timeline(None, None, 6000));
    assert_eq!(vt_cues(&plan), (0, 5250, 5250));
    assert!(plan.warnings.is_empty());
}

#[test]
fn silence_trimming_keeps_headroom_and_tail() {
    let plan = between(recording(10_000, 1000, 2000), timeline(None, None, 10_000));
    assert_eq!(vt_cues(&plan), (850, 8250, 8250));
    assert_eq!(plan.voice_track.air_length(), TimeSpan::from_millis(7400));
}

#[test]
fn trimming_with_small_silences_never_goes_below_zero_or_above_duration() {
    let plan = between(recording(3000, 50, 100), timeline(None, None, 3000));
    assert_eq!(vt_cues(&plan), (0, 3000, 3000));
}

#[test]
fn previous_fade_is_kept_when_voice_starts_just_before_its_cue_out() {
    // Precedent sans segue (enchaine au cue-out 180 000) ; voix a 179 800 : moins de 500 ms avant le cue-out, pas de fondu impose.
    let mut p = entry(1, "P", 180_000, None);
    (p.fade_out_ms, p.cues.fade_out_ms) = (1234, Some(1234));
    let plan = build(Some(&p), Some(&next()), recording(4000, 0, 0), timeline(179_800, None, 4000));
    assert_eq!((previous_segue(&plan), previous_fade(&plan)), (Some(179_800), Some(1234)));
}

#[test]
fn previous_segue_never_moves_later_than_the_current_one() {
    // Position 176 900 + cue-in 850 = 177 750 > segue courant 177 000 : on garde 177 000.
    let plan = between(recording(10_000, 1000, 0), timeline(176_900, None, 10_000));
    assert_eq!(previous_segue(&plan), Some(177_000));
}

#[test]
fn title_is_truncated_to_120_characters() {
    let (a, b) = (entry(1, &"a".repeat(100), 60_000, None), entry(2, &"b".repeat(100), 60_000, None));
    let title = build(Some(&a), Some(&b), recording(2000, 0, 0), timeline(None, None, 2000))
        .voice_track
        .title;
    assert_eq!(title.len(), 120);
    assert!(title.starts_with("VT : aaaa"));
}

#[test]
fn warns_when_voice_track_is_long() {
    let plan = between(recording(50_000, 0, 0), timeline(None, None, 50_000));
    assert_single_warning(&plan, "Voice track long");
}

#[test]
fn warns_when_next_is_started_less_than_300ms_after_the_voice() {
    let plan = between(recording(5000, 200, 0), timeline(None, 250, 5000));
    assert_eq!(vt_cues(&plan).2, 250);
    assert_single_warning(&plan, "moins de 300 ms");
}

#[test]
fn warns_when_previous_is_cut_by_more_than_20_seconds() {
    let plan = between(recording(5000, 0, 0), timeline(150_000, None, 5000));
    assert_eq!(previous_segue(&plan), Some(150_000));
    assert_single_warning(&plan, "coupé de 27 s");
}

#[test]
fn warns_when_recording_is_almost_empty() {
    let plan = between(recording(2000, 1000, 1000), timeline(None, None, 2000));
    assert_eq!(vt_cues(&plan), (850, 1250, 1250));
    assert_single_warning(&plan, "Prise presque vide");
}

#[test]
fn warns_about_long_leading_silence_but_trims_it_anyway() {
    let plan = between(recording(12_000, 6000, 0), timeline(None, None, 12_000));
    assert_eq!(vt_cues(&plan).0, 5850);
    assert_single_warning(&plan, "Silence de tête");
}

#[test]
fn warns_when_voice_runs_past_the_intro_of_the_next() {
    // Suivant lance a 1 s, voix jusqu'a 20 s : 19 s de voix sur une intro de 12 s.
    let plan = between(recording(20_000, 0, 0), timeline(None, 1000, 20_000));
    assert_single_warning(&plan, "dépasse la fin d'intro de « Titre suivant » de 7 s");
    assert_single_warning(&plan, "chant");
}

#[test]
fn silent_recording_keeps_the_whole_file_and_warns() {
    // Silences qui se recouvrent : rognage impossible, on garde tout, on avertit.
    let plan = between(recording(1000, 1000, 1000), timeline(None, None, 1000));
    assert_eq!(vt_cues(&plan), (0, 1000, 1000));
    assert_single_warning(&plan, "Prise presque vide");
}

#[test]
fn extreme_data_is_clamped_without_exception() {
    let options = VoiceTrackOptions {
        preroll_ms: -1,
        headroom_ms: -1,
        tail_ms: -1,
        long_track_warning_ms: 0,
        previous_fade_out_ms: -1,
    };
    let take = recording(-500, -100, i32::MAX);
    let measured = timeline(i32::MAX, i32::MIN, -500);
    let plan = voice_track_planner::build(Some(&previous()), Some(&next()), &take, measured, &options).unwrap();

    assert_eq!(plan.voice_track.duration_ms, 0);
    assert_eq!(vt_cues(&plan), (0, 0, 0));
    assert_eq!(plan.previous_cues, Some(previous().cues), "position au-dela du segue : inchange");
    assert_eq!(cue_rules::validate(plan.previous_cues.as_ref().unwrap(), 180_000), [""; 0]);
    assert!(!plan.warnings.is_empty());
}

#[test]
fn next_offset_beyond_the_recording_is_clamped_to_cue_out() {
    let plan = between(recording(4000, 0, 500), timeline(None, 99_000, 4000));
    assert_eq!(vt_cues(&plan).2, 3750);
    assert_valid(&plan, 180_000);
}

#[test]
fn produced_cues_are_valid_for_cue_rules() {
    assert_valid(&between(recording(8000, 200, 400), timeline(170_000, 4000, 8000)), 180_000);
}

#[test]
fn title_truncation_never_splits_a_surrogate_pair() {
    // 5 (« VT : ») + 114 'a' = 119 caracteres, puis un emoji (2 unites UTF-16) : couper a 120 tomberait entre les deux moities.
    let a = entry(1, &format!("{}\u{1F600}", "a".repeat(114)), 60_000, None);
    let b = entry(2, &"b".repeat(50), 60_000, None);
    let title = build(Some(&a), Some(&b), recording(2000, 0, 0), timeline(None, None, 2000))
        .voice_track
        .title;
    assert_eq!(title, format!("VT : {}", "a".repeat(114)));
}

#[test]
fn voice_started_during_the_previous_intro_keeps_its_revised_cues_valid() {
    // Element court (sweeper 8 s, intro 5 s, segue 7 s) : la voix commence a 2 s, pendant l'intro. La fin d'intro ne peut pas rester apres le nouveau segue, elle est ramenee au segue.
    let sweeper = with_intro(entry(1, "Sweeper", 8000, 7000), 5000);
    let plan = build(Some(&sweeper), Some(&next()), recording(4000, 0, 0), timeline(2000, None, 4000));
    let cues = plan.previous_cues.as_ref().unwrap();
    assert_eq!((cues.segue_ms, cues.intro_end_ms), (Some(2000), Some(2000)));
    assert_valid(&plan, 8000);

    // Voix apres la fin d'intro : la fin d'intro n'est pas touchee.
    let later = build(Some(&sweeper), Some(&next()), recording(4000, 0, 0), timeline(6000, None, 4000));
    assert_eq!(later.previous_cues.unwrap().intro_end_ms, Some(5000));
}

// ------------------------------------------------------------------ un seul element (2026-09-23 : « caler la voix sur un ou deux elements »)

#[test]
fn without_previous_the_voice_is_placed_before_the_next_and_nothing_is_revised() {
    // Voix « avant B » : la prise demarre seule, B est lance a 3 s ; aucun precedent a retoucher.
    let plan = build(None, Some(&next()), recording(6000, 200, 300), timeline(None, 3000, 6000));
    assert!(!plan.has_previous());
    assert_eq!(plan.voice_track.title, "VT : avant Titre suivant");
    assert_eq!(vt_cues(&plan), (50, 5950, 3000));
    assert!(plan.warnings.is_empty());
    assert_valid(&plan, 0);
}

#[test]
fn without_next_the_voice_covers_the_end_of_the_previous_and_segues_at_its_own_end() {
    // Voix « apres A » : la voix commence quand A est a 2:50, personne n'est lance ; le VT enchaine a sa fin (segue = cue-out).
    let plan = build(Some(&previous()), None, recording(8000, 0, 400), timeline(170_000, None, 8000));
    assert!(plan.has_previous());
    assert_eq!(plan.voice_track.title, "VT : après Titre précédent");
    assert_eq!(vt_cues(&plan).2, 7850);
    assert_eq!((previous_segue(&plan), previous_fade(&plan)), (Some(170_000), Some(2000)));
    assert!(plan.warnings.is_empty());

    // Un depart de suivant sans suivant (impossible depuis la session) est ignore, pas d'erreur.
    let stray = build(Some(&previous()), None, recording(8000, 0, 0), timeline(170_000, 2000, 8000));
    assert_eq!(vt_cues(&stray).2, 8000);
}

#[test]
fn without_any_element_the_planner_refuses() {
    let options = VoiceTrackOptions::default();
    assert!(voice_track_planner::build(None, None, &recording(2000, 0, 0), timeline(None, None, 2000), &options).is_err());
}

// ------------------------------------------------------------------ recalage apres coup (poignees de la fenetre)

#[test]
fn revise_moves_the_next_start_and_the_previous_segue_and_refreshes_only_the_placement_warnings() {
    let plan = between(recording(50_000, 200, 400), timeline(150_000, 250, 50_000));
    assert_eq!(plan.warnings.len(), 4, "long, lance trop tot, depasse l'intro, precedent coupe");

    // B recule a 6 s dans la prise (plus d'alerte « trop tot »), A coupe de 5 s seulement (plus d'alerte de coupe) ; « long » reste.
    let measured = timeline(172_000, 6000, 50_000);
    let revised = revise(&plan, measured);
    assert_eq!(vt_cues(&revised), (50, 49_850, 6000), "le rognage n'est pas refait");
    assert_eq!(revised.voice_track.file_path, plan.voice_track.file_path);
    assert_eq!(revised.voice_track.title, plan.voice_track.title);
    assert_eq!((previous_segue(&revised), previous_fade(&revised)), (Some(172_050), Some(2000)));
    assert_eq!(revised.timeline, measured);
    assert_eq!(revised.warnings.len(), 2);
    assert_single_warning(&revised, "Voice track long");
    assert_single_warning(&revised, "dépasse la fin d'intro");
    assert_valid(&revised, 180_000);

    // Les avertissements etrangers au placement (session de demonstration, etc.) sont conserves tels quels.
    let mut custom = plan;
    custom.warnings.push("Session de démonstration.".to_owned());
    assert_single_warning(&revise(&custom, measured), "Session de démonstration.");
}

#[test]
fn revise_clamps_like_build_and_exposes_the_ranges() {
    let plan = between(recording(8000, 200, 400), timeline(170_000, 4000, 8000));
    assert_eq!(next_start_range(&plan), (50, 7850));
    let why = "cue-in 0 et segue 177 000, moins le rognage de tete de 50 ms";
    assert_eq!(previous_position_range(&plan, Some(&previous())), Some((-50, 176_950)), "{why}");
    assert_eq!(previous_position_range(&plan, None), None);

    let too_late = revise(&plan, timeline(176_990, 9999, 8000));
    assert_eq!(vt_cues(&too_late).2, 7850, "B ne part jamais apres la fin de la voix");
    assert_eq!(
        previous_segue(&too_late),
        Some(177_000),
        "l'enchainement de A ne recule jamais apres l'original"
    );
    let too_early = revise(&plan, timeline(-500, -100, 8000));
    assert_eq!(vt_cues(&too_early).2, 50, "B ne part jamais avant le debut de la voix");
    assert_eq!(previous_segue(&too_early), Some(0), "jamais avant le cue-in de A");
    assert_eq!(revise(&plan, plan.timeline).voice_track.cues, plan.voice_track.cues);
}
