//! Calage du resultat : le debut de la voix par rapport a A, et le depart de B sous elle.

use radio_automation::voice_tracking::{VoiceTrackPlanResult, VoiceTrackTimeline, voice_track_planner};
use radio_ui::instruments::{VoiceTrackHandle, VoiceTrackHandleMove};

use super::VoiceTrackViewModel;
use crate::{
    shortcuts::{KeyModifiers, shortcut_catalog},
    view_models::time_text,
};

pub(super) fn default_hint() -> String {
    format!(
        "Glissez la voix ou le départ de B sur la ligne de temps, ou choisissez une poignée (1 la voix, 2 le départ de B) et calez-la : ← → 0,1 s, {} 1 s, {} \
         0,01 s.",
        shortcut_catalog::modifier_name(KeyModifiers::SHIFT),
        shortcut_catalog::command_key_name()
    )
}

impl VoiceTrackViewModel {
    /// Poignee que calent les fleches : celle choisie, sinon le depart de B quand il existe, sinon la voix.
    pub fn calage_handle(&self) -> VoiceTrackHandle {
        let default = if self.has_next() {
            VoiceTrackHandle::Next
        } else {
            VoiceTrackHandle::Voice
        };
        self.timeline.selected_handle.get().unwrap_or(default)
    }

    pub fn is_voice_handle_chosen(&self) -> bool {
        self.calage_handle() == VoiceTrackHandle::Voice
    }

    pub fn is_next_handle_chosen(&self) -> bool {
        self.calage_handle() == VoiceTrackHandle::Next
    }

    pub(super) fn can_nudge_voice(&self) -> bool {
        self.has_result() && self.has_previous()
    }

    pub(super) fn can_nudge_next(&self) -> bool {
        self.has_result() && self.has_next()
    }

    pub(super) fn can_nudge_selected(&self) -> bool {
        match self.calage_handle() {
            VoiceTrackHandle::Voice => self.can_nudge_voice(),
            VoiceTrackHandle::Next => self.can_nudge_next(),
        }
    }

    pub(super) fn nudge_selected(&self, delta_ms: i32) {
        match self.calage_handle() {
            VoiceTrackHandle::Voice => self.nudge_voice(delta_ms),
            VoiceTrackHandle::Next => self.nudge_next(delta_ms),
        }
    }

    pub(super) fn nudge_voice(&self, delta_ms: i32) {
        if let Some((plan, previous)) = self.plan.get().zip(self.previous.get()).filter(|_| self.can_nudge_voice()) {
            let from = plan.timeline.previous_position_at_record_start_ms;
            let from = from.unwrap_or_else(|| previous.next_start_ms() - plan.voice_track.cue_in_ms());
            self.move_voice_to(&plan, from.saturating_add(delta_ms));
        }
    }

    pub(super) fn nudge_next(&self, delta_ms: i32) {
        if let Some(plan) = self.plan.get().filter(|_| self.can_nudge_next()) {
            let from = plan.timeline.next_start_offset_in_recording_ms;
            self.move_next_to(&plan, from.unwrap_or(plan.voice_track.cue_out_ms()).saturating_add(delta_ms));
        }
    }

    /// Glisser d'un bloc sur la ligne de temps : la nouvelle abscisse de son debut.
    pub(super) fn move_handle(&self, to: &VoiceTrackHandleMove) {
        let Some(plan) = self.plan.get() else { return };
        self.timeline.selected_handle.set(Some(to.handle));
        match to.handle {
            // Le bloc voix commence a la premiere colonne de la prise : la position de A au debut de la prise, a son decalage pres.
            VoiceTrackHandle::Voice if self.can_nudge_voice() => {
                self.move_voice_to(&plan, self.timeline.previous_file_ms(to.axis_ms));
            }
            VoiceTrackHandle::Voice => {
                self.adjust_hint.set(if self.has_previous() {
                    ""
                } else {
                    "Sans précédent, c'est le départ de B qui se règle : glissez B ou utilisez ← →."
                });
            }
            VoiceTrackHandle::Next => match self.timeline.voice_start_ms.get().filter(|_| self.can_nudge_next()) {
                Some(voice_start) => self.move_next_to(&plan, to.axis_ms.saturating_sub(voice_start)),
                None => {
                    self.adjust_hint.set(if self.has_next() {
                        ""
                    } else {
                        "Sans suivant, rien ne part sous la voix : seul le début de la voix se règle."
                    });
                }
            },
        }
    }

    /// 1 la voix, 2 le depart de B, ou un clic sur la ligne de temps.
    pub(super) fn select_handle(&self, handle: Option<VoiceTrackHandle>) {
        let refusal = match handle {
            Some(VoiceTrackHandle::Voice) if !self.has_previous() => "Sans précédent, c'est le départ de B qui se règle.",
            Some(VoiceTrackHandle::Next) if !self.has_next() => "Sans suivant, seul le début de la voix se règle.",
            _ => {
                self.timeline.selected_handle.set(handle);
                return;
            }
        };
        if self.is_done() {
            self.adjust_hint.set(refusal);
        }
    }

    fn move_voice_to(&self, plan: &VoiceTrackPlanResult, position_ms: i32) {
        let Some(previous) = self.previous.get() else { return };
        let Some((min, max)) = voice_track_planner::previous_position_range(plan, Some(&previous)) else {
            return;
        };
        let refusal = if position_ms > max {
            Some(format!(
                "La voix ne peut pas commencer après l'enchaînement prévu de « {} » ({}) : il serait déjà terminé.",
                previous.title,
                time_text::duration_ms(previous.next_start_ms().into())
            ))
        } else {
            (position_ms < min).then(|| format!("La voix ne peut pas commencer avant le début de « {} ».", previous.title))
        };
        let timeline = VoiceTrackTimeline {
            previous_position_at_record_start_ms: Some(position_ms.clamp(min, max)),
            ..plan.timeline
        };
        self.revise(plan, timeline, refusal);
    }

    fn move_next_to(&self, plan: &VoiceTrackPlanResult, offset_ms: i32) {
        let Some(next) = self.next.get() else { return };
        let (min, max) = voice_track_planner::next_start_range(plan);
        let refusal = if offset_ms < min {
            Some(format!("« {} » ne peut pas partir avant le début de la voix.", next.title))
        } else {
            (offset_ms > max).then(|| {
                format!(
                    "« {} » ne peut pas partir après la fin de la voix : au plus tard, il démarre quand la voix se termine.",
                    next.title
                )
            })
        };
        let timeline = VoiceTrackTimeline {
            next_start_offset_in_recording_ms: Some(offset_ms.clamp(min, max)),
            ..plan.timeline
        };
        self.revise(plan, timeline, refusal);
    }

    fn revise(&self, plan: &VoiceTrackPlanResult, timeline: VoiceTrackTimeline, refusal: Option<String>) {
        self.stop_replay();
        if timeline != plan.timeline {
            let (previous, next) = (self.previous.get(), self.next.get());
            if let Ok(plan) = voice_track_planner::revise(plan, previous.as_deref(), next.as_deref(), timeline, &self.options) {
                self.plan.set(Some(plan));
            }
        }
        self.adjust_hint.set(refusal.unwrap_or_else(default_hint));
        self.refresh();
    }
}
