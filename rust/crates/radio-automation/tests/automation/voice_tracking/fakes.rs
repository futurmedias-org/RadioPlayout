use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use radio_audio::{AudioError, AudioFormat, TimeSpan};
use radio_automation::voice_tracking::*;
use radio_automation::*;
use radio_contracts::{CuePointsDto, DateTime};

use crate::common::cues;

/// Enregistreur bouchonne : cree un fichier vide au depart, mesure l'ecoule sur l'horloge manuelle, rend un resultat configurable.
pub struct FakeVoiceRecorder {
    clock: Arc<ManualClock>,
    pub take: Mutex<Take>,
}

pub struct Take {
    pub started_path: Option<PathBuf>,
    started_utc: DateTime,
    pub stop_count: u32,
    pub leading_silence_ms: i32,
    pub trailing_silence_ms: i32,
    /// Remplace la duree mesuree sur l'horloge.
    pub forced_duration_ms: Option<i32>,
    /// L'arret echoue avec ce texte (finalisation du fichier impossible) et l'enregistreur s'arrete.
    pub fail_on_stop: Option<&'static str>,
    pub recording: bool,
    pub input_peak_dbfs: f64,
    pub gain_reduction_db: f64,
    pub gate_open: bool,
}

impl VoiceTrackRecorder for FakeVoiceRecorder {
    fn is_recording(&self) -> bool {
        self.take.lock().unwrap().recording
    }

    fn elapsed(&self) -> TimeSpan {
        let take = self.take.lock().unwrap();
        if take.recording {
            self.clock.utc_now().since(take.started_utc)
        } else {
            TimeSpan::ZERO
        }
    }

    fn input_peak_dbfs(&self) -> f64 {
        self.take.lock().unwrap().input_peak_dbfs
    }

    fn gain_reduction_db(&self) -> f64 {
        self.take.lock().unwrap().gain_reduction_db
    }

    fn gate_open(&self) -> bool {
        self.take.lock().unwrap().gate_open
    }

    fn start(&self, file_path: &Path) -> Result<(), AudioError> {
        let mut take = self.take.lock().unwrap();
        if take.recording {
            return Err(AudioError::InvalidOperation("deja en cours".to_owned()));
        }
        take.started_path = Some(file_path.to_owned());
        std::fs::write(file_path, [])?;
        take.started_utc = self.clock.utc_now();
        take.recording = true;
        Ok(())
    }

    fn stop(&self) -> Result<RecordingResult, AudioError> {
        let elapsed = self.elapsed();
        let mut take = self.take.lock().unwrap();
        if !take.recording {
            return Err(AudioError::InvalidOperation("rien en cours".to_owned()));
        }
        take.recording = false;
        take.stop_count += 1;
        if let Some(message) = take.fail_on_stop {
            return Err(io::Error::other(message).into());
        }
        Ok(RecordingResult {
            leading_silence_ms: take.leading_silence_ms,
            trailing_silence_ms: take.trailing_silence_ms,
            ..recording_at(
                &take.started_path.as_ref().unwrap().to_string_lossy(),
                take.forced_duration_ms.unwrap_or(elapsed.total_milliseconds() as i32),
            )
        })
    }
}

/// Bus d'ecoute bouchonne : enregistre les appels, positions pilotees par le test. Avec `ducks`, il sait aussi baisser l'hote.
pub struct FakeVoiceTrackAudio {
    pub recorder: FakeVoiceRecorder,
    pub seen: Mutex<Seen>,
    ducks: bool,
}

#[derive(Default)]
pub struct Seen {
    pub calls: Vec<String>,
    pub previous_played: Option<PlaylistEntry>,
    pub previous_start_ms: Option<i32>,
    pub next_played: Option<PlaylistEntry>,
    pub last_stop_fade: Option<TimeSpan>,
    pub previous_position_ms: Option<i32>,
    pub next_position_ms: Option<i32>,
    pub ducks: Vec<(f32, i32)>,
}

impl FakeVoiceTrackAudio {
    pub fn new(clock: &Arc<ManualClock>, ducks: bool) -> Arc<Self> {
        let take = Take {
            started_path: None,
            started_utc: DateTime::MIN,
            stop_count: 0,
            leading_silence_ms: 0,
            trailing_silence_ms: 0,
            forced_duration_ms: None,
            fail_on_stop: None,
            recording: false,
            input_peak_dbfs: -20.0,
            gain_reduction_db: 1.5,
            gate_open: true,
        };
        Arc::new(FakeVoiceTrackAudio {
            recorder: FakeVoiceRecorder {
                clock: clock.clone(),
                take: Mutex::new(take),
            },
            seen: Mutex::default(),
            ducks,
        })
    }

    pub fn see<R>(&self, f: impl FnOnce(&mut Seen) -> R) -> R {
        f(&mut self.seen.lock().unwrap())
    }

