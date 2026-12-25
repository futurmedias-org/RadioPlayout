//! Ce que l'ecran ecrit et dessine d'une voix posee.

use radio_automation::voice_tracking::VoiceTrackState;
use radio_contracts::voice_overlay_rules;

use super::{PREROLL_MS, VoiceOverViewModel};
use crate::{
    shortcuts::shortcut_catalog,
    view_models::{
        time_text,
        voice_track_view_model::{TakeState, VoiceTrackPrimaryTone, level_text},
    },
};

fn seconds(ms: i32) -> String {
    time_text::seconds_ms(ms.into(), 1)
}

fn precise(ms: i32) -> String {
    time_text::precise_ms(ms.into(), 1)
}

impl VoiceOverViewModel {
    pub fn window_title(&self) -> String {
        format!("Voice track pendant « {} »", self.host_title.get())
    }

    pub fn host_label(&self) -> String {
        time_text::item_label(&self.host_artist.get(), &self.host_title.get())
    }

    // ---- etat

    pub fn state(&self) -> TakeState {
        TakeState(self.state.get())
    }

    pub fn is_idle(&self) -> bool {
        self.state.get() == VoiceTrackState::Idle
    }

    pub fn is_previewing(&self) -> bool {
        self.state.get() == VoiceTrackState::Previewing
    }

    pub fn is_recording(&self) -> bool {
        matches!(self.state.get(), VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext)
    }

    pub fn is_done(&self) -> bool {
        self.state.get() == VoiceTrackState::Done
    }

    pub fn is_cancelled(&self) -> bool {
        self.state.get() == VoiceTrackState::Cancelled
    }

    pub fn show_flow_buttons(&self) -> bool {
        matches!(
            self.state.get(),
            VoiceTrackState::Idle | VoiceTrackState::Previewing | VoiceTrackState::Recording
        )
    }

    pub fn show_result_buttons(&self) -> bool {
        self.is_done()
    }

    /// La baisse se regle aussi avant de parler ; l'ecoute la suit.
    pub fn show_sound(&self) -> bool {
        !self.is_recording() && !self.is_cancelled()
    }

    /// La voix deja posee est a l'ecran, sans nouvelle prise.
    fn shows_placed_voice(&self) -> bool {
        self.is_editing.get()
            && self
                .plan
                .with(|plan| plan.as_ref().is_some_and(|plan| plan.overlay.media_item_id.is_some()))
    }

