use std::sync::Arc;

use radio_audio::{AudioError, TimeSpan};
use radio_automation::voice_tracking::VoiceTrackState::*;
use radio_automation::voice_tracking::*;
use radio_automation::*;
use radio_contracts::DateTime;

use super::fakes::*;
use crate::common::{ms, secs};

struct Bench {
    clock: Arc<ManualClock>,
    audio: Arc<FakeVoiceTrackAudio>,
    path: TempPath,
    previous: PlaylistEntry,
    next: PlaylistEntry,
}

impl Bench {
    fn new() -> Self {
        let clock = Arc::new(ManualClock::new(DateTime::utc(2026, 9, 21, 10, 0, 0)));
        Bench {
            audio: FakeVoiceTrackAudio::new(&clock, false),
            clock,
            path: TempPath::new(),
            previous: entry(1, "Précédent", 180_000, 177_000),
            next: with_intro(entry(2, "Suivant", 200_000, 197_000), 10_000),
        }
    }

    fn session(&self) -> (VoiceTrackSession, States) {
        let s = self.between(Some(self.previous.clone()), Some(self.next.clone())).unwrap();
        let states = record_states(s.state_changed());
        (s, states)
    }

    fn between(&self, previous: Option<PlaylistEntry>, next: Option<PlaylistEntry>) -> Result<VoiceTrackSession, AudioError> {
        let options = VoiceTrackOptions::default();
        VoiceTrackSession::with_clock(previous, next, self.audio.clone(), &self.path.0, options, self.clock.clone())
    }

    fn previous_start_ms(&self) -> Option<i32> {
        self.audio.see(|s| s.previous_start_ms)
    }
}

#[track_caller]
fn assert_refused<T: std::fmt::Debug>(result: Result<T, AudioError>, message: &str) {
    assert!(
        matches!(&result, Err(AudioError::InvalidOperation(m)) if m == message),
        "{result:?}"
    );
}

#[test]
fn preview_plays_previous_from_preroll_before_its_segue() {
    let b = Bench::new();
    let (s, states) = b.session();
    assert_eq!(s.state(), Idle);

    s.start_preview().unwrap();

    assert_eq!(s.state(), Previewing);
    assert_eq!(b.audio.see(|s| s.previous_played.clone()).as_ref(), Some(&b.previous));
    assert_eq!(b.previous_start_ms(), Some(177_000 - 8000));
    assert_eq!(*states.lock().unwrap(), [Previewing]);

    s.start_preview().unwrap(); // un second appel est ignore
    assert_eq!(b.audio.calls().len(), 1);
}

#[test]
fn preview_start_is_never_before_cue_in() {
    let b = Bench::new();
    let s = b.between(Some(entry(3, "Court", 5000, None)), Some(b.next.clone())).unwrap();
    s.start_preview().unwrap();
    assert_eq!(b.previous_start_ms(), Some(0));
}

#[test]
fn full_flow_preview_record_next_stop_builds_a_coherent_plan() {
    let b = Bench::new();
    let (s, states) = b.session();
    s.start_preview().unwrap();
    b.audio.set_previous_position(172_000); // la voix demarre quand le precedent est a 2:52

    b.clock.advance(secs(3.0));
    s.start_recording().unwrap();
    assert_eq!(s.state(), Recording);
    assert_eq!(s.previous_position_at_record_start_ms(), Some(172_000));
    assert_eq!(
        b.audio.take(|t| (t.started_path.clone(), t.recording)),
        (Some(b.path.0.clone()), true)
    );

    b.clock.advance(ms(3500));
    assert_eq!(s.recording_elapsed(), ms(3500));
    s.start_next().unwrap();
    assert_eq!(s.state(), RecordingWithNext);
    assert_eq!(s.next_start_offset_in_recording_ms(), Some(3500));
    assert_eq!(b.audio.see(|s| s.next_played.clone()).as_ref(), Some(&b.next));

    // Une seconde fois : ignore.
    b.clock.advance(ms(500));
    s.start_next().unwrap();
    assert_eq!(s.next_start_offset_in_recording_ms(), Some(3500));
    assert_eq!(b.audio.count("PlayNext"), 1);

    b.clock.advance(ms(2000));
    b.audio.take(|t| (t.leading_silence_ms, t.trailing_silence_ms) = (250, 300));
    let plan = s.stop().unwrap();

    assert_eq!(s.state(), Done);
    assert_eq!(*states.lock().unwrap(), [Previewing, Recording, RecordingWithNext, Done]);
    assert!(!b.audio.recorder.is_recording());
    assert_eq!(b.audio.see(|s| s.last_stop_fade), Some(ms(300)));
    assert_eq!(s.recording_elapsed(), ms(6000));

    assert_eq!(plan.timeline, timeline(172_000, 3500, 6000));
    let vt = &plan.voice_track;
    assert_eq!((&vt.file_path, vt.duration_ms), (&b.path.text(), 6000));
    assert_eq!(
        (vt.cues.cue_in_ms, vt.cues.cue_out_ms, vt.cues.segue_ms),
        (100, Some(5950), Some(3500))
    );
    let revised = plan.previous_cues.as_ref().unwrap();
    assert_eq!((revised.segue_ms, revised.fade_out_ms), (Some(172_100), Some(2000)));
    assert!(plan.warnings.is_empty());
    assert_eq!(s.plan().as_ref(), Some(&plan));
    assert_eq!(s.stop().unwrap(), plan, "sans effet une fois termine");
    assert!(b.path.0.exists());
}

