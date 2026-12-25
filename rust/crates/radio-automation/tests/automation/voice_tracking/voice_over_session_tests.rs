use std::sync::Arc;

use radio_audio::AudioError;
use radio_automation::voice_tracking::VoiceTrackState::*;
use radio_automation::voice_tracking::*;
use radio_automation::*;
use radio_contracts::DateTime;

use super::fakes::*;
use crate::common::assert_contains;

struct Bench {
    audio: Arc<FakeVoiceTrackAudio>,
    path: TempPath,
    host: PlaylistEntry,
}

impl Bench {
    fn new() -> Self {
        let clock = Arc::new(ManualClock::new(DateTime::utc(2026, 10, 1, 10, 0, 0)));
        Bench {
            audio: FakeVoiceTrackAudio::new(&clock, true),
            path: TempPath::new(),
            host: with_intro(entry(1, "Hôte", 200_000, 195_000), 15_000),
        }
    }

    fn session(&self) -> (VoiceOverSession, States) {
        let options = VoiceTrackOptions::default();
        let s = VoiceOverSession::new(self.host.clone(), self.audio.clone(), &self.path.0, options).unwrap();
        let states = record_states(s.state_changed());
        (s, states)
    }

    fn previous_start_ms(&self) -> Option<i32> {
        self.audio.see(|s| s.previous_start_ms)
    }

    fn force_duration(&self, ms: i32) {
        self.audio.take(|t| t.forced_duration_ms = Some(ms));
    }
}

fn duck(duck_db: f64) -> VoiceOverlaySound {
    VoiceOverlaySound {
        duck_db,
        ..Default::default()
    }
}

#[test]
fn preview_plays_the_host_from_the_chosen_position_bounded_to_its_cues() {
    let b = Bench::new();
    let (s, states) = b.session();
    s.start_preview(-500).unwrap();
    assert_eq!(b.audio.see(|s| s.previous_played.clone()).as_ref(), Some(&b.host));
    assert_eq!(b.previous_start_ms(), Some(0), "jamais avant le cue-in");
    assert_eq!(s.state(), Previewing);

    s.stop_preview();
    assert_eq!(s.state(), Idle);
    assert_eq!(b.audio.calls(), ["PlayPrevious(0)", "StopAll"]);

    s.start_preview(10_000).unwrap();
    assert_eq!(b.previous_start_ms(), Some(10_000));
    assert_eq!(*states.lock().unwrap(), [Previewing, Idle, Previewing]);
}

#[test]
fn recording_over_the_host_ducks_it_at_the_monitor_and_places_the_voice_where_the_host_was() {
    let b = Bench::new();
    let (s, _) = b.session();
    s.start_preview(10_000).unwrap();
    b.audio.set_previous_position(12_000);

    s.start_recording(&VoiceOverlaySound::default()).unwrap();

    assert_eq!(s.state(), Recording);
    assert_eq!(s.host_position_at_record_start_ms(), Some(12_000));
    let ducks = b.audio.see(|s| s.ducks.clone());
    assert_eq!(ducks.len(), 1);
    assert_close!(ducks[0].0, 10f32.powf(-12.0 / 20.0), 1e-4, "-12 dB");
    assert_eq!(ducks[0].1, 400);

    b.audio.take(|t| (t.forced_duration_ms, t.leading_silence_ms) = (Some(6000), 650));
    let sound = VoiceOverlaySound {
        gain_db: 2.0,
        ..Default::default()
    };
    let overlay = s.stop(0, &sound).unwrap().overlay;

    assert_eq!(s.state(), Done);
    // Rognage de tete : 650 - 150 de marge = 500 ms ; la voix devient audible a 12 000 + 500 dans le fichier de l'hote.
    assert_eq!((overlay.cue_in_ms, overlay.offset_ms), (500, 12_500));
    assert_eq!((overlay.file_path, overlay.media_item_id), (b.path.text(), None));
    assert_eq!((overlay.duck_db, overlay.gain_db), (-12.0, 2.0));
    assert_eq!(b.audio.calls().last().unwrap(), "StopAll");
}

#[test]
fn no_duck_at_the_monitor_when_the_setting_is_zero_or_the_host_is_not_playing() {
    let b = Bench::new();
    let (s, _) = b.session();
    s.start_preview(0).unwrap();
    s.start_recording(&duck(0.0)).unwrap();
    s.cancel();
    drop(s);
    let (s, _) = b.session();
    s.start_recording(&duck(-12.0)).unwrap();
    assert_eq!(s.host_position_at_record_start_ms(), None);
    s.cancel();
    assert!(b.audio.see(|s| s.ducks.is_empty()));
}

#[test]
fn without_listening_the_voice_goes_to_the_fallback_offset() {
    let b = Bench::new();
    let (s, _) = b.session();
    let sound = VoiceOverlaySound::default();
    s.start_recording(&sound).unwrap();
    b.force_duration(4000);
    assert_eq!(s.stop(15_000, &sound).unwrap().overlay.offset_ms, 15_000);
}

#[test]
fn cancel_during_the_take_deletes_the_file_and_a_finished_take_survives_dispose() {
    let b = Bench::new();
    let sound = VoiceOverlaySound::default();
    let (s, _) = b.session();
    s.start_recording(&sound).unwrap();
    assert!(b.path.0.exists());
    s.cancel();
    assert_eq!(s.state(), Cancelled);
    assert!(!b.path.0.exists());
    assert_contains(Some(&s.stop(0, &sound).unwrap_err().to_string()), "annulée");
    drop(s);

    let (done, _) = b.session();
    done.start_recording(&sound).unwrap();
    b.force_duration(3000);
    done.stop(0, &sound).unwrap();
    done.cancel();
    drop(done);
    let why = "une prise terminee appartient a la fenetre (validation ou suppression explicite)";
    assert!(b.path.0.exists(), "{why}");
}

#[test]
fn a_failing_recorder_stop_cancels_the_session_and_rethrows() {
    let b = Bench::new();
    let (s, _) = b.session();
    let sound = VoiceOverlaySound::default();
    s.start_recording(&sound).unwrap();
    b.audio.take(|t| t.fail_on_stop = Some("disque plein"));
    let error = s.stop(0, &sound).unwrap_err();
    assert!(
        matches!(&error, AudioError::Io { source, .. } if source.to_string() == "disque plein"),
        "{error:?}"
    );
    assert_eq!(s.state(), Cancelled);
    assert!(!b.path.0.exists());
}
