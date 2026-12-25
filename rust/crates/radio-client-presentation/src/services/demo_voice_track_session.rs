//! Voice tracking de demonstration, sans micro ni moteur audio. Porte de `DemoVoiceTrackSession.cs`.

use std::f64::consts::PI;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use radio_audio::{AudioError, AudioFormat, TimeSpan};
use radio_automation::voice_tracking::{
    RecordingResult, VoiceTrack, VoiceTrackOptions, VoiceTrackPlanResult, VoiceTrackState, VoiceTrackTimeline, voice_track_planner,
};
use radio_automation::{Event, PlaylistEntry};
use radio_client_core::Result;
use radio_client_core::voice_track_studio::{VoiceTrackLiveWave, VoiceTrackReplay, VoiceTrackReplayRequest};
use uuid::Uuid;

use crate::support::lock;

const DEMO_FILE_MS: i32 = 2000;
pub(crate) const DEMO_WARNING: &str = "Session de démonstration : le fichier produit est 2 s de silence.";

/// Positions du precedent et du suivant, duree de la prise et niveaux simules sur une horloge, entre deux elements ou sur un seul. `stop` passe par le vrai planificateur
/// (rognage, segue, marqueurs revises), sur un WAV de 2 s de silence ecrit dans le dossier temporaire ; reecoute et onde en direct simulees. Sert a la maquette et quand le
/// micro n'est pas disponible. Laisser tomber une session encore active l'abandonne.
#[derive(Debug)]
pub struct DemoVoiceTrackSession {
    previous: Option<PlaylistEntry>,
    next: Option<PlaylistEntry>,
    options: VoiceTrackOptions,
    previous_start_ms: i32,
    clock: Instant,
    inner: Mutex<Inner>,
    state_changed: Event<VoiceTrackState>,
}

/// Instants en ms de l'horloge de la session.
#[derive(Debug)]
struct Inner {
    state: VoiceTrackState,
    preview_started_at: Option<i64>,
    record_started_at: Option<i64>,
    record_stopped_at: Option<i64>,
    next_started_at: Option<i64>,
    previous_position_at_record_start: Option<i32>,
    file_path: Option<PathBuf>,
    replay: Option<(VoiceTrackReplayRequest, i64)>,
}

impl Inner {
    fn is_recording(&self) -> bool {
        matches!(self.state, VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext)
    }
}

impl DemoVoiceTrackSession {
    /// Erreur sans precedent ni suivant.
    pub fn new(
        previous: Option<PlaylistEntry>,
        next: Option<PlaylistEntry>,
        options: Option<VoiceTrackOptions>,
    ) -> Result<Self, AudioError> {
        if previous.is_none() && next.is_none() {
            return Err(AudioError::InvalidArgument(
                "Un voice track se pose sur au moins un élément (précédent ou suivant).".to_owned(),
            ));
        }
        let options = options.unwrap_or_default();
        let previous_start_ms = previous
            .as_ref()
            .map_or(0, |p| p.cue_in_ms().max(p.next_start_ms().wrapping_sub(options.preroll_ms)));
        Ok(DemoVoiceTrackSession {
            previous,
            next,
            options,
            previous_start_ms,
            clock: Instant::now(),
            inner: Mutex::new(Inner {
                state: VoiceTrackState::Idle,
                preview_started_at: None,
                record_started_at: None,
                record_stopped_at: None,
                next_started_at: None,
                previous_position_at_record_start: None,
                file_path: None,
                replay: None,
            }),
            state_changed: Event::new(),
        })
    }

    pub fn is_recording(&self) -> bool {
        lock(&self.inner).is_recording()
    }

    fn now_ms(&self) -> i64 {
        elapsed_ms(self.clock)
    }

    fn previous_at(&self, inner: &Inner, now: i64) -> Option<i32> {
        let previous = self.previous.as_ref()?;
        let started = inner.preview_started_at?;
        if matches!(
            inner.state,
            VoiceTrackState::Idle | VoiceTrackState::Done | VoiceTrackState::Cancelled
        ) {
            return None;
        }
        // Le precedent descend des que la voix commence.
        if inner
            .record_started_at
            .is_some_and(|r| now - r >= i64::from(self.options.previous_fade_out_ms))
        {
            return None;
        }
        position(self.previous_start_ms, now - started, previous.cue_out_ms())
    }

