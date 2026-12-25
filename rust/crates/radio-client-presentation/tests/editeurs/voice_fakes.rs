//! Prises bouchonnees : positions et niveaux poses par le test, ordres retenus. Elles sont lues apres leur fin, donc hors de la session.

use std::sync::{Arc, Mutex, MutexGuard};

use radio_audio::{AudioError, AudioFormat, TimeSpan};
use radio_automation::{
    Event, PlaylistEntry,
    voice_tracking::{
        RecordingResult, VoiceOver, VoiceOverlayPlanResult, VoiceOverlaySound, VoiceTrack, VoiceTrackOptions, VoiceTrackPlanResult,
        VoiceTrackState, VoiceTrackTimeline, voice_overlay_planner,
    },
};
use radio_client_core::{
    Result,
    voice_track_studio::{VoiceOverReplay, VoiceTrackLiveWave, VoiceTrackReplay, VoiceTrackReplayRequest},
};
use radio_contracts::{CuePointsDto, ItemKind, VoiceOverlayDto};
use uuid::Uuid;

pub fn previous() -> PlaylistEntry {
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
            ..CuePointsDto::default()
        },
        ..PlaylistEntry::default()
    }
}

pub fn next() -> PlaylistEntry {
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
            ..CuePointsDto::default()
        },
        ..PlaylistEntry::default()
    }
}

/// Un fichier vide, comme une prise que personne ne lira.
fn empty_take() -> String {
    let path = std::env::temp_dir().join(format!("prise-{}.wav", Uuid::new_v4().simple()));
    std::fs::write(&path, []).unwrap();
    path.to_string_lossy().into_owned()
}

fn delete(path: Option<&str>) {
    if let Some(path) = path {
        let _ = std::fs::remove_file(path);
    }
}

/// Ce qu'une prise entre deux elements entend et recoit.
pub struct Take {
    pub calls: Vec<&'static str>,
    pub state: VoiceTrackState,
    pub plan: Option<VoiceTrackPlanResult>,
    pub refuses_to_record: Option<&'static str>,
    pub file: Option<String>,
    /// Comme la vraie session : une prise finie garde son fichier.
    pub keeps_file_when_done: bool,
    pub previous_ms: Option<i32>,
    pub next_ms: Option<i32>,
    pub elapsed_ms: i64,
    pub peak_dbfs: f64,
    pub reduction_db: f64,
    pub gate_open: bool,
    pub is_released: bool,
    pub live_peak: f32,
    pub peaks_taken: u32,
    pub replayed: Option<VoiceTrackReplayRequest>,
    pub replay_ended: bool,
    pub replay_previous_ms: Option<i32>,
    pub replay_voice_ms: Option<i32>,
    pub replay_next_ms: Option<i32>,
}

pub struct TakeProbe {
    pub previous: Option<PlaylistEntry>,
    pub next: Option<PlaylistEntry>,
    take: Mutex<Take>,
}

impl TakeProbe {
    fn new(previous: Option<PlaylistEntry>, next: Option<PlaylistEntry>) -> Self {
        Self {
            previous,
            next,
            take: Mutex::new(Take {
                calls: Vec::new(),
                state: VoiceTrackState::Idle,
                plan: None,
                refuses_to_record: None,
                file: None,
                keeps_file_when_done: false,
                previous_ms: None,
                next_ms: None,
                elapsed_ms: 0,
                peak_dbfs: f64::NEG_INFINITY,
                reduction_db: 0.0,
                gate_open: false,
                is_released: false,
                live_peak: 0.0,
                peaks_taken: 0,
                replayed: None,
                replay_ended: false,
                replay_previous_ms: None,
                replay_voice_ms: None,
                replay_next_ms: None,
            }),
        }
    }

