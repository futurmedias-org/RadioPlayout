use std::rc::Rc;

use radio_ui::{bindable, model::Observable};

/// Ce que dessine la ligne de temps d'une voix posee, en ms depuis le debut (cue-in) de l'element : l'element et la zone ou il baisse, la voix (premiere colonne a
/// `voice_start_ms`, partie gardee entre les deux rognages). Avant la prise, `cursor_ms` marque ou elle commencera.
#[derive(Debug)]
pub struct VoiceOverTimelineModel {
    pub view_start_ms: Observable<i32>,
    pub view_length_ms: Observable<i32>,

    pub host_label: Observable<String>,
    pub host_peaks: Observable<Option<Rc<[u8]>>>,
    pub host_ms_per_column: Observable<i32>,
    pub host_cue_in_ms: Observable<i32>,
    pub host_cue_out_ms: Observable<i32>,
    /// Depart du suivant (ms fichier) : au-dela, la voix continue seule sur le suivant.
    pub host_next_start_ms: Observable<i32>,
    pub host_intro_end_ms: Observable<Option<i32>>,

    pub voice_label: &'static str,
    pub voice_peaks: Observable<Option<Rc<[u8]>>>,
    pub voice_columns: Observable<i32>,
    pub voice_ms_per_column: Observable<i32>,
    pub voice_gate: Observable<Option<Rc<[u8]>>>,
    pub voice_version: Observable<i32>,
    pub voice_start_ms: Observable<Option<i32>>,
    pub voice_length_ms: Observable<i32>,
    pub voice_trim_in_ms: Observable<i32>,
    pub voice_trim_out_ms: Observable<i32>,
    pub is_recording_live: Observable<bool>,

    pub cursor_ms: Observable<i32>,
    /// Gain lineaire de l'element sous la voix (1 : pas de baisse).
    pub duck_gain: Observable<f64>,
    pub duck_down_ms: Observable<i32>,
    pub duck_up_ms: Observable<i32>,
    pub playhead_ms: Observable<Option<i32>>,
    pub can_move_voice: Observable<bool>,
    pub is_voice_selected: Observable<bool>,
}

bindable!(VoiceOverTimelineModel {
    view_start_ms, view_length_ms, fn view_end_ms,
    host_label, fn host_peaks, host_ms_per_column, host_cue_in_ms, host_cue_out_ms, host_next_start_ms, host_intro_end_ms, fn host_air_ms,
    fn host_end_axis_ms,
    voice_label, fn voice_peaks, voice_columns, voice_ms_per_column, fn voice_gate, voice_version, voice_start_ms, voice_length_ms, voice_trim_in_ms,
    voice_trim_out_ms, is_recording_live, fn voice_audible_start_ms, fn voice_audible_end_ms, fn has_voice,
    cursor_ms, duck_gain, duck_down_ms, duck_up_ms, playhead_ms, can_move_voice, is_voice_selected
});

impl Default for VoiceOverTimelineModel {
    fn default() -> Self {
        Self {
            view_start_ms: Observable::default(),
            view_length_ms: Observable::new(Self::MIN_VIEW_MS),
            host_label: Observable::new("Élément".to_owned()),
            host_peaks: Observable::default(),
            host_ms_per_column: Observable::new(20),
            host_cue_in_ms: Observable::default(),
            host_cue_out_ms: Observable::default(),
            host_next_start_ms: Observable::default(),
            host_intro_end_ms: Observable::default(),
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
            cursor_ms: Observable::default(),
            duck_gain: Observable::new(1.0),
            duck_down_ms: Observable::default(),
            duck_up_ms: Observable::default(),
            playhead_ms: Observable::default(),
            can_move_voice: Observable::default(),
            is_voice_selected: Observable::default(),
        }
    }
}

fn smooth(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl VoiceOverTimelineModel {
    pub const MIN_VIEW_MS: i32 = 30_000;
    pub const VIEW_MARGIN_MS: i32 = 8000;

    pub fn host_peaks(&self) -> Option<Rc<[u8]>> {
        self.host_peaks.get()
    }

    pub fn voice_peaks(&self) -> Option<Rc<[u8]>> {
        self.voice_peaks.get()
    }

    pub fn voice_gate(&self) -> Option<Rc<[u8]>> {
        self.voice_gate.get()
    }

    pub fn view_end_ms(&self) -> i32 {
        self.view_start_ms.get() + self.view_length_ms.get()
    }

    /// Duree d'antenne de l'element (axe du depart du suivant).
    pub fn host_air_ms(&self) -> i32 {
        (self.host_next_start_ms.get() - self.host_cue_in_ms.get()).max(0)
    }

    pub fn host_end_axis_ms(&self) -> i32 {
        (self.host_cue_out_ms.get() - self.host_cue_in_ms.get()).max(0)
    }

    pub fn voice_audible_start_ms(&self) -> Option<i32> {
        Some(self.voice_start_ms.get()? + self.voice_trim_in_ms.get())
    }

    pub fn voice_audible_end_ms(&self) -> Option<i32> {
        Some(self.voice_start_ms.get()? + self.voice_trim_out_ms.get())
    }

    pub fn has_voice(&self) -> bool {
        self.voice_start_ms.get().is_some() && self.voice_columns.get() > 0
    }

    /// Gain de l'element a un instant de l'axe, de la meme forme que le moteur. Sans prise, ou pendant, la baisse n'est pas dessinee.
    pub fn duck_at(&self, axis_ms: i32) -> f64 {
        let Some((start, end)) = self.voice_audible_start_ms().zip(self.voice_audible_end_ms()) else {
            return 1.0;
        };
        let (gain, down, up) = (self.duck_gain.get(), self.duck_down_ms.get().max(0), self.duck_up_ms.get().max(0));
        if gain >= 1.0 || self.is_recording_live.get() {
            return 1.0;
        }
        let gain = gain.max(0.0);
        let part = |from: i32, length: i32| f64::from(axis_ms - from) / f64::from(length);
        if axis_ms >= start && axis_ms <= end {
            gain
        } else if axis_ms > start - down && axis_ms < start {
            1.0 + (gain - 1.0) * smooth(part(start - down, down))
        } else if axis_ms > end && axis_ms < end + up {
            gain + (1.0 - gain) * smooth(part(end, up))
        } else {
            1.0
        }
    }

    /// Fenetre autour d'une voix ou du curseur, baisse et marges comprises, jamais avant le debut de l'element.
    pub fn fit_around(&self, start_axis_ms: i32, length_ms: i32) {
        let mut from = start_axis_ms - self.duck_down_ms.get().max(0) - Self::VIEW_MARGIN_MS;
        let to = start_axis_ms
            .saturating_add(length_ms.max(0))
            .saturating_add(self.duck_up_ms.get().max(0) + Self::VIEW_MARGIN_MS);
        let length = to.saturating_sub(from).max(Self::MIN_VIEW_MS);
        if to.saturating_sub(from) < Self::MIN_VIEW_MS {
            from = start_axis_ms + length_ms / 2 - length / 2;
        }
        self.view_start_ms.set(from.max(0));
        self.view_length_ms.set(length);
    }

    /// Garde la tete de lecture dans la fenetre, au premier tiers.
    pub fn follow(&self, axis_ms: i32) {
        let length = self.view_length_ms.get();
        if axis_ms < self.view_start_ms.get() || axis_ms > self.view_end_ms() - length / 6 {
            self.view_start_ms.set((axis_ms - length / 3).max(0));
        }
    }
}
