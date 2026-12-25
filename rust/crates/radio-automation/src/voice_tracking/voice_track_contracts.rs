//! Porte de `VoiceTrackContracts.cs`.

use std::path::Path;

use radio_audio::{AudioError, AudioFormat, TimeSpan};
use radio_contracts::CuePointsDto;

use crate::event::Event;
use crate::playlist_model::PlaylistEntry;

/// Resultat d'un enregistrement termine (fichier WAV finalise, pret a etre lu par le moteur).
#[derive(Clone, Debug, PartialEq)]
pub struct RecordingResult {
    pub file_path: String,
    pub duration_ms: i32,
    pub leading_silence_ms: i32,
    pub trailing_silence_ms: i32,
    pub peak_dbfs: f64,
    pub format: AudioFormat,
}

/// Enregistreur de voix : entree audio -> gate + compression legere -> fichier WAV (`IVoiceRecorder` en C#). L'implementation est
/// [`radio_audio::recording`], adaptee cote client ; bouchon dans les tests. Les niveaux sont lus a 25 Hz par l'interface.
pub trait VoiceTrackRecorder: Send + Sync {
    fn is_recording(&self) -> bool;
    fn elapsed(&self) -> TimeSpan;
    /// Crete instantanee de l'entree en dBFS (-inf = silence).
    fn input_peak_dbfs(&self) -> f64;
    fn gain_reduction_db(&self) -> f64;
    fn gate_open(&self) -> bool;
    fn start(&self, file_path: &Path) -> Result<(), AudioError>;
    /// Arrete et finalise le fichier. Erreur si rien n'est en cours.
    fn stop(&self) -> Result<RecordingResult, AudioError>;
}

/// Ce que la session de voice tracking commande au moteur audio : lecture de la fin du precedent et du debut du suivant sur le bus d'ecoute du studio (jamais l'antenne),
/// enregistreur. Implementation reelle cote client (players + micro), bouchon dans les tests de la session. Une session appelle ces methodes sous son verrou : elles ne
/// doivent pas la rappeler.
pub trait VoiceTrackAudio: Send + Sync {
    /// Joue l'element precedent a partir de `start_ms` (ms dans le fichier) sur le bus d'ecoute.
    fn play_previous(&self, previous: &PlaylistEntry, start_ms: i32) -> Result<(), AudioError>;
    /// Joue l'element suivant depuis son cue-in sur le bus d'ecoute.
    fn play_next(&self, next: &PlaylistEntry) -> Result<(), AudioError>;
    fn stop_all(&self, fade: TimeSpan);
    /// Position courante dans le fichier precedent (ms), `None` si arrete ou termine.
    fn previous_position_ms(&self) -> Option<i32>;
    fn next_position_ms(&self) -> Option<i32>;
    fn recorder(&self) -> &dyn VoiceTrackRecorder;
    /// Baisse de l'ecoute, si cet audio la sait ; sinon la session reste sans baisse a l'ecoute.
    fn monitor_duck(&self) -> Option<&dyn VoiceMonitorDuck> {
        None
    }
}