    pub fn see(&self) -> MutexGuard<'_, Take> {
        self.take.lock().unwrap()
    }

    pub fn calls(&self) -> Vec<&'static str> {
        self.see().calls.clone()
    }

    pub fn file(&self) -> String {
        self.see().file.clone().expect("rien n'a ete enregistre")
    }

    /// Plan coherent avec le placement : pas de marqueurs revises sans precedent, enchainement a la fin de la voix sans suivant lance.
    pub fn plan(&self, recording_ms: i32, next_offset_ms: Option<i32>, previous_ms: i32, warnings: &[&str]) -> VoiceTrackPlanResult {
        let next_offset_ms = next_offset_ms.filter(|_| self.next.is_some());
        VoiceTrackPlanResult {
            voice_track: PlaylistEntry {
                kind: ItemKind::Voicetrack,
                title: "Voice track".to_owned(),
                artist: "Studio".to_owned(),
                file_path: self.see().file.clone().unwrap_or_default(),
                duration_ms: recording_ms,
                cues: CuePointsDto {
                    cue_out_ms: Some(recording_ms),
                    segue_ms: Some(next_offset_ms.unwrap_or(recording_ms)),
                    fade_out_ms: Some(0),
                    ..CuePointsDto::default()
                },
                fade_out_ms: 0,
                ..PlaylistEntry::default()
            },
            previous_cues: self.previous.as_ref().map(|previous| CuePointsDto {
                segue_ms: Some(previous_ms),
                fade_out_ms: Some(2000),
                ..previous.cues.clone()
            }),
            timeline: VoiceTrackTimeline {
                previous_position_at_record_start_ms: self.previous.as_ref().map(|_| previous_ms),
                next_start_offset_in_recording_ms: next_offset_ms,
                recording_duration_ms: recording_ms,
            },
            warnings: warnings.iter().map(|&warning| warning.to_owned()).collect(),
        }
    }
}

/// La session donnee au ViewModel. La lacher la libere, comme `Dispose`.
pub struct FakeTake {
    probe: Arc<TakeProbe>,
    changed: Event<VoiceTrackState>,
}

impl FakeTake {
    pub fn new(previous: Option<PlaylistEntry>, next: Option<PlaylistEntry>) -> (Arc<Self>, Arc<TakeProbe>) {
        let probe = Arc::new(TakeProbe::new(previous, next));
        let take = Self {
            probe: probe.clone(),
            changed: Event::new(),
        };
        (Arc::new(take), probe)
    }

    fn set(&self, state: VoiceTrackState) {
        self.probe.see().state = state;
        self.changed.raise(&state);
    }

    fn keeps_file(&self) -> bool {
        let take = self.probe.see();
        take.keeps_file_when_done && take.state == VoiceTrackState::Done
    }

    fn call(&self, call: &'static str) {
        self.probe.see().calls.push(call);
    }
}

impl Drop for FakeTake {
    fn drop(&mut self) {
        if !self.keeps_file() {
            delete(self.probe.see().file.as_deref());
        }
        self.probe.see().is_released = true;
    }
}

impl VoiceTrack for FakeTake {
    fn previous(&self) -> Option<&PlaylistEntry> {
        self.probe.previous.as_ref()
    }

    fn next(&self) -> Option<&PlaylistEntry> {
        self.probe.next.as_ref()
    }

    fn state(&self) -> VoiceTrackState {
        self.probe.see().state
    }

    fn state_changed(&self) -> &Event<VoiceTrackState> {
        &self.changed
    }

    fn start_preview(&self) -> Result<(), AudioError> {
        self.call("preview");
        if self.probe.previous.is_some() {
            self.set(VoiceTrackState::Previewing);
        }
        Ok(())
    }

    fn start_recording(&self) -> Result<(), AudioError> {
        self.call("record");
        if let Some(reason) = self.probe.see().refuses_to_record {
            return Err(AudioError::InvalidOperation(reason.to_owned()));
        }
        self.probe.see().file = Some(empty_take());
        self.set(VoiceTrackState::Recording);
        Ok(())
    }