#[test]
fn recording_without_preview_has_no_previous_position() {
    let b = Bench::new();
    let (s, _) = b.session();
    s.start_recording().unwrap();
    assert_eq!(s.state(), Recording);
    assert_eq!(s.previous_position_at_record_start_ms(), None);

    b.clock.advance(secs(4.0));
    let plan = s.stop().unwrap();
    assert_eq!(plan.timeline, timeline(None, None, 4000));
    assert_eq!(plan.previous_cues.as_ref(), Some(&b.previous.cues));
    assert_eq!(
        plan.voice_track.cues.segue_ms,
        Some(4000),
        "= cue-out : le suivant enchaine a la fin de la voix"
    );
}

#[test]
fn start_recording_twice_is_ignored() {
    let b = Bench::new();
    let (s, states) = b.session();
    s.start_recording().unwrap();
    s.start_recording().unwrap();
    assert_eq!(s.state(), Recording);
    assert_eq!(*states.lock().unwrap(), [Recording]);
}

#[test]
fn start_next_outside_recording_is_ignored() {
    let b = Bench::new();
    let (s, _) = b.session();
    s.start_next().unwrap();
    s.start_preview().unwrap();
    s.start_next().unwrap();
    assert_eq!(s.state(), Previewing);
    assert!(b.audio.see(|s| s.next_played.is_none()));
}

#[test]
fn stop_from_idle_or_previewing_throws() {
    let b = Bench::new();
    let (s, _) = b.session();
    assert_refused(s.stop(), "rien n'a été enregistré");
    s.start_preview().unwrap();
    assert_refused(s.stop(), "rien n'a été enregistré");
    assert_eq!(s.state(), Previewing);
}

#[test]
fn cancel_while_recording_stops_and_deletes_the_file() {
    let b = Bench::new();
    let (s, states) = b.session();
    s.start_preview().unwrap();
    s.start_recording().unwrap();
    b.clock.advance(secs(2.0));
    s.start_next().unwrap();
    assert!(b.path.0.exists());

    s.cancel();

    assert_eq!(s.state(), Cancelled);
    assert_eq!(b.audio.take(|t| (t.recording, t.stop_count)), (false, 1));
    assert_eq!(b.audio.calls().last().unwrap(), "StopAll");
    assert!(!b.path.0.exists());
    assert_eq!(states.lock().unwrap().last(), Some(&Cancelled));
    assert!(s.stop().is_err());

    s.cancel(); // une seconde fois : sans effet
    assert_eq!(b.audio.count("StopAll"), 1);
}

#[test]
fn cancel_while_previewing_only_stops_the_audio() {
    let b = Bench::new();
    let (s, _) = b.session();
    s.start_preview().unwrap();
    s.cancel();
    assert_eq!(s.state(), Cancelled);
    assert_eq!(b.audio.take(|t| t.stop_count), 0);
    assert_eq!(b.audio.calls(), ["PlayPrevious(169000)", "StopAll"]);
}

#[test]
fn dispose_cancels_an_active_recording() {
    let b = Bench::new();
    let (s, states) = b.session();
    s.start_recording().unwrap();
    drop(s);
    assert_eq!(states.lock().unwrap().last(), Some(&Cancelled));
    assert!(!b.path.0.exists());
}

#[test]
fn live_properties_are_delegated_to_audio_and_recorder() {
    let b = Bench::new();
    let (s, _) = b.session();
    b.audio
        .see(|s| (s.previous_position_ms, s.next_position_ms) = (Some(1234), Some(56)));
    b.audio
        .take(|t| (t.input_peak_dbfs, t.gain_reduction_db, t.gate_open) = (-12.5, 2.5, false));

    assert_eq!((s.previous_position_ms(), s.next_position_ms()), (Some(1234), Some(56)));
    assert_eq!((s.input_peak_dbfs(), s.gain_reduction_db(), s.gate_open()), (-12.5, 2.5, false));
    assert_eq!(s.recording_elapsed(), TimeSpan::ZERO);
}

