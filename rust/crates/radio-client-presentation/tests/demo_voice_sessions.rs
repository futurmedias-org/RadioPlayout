//! Prises de voix simulees : vrais planificateurs, fichier de silence.

use std::path::Path;

use radio_automation::PlaylistEntry;
use radio_automation::voice_tracking::{VoiceOver, VoiceOverlaySound, VoiceTrack, VoiceTrackState};
use radio_client_core::voice_track_studio::{VoiceTrackLiveWave, VoiceTrackReplay, VoiceTrackReplayRequest};
use radio_client_presentation::services::demo_voice_over_session::DemoVoiceOverSession;
use radio_client_presentation::services::demo_voice_track_session::DemoVoiceTrackSession;
use radio_contracts::{CuePointsDto, ItemKind};

fn previous() -> PlaylistEntry {
    PlaylistEntry {
        id: 11,
        title: "Houdini".to_owned(),
        artist: "Dua Lipa".to_owned(),
        duration_ms: 185_000,
        cues: CuePointsDto {
            cue_in_ms: 120,
            cue_out_ms: Some(184_500),
            outro_start_ms: Some(179_000),
            segue_ms: Some(181_000),
            gain_db: -3.5,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn next() -> PlaylistEntry {
    PlaylistEntry {
        id: 12,
        title: "Padam Padam".to_owned(),
        artist: "Kylie Minogue".to_owned(),
        duration_ms: 170_000,
        cues: CuePointsDto {
            cue_out_ms: Some(169_000),
            intro_end_ms: Some(12_000),
            segue_ms: Some(166_000),
            gain_db: -2.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

#[test]
fn demo_session_simulates_a_take_through_the_real_planner_and_writes_a_two_second_silent_wav() {
    let s = DemoVoiceTrackSession::new(Some(previous()), Some(next()), None).unwrap();
    s.start_preview().unwrap();
    let position = VoiceTrack::previous_position_ms(&s).unwrap();
    assert!(
        (173_000..=174_000).contains(&position),
        "8 s de preroll avant l'enchainement a 181 000 : {position}"
    );
    assert!(s.input_peak_dbfs() < -45.0);
    assert_eq!(s.take_peak(), 0.0);
    s.start_recording().unwrap();
    assert!(s.is_recording());
    s.start_next().unwrap();
    assert!(VoiceTrack::next_position_ms(&s).is_some());
    let plan = s.stop().unwrap();
    assert_eq!(s.state(), VoiceTrackState::Done);
    assert_eq!(plan.voice_track.kind, ItemKind::Voicetrack);
    assert_eq!(
        plan.voice_track.duration_ms, plan.timeline.recording_duration_ms,
        "la duree de la prise, pas celle du fichier de silence"
    );
    assert_eq!(plan.voice_track.title, "VT : Houdini -> Padam Padam");
    let started = plan.timeline.previous_position_at_record_start_ms.unwrap();
    assert!((173_000..=175_000).contains(&started));
    assert!(plan.timeline.next_start_offset_in_recording_ms.is_some());
    let revised = plan.previous_cues.clone().unwrap();
    assert_eq!(
        revised.segue_ms,
        Some(started + plan.voice_track.cue_in_ms()),
        "l'enchainement est avance la ou la voix devient audible"
    );
    assert_eq!(revised.fade_out_ms, Some(2000));
    assert!(plan.warnings.iter().any(|w| w.contains("démonstration")));
    let file = Path::new(&plan.voice_track.file_path).to_owned();
    assert_eq!(
        file.metadata().unwrap().len(),
        44 + 2 * 48_000 * 2 * 2,
        "en-tete 44 octets + 2 s PCM 16 bits stereo"
    );

    // Reecoute simulee : A pendant l'amorce, puis la voix, puis B.
    let request = VoiceTrackReplayRequest::new(Some(previous()), Some(revised), plan.voice_track, Some(next()));
    s.play_result(&request).unwrap();
    assert!(s.is_replaying());
    assert!(VoiceTrackReplay::previous_position_ms(&s).is_some());
    s.stop_replay();
    assert!(!s.is_replaying());

    s.cancel();
    assert!(!file.exists(), "cancel supprime le fichier");

    // Un seul element : sans precedent l'ecoute est ignoree, sans suivant le depart de B est ignore.
    let before = DemoVoiceTrackSession::new(None, Some(next()), None).unwrap();
    before.start_preview().unwrap();
    assert_eq!(before.state(), VoiceTrackState::Idle);
    before.start_recording().unwrap();
    before.start_next().unwrap();
    assert_eq!(before.state(), VoiceTrackState::RecordingWithNext);
    assert!(!before.stop().unwrap().has_previous());
    before.cancel();
    let after = DemoVoiceTrackSession::new(Some(previous()), None, None).unwrap();
    after.start_recording().unwrap();
    after.start_next().unwrap();
    assert_eq!(after.state(), VoiceTrackState::Recording);
    assert!(after.stop().unwrap().voice_track.title.starts_with("VT : après"));
    after.cancel();
}

#[test]
fn a_session_without_neighbours_is_refused_with_the_sentence_of_the_real_one() {
    let refusal = DemoVoiceTrackSession::new(None, None, None).unwrap_err();
    assert_eq!(
        refusal.to_string(),
        "Un voice track se pose sur au moins un élément (précédent ou suivant)."
    );
}

#[test]
fn stopping_before_recording_is_refused_and_a_cancelled_session_stays_cancelled() {
    let s = DemoVoiceTrackSession::new(Some(previous()), None, None).unwrap();
    assert!(s.stop().is_err());
    s.cancel();
    s.cancel();
    assert!(s.start_recording().is_err());
    assert_eq!(s.state(), VoiceTrackState::Cancelled);
}

#[test]
fn demo_session_produces_a_real_plan_on_a_silent_wav() {
    let host = PlaylistEntry {
        id: 42,
        media_item_id: Some(4200),
        title: "Houdini".to_owned(),
        artist: "Dua Lipa".to_owned(),
        duration_ms: 200_000,
        file_path: r"C:\media\houdini.flac".to_owned(),
        cues: CuePointsDto {
            cue_out_ms: Some(200_000),
            intro_end_ms: Some(15_000),
            segue_ms: Some(195_000),
            fade_out_ms: Some(3000),
            ..Default::default()
        },
        ..Default::default()
    };
    let sound = VoiceOverlaySound {
        duck_db: -12.0,
        ..Default::default()
    };
    let s = DemoVoiceOverSession::new(host, None);
    s.start_preview(10_000).unwrap();
    s.start_recording(&sound).unwrap();
    let plan = s.stop(0, &sound).unwrap();
    assert!(Path::new(&plan.overlay.file_path).exists());
    assert!(plan.overlay.offset_ms >= 10_000);
    s.cancel();
    assert!(
        Path::new(&plan.overlay.file_path).exists(),
        "la voix est peut-etre deja posee : comme le C#, son fichier reste"
    );
    std::fs::remove_file(plan.overlay.file_path).unwrap();
}