    pub fn state_label(&self) -> &'static str {
        match self.state.get() {
            VoiceTrackState::Idle => "PRÊT",
            VoiceTrackState::Previewing => "ÉCOUTE",
            VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext => "ENREGISTREMENT",
            VoiceTrackState::Done if self.shows_placed_voice() => "VOIX POSÉE",
            VoiceTrackState::Done => "TERMINÉ",
            VoiceTrackState::Cancelled => "ANNULÉ",
        }
    }

    pub fn state_hint(&self) -> &'static str {
        match self.state.get() {
            VoiceTrackState::Idle => "rien n'est enregistré",
            VoiceTrackState::Previewing => "écoute de l'élément sur le casque · rien n'est enregistré",
            VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext => "micro ouvert : la prise s'enregistre, l'élément baisse",
            VoiceTrackState::Done if self.is_committed.get() => "voix posée",
            VoiceTrackState::Done if self.shows_placed_voice() => "voix déjà posée : déplacez-la, réglez-la ou retirez-la",
            VoiceTrackState::Done => "voix prête, pas encore posée",
            VoiceTrackState::Cancelled => "rien n'a été posé",
        }
    }

    pub fn primary_label(&self) -> &'static str {
        match self.state.get() {
            VoiceTrackState::Idle => "▶ Écouter l'élément",
            VoiceTrackState::Previewing => "● Parler",
            VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext => "■ Stop",
            VoiceTrackState::Done | VoiceTrackState::Cancelled => "",
        }
    }

    pub fn primary_tone(&self) -> VoiceTrackPrimaryTone {
        match self.state.get() {
            VoiceTrackState::Previewing => VoiceTrackPrimaryTone::Record,
            VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext => VoiceTrackPrimaryTone::Stop,
            VoiceTrackState::Idle | VoiceTrackState::Done | VoiceTrackState::Cancelled => VoiceTrackPrimaryTone::Go,
        }
    }

    /// Ce que fera la prochaine touche, en une phrase.
    pub fn hint_text(&self) -> String {
        match self.state.get() {
            VoiceTrackState::Idle => {
                let at = precise(self.offset_ms.get());
                format!(
                    "Espace : l'élément joue au casque depuis {} avant {at} ; M ouvre le micro tout de suite, la voix partira à {at}.",
                    seconds(PREROLL_MS)
                )
            }
            VoiceTrackState::Previewing => {
                "Espace : le micro s'ouvre, la voix commence là où vous parlez ; l'élément baisse sous elle.".to_owned()
            }
            VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext => {
                "Espace ou F12 : fin de la prise ; vous pourrez ensuite déplacer la voix et régler la baisse.".to_owned()
            }
            VoiceTrackState::Done => {
                let replay = if self.can_replay() { "Espace pour réécouter et " } else { "" };
                format!(
                    "Glissez la voix ou calez-la (← →), réglez la baisse, puis {replay}{} pour poser la voix.",
                    shortcut_catalog::display("Ctrl+S")
                )
            }
            VoiceTrackState::Cancelled => format!(
                "{} pour réessayer, {} pour fermer.",
                shortcut_catalog::display("Back"),
                shortcut_catalog::display("Escape")
            ),
        }
    }

    // ---- calage

    pub fn offset_text(&self) -> String {
        format!("{} dans l'élément", precise(self.offset_ms.get()))
    }

    /// Position ecoutee de l'element, depuis son debut.
    fn heard_axis_ms(&self) -> Option<i32> {
        let host = self.host.get()?;
        self.host_position_ms.get().map(|at| at - host.cue_in_ms())
    }

    pub fn counter_label(&self) -> &'static str {
        match self.state.get() {
            VoiceTrackState::Previewing if self.heard_axis_ms().is_some() => "élément",
            VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext => "prise",
            VoiceTrackState::Done if self.has_plan() => "voix",
            _ => "début de la voix",
        }
    }

    pub fn counter_text(&self) -> String {
        let counted = match self.state.get() {
            VoiceTrackState::Previewing => self.heard_axis_ms().map(precise),
            VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext => Some(time_text::duration(self.recording_elapsed.get())),
            VoiceTrackState::Done => self
                .plan
                .with(|plan| plan.as_ref().map(|plan| time_text::duration_ms(plan.overlay.voice_ms().into()))),
            VoiceTrackState::Idle | VoiceTrackState::Cancelled => None,
        };
        counted.unwrap_or_else(|| precise(self.offset_ms.get()))
    }

    pub fn voice_length_text(&self) -> String {
        self.plan
            .with(|plan| plan.as_ref().map(|plan| (plan.overlay.voice_ms(), plan.overlay.offset_ms)))
            .map(|(voice, offset)| format!("voix de {} à {} · {}", seconds(voice), precise(offset), self.duck_text()))
            .unwrap_or_default()
    }

    // ---- son et micro

    pub fn duck_text(&self) -> String {
        level_text::duck(self.duck_db.get())
    }

    pub fn down_text(&self) -> String {
        seconds(self.duck_down_ms.get())
    }

    pub fn up_text(&self) -> String {
        seconds(self.duck_up_ms.get())
    }

    pub fn gain_text(&self) -> String {
        level_text::gain(self.gain_db.get())
    }

    pub fn min_duck_db(&self) -> f64 {
        level_text::MIN_DUCK_DB
    }

    pub fn min_gain_db(&self) -> f64 {
        level_text::MIN_GAIN_DB
    }

    pub fn max_gain_db(&self) -> f64 {
        level_text::MAX_GAIN_DB
    }

    pub fn max_fade_ms(&self) -> i32 {
        voice_overlay_rules::MAX_FADE_MS
    }

    pub fn input_level_text(&self) -> String {
        level_text::input(self.input_peak_dbfs.get())
    }

    pub fn is_compressing(&self) -> bool {
        level_text::is_compressing(self.gain_reduction_db.get())
    }

    pub fn gain_reduction_text(&self) -> String {
        level_text::compression(self.gain_reduction_db.get())
    }

    pub fn gate_label(&self) -> &'static str {
        level_text::gate(self.gate_open.get())
    }

    // ---- resultat

    pub fn has_plan(&self) -> bool {
        self.plan.with(Option::is_some)
    }

    pub fn warnings(&self) -> Vec<String> {
        self.plan
            .with(|plan| plan.as_ref().map(|plan| plan.warnings.clone()).unwrap_or_default())
    }

    pub fn has_warnings(&self) -> bool {
        self.plan.with(|plan| plan.as_ref().is_some_and(|plan| !plan.warnings.is_empty()))
    }

    pub fn warnings_text(&self) -> String {
        self.warnings().join("  ·  ")
    }

    pub fn replay_label(&self) -> &'static str {
        if self.is_replaying.get() {
            "■ Arrêter"
        } else {
            "◁ Réécouter"
        }
    }

    /// Le poste sait rejouer le resultat.
    pub fn can_replay(&self) -> bool {
        self.can_replay.get()
    }

    pub fn can_remove(&self) -> bool {
        self.is_editing.get() && self.remove_handler.borrow().is_some()
    }

    pub fn has_status(&self) -> bool {
        self.status.with(|status| !status.is_empty())
    }

    pub(super) fn refresh_timeline(&self) {
        let timeline = &self.timeline;
        let is_recording = self.is_recording();
        let history = self.history.borrow();
        timeline.duck_gain.set(level_text::duck_gain(self.duck_db.get()));
        timeline.duck_down_ms.set(self.duck_down_ms.get());
        timeline.duck_up_ms.set(self.duck_up_ms.get());
        timeline.cursor_ms.set(self.offset_ms.get());
        timeline.is_recording_live.set(is_recording);
        timeline
            .can_move_voice
            .set(self.is_done() && self.has_plan() && !self.is_busy.get());
        timeline.voice_peaks.set(Some(history.peaks()));
        timeline.voice_columns.set(history.count() as i32);
        timeline.voice_ms_per_column.set(history.ms_per_column());
        timeline.voice_gate.set(is_recording.then(|| history.gate()));
        timeline.voice_version.set(history.version());

        let recorded_from = self.record_start_axis.get().filter(|_| is_recording);
        let voice = self.plan.with(|plan| plan.as_ref().map(|plan| plan.overlay.clone()));
        let (start, length, trim_in, trim_out) = match (voice, recorded_from) {
            (Some(voice), _) => (
                Some(voice.offset_ms - voice.cue_in_ms),
                voice.duration_ms,
                voice.cue_in_ms,
                voice.cue_out_ms,
            ),
            (None, Some(start)) => (Some(start), history.duration_ms(), 0, history.duration_ms()),
            (None, None) => (None, 0, 0, 0),
        };
        timeline.voice_start_ms.set(start);
        timeline.voice_length_ms.set(length);
        timeline.voice_trim_in_ms.set(trim_in);
        timeline.voice_trim_out_ms.set(trim_out);

        let cue_in = self.host.with(|host| host.as_ref().map_or(0, |host| host.cue_in_ms()));
        let replayed = self
            .host_replay_position_ms
            .get()
            .filter(|_| self.is_replaying.get())
            .map(|at| at - cue_in);
        let heard = || self.heard_axis_ms().filter(|_| self.is_previewing() || is_recording);
        let spoken = || recorded_from.map(|start| start + history.duration_ms());
        let playhead = replayed.or_else(heard).or_else(spoken);
        timeline.playhead_ms.set(playhead);
        if let Some(at) = playhead {
            timeline.follow(at);
        }
    }
}