    pub fn take<R>(&self, f: impl FnOnce(&mut Take) -> R) -> R {
        f(&mut self.recorder.take.lock().unwrap())
    }

    pub fn calls(&self) -> Vec<String> {
        self.see(|s| s.calls.clone())
    }

    pub fn count(&self, call: &str) -> usize {
        self.see(|s| s.calls.iter().filter(|c| *c == call).count())
    }

    pub fn set_previous_position(&self, ms: i32) {
        self.see(|s| s.previous_position_ms = Some(ms));
    }
}

impl VoiceTrackAudio for FakeVoiceTrackAudio {
    fn play_previous(&self, previous: &PlaylistEntry, start_ms: i32) -> Result<(), AudioError> {
        self.see(|s| {
            s.calls.push(format!("PlayPrevious({start_ms})"));
            s.previous_played = Some(previous.clone());
            s.previous_start_ms = Some(start_ms);
            s.previous_position_ms = Some(start_ms);
        });
        Ok(())
    }

    fn play_next(&self, next: &PlaylistEntry) -> Result<(), AudioError> {
        self.see(|s| {
            s.calls.push("PlayNext".to_owned());
            s.next_played = Some(next.clone());
            s.next_position_ms = Some(next.cue_in_ms());
        });
        Ok(())
    }

    fn stop_all(&self, fade: TimeSpan) {
        self.see(|s| {
            s.calls.push("StopAll".to_owned());
            s.last_stop_fade = Some(fade);
            s.previous_position_ms = None;
            s.next_position_ms = None;
        });
    }

    fn previous_position_ms(&self) -> Option<i32> {
        self.see(|s| s.previous_position_ms)
    }

    fn next_position_ms(&self) -> Option<i32> {
        self.see(|s| s.next_position_ms)
    }

    fn recorder(&self) -> &dyn VoiceTrackRecorder {
        &self.recorder
    }

    fn monitor_duck(&self) -> Option<&dyn VoiceMonitorDuck> {
        self.ducks.then_some(self)
    }
}

impl VoiceMonitorDuck for FakeVoiceTrackAudio {
    fn duck_previous(&self, gain_linear: f32, ramp_ms: i32) {
        self.see(|s| s.ducks.push((gain_linear, ramp_ms)));
    }

    fn set_next_start_gain(&self, _gain_linear: f32) {}
}

/// Chemin d'enregistrement propre au test, efface a la fin.
pub struct TempPath(pub PathBuf);

impl TempPath {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!("radio-vt-test-{}-{}.wav", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        TempPath(std::env::temp_dir().join(name))
    }

    pub fn text(&self) -> String {
        self.0.to_string_lossy().into_owned()
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Titre avec segue a `segue_ms` (`None` = enchaine au cue-out) et fondu de 3 s.
pub fn entry(id: i64, title: &str, duration_ms: i32, segue_ms: impl Into<Option<i32>>) -> PlaylistEntry {
    PlaylistEntry {
        id,
        media_item_id: Some(100 + id),
        title: title.to_owned(),
        artist: format!("Artiste {id}"),
        duration_ms,
        file_path: format!("C:\\media\\{id}.flac"),
        cues: CuePointsDto {
            fade_out_ms: Some(3000),
            gain_db: -1.5,
            ..cues(0, duration_ms, segue_ms)
        },
        fade_out_ms: 3000,
        ..Default::default()
    }
}

pub fn with_intro(mut e: PlaylistEntry, intro_end_ms: i32) -> PlaylistEntry {
    e.cues.intro_end_ms = Some(intro_end_ms);
    e
}

pub fn recording(duration_ms: i32, leading_silence_ms: i32, trailing_silence_ms: i32) -> RecordingResult {
    RecordingResult {
        leading_silence_ms,
        trailing_silence_ms,
        ..recording_at("C:\\vt\\vt.wav", duration_ms)
    }
}

fn recording_at(path: &str, duration_ms: i32) -> RecordingResult {
    RecordingResult {
        file_path: path.to_owned(),
        duration_ms,
        leading_silence_ms: 0,
        trailing_silence_ms: 0,
        peak_dbfs: -6.0,
        format: AudioFormat::STUDIO48,
    }
}

pub fn timeline(previous: impl Into<Option<i32>>, next: impl Into<Option<i32>>, duration: i32) -> VoiceTrackTimeline {
    VoiceTrackTimeline {
        previous_position_at_record_start_ms: previous.into(),
        next_start_offset_in_recording_ms: next.into(),
        recording_duration_ms: duration,
    }
}

/// Etats annonces par une session.
pub type States = Arc<Mutex<Vec<VoiceTrackState>>>;

pub fn record_states(event: &Event<VoiceTrackState>) -> States {
    let states = States::default();
    let into = states.clone();
    event.subscribe(move |s| into.lock().unwrap().push(*s));
    states
}