    /// La reecoute en cours et le temps ecoule ; `None` quand elle est finie.
    fn replaying<T>(&self, read: impl FnOnce(&VoiceTrackReplayRequest, i64) -> Option<T>) -> Option<T> {
        let inner = lock(&self.inner);
        let (request, started) = inner.replay.as_ref()?;
        let elapsed = self.now_ms() - started;
        if elapsed < replay_total_ms(request) {
            read(request, elapsed)
        } else {
            None
        }
    }
}

/// Position `start + elapsed` dans un fichier, tant qu'elle est avant la fin.
pub(crate) fn position(start_ms: i32, elapsed: i64, end_ms: i32) -> Option<i32> {
    i32::try_from(i64::from(start_ms) + elapsed).ok().filter(|p| *p < end_ms)
}

pub(crate) fn elapsed_ms(clock: Instant) -> i64 {
    i64::try_from(clock.elapsed().as_millis()).unwrap_or(i64::MAX)
}

fn lead_ms(r: &VoiceTrackReplayRequest) -> i64 {
    if r.previous.is_some() { i64::from(r.lead_in_ms.max(0)) } else { 0 }
}

/// Duree de la voix et depart du suivant dans elle.
fn voice_and_segue_ms(r: &VoiceTrackReplayRequest) -> (i64, i64) {
    let vt = &r.voice_track;
    let voice = (i64::from(vt.cue_out_ms()) - i64::from(vt.cue_in_ms())).max(0);
    let segue = i64::from(vt.cues.segue_ms.unwrap_or(vt.cue_out_ms())) - i64::from(vt.cue_in_ms());
    (voice, segue.clamp(0, voice))
}

/// Amorce, puis la voix, puis le suivant jusqu'a `stop_after_next_ms` (ou la fin de la voix seule).
fn replay_total_ms(r: &VoiceTrackReplayRequest) -> i64 {
    let (voice, segue) = voice_and_segue_ms(r);
    let rest = voice - segue;
    let after_voice = if r.next.is_some() {
        rest.max(i64::from(r.stop_after_next_ms.max(0))) - rest
    } else {
        500
    };
    lead_ms(r) + voice + after_voice
}

/// Crete simulee de type parole : phrases de 2,5 s, une pause sur trois, ondulation lente et rapide.
pub(crate) fn speech_peak_dbfs(t: f64) -> f64 {
    let wave = |hz: f64| (2.0 * PI * hz * t).sin();
    if (t / 2.5) as i32 % 3 == 2 {
        -52.0 + 2.0 * wave(7.0)
    } else {
        -18.0 + 8.0 * wave(0.9) + 4.0 * wave(3.1)
    }
}

/// Onde en direct : cette crete, avec le grain d'une voix (syllabes a 6 Hz).
pub(crate) fn speech_wave(t: f64) -> f32 {
    let syllable = 0.55 + 0.45 * (2.0 * PI * 3.0 * t).sin().abs();
    (10f64.powf(speech_peak_dbfs(t) / 20.0) * syllable) as f32
}

/// La prise simulee : 150 ms de silence de tete, 250 de fin.
pub(crate) fn demo_recording(file: &Path, recording_ms: i32) -> RecordingResult {
    RecordingResult {
        file_path: file.to_string_lossy().into_owned(),
        duration_ms: recording_ms,
        leading_silence_ms: recording_ms.min(150),
        trailing_silence_ms: recording_ms.min(250),
        peak_dbfs: -12.0,
        format: AudioFormat::STUDIO48,
    }
}

pub(crate) fn demo_silence_wav() -> Result<PathBuf, AudioError> {
    write_silence_wav(DEMO_FILE_MS).map_err(|source| AudioError::Io {
        context: "Fichier de démonstration".to_owned(),
        source,
    })
}

pub(crate) fn demo_warnings(warnings: Vec<String>) -> Vec<String> {
    std::iter::once(DEMO_WARNING.to_owned()).chain(warnings).collect()
}