    fn start_next(&self) -> Result<(), AudioError> {
        self.call("next");
        if self.probe.next.is_some() {
            self.set(VoiceTrackState::RecordingWithNext);
        }
        Ok(())
    }

    fn stop(&self) -> Result<VoiceTrackPlanResult, AudioError> {
        self.call("stop");
        self.set(VoiceTrackState::Done);
        let plan = self.probe.see().plan.clone();
        Ok(plan.unwrap_or_else(|| self.probe.plan(6000, Some(4000), 170_000, &[])))
    }

    fn cancel(&self) {
        self.call("cancel");
        if !self.keeps_file() {
            delete(self.probe.see().file.as_deref());
            self.set(VoiceTrackState::Cancelled);
        }
    }

    fn previous_position_ms(&self) -> Option<i32> {
        self.probe.see().previous_ms
    }

    fn next_position_ms(&self) -> Option<i32> {
        self.probe.see().next_ms
    }

    fn recording_elapsed(&self) -> TimeSpan {
        TimeSpan::from_millis(self.probe.see().elapsed_ms)
    }

    fn input_peak_dbfs(&self) -> f64 {
        self.probe.see().peak_dbfs
    }

    fn gain_reduction_db(&self) -> f64 {
        self.probe.see().reduction_db
    }

    fn gate_open(&self) -> bool {
        self.probe.see().gate_open
    }
}

impl VoiceTrackLiveWave for FakeTake {
    fn take_peak(&self) -> f32 {
        let mut take = self.probe.see();
        take.peaks_taken += 1;
        take.live_peak
    }
}

impl VoiceTrackReplay for FakeTake {
    fn is_replaying(&self) -> bool {
        let take = self.probe.see();
        take.replayed.is_some() && !take.replay_ended
    }

    fn previous_position_ms(&self) -> Option<i32> {
        self.probe.see().replay_previous_ms
    }

    fn voice_position_ms(&self) -> Option<i32> {
        self.probe.see().replay_voice_ms
    }

    fn next_position_ms(&self) -> Option<i32> {
        self.probe.see().replay_next_ms
    }

    fn play_result(&self, request: &VoiceTrackReplayRequest) -> Result<()> {
        let mut take = self.probe.see();
        take.calls.push("replay");
        take.replayed = Some(request.clone());
        take.replay_ended = false;
        Ok(())
    }

    fn stop_replay(&self) {
        let mut take = self.probe.see();
        if take.replayed.take().is_some() {
            take.calls.push("stop-replay");
        }
    }
}

/// Ce qu'une prise posee pendant un element entend et recoit.
pub struct Over {
    pub calls: Vec<String>,
    pub state: VoiceTrackState,
    pub recorded_with: Option<VoiceOverlaySound>,
    pub file: Option<String>,
    pub host_ms: Option<i32>,
    host_at_record_ms: Option<i32>,
    is_replaying: bool,
    pub replayed: Option<(VoiceOverlayDto, i32)>,
    pub is_released: bool,
}

pub struct OverProbe(Mutex<Over>);

impl OverProbe {
    pub fn see(&self) -> MutexGuard<'_, Over> {
        self.0.lock().unwrap()
    }

    pub fn calls(&self) -> Vec<String> {
        self.see().calls.clone()
    }

    pub fn file(&self) -> String {
        self.see().file.clone().expect("rien n'a ete enregistre")
    }
}

impl Drop for OverProbe {
    fn drop(&mut self) {
        delete(self.see().file.as_deref());
    }
}

/// Session de voix posee ; son plan vient du vrai planificateur.
pub struct FakeOver {
    host: PlaylistEntry,
    probe: Arc<OverProbe>,
    changed: Event<VoiceTrackState>,
}

impl FakeOver {
    pub fn new(host: PlaylistEntry) -> (Arc<Self>, Arc<OverProbe>) {
        let probe = Arc::new(OverProbe(Mutex::new(Over {
            calls: Vec::new(),
            state: VoiceTrackState::Idle,
            recorded_with: None,
            file: None,
            host_ms: None,
            host_at_record_ms: None,
            is_replaying: false,
            replayed: None,
            is_released: false,
        })));
        let over = Self {
            host,
            probe: probe.clone(),
            changed: Event::new(),
        };
        (Arc::new(over), probe)
    }

