//! Porte de `VoiceOverSession.cs`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use radio_audio::{AudioError, FadeShapes, TimeSpan};
use radio_contracts::voice_overlay_rules;

use crate::event::Event;
use crate::playlist_model::PlaylistEntry;
use crate::sync::lock;
use crate::voice_tracking::voice_overlay_planner::{self, VoiceOverlayPlanResult, VoiceOverlaySound};
use crate::voice_tracking::voice_track_contracts::{VoiceTrackAudio, VoiceTrackOptions, VoiceTrackState};
use crate::voice_tracking::voice_track_session::{STOP_FADE, abandon, check_recording_path};

/// Prise d'une voix posee PENDANT un element (complement ADR-0014 du 2026-10-01) ; `IVoiceOverSession` en C# : ecoute de l'hote depuis la position choisie, prise (l'hote
/// baisse au casque comme il baissera a l'antenne), arret => plan ([`voice_overlay_planner`]). Consommee par la fenetre « voice track pendant » du poste.
pub trait VoiceOver: Send + Sync {
    fn host(&self) -> &PlaylistEntry;
    fn state(&self) -> VoiceTrackState;
    fn state_changed(&self) -> &Event<VoiceTrackState>;

    /// L'hote joue au casque depuis `from_file_ms` (ms dans son fichier). Au repos seulement.
    fn start_preview(&self, from_file_ms: i32) -> Result<(), AudioError>;
    /// Arrete l'ecoute et revient au repos.
    fn stop_preview(&self);
    /// Ouvre le micro ; si l'hote joue, sa position est retenue (decalage de la voix) et il descend selon le reglage.
    fn start_recording(&self, sound: &VoiceOverlaySound) -> Result<(), AudioError>;
    /// Arrete tout, finalise le fichier et construit le plan ; sans ecoute, la voix part a `fallback_offset_ms`.
    fn stop(&self, fallback_offset_ms: i32, sound: &VoiceOverlaySound) -> Result<VoiceOverlayPlanResult, AudioError>;
    fn cancel(&self);

    fn host_position_ms(&self) -> Option<i32>;
    fn recording_elapsed(&self) -> TimeSpan;
    fn input_peak_dbfs(&self) -> f64;
    fn gain_reduction_db(&self) -> f64;
    fn gate_open(&self) -> bool;
}

/// Session reelle de voix posee : l'audio du studio ([`VoiceTrackAudio`], l'hote joue comme un « precedent » sur le bus d'ecoute) et son enregistreur ; la baisse a l'ecoute passe
/// par [`VoiceTrackAudio::monitor_duck`] quand l'audio la sait. Machine a etats Idle → Previewing → Recording → Done (ou Cancelled), thread-safe par verrou ; `state_changed` est
/// leve hors verrou. L'objet audio appartient a l'appelant.
///
/// Laisser tomber une session encore active l'abandonne (`Dispose` en C#).
pub struct VoiceOverSession {
    host: PlaylistEntry,
    audio: Arc<dyn VoiceTrackAudio>,
    recording_file_path: PathBuf,
    options: VoiceTrackOptions,
    inner: Mutex<Inner>,
    state_changed: Event<VoiceTrackState>,
}

struct Inner {
    state: VoiceTrackState,
    host_position_at_record_start_ms: Option<i32>,
    final_elapsed: TimeSpan,
}

impl VoiceOverSession {
    pub fn new(
        host: PlaylistEntry,
        audio: Arc<dyn VoiceTrackAudio>,
        recording_file_path: impl Into<PathBuf>,
        options: VoiceTrackOptions,
    ) -> Result<Self, AudioError> {
        let recording_file_path = recording_file_path.into();
        check_recording_path(&recording_file_path)?;
        Ok(VoiceOverSession {
            host,
            audio,
            recording_file_path,
            options,
            inner: Mutex::new(Inner {
                state: VoiceTrackState::Idle,
                host_position_at_record_start_ms: None,
                final_elapsed: TimeSpan::ZERO,
            }),
            state_changed: Event::new(),
        })
    }

    /// Audio du studio (le poste y retrouve la reecoute et l'onde en direct).
    pub fn audio(&self) -> &Arc<dyn VoiceTrackAudio> {
        &self.audio
    }

    /// Position de l'hote (ms fichier) au debut de la prise ; `None` s'il n'etait pas ecoute.
    pub fn host_position_at_record_start_ms(&self) -> Option<i32> {
        lock(&self.inner).host_position_at_record_start_ms
    }