/// Baisse de l'ecoute pendant une prise (complement ADR-0014 du 2026-10-01) : l'animateur entend au casque ce qui passera a l'antenne.
pub trait VoiceMonitorDuck: Send + Sync {
    /// Ce qui joue au casque (fin du precedent, ou element sous une voix posee) descend a `gain_linear` en `ramp_ms`.
    fn duck_previous(&self, gain_linear: f32, ramp_ms: i32);
    /// Gain de depart du prochain suivant lance sous la voix (1 = son niveau).
    fn set_next_start_gain(&self, gain_linear: f32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceTrackState {
    Idle,
    /// La fin du precedent joue sur le bus d'ecoute, rien n'est enregistre.
    Previewing,
    Recording,
    /// Le suivant a ete lance pendant l'enregistrement (talk-over sur l'intro).
    RecordingWithNext,
    Done,
    Cancelled,
}

/// Chronologie mesuree pendant la session, en ms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceTrackTimeline {
    /// `None` = le precedent etait deja termine (ou pas joue).
    pub previous_position_at_record_start_ms: Option<i32>,
    pub next_start_offset_in_recording_ms: Option<i32>,
    pub recording_duration_ms: i32,
}

/// Resultat pret a inserer dans la playlist ou le log.
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceTrackPlanResult {
    /// L'element VT (Kind Voicetrack), marqueurs poses : cue-in / cue-out = rognage des silences, segue = instant ou le suivant demarre.
    pub voice_track: PlaylistEntry,
    /// Marqueurs revises du precedent (son segue avance a l'instant ou la voix a commence). `None` quand la prise n'a pas de precedent (voix « avant B ») : aucun element
    /// n'est alors retouche a l'insertion.
    pub previous_cues: Option<CuePointsDto>,
    pub timeline: VoiceTrackTimeline,
    /// Ce que l'operateur doit savoir (VT tres long, suivant lance tres tard, etc.), jamais bloquant.
    pub warnings: Vec<String>,
}

impl VoiceTrackPlanResult {
    /// La prise couvre la fin d'un precedent : ses marqueurs ([`previous_cues`](Self::previous_cues)) sont appliques a l'insertion.
    pub fn has_previous(&self) -> bool {
        self.previous_cues.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceTrackOptions {
    /// Combien de la fin du precedent on ecoute avant son segue.
    pub preroll_ms: i32,
    /// Marge gardee avant la voix au rognage du debut.
    pub headroom_ms: i32,
    /// Marge gardee apres la voix au rognage de la fin.
    pub tail_ms: i32,
    /// Au-dela, avertissement « voice track long ».
    pub long_track_warning_ms: i32,
    /// Fondu du precedent quand la voix couvre sa fin.
    pub previous_fade_out_ms: i32,
}

impl Default for VoiceTrackOptions {
    fn default() -> Self {
        VoiceTrackOptions {
            preroll_ms: 8000,
            headroom_ms: 150,
            tail_ms: 250,
            long_track_warning_ms: 45_000,
            previous_fade_out_ms: 2000,
        }
    }
}

/// Session de voice tracking entre deux elements, ou sur un seul (`previous` absent = voix « avant B », `next` absent = voix « apres A ») ; `IVoiceTrackSession` en C#.
/// Machine a etats pilotee par l'operateur (boutons / raccourcis) : `start_preview` (ecoute de la fin du precedent, ignore sans precedent) -> `start_recording` ->
/// [`start_next`, ignore sans suivant] -> `stop` => plan. Implementee par [`VoiceTrackSession`](super::VoiceTrackSession) ; consommee par l'ecran du poste.
pub trait VoiceTrack: Send + Sync {
    /// Element dont la voix couvre la fin ; `None` quand la prise se pose seulement avant le suivant.
    fn previous(&self) -> Option<&PlaylistEntry>;
    /// Element lance sous la voix ; `None` quand la prise se pose seulement apres le precedent.
    fn next(&self) -> Option<&PlaylistEntry>;
    fn state(&self) -> VoiceTrackState;
    fn state_changed(&self) -> &Event<VoiceTrackState>;

    fn start_preview(&self) -> Result<(), AudioError>;
    fn start_recording(&self) -> Result<(), AudioError>;
    fn start_next(&self) -> Result<(), AudioError>;
    /// Arrete tout, finalise l'enregistrement et construit le plan. Etat Done.
    fn stop(&self) -> Result<VoiceTrackPlanResult, AudioError>;
    /// Abandonne : arrete tout, supprime le fichier en cours s'il existe. Etat Cancelled.
    fn cancel(&self);

    // Lecture a 25 Hz par l'interface
    fn previous_position_ms(&self) -> Option<i32>;
    fn next_position_ms(&self) -> Option<i32>;
    fn recording_elapsed(&self) -> TimeSpan;
    fn input_peak_dbfs(&self) -> f64;
    fn gain_reduction_db(&self) -> f64;
    fn gate_open(&self) -> bool;
}