    fn step(&self, call: String, state: VoiceTrackState) -> MutexGuard<'_, Over> {
        let mut over = self.probe.see();
        over.calls.push(call);
        over.state = state;
        over
    }
}

impl Drop for FakeOver {
    fn drop(&mut self) {
        self.probe.see().is_released = true;
    }
}

impl VoiceOver for FakeOver {
    fn host(&self) -> &PlaylistEntry {
        &self.host
    }

    fn state(&self) -> VoiceTrackState {
        self.probe.see().state
    }

    fn state_changed(&self) -> &Event<VoiceTrackState> {
        &self.changed
    }

    fn start_preview(&self, from_file_ms: i32) -> Result<(), AudioError> {
        self.step(format!("preview({from_file_ms})"), VoiceTrackState::Previewing).host_ms = Some(from_file_ms);
        Ok(())
    }

    fn stop_preview(&self) {
        self.step("stop-preview".to_owned(), VoiceTrackState::Idle).host_ms = None;
    }

    fn start_recording(&self, sound: &VoiceOverlaySound) -> Result<(), AudioError> {
        let is_listening = self.state() == VoiceTrackState::Previewing;
        let mut over = self.step("record".to_owned(), VoiceTrackState::Recording);
        over.recorded_with = Some(*sound);
        over.host_at_record_ms = over.host_ms.filter(|_| is_listening);
        over.file = Some(empty_take());
        Ok(())
    }

    fn stop(&self, fallback_offset_ms: i32, sound: &VoiceOverlaySound) -> Result<VoiceOverlayPlanResult, AudioError> {
        let over = self.step("stop".to_owned(), VoiceTrackState::Done);
        let recording = RecordingResult {
            file_path: over.file.clone().unwrap(),
            duration_ms: 6000,
            leading_silence_ms: 0,
            trailing_silence_ms: 0,
            peak_dbfs: -6.0,
            format: AudioFormat::STUDIO48,
        };
        let options = VoiceTrackOptions::default();
        Ok(voice_overlay_planner::build(
            &self.host,
            &recording,
            over.host_at_record_ms,
            fallback_offset_ms,
            sound,
            &options,
        ))
    }

    fn cancel(&self) {
        drop(self.step("cancel".to_owned(), VoiceTrackState::Cancelled));
    }

    fn host_position_ms(&self) -> Option<i32> {
        self.probe.see().host_ms
    }

    fn recording_elapsed(&self) -> TimeSpan {
        TimeSpan::ZERO
    }

    fn input_peak_dbfs(&self) -> f64 {
        f64::NEG_INFINITY
    }

    fn gain_reduction_db(&self) -> f64 {
        0.0
    }

    fn gate_open(&self) -> bool {
        false
    }
}

impl VoiceTrackLiveWave for FakeOver {
    fn take_peak(&self) -> f32 {
        0.0
    }
}

impl VoiceOverReplay for FakeOver {
    fn is_replaying(&self) -> bool {
        self.probe.see().is_replaying
    }

    fn host_replay_position_ms(&self) -> Option<i32> {
        None
    }

    fn voice_replay_position_ms(&self) -> Option<i32> {
        None
    }

    fn play_overlay(&self, _host: &PlaylistEntry, overlay: &VoiceOverlayDto, lead_in_ms: i32) -> Result<()> {
        let mut over = self.probe.see();
        over.calls.push("replay".to_owned());
        over.replayed = Some((overlay.clone(), lead_in_ms));
        over.is_replaying = true;
        Ok(())
    }

    fn stop_replay(&self) {
        let mut over = self.probe.see();
        if std::mem::take(&mut over.is_replaying) {
            over.calls.push("stop-replay".to_owned());
        }
    }
}