/// WAV PCM 16 bits, 48 kHz stereo, silence, dans le dossier temporaire.
pub fn write_silence_wav(duration_ms: i32) -> io::Result<PathBuf> {
    const BITS: u16 = 16;
    let format = AudioFormat::STUDIO48;
    let block_align = format.channels as u16 * BITS / 8;
    let frames = format.frames_from_duration(TimeSpan::from_millis(duration_ms.into())).max(0) as u32;
    let data_bytes = frames * u32::from(block_align);
    let path = std::env::temp_dir().join(format!("radio-vt-demo-{}.wav", Uuid::new_v4().simple()));
    let mut w = BufWriter::new(File::create_new(&path)?);
    w.write_all(b"RIFF")?;
    w.write_all(&(36 + data_bytes).to_le_bytes())?;
    w.write_all(b"WAVEfmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?;
    w.write_all(&(format.channels as u16).to_le_bytes())?;
    w.write_all(&format.sample_rate.to_le_bytes())?;
    w.write_all(&(format.sample_rate * u32::from(block_align)).to_le_bytes())?;
    w.write_all(&block_align.to_le_bytes())?;
    w.write_all(&BITS.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_bytes.to_le_bytes())?;
    w.write_all(&vec![0; data_bytes as usize])?;
    w.flush()?;
    Ok(path)
}

impl VoiceTrack for DemoVoiceTrackSession {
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
        {
            let mut inner = lock(&self.inner);
            if inner.state != VoiceTrackState::Idle {
                return Err(AudioError::InvalidOperation("L'écoute ne peut démarrer qu'au repos.".to_owned()));
            }
            // Rien a ecouter : la prise demarre seule.
            if self.previous.is_none() {
                return Ok(());
            }
            inner.preview_started_at = Some(self.now_ms());
            inner.state = VoiceTrackState::Previewing;
        }
        self.state_changed.raise(&VoiceTrackState::Previewing);
        Ok(())
    }

    fn start_recording(&self) -> Result<(), AudioError> {
        {
            let mut inner = lock(&self.inner);
            if !matches!(inner.state, VoiceTrackState::Idle | VoiceTrackState::Previewing) {
                return Err(AudioError::InvalidOperation(
                    "Un enregistrement est déjà en cours ou terminé.".to_owned(),
                ));
            }
            let now = self.now_ms();
            inner.previous_position_at_record_start = self.previous_at(&inner, now);
            inner.record_started_at = Some(now);
            inner.state = VoiceTrackState::Recording;
        }
        self.state_changed.raise(&VoiceTrackState::Recording);
        Ok(())
    }

    fn start_next(&self) -> Result<(), AudioError> {
        {
            let mut inner = lock(&self.inner);
            if inner.state != VoiceTrackState::Recording {
                return Err(AudioError::InvalidOperation(
                    "Le suivant ne peut être lancé que pendant l'enregistrement.".to_owned(),
                ));
            }
            if self.next.is_none() {
                return Ok(());
            }
            inner.next_started_at = Some(self.now_ms());
            inner.state = VoiceTrackState::RecordingWithNext;
        }
        self.state_changed.raise(&VoiceTrackState::RecordingWithNext);
        Ok(())
    }

    fn stop(&self) -> Result<VoiceTrackPlanResult, AudioError> {
        let plan = {
            let mut inner = lock(&self.inner);
            let Some(start) = inner.record_started_at.filter(|_| inner.is_recording()) else {
                return Err(AudioError::InvalidOperation("Aucun enregistrement en cours.".to_owned()));
            };
            let now = self.now_ms();
            inner.record_stopped_at = Some(now);
            let recording_ms = (now - start) as i32;
            let file = demo_silence_wav()?;
            let recording = demo_recording(&file, recording_ms);
            inner.file_path = Some(file);
            // Le vrai planificateur, sur une prise de la duree reelle : seul le fichier est un silence de 2 s.
            let timeline = VoiceTrackTimeline {
                previous_position_at_record_start_ms: inner.previous_position_at_record_start,
                next_start_offset_in_recording_ms: inner.next_started_at.map(|n| (n - start) as i32),
                recording_duration_ms: recording_ms,
            };
            let mut plan = voice_track_planner::build(self.previous.as_ref(), self.next.as_ref(), &recording, timeline, &self.options)
                .map_err(|e| AudioError::InvalidArgument(e.0))?;
            plan.warnings = demo_warnings(plan.warnings);
            plan.voice_track.note = Some("démo".to_owned());
            inner.state = VoiceTrackState::Done;
            plan
        };
        self.state_changed.raise(&VoiceTrackState::Done);
        Ok(plan)
    }

    fn cancel(&self) {
        {
            let mut inner = lock(&self.inner);
            if inner.state == VoiceTrackState::Cancelled {
                return;
            }
            inner.replay = None;
            if let Some(file) = inner.file_path.take() {
                // Un fichier encore ouvert par un player reste au nettoyage du dossier temporaire.
                let _ = fs::remove_file(file);
            }
            let now = self.now_ms();
            inner.record_stopped_at.get_or_insert(now);
            inner.state = VoiceTrackState::Cancelled;
        }
        self.state_changed.raise(&VoiceTrackState::Cancelled);
    }

    fn previous_position_ms(&self) -> Option<i32> {
        self.previous_at(&lock(&self.inner), self.now_ms())
    }

    fn next_position_ms(&self) -> Option<i32> {
        let next = self.next.as_ref()?;
        let inner = lock(&self.inner);
        let started = inner.next_started_at?;
        if matches!(inner.state, VoiceTrackState::Done | VoiceTrackState::Cancelled) {
            return None;
        }
        position(next.cue_in_ms(), self.now_ms() - started, next.cue_out_ms())
    }

    fn recording_elapsed(&self) -> TimeSpan {
        let inner = lock(&self.inner);
        let elapsed = inner
            .record_started_at
            .map(|r| inner.record_stopped_at.unwrap_or_else(|| self.now_ms()) - r);
        TimeSpan::from_millis(elapsed.unwrap_or(0))
    }

    fn input_peak_dbfs(&self) -> f64 {
        if self.is_recording() {
            speech_peak_dbfs(self.recording_elapsed().total_seconds())
        } else {
            -60.0
        }
    }

    fn gain_reduction_db(&self) -> f64 {
        ((self.input_peak_dbfs() + 14.0) * 0.6).max(0.0)
    }

    fn gate_open(&self) -> bool {
        self.input_peak_dbfs() > -45.0
    }
}