    /// Range le nouvel etat, rend le verrou, puis annonce.
    fn transition(&self, mut inner: MutexGuard<'_, Inner>, state: VoiceTrackState) {
        inner.state = state;
        drop(inner);
        self.state_changed.raise(&state);
    }

    fn abandon(&self, inner: &mut Inner, discard_recording: bool) {
        if let Some(elapsed) = abandon(self.audio.as_ref(), &self.recording_file_path, discard_recording) {
            inner.final_elapsed = elapsed;
        }
    }
}

impl VoiceOver for VoiceOverSession {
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
        let inner = lock(&self.inner);
        if inner.state == VoiceTrackState::Idle {
            let (first, last) = (self.host.cue_in_ms(), self.host.cue_out_ms() - 1);
            self.audio.play_previous(&self.host, from_file_ms.clamp(first, last.max(first)))?;
            self.transition(inner, VoiceTrackState::Previewing);
        }
        Ok(())
    }

    fn stop_preview(&self) {
        let inner = lock(&self.inner);
        if inner.state == VoiceTrackState::Previewing {
            self.audio.stop_all(STOP_FADE);
            self.transition(inner, VoiceTrackState::Idle);
        }
    }

    fn start_recording(&self, sound: &VoiceOverlaySound) -> Result<(), AudioError> {
        let mut inner = lock(&self.inner);
        let host_playing = match inner.state {
            VoiceTrackState::Idle => false,
            VoiceTrackState::Previewing => true,
            _ => return Ok(()),
        };
        inner.host_position_at_record_start_ms = if host_playing { self.audio.previous_position_ms() } else { None };
        self.audio.recorder().start(&self.recording_file_path)?;
        // A l'ecoute comme a l'antenne : l'hote descend sous la voix des que le micro s'ouvre.
        if let Some(duck) = self.audio.monitor_duck().filter(|_| host_playing && sound.duck_db < -0.05) {
            let gain = FadeShapes::db_to_linear(voice_overlay_rules::clamp_duck(sound.duck_db) as f32);
            duck.duck_previous(gain, voice_overlay_rules::clamp_fade(sound.duck_down_ms));
        }
        self.transition(inner, VoiceTrackState::Recording);
        Ok(())
    }

    fn stop(&self, fallback_offset_ms: i32, sound: &VoiceOverlaySound) -> Result<VoiceOverlayPlanResult, AudioError> {
        let mut inner = lock(&self.inner);
        if inner.state != VoiceTrackState::Recording {
            let why = if inner.state == VoiceTrackState::Cancelled {
                "la session a été annulée"
            } else {
                "rien n'a été enregistré"
            };
            return Err(AudioError::InvalidOperation(why.to_owned()));
        }
        match self.audio.recorder().stop() {
            Ok(recording) => {
                inner.final_elapsed = TimeSpan::from_millis(recording.duration_ms.max(0).into());
                self.audio.stop_all(STOP_FADE);
                let position = inner.host_position_at_record_start_ms;
                let plan = voice_overlay_planner::build(&self.host, &recording, position, fallback_offset_ms, sound, &self.options);
                self.transition(inner, VoiceTrackState::Done);
                Ok(plan)
            }
            Err(error) => {
                self.abandon(&mut inner, true);
                self.transition(inner, VoiceTrackState::Cancelled);
                Err(error)
            }
        }
    }

    fn cancel(&self) {
        let mut inner = lock(&self.inner);
        if matches!(inner.state, VoiceTrackState::Done | VoiceTrackState::Cancelled) {
            return;
        }
        let discard = inner.state == VoiceTrackState::Recording || self.audio.recorder().is_recording();
        self.abandon(&mut inner, discard);
        self.transition(inner, VoiceTrackState::Cancelled);
    }

    fn host_position_ms(&self) -> Option<i32> {
        self.audio.previous_position_ms()
    }

    fn recording_elapsed(&self) -> TimeSpan {
        let recorder = self.audio.recorder();
        if recorder.is_recording() {
            recorder.elapsed()
        } else {
            lock(&self.inner).final_elapsed
        }
    }

    fn input_peak_dbfs(&self) -> f64 {
        self.audio.recorder().input_peak_dbfs()
    }

    fn gain_reduction_db(&self) -> f64 {
        self.audio.recorder().gain_reduction_db()
    }

    fn gate_open(&self) -> bool {
        self.audio.recorder().gate_open()
    }
}

impl Drop for VoiceOverSession {
    fn drop(&mut self) {
        if self.state() != VoiceTrackState::Idle {
            self.cancel();
        }
    }
}