#[test]
fn start_next_falls_back_to_recorder_elapsed_when_clock_did_not_advance() {
    // Horloge figee (ex. horloge systeme a resolution grossiere) : on prend l'ecoule de l'enregistreur (ici 0 aussi).
    let b = Bench::new();
    let (s, _) = b.session();
    s.start_recording().unwrap();
    s.start_next().unwrap();
    assert_eq!(s.next_start_offset_in_recording_ms(), Some(0));
}

#[test]
fn stop_when_the_recorder_fails_to_finalize_cleans_up_cancels_and_rethrows() {
    // Disque plein a la finalisation : la prise est perdue, mais le bus d'ecoute est coupe, le fichier partiel supprime et la session annulee (pas bloquee en enregistrement) ; l'erreur
    // d'origine remonte a l'interface.
    let b = Bench::new();
    let (s, states) = b.session();
    s.start_preview().unwrap();
    s.start_recording().unwrap();
    b.clock.advance(secs(2.0));
    s.start_next().unwrap();
    b.audio.take(|t| t.fail_on_stop = Some("disque plein"));

    let error = s.stop().unwrap_err();
    assert!(
        matches!(&error, AudioError::Io { source, .. } if source.to_string() == "disque plein"),
        "{error:?}"
    );

    assert_eq!(s.state(), Cancelled);
    assert_eq!(s.plan(), None);
    assert_eq!(b.audio.take(|t| t.stop_count), 1);
    assert_eq!(b.audio.calls().last().unwrap(), "StopAll");
    assert!(!b.path.0.exists());
    assert_eq!(states.lock().unwrap().last(), Some(&Cancelled));
    assert_refused(s.stop(), "la session a été annulée");
    s.cancel(); // apres coup : sans effet
    assert_eq!(b.audio.count("StopAll"), 1);
}

#[test]
fn session_without_previous_ignores_preview_and_records_before_the_next() {
    // Voix « avant B » : pas de fin de precedent a ecouter, la prise demarre seule, Espace lance B.
    let b = Bench::new();
    let s = b.between(None, Some(b.next.clone())).unwrap();
    assert_eq!(s.previous(), None);
    s.start_preview().unwrap();
    assert_eq!(s.state(), Idle, "rien a ecouter sans precedent");
    assert!(b.audio.calls().is_empty());
    s.start_recording().unwrap();
    b.clock.advance(secs(2.0));
    s.start_next().unwrap();
    assert_eq!(s.state(), RecordingWithNext);
    b.clock.advance(secs(3.0));
    let plan = s.stop().unwrap();
    assert!(!plan.has_previous());
    assert_eq!(plan.timeline, timeline(None, 2000, 5000));
    assert_eq!(plan.voice_track.cues.segue_ms, Some(2000));
    assert!(plan.voice_track.title.starts_with("VT : avant"));
}

#[test]
fn session_without_next_ignores_start_next_and_ends_at_stop() {
    // Voix « apres A » : on ecoute la fin de A, on parle dessus, personne n'est lance ; le VT enchaine a sa fin.
    let b = Bench::new();
    let s = b.between(Some(b.previous.clone()), None).unwrap();
    assert_eq!(s.next(), None);
    s.start_preview().unwrap();
    b.audio.set_previous_position(172_000);
    s.start_recording().unwrap();
    b.clock.advance(secs(2.0));
    s.start_next().unwrap();
    assert_eq!(s.state(), Recording, "pas de suivant a lancer");
    assert!(b.audio.see(|s| s.next_played.is_none()));
    b.clock.advance(secs(2.0));
    let plan = s.stop().unwrap();
    assert_eq!(plan.previous_cues.unwrap().segue_ms, Some(172_000));
    assert_eq!(plan.timeline.next_start_offset_in_recording_ms, None);
    assert_eq!(plan.voice_track.cues.segue_ms, Some(4000));
    assert!(plan.voice_track.title.starts_with("VT : après"));
}

#[test]
fn session_needs_at_least_one_element_and_exposes_its_audio() {
    let b = Bench::new();
    assert!(matches!(b.between(None, None).err(), Some(AudioError::InvalidArgument(_))));
    let (s, _) = b.session();
    let audio: Arc<dyn VoiceTrackAudio> = b.audio.clone();
    assert!(
        Arc::ptr_eq(s.audio(), &audio),
        "le client y retrouve les crêtes en direct et la réécoute"
    );
}

#[test]
fn cancel_while_previewing_does_not_delete_a_foreign_file_at_the_recording_path() {
    // Rien n'a ete enregistre : un fichier qui existerait deja a cet emplacement n'est pas a nous, on n'y touche pas.
    let b = Bench::new();
    std::fs::write(&b.path.0, [1, 2, 3]).unwrap();
    let (s, _) = b.session();
    s.start_preview().unwrap();
    s.cancel();
    assert!(b.path.0.exists());
}
