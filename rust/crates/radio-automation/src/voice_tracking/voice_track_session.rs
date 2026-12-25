//! Porte de `VoiceTrackSession.cs`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use radio_audio::{AudioError, TimeSpan};
use radio_contracts::DateTime;

use crate::clock::{Clock, DateTimeSpans, SystemClock};
use crate::event::Event;
use crate::playlist_model::PlaylistEntry;
use crate::sync::lock;
use crate::voice_tracking::voice_track_contracts::{
    RecordingResult, VoiceTrack, VoiceTrackAudio, VoiceTrackOptions, VoiceTrackPlanResult, VoiceTrackState, VoiceTrackTimeline,
};
use crate::voice_tracking::voice_track_planner;

pub(crate) const STOP_FADE: TimeSpan = TimeSpan::from_millis(300);

/// Session de voice tracking entre deux elements, ou sur un seul : machine a etats pilotee par l'operateur, qui commande le bus d'ecoute et l'enregistreur via
/// [`VoiceTrackAudio`] et memorise la chronologie (position du precedent au debut de la voix, offset du lancement du suivant) pour construire le plan avec
/// [`voice_track_planner`]. Sans precedent, `start_preview` est ignore (la prise demarre seule) ; sans suivant, `start_next` est ignore (la voix s'arrete au STOP).
/// Thread-safe par verrou simple ; `state_changed` est leve hors verrou. L'objet audio appartient a l'appelant.
///
/// Laisser tomber une session encore active l'abandonne (`Dispose` en C#).
pub struct VoiceTrackSession {
    previous: Option<PlaylistEntry>,
    next: Option<PlaylistEntry>,
    audio: Arc<dyn VoiceTrackAudio>,
    recording_file_path: PathBuf,
    options: VoiceTrackOptions,
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
    state_changed: Event<VoiceTrackState>,
}

struct Inner {
    state: VoiceTrackState,
    previous_position_at_record_start_ms: Option<i32>,
    next_start_offset_ms: Option<i32>,
    record_start_utc: DateTime,
    final_elapsed: TimeSpan,
    plan: Option<VoiceTrackPlanResult>,
}

pub(crate) fn check_recording_path(path: &Path) -> Result<(), AudioError> {
    if path.to_string_lossy().trim().is_empty() {
        return Err(AudioError::InvalidArgument("Chemin du fichier d'enregistrement requis.".to_owned()));
    }
    Ok(())
}

/// Si une prise est a jeter, arrete l'enregistreur (s'il tourne encore) et supprime le fichier ; coupe le bus d'ecoute dans tous les cas. Rend la duree de la prise jetee.
/// Aucune erreur pour l'enregistreur ou le fichier (ils peuvent avoir deja echoue). Le fichier n'est touche que si une prise a ete lancee : on ne supprime pas ce qu'on n'a
/// pas cree.
pub(crate) fn abandon(audio: &dyn VoiceTrackAudio, path: &Path, discard_recording: bool) -> Option<TimeSpan> {
    let elapsed = discard_recording.then(|| {
        let recorder = audio.recorder();
        let elapsed = recorder.elapsed();
        if recorder.is_recording() {
            let _ = recorder.stop(); // il peut avoir deja echoue : on supprime quand meme
        }
        let _ = std::fs::remove_file(path); // verrouille ou deja supprime : sans consequence pour l'operateur
        elapsed
    });
    audio.stop_all(STOP_FADE);
    elapsed
}

impl VoiceTrackSession {
    /// Au moins un des deux elements est obligatoire.
    pub fn new(
        previous: Option<PlaylistEntry>,
        next: Option<PlaylistEntry>,
        audio: Arc<dyn VoiceTrackAudio>,
        recording_file_path: impl Into<PathBuf>,
        options: VoiceTrackOptions,
    ) -> Result<Self, AudioError> {
        Self::with_clock(previous, next, audio, recording_file_path, options, Arc::new(SystemClock))
    }

