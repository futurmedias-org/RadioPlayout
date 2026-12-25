//! Voix posee de demonstration (complement ADR-0014 du 2026-10-01), sans micro ni moteur audio. Porte de `DemoVoiceOverSession.cs`.

use std::sync::Mutex;
use std::time::Instant;

use radio_audio::{AudioError, TimeSpan};
use radio_automation::voice_tracking::{
    VoiceOver, VoiceOverlayPlanResult, VoiceOverlaySound, VoiceTrackOptions, VoiceTrackState, voice_overlay_planner,
};
use radio_automation::{Event, PlaylistEntry};
use radio_client_core::Result;
use radio_client_core::voice_track_studio::{VoiceOverReplay, VoiceTrackLiveWave};
use radio_contracts::VoiceOverlayDto;

use super::demo_voice_track_session::{
    demo_recording, demo_silence_wav, demo_warnings, elapsed_ms, position, speech_peak_dbfs, speech_wave,
};
use crate::support::lock;

/// Position de l'hote, duree de la prise et niveaux simules sur une horloge ; `stop` passe par le vrai planificateur (rognage, decalage, debordement) sur un WAV de 2 s de
/// silence ecrit dans le dossier temporaire ; reecoute et onde en direct simulees. Laisser tomber une session encore active l'abandonne.
#[derive(Debug)]
pub struct DemoVoiceOverSession {
    host: PlaylistEntry,
    options: VoiceTrackOptions,
    clock: Instant,
    inner: Mutex<Inner>,
    state_changed: Event<VoiceTrackState>,
}

/// Instants en ms de l'horloge de la session.
#[derive(Debug)]
struct Inner {
    state: VoiceTrackState,
    preview_started_at: Option<i64>,
    preview_from_ms: i32,
    record_started_at: Option<i64>,
    record_stopped_at: Option<i64>,
    host_at_record_start: Option<i32>,
    replay: Option<Replay>,
}

#[derive(Debug, Clone)]
struct Replay {
    overlay: VoiceOverlayDto,
    host_start_ms: i32,
    started_at: i64,
}

impl DemoVoiceOverSession {
    pub fn new(host: PlaylistEntry, options: Option<VoiceTrackOptions>) -> Self {
        DemoVoiceOverSession {
            host,
            options: options.unwrap_or_default(),
            clock: Instant::now(),
            inner: Mutex::new(Inner {
                state: VoiceTrackState::Idle,
                preview_started_at: None,
                preview_from_ms: 0,
                record_started_at: None,
                record_stopped_at: None,
                host_at_record_start: None,
                replay: None,
            }),
            state_changed: Event::new(),
        }
    }

    fn now_ms(&self) -> i64 {
        elapsed_ms(self.clock)
    }

    fn host_at(&self, inner: &Inner, now: i64) -> Option<i32> {
        let started = inner.preview_started_at?;
        if matches!(
            inner.state,
            VoiceTrackState::Idle | VoiceTrackState::Done | VoiceTrackState::Cancelled
        ) {
            return None;
        }
        position(inner.preview_from_ms, now - started, self.host.cue_out_ms())
    }

    /// Secondes de prise quand elle est en cours.
    fn recording_seconds(&self) -> Option<f64> {
        (self.state() == VoiceTrackState::Recording).then(|| self.recording_elapsed().total_seconds())
    }

    /// Reecoute en cours, temps ecoule et depart de la voix dans elle ; `None` quand elle est finie.
    fn replaying(&self) -> Option<(Replay, i64, i64)> {
        let replay = lock(&self.inner).replay.clone()?;
        let elapsed = self.now_ms() - replay.started_at;
        let overlay = &replay.overlay;
        let voice_at = i64::from(overlay.offset_ms) + i64::from(self.host.cue_in_ms()) - i64::from(replay.host_start_ms);
        let end = voice_at + i64::from(overlay.voice_ms()) + i64::from(overlay.duck_up_ms) + 1000;
        (elapsed < end).then_some((replay, elapsed, voice_at))
    }
}

impl VoiceOver for DemoVoiceOverSession {
    fn host(&self) -> &PlaylistEntry {
        &self.host
    }

    fn state(&self) -> VoiceTrackState {
        lock(&self.inner).state
    }

    fn state_changed(&self) -> &Event<VoiceTrackState> {
        &self.state_changed
    }

    fn start_preview(&self, from_file_ms: i32) -> Result<(), AudioError> {
        {
            let mut inner = lock(&self.inner);
            if inner.state != VoiceTrackState::Idle {
                return Ok(());
            }
            let cue_in = self.host.cue_in_ms();
            inner.preview_from_ms = from_file_ms.clamp(cue_in, cue_in.max(self.host.cue_out_ms().wrapping_sub(1)));
            inner.preview_started_at = Some(self.now_ms());
            inner.state = VoiceTrackState::Previewing;
        }
        self.state_changed.raise(&VoiceTrackState::Previewing);
        Ok(())
    }

