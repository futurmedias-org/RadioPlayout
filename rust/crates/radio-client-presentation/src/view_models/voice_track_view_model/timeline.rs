use std::rc::Rc;

use radio_ui::{bindable, instruments::VoiceTrackHandle, model::Observable};

/// Ce que dessine la ligne de temps a trois pistes, en ms sur un axe commun : la fin de A (axe = ms fichier − `previous_offset_ms`), la voix (premiere colonne a
/// `voice_start_ms`), le debut de B (pose a `next_start_ms`, en fantome a `next_ghost_ms` tant qu'il n'est pas lance). Rempli a chaque tic.
#[derive(Debug)]
pub struct VoiceTrackTimelineModel {
    pub view_start_ms: Observable<i32>,
    pub view_length_ms: Observable<i32>,
    /// « 0 » de la regle : l'enchainement de A, ou le debut de la voix sans A.
    pub ruler_zero_ms: Observable<i32>,

    pub has_previous: Observable<bool>,
    pub previous_label: &'static str,
    pub previous_peaks: Observable<Option<Rc<[u8]>>>,
    pub previous_ms_per_column: Observable<i32>,
    pub previous_duration_ms: Observable<i32>,
    pub previous_offset_ms: Observable<i32>,
    pub previous_cue_in_ms: Observable<i32>,
    pub previous_cue_out_ms: Observable<i32>,
    /// Enchainement d'origine de A (ms fichier).
    pub previous_segue_ms: Observable<i32>,
    /// Ou A baisse sous la voix (ms fichier) ; `None` tant qu'elle n'a pas commence.
    pub previous_fade_start_ms: Observable<Option<i32>>,
    pub previous_fade_ms: Observable<i32>,

    pub voice_label: &'static str,
    pub voice_peaks: Observable<Option<Rc<[u8]>>>,
    pub voice_columns: Observable<i32>,
    pub voice_ms_per_column: Observable<i32>,
    pub voice_gate: Observable<Option<Rc<[u8]>>>,
    pub voice_version: Observable<i32>,
    /// `None` tant que rien n'est enregistre.
    pub voice_start_ms: Observable<Option<i32>>,
    pub voice_length_ms: Observable<i32>,
    /// Partie gardee apres rognage (ms dans la prise).
    pub voice_trim_in_ms: Observable<i32>,
    pub voice_trim_out_ms: Observable<i32>,
    pub is_recording_live: Observable<bool>,

    pub has_next: Observable<bool>,
    pub next_label: &'static str,
    pub next_peaks: Observable<Option<Rc<[u8]>>>,
    pub next_ms_per_column: Observable<i32>,
    pub next_duration_ms: Observable<i32>,
    pub next_start_ms: Observable<Option<i32>>,
    pub next_ghost_ms: Observable<Option<i32>>,
    pub next_cue_in_ms: Observable<i32>,
    pub next_intro_end_ms: Observable<Option<i32>>,
    pub next_cue_out_ms: Observable<i32>,

    pub playhead_ms: Observable<Option<i32>>,
    pub is_ducking: Observable<bool>,
    pub can_move_voice: Observable<bool>,
    pub can_move_next: Observable<bool>,
    pub selected_handle: Observable<Option<VoiceTrackHandle>>,
}

bindable!(VoiceTrackTimelineModel {
    view_start_ms, view_length_ms, ruler_zero_ms, fn view_end_ms,
    has_previous, previous_label, fn previous_peaks, previous_ms_per_column, previous_duration_ms, previous_offset_ms, previous_cue_in_ms,
    previous_cue_out_ms, previous_segue_ms, previous_fade_start_ms, previous_fade_ms,
    voice_label, fn voice_peaks, voice_columns, voice_ms_per_column, fn voice_gate, voice_version, voice_start_ms, voice_length_ms, voice_trim_in_ms,
    voice_trim_out_ms, is_recording_live, fn voice_end_ms,
    has_next, next_label, fn next_peaks, next_ms_per_column, next_duration_ms, next_start_ms, next_ghost_ms, next_cue_in_ms, next_intro_end_ms,
    next_cue_out_ms, fn next_intro_end_axis_ms,
    playhead_ms, is_ducking, can_move_voice, can_move_next, selected_handle
});

impl Default for VoiceTrackTimelineModel {
    fn default() -> Self {
        Self {
            view_start_ms: Observable::new(-20_000),
            view_length_ms: Observable::new(45_000),
            ruler_zero_ms: Observable::default(),
            has_previous: Observable::default(),
            previous_label: "A — fin",
            previous_peaks: Observable::default(),
            previous_ms_per_column: Observable::new(20),
            previous_duration_ms: Observable::default(),
            previous_offset_ms: Observable::default(),
            previous_cue_in_ms: Observable::default(),
            previous_cue_out_ms: Observable::default(),
            previous_segue_ms: Observable::default(),
            previous_fade_start_ms: Observable::default(),
            previous_fade_ms: Observable::new(2000),
            voice_label: "Voix",
            voice_peaks: Observable::default(),
            voice_columns: Observable::default(),
            voice_ms_per_column: Observable::new(20),
            voice_gate: Observable::default(),
            voice_version: Observable::default(),
            voice_start_ms: Observable::default(),
            voice_length_ms: Observable::default(),
            voice_trim_in_ms: Observable::default(),
            voice_trim_out_ms: Observable::default(),
            is_recording_live: Observable::default(),
            has_next: Observable::default(),
            next_label: "B — intro",
            next_peaks: Observable::default(),
            next_ms_per_column: Observable::new(20),
            next_duration_ms: Observable::default(),
            next_start_ms: Observable::default(),
            next_ghost_ms: Observable::default(),
            next_cue_in_ms: Observable::default(),
            next_intro_end_ms: Observable::default(),
            next_cue_out_ms: Observable::default(),
            playhead_ms: Observable::default(),
            is_ducking: Observable::default(),
            can_move_voice: Observable::default(),
            can_move_next: Observable::default(),
            selected_handle: Observable::default(),
        }
    }
}

impl VoiceTrackTimelineModel {
    pub fn previous_peaks(&self) -> Option<Rc<[u8]>> {
        self.previous_peaks.get()
    }

    pub fn voice_peaks(&self) -> Option<Rc<[u8]>> {
        self.voice_peaks.get()
    }

    pub fn voice_gate(&self) -> Option<Rc<[u8]>> {
        self.voice_gate.get()
    }

    pub fn next_peaks(&self) -> Option<Rc<[u8]>> {
        self.next_peaks.get()
    }

    /// Axe → ms dans le fichier de A.
    pub fn previous_file_ms(&self, axis_ms: i32) -> i32 {
        axis_ms.saturating_add(self.previous_offset_ms.get())
    }

    /// Ms dans le fichier de A → axe.
    pub fn previous_axis_ms(&self, file_ms: i32) -> i32 {
        file_ms.saturating_sub(self.previous_offset_ms.get())
    }

    pub fn voice_end_ms(&self) -> Option<i32> {
        Some(self.voice_start_ms.get()? + self.voice_length_ms.get())
    }

    /// Fin d'intro de B, pose ou fantome.
    pub fn next_intro_end_axis_ms(&self) -> Option<i32> {
        let start = self.next_start_ms.get().or_else(|| self.next_ghost_ms.get())?;
        Some(start + (self.next_intro_end_ms.get()? - self.next_cue_in_ms.get()).max(0))
    }

    pub fn view_end_ms(&self) -> i32 {
        self.view_start_ms.get() + self.view_length_ms.get()
    }
}