    pub fn with_clock(
        previous: Option<PlaylistEntry>,
        next: Option<PlaylistEntry>,
        audio: Arc<dyn VoiceTrackAudio>,
        recording_file_path: impl Into<PathBuf>,
        options: VoiceTrackOptions,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, AudioError> {
        voice_track_planner::check_neighbors(previous.as_ref(), next.as_ref()).map_err(|e| AudioError::InvalidArgument(e.0))?;
        let recording_file_path = recording_file_path.into();
        check_recording_path(&recording_file_path)?;
        Ok(VoiceTrackSession {
            previous,
            next,
            audio,
            recording_file_path,
            options,
            clock,
            inner: Mutex::new(Inner {
                state: VoiceTrackState::Idle,
                previous_position_at_record_start_ms: None,
                next_start_offset_ms: None,
                record_start_utc: DateTime::MIN,
                final_elapsed: TimeSpan::ZERO,
                plan: None,
            }),
            state_changed: Event::new(),
        })
    }

    /// Bus d'ecoute et enregistreur de la session.
    pub fn audio(&self) -> &Arc<dyn VoiceTrackAudio> {
        &self.audio
    }

    /// Position (ms dans le precedent) au moment ou l'enregistrement a demarre ; `None` si le precedent n'etait pas joue.
    pub fn previous_position_at_record_start_ms(&self) -> Option<i32> {
        lock(&self.inner).previous_position_at_record_start_ms
    }

    /// Offset (ms depuis le debut de l'enregistrement) du lancement du suivant ; `None` s'il n'a pas ete lance.
    pub fn next_start_offset_in_recording_ms(&self) -> Option<i32> {
        lock(&self.inner).next_start_offset_ms
    }

    /// Plan construit par `stop`, `None` tant que la session n'est pas terminee.
    pub fn plan(&self) -> Option<VoiceTrackPlanResult> {
        lock(&self.inner).plan.clone()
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

    fn elapsed_since_record_start_ms(&self, record_start_utc: DateTime) -> i32 {
        let mut elapsed = self.clock.utc_now().since(record_start_utc);
        if elapsed <= TimeSpan::ZERO {
            elapsed = self.audio.recorder().elapsed(); // horloge non avancee : on se rabat sur l'enregistreur
        }
        elapsed.total_milliseconds().max(0.0) as i32
    }

    fn finish(&self, inner: &mut Inner, recording: &RecordingResult) -> Result<VoiceTrackPlanResult, AudioError> {
        inner.final_elapsed = TimeSpan::from_millis(recording.duration_ms.max(0).into());
        self.audio.stop_all(STOP_FADE);
        let timeline = VoiceTrackTimeline {
            previous_position_at_record_start_ms: inner.previous_position_at_record_start_ms,
            next_start_offset_in_recording_ms: inner.next_start_offset_ms,
            recording_duration_ms: recording.duration_ms,
        };
        let plan = voice_track_planner::build(self.previous.as_ref(), self.next.as_ref(), recording, timeline, &self.options)
            .map_err(|e| AudioError::InvalidArgument(e.0))?;
        inner.plan = Some(plan.clone());
        Ok(plan)
    }
}

impl VoiceTrack for VoiceTrackSession {
    fn previous(&self) -> Option<&PlaylistEntry> {
        self.previous.as_ref()
    }

    fn next(&self) -> Option<&PlaylistEntry> {
        self.next.as_ref()
    }

    fn state(&self) -> VoiceTrackState {
        lock(&self.inner).state
    }

    fn state_changed(&self) -> &Event<VoiceTrackState> {
        &self.state_changed
    }

    fn start_preview(&self) -> Result<(), AudioError> {
        let inner = lock(&self.inner);
        if let Some(previous) = self.previous.as_ref().filter(|_| inner.state == VoiceTrackState::Idle) {
            let start = previous.next_start_ms() - self.options.preroll_ms.max(0);
            self.audio.play_previous(previous, start.max(previous.cue_in_ms()))?;
            self.transition(inner, VoiceTrackState::Previewing);
        }
        Ok(())
    }

    fn start_recording(&self) -> Result<(), AudioError> {
        let mut inner = lock(&self.inner);
        inner.previous_position_at_record_start_ms = match inner.state {
            VoiceTrackState::Idle => None,
            VoiceTrackState::Previewing => self.audio.previous_position_ms(),
            _ => return Ok(()),
        };
        self.audio.recorder().start(&self.recording_file_path)?;
        inner.record_start_utc = self.clock.utc_now();
        self.transition(inner, VoiceTrackState::Recording);
        Ok(())
    }

    fn start_next(&self) -> Result<(), AudioError> {
        let mut inner = lock(&self.inner);
        if let Some(next) = self.next.as_ref().filter(|_| inner.state == VoiceTrackState::Recording) {
            inner.next_start_offset_ms = Some(self.elapsed_since_record_start_ms(inner.record_start_utc));
            self.audio.play_next(next)?;
            self.transition(inner, VoiceTrackState::RecordingWithNext);
        }
        Ok(())
    }

    /// Une fois la session terminee, rend le meme plan. Si le fichier n'a pas pu etre finalise (disque plein, peripherique perdu...), la prise est perdue : la session ne reste
    /// pas en enregistrement avec le bus d'ecoute qui tourne, elle est nettoyee comme par `cancel`, puis l'erreur remonte.
    fn stop(&self) -> Result<VoiceTrackPlanResult, AudioError> {
        let mut inner = lock(&self.inner);
        let nothing = |why: &str| Err(AudioError::InvalidOperation(why.to_owned()));
        match inner.state {
            VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext => {}
            VoiceTrackState::Cancelled => return nothing("la session a été annulée"),
            _ => return inner.plan.clone().map_or_else(|| nothing("rien n'a été enregistré"), Ok),
        }
        match self.audio.recorder().stop() {
            Ok(recording) => {
                let plan = self.finish(&mut inner, &recording)?;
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
        let recording = match inner.state {
            VoiceTrackState::Done | VoiceTrackState::Cancelled => return,
            VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext => true,
            VoiceTrackState::Idle | VoiceTrackState::Previewing => false,
        };
        self.abandon(&mut inner, recording || self.audio.recorder().is_recording());
        self.transition(inner, VoiceTrackState::Cancelled);
    }

    // Lecture a 25 Hz par l'interface : deleguee au bus d'ecoute et a l'enregistreur.
    fn previous_position_ms(&self) -> Option<i32> {
        self.audio.previous_position_ms()
    }

    fn next_position_ms(&self) -> Option<i32> {
        self.audio.next_position_ms()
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

impl Drop for VoiceTrackSession {
    fn drop(&mut self) {
        if self.state() != VoiceTrackState::Idle {
            self.cancel();
        }
    }
}