impl VoiceTrackLiveWave for DemoVoiceTrackSession {
    fn take_peak(&self) -> f32 {
        if self.is_recording() {
            speech_wave(self.recording_elapsed().total_seconds())
        } else {
            0.0
        }
    }
}

/// Positions deroulees sur l'horloge, comme si les trois players etaient chaines.
impl VoiceTrackReplay for DemoVoiceTrackSession {
    fn is_replaying(&self) -> bool {
        self.replaying(|_, _| Some(())).is_some()
    }

    fn previous_position_ms(&self) -> Option<i32> {
        self.replaying(|r, elapsed| {
            let previous = r.previous.as_ref()?;
            let cues = r.previous_cues.as_ref().unwrap_or(&previous.cues);
            let segue = i64::from(cues.segue_ms.unwrap_or(previous.cue_out_ms()));
            let fade = i64::from(cues.fade_out_ms.unwrap_or(previous.fade_out_ms));
            let lead = i64::from(r.lead_in_ms.max(0));
            if elapsed > lead + fade {
                return None;
            }
            i32::try_from(segue - lead + elapsed).ok().filter(|p| *p < previous.cue_out_ms())
        })
    }

    fn voice_position_ms(&self) -> Option<i32> {
        self.replaying(|r, elapsed| {
            let t = elapsed - lead_ms(r);
            if t < 0 {
                None
            } else {
                position(r.voice_track.cue_in_ms(), t, r.voice_track.cue_out_ms())
            }
        })
    }

    fn next_position_ms(&self) -> Option<i32> {
        self.replaying(|r, elapsed| {
            let next = r.next.as_ref()?;
            let t = elapsed - lead_ms(r) - voice_and_segue_ms(r).1;
            if t < 0 {
                None
            } else {
                position(next.cue_in_ms(), t, next.cue_out_ms())
            }
        })
    }

    fn play_result(&self, request: &VoiceTrackReplayRequest) -> Result<()> {
        lock(&self.inner).replay = Some((request.clone(), self.now_ms()));
        Ok(())
    }

    fn stop_replay(&self) {
        lock(&self.inner).replay = None;
    }
}

impl Drop for DemoVoiceTrackSession {
    fn drop(&mut self) {
        if !matches!(self.state(), VoiceTrackState::Done | VoiceTrackState::Cancelled) {
            self.cancel();
        }
    }
}