    fn stop_preview(&self) {
        {
            let mut inner = lock(&self.inner);
            if inner.state != VoiceTrackState::Previewing {
                return;
            }
            inner.preview_started_at = None;
            inner.state = VoiceTrackState::Idle;
        }
        self.state_changed.raise(&VoiceTrackState::Idle);
    }

    fn start_recording(&self, _sound: &VoiceOverlaySound) -> Result<(), AudioError> {
        {
            let mut inner = lock(&self.inner);
            if !matches!(inner.state, VoiceTrackState::Idle | VoiceTrackState::Previewing) {
                return Ok(());
            }
            let now = self.now_ms();
            inner.host_at_record_start = self.host_at(&inner, now);
            inner.record_started_at = Some(now);
            inner.state = VoiceTrackState::Recording;
        }
        self.state_changed.raise(&VoiceTrackState::Recording);
        Ok(())
    }

    fn stop(&self, fallback_offset_ms: i32, sound: &VoiceOverlaySound) -> Result<VoiceOverlayPlanResult, AudioError> {
        let plan = {
            let mut inner = lock(&self.inner);
            let Some(start) = inner.record_started_at.filter(|_| inner.state == VoiceTrackState::Recording) else {
                return Err(AudioError::InvalidOperation("Aucun enregistrement en cours.".to_owned()));
            };
            let now = self.now_ms();
            inner.record_stopped_at = Some(now);
            let recording = demo_recording(&demo_silence_wav()?, (now - start) as i32);
            let mut plan = voice_overlay_planner::build(
                &self.host,
                &recording,
                inner.host_at_record_start,
                fallback_offset_ms,
                sound,
                &self.options,
            );
            plan.warnings = demo_warnings(plan.warnings);
            inner.preview_started_at = None;
            inner.state = VoiceTrackState::Done;
            plan
        };
        self.state_changed.raise(&VoiceTrackState::Done);
        Ok(plan)
    }

    /// Le fichier d'une prise finie reste : la voix est peut-etre deja posee.
    fn cancel(&self) {
        {
            let mut inner = lock(&self.inner);
            if inner.state == VoiceTrackState::Cancelled {
                return;
            }
            inner.replay = None;
            let now = self.now_ms();
            inner.record_stopped_at.get_or_insert(now);
            inner.state = VoiceTrackState::Cancelled;
        }
        self.state_changed.raise(&VoiceTrackState::Cancelled);
    }

    fn host_position_ms(&self) -> Option<i32> {
        self.host_at(&lock(&self.inner), self.now_ms())
    }

    fn recording_elapsed(&self) -> TimeSpan {
        let inner = lock(&self.inner);
        let elapsed = inner
            .record_started_at
            .map(|r| inner.record_stopped_at.unwrap_or_else(|| self.now_ms()) - r);
        TimeSpan::from_millis(elapsed.unwrap_or(0))
    }

    fn input_peak_dbfs(&self) -> f64 {
        self.recording_seconds().map_or(-60.0, speech_peak_dbfs)
    }

    fn gain_reduction_db(&self) -> f64 {
        ((self.input_peak_dbfs() + 14.0) * 0.6).max(0.0)
    }

    fn gate_open(&self) -> bool {
        self.input_peak_dbfs() > -45.0
    }
}

impl VoiceTrackLiveWave for DemoVoiceOverSession {
    fn take_peak(&self) -> f32 {
        self.recording_seconds().map_or(0.0, speech_wave)
    }
}

impl VoiceOverReplay for DemoVoiceOverSession {
    fn is_replaying(&self) -> bool {
        self.replaying().is_some()
    }

    fn host_replay_position_ms(&self) -> Option<i32> {
        let (replay, elapsed, _) = self.replaying()?;
        let at = i64::from(replay.host_start_ms) + elapsed;
        Some(at.min(i64::from(self.host.cue_out_ms())) as i32)
    }

    fn voice_replay_position_ms(&self) -> Option<i32> {
        let (replay, elapsed, voice_at) = self.replaying()?;
        let t = elapsed - voice_at;
        (0..i64::from(replay.overlay.voice_ms()))
            .contains(&t)
            .then(|| replay.overlay.cue_in_ms.wrapping_add(t as i32))
    }

    fn play_overlay(&self, host: &PlaylistEntry, overlay: &VoiceOverlayDto, lead_in_ms: i32) -> Result<()> {
        let voice_at = host.cue_in_ms().saturating_add(overlay.offset_ms);
        let replay = Replay {
            overlay: overlay.clone(),
            host_start_ms: host.cue_in_ms().max(voice_at.saturating_sub(lead_in_ms.max(0))),
            started_at: self.now_ms(),
        };
        lock(&self.inner).replay = Some(replay);
        Ok(())
    }

    fn stop_replay(&self) {
        lock(&self.inner).replay = None;
    }
}

impl Drop for DemoVoiceOverSession {
    fn drop(&mut self) {
        if !matches!(self.state(), VoiceTrackState::Done | VoiceTrackState::Cancelled) {
            self.cancel();
        }
    }
}
