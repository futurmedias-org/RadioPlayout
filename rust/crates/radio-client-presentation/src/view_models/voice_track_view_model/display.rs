//! Ce que l'ecran ecrit et dessine d'une prise : elements, etat, compteur, ligne de temps.

use radio_audio::TimeSpan;
use radio_automation::{
    PlaylistEntry,
    voice_tracking::{VoiceTrackState, voice_track_planner},
};
use radio_contracts::ItemKind;

use super::{
    ItemType, TakeState, VoiceTrackCounterTone, VoiceTrackPlacement, VoiceTrackPrimaryTone, VoiceTrackStepKind, VoiceTrackViewModel, flow,
    level_text,
};
use crate::{
    services::wording,
    view_models::{item_type, time_text},
};

const COUNTER_WARNING_MS: i32 = 3000;
/// Fin de A visible avant son enchainement.
const TAIL_VIEW_MS: i32 = 20_000;
const MIN_VIEW_MS: i32 = 45_000;
const VIEW_MARGIN_MS: i32 = 6000;

/// Duree ecoulee d'une prise, a la seconde.
fn elapsed(ms: i32) -> String {
    time_text::duration_ms(ms.max(0).into())
}

/// Compte a rebours ecrit comme le reste d'un deck, sans signe : « 0:12 », « 7.9 » sous 10 s.
fn countdown(ms: i32) -> String {
    time_text::remaining_unsigned(TimeSpan::from_millis(ms.max(0).into()))
}

fn seconds(ms: i32) -> String {
    time_text::seconds_ms(ms.into(), 1)
}

/// Cle de pinceau du type, de la meme famille que la playlist.
fn kind_brush_key(kind: Option<ItemKind>) -> &'static str {
    match kind {
        None => "Brush.Surface.3",
        Some(ItemKind::Music) => "Brush.Type.Music",
        Some(ItemKind::Ad) => "Brush.Type.Ad",
        Some(ItemKind::News) => "Brush.Type.News",
        Some(ItemKind::Voicetrack) => "Brush.Type.Voicetrack",
        Some(ItemKind::Bed | ItemKind::Stream) => "Brush.Type.Bed",
        Some(_) => "Brush.Type.Jingle",
    }
}

fn kind_label(kind: Option<ItemKind>) -> &'static str {
    kind.map_or("", |kind| wording::type_code(item_type(kind)))
}

impl VoiceTrackViewModel {
    // ---- elements

    fn of_previous<T: Default>(&self, read: impl FnOnce(&PlaylistEntry) -> T) -> T {
        self.previous.with(|entry| entry.as_deref().map(read).unwrap_or_default())
    }

    fn of_next<T: Default>(&self, read: impl FnOnce(&PlaylistEntry) -> T) -> T {
        self.next.with(|entry| entry.as_deref().map(read).unwrap_or_default())
    }

    pub fn has_previous(&self) -> bool {
        self.previous.with(Option::is_some)
    }

    pub fn has_next(&self) -> bool {
        self.next.with(Option::is_some)
    }

    pub fn placement(&self) -> VoiceTrackPlacement {
        flow::placement_of(self.has_previous(), self.has_next())
    }

    pub fn previous_title(&self) -> String {
        self.of_previous(|entry| entry.title.clone())
    }

    pub fn previous_artist(&self) -> String {
        self.of_previous(|entry| entry.artist.clone())
    }

    pub fn previous_segue_text(&self) -> String {
        self.of_previous(|entry| format!("enchaînement à {}", time_text::duration_ms(entry.next_start_ms().into())))
    }

    pub fn previous_kind_label(&self) -> &'static str {
        kind_label(self.of_previous(|entry| Some(entry.kind)))
    }

    pub fn previous_kind_brush_key(&self) -> &'static str {
        kind_brush_key(self.of_previous(|entry| Some(entry.kind)))
    }

    pub fn previous_type(&self) -> ItemType {
        self.of_previous(|entry| Some(item_type(entry.kind))).unwrap_or(ItemType::Music)
    }

    pub fn next_title(&self) -> String {
        self.of_next(|entry| entry.title.clone())
    }

    pub fn next_artist(&self) -> String {
        self.of_next(|entry| entry.artist.clone())
    }

    pub fn next_intro_text(&self) -> String {
        self.of_next(|entry| match entry.intro_ms() {
            Some(intro) if intro > 0 => format!("intro de {}", seconds(intro)),
            _ => "sans intro".to_owned(),
        })
    }

    pub fn next_kind_label(&self) -> &'static str {
        kind_label(self.of_next(|entry| Some(entry.kind)))
    }

    pub fn next_kind_brush_key(&self) -> &'static str {
        kind_brush_key(self.of_next(|entry| Some(entry.kind)))
    }

    pub fn next_type(&self) -> ItemType {
        self.of_next(|entry| Some(item_type(entry.kind))).unwrap_or(ItemType::Music)
    }

    pub fn window_title(&self) -> String {
        match self.placement() {
            VoiceTrackPlacement::Between => format!("Voice track — {} ▸ {}", self.previous_title(), self.next_title()),
            VoiceTrackPlacement::AfterPrevious => format!("Voice track — après « {} »", self.previous_title()),
            VoiceTrackPlacement::BeforeNext => format!("Voice track — avant « {} »", self.next_title()),
        }
    }

    pub fn placement_text(&self) -> &'static str {
        match self.placement() {
            VoiceTrackPlacement::Between => "entre A et B",
            VoiceTrackPlacement::AfterPrevious => "après A — pas de suivant lancé sous la voix",
            VoiceTrackPlacement::BeforeNext => "avant B — la prise démarre seule",
        }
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

    pub fn state_label(&self) -> &'static str {
        match self.state.get() {
            VoiceTrackState::Idle => "PRÊT",
            VoiceTrackState::Previewing => "ÉCOUTE",
            VoiceTrackState::Recording => "ENREGISTREMENT",
            VoiceTrackState::RecordingWithNext => "ENREGISTREMENT + SUIVANT",
            VoiceTrackState::Done => "TERMINÉ",
            VoiceTrackState::Cancelled => "ANNULÉ",
        }
    }

    /// Ce qui se passe, et ce qui serait perdu a la fermeture.
    pub fn state_hint(&self) -> &'static str {
        match self.state.get() {
            VoiceTrackState::Idle => "rien n'est enregistré",
            VoiceTrackState::Previewing => "écoute de A sur le casque · rien n'est enregistré",
            VoiceTrackState::Recording => "micro ouvert : la prise s'enregistre",
            VoiceTrackState::RecordingWithNext => "micro ouvert, B lancé sous la voix",
            VoiceTrackState::Done => "prise terminée, pas encore dans la playlist",
            VoiceTrackState::Cancelled => "rien n'a été inséré dans la playlist",
        }
    }

    pub fn show_primary_button(&self) -> bool {
        !self.is_done() && !self.is_cancelled()
    }

    pub fn show_result_buttons(&self) -> bool {
        self.is_done()
    }

    pub fn has_status(&self) -> bool {
        self.status.with(|status| !status.is_empty())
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

    // ---- deroule

    /// Le poste sait rejouer le resultat.
    pub fn can_replay(&self) -> bool {
        self.can_replay.get()
    }

    pub fn replay_label(&self) -> &'static str {
        if self.is_replaying.get() {
            "■ Arrêter"
        } else {
            "◁ Réécouter"
        }
    }

    /// ÉCOUTER une fois la prise finie, VALIDER apres la reecoute, ou tout de suite quand le poste ne sait pas reecouter.
    pub fn current_step(&self) -> Option<VoiceTrackStepKind> {
        let has_listened = self.has_replayed.get() || !self.can_replay();
        flow::current_step(self.state.get(), self.placement(), has_listened)
    }

    pub fn hint_text(&self) -> String {
        if !self.has_session.get() {
            return String::new();
        }
        let context = flow::HintContext {
            previous_title: &self.previous_title(),
            next_title: &self.next_title(),
            preroll_ms: self.options.preroll_ms.max(0),
            can_replay: self.can_replay(),
            is_replaying: self.is_replaying.get(),
        };
        flow::hint(self.state.get(), self.placement(), context)
    }

    pub fn primary_label(&self) -> &'static str {
        flow::primary(self.state.get(), self.placement()).map_or("", |(label, _)| label)
    }

    pub fn primary_tone(&self) -> VoiceTrackPrimaryTone {
        flow::primary(self.state.get(), self.placement()).map_or(VoiceTrackPrimaryTone::Go, |(_, tone)| tone)
    }

    // ---- son et micro

    pub fn voice_gain_text(&self) -> String {
        level_text::gain(self.voice_gain_db.get())
    }

    pub fn duck_text(&self) -> String {
        level_text::duck(self.duck_db.get())
    }

    pub fn duck_times_text(&self) -> String {
        format!(
            "descente {} · remontée {}",
            seconds(self.duck_down_ms.get()),
            seconds(self.duck_up_ms.get())
        )
    }

    /// « dessous −12 dB », « · voix +2 dB » quand le gain n'est pas nul.
    pub fn sound_summary(&self) -> String {
        let under = if level_text::has_no_duck(self.duck_db.get()) {
            "sans baisse".to_owned()
        } else {
            format!("dessous {}", self.duck_text())
        };
        if self.voice_gain_db.get().abs() < 0.05 {
            under
        } else {
            format!("{under} · voix {}", self.voice_gain_text())
        }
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

    pub fn input_level(&self) -> f64 {
        level_text::level(self.input_peak_dbfs.get())
    }

    pub fn input_level_text(&self) -> String {
        level_text::input(self.input_peak_dbfs.get())
    }

    pub fn is_input_hot(&self) -> bool {
        level_text::is_hot(self.input_peak_dbfs.get())
    }

    pub fn mic_zone_label(&self) -> &'static str {
        level_text::zone(self.input_peak_dbfs.get())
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

    // ---- positions

    pub fn previous_remaining_text(&self) -> String {
        self.previous_remaining_ms.get().map_or_else(|| "—".to_owned(), countdown)
    }

    pub fn previous_position_text(&self) -> String {
        self.previous_position_ms.get().map_or_else(|| "—".to_owned(), elapsed)
    }

    pub fn next_position_text(&self) -> String {
        self.next_position_ms.get().map_or_else(|| "—".to_owned(), elapsed)
    }

    pub fn next_intro_remaining_text(&self) -> String {
        let intro_end = self.of_next(|entry| entry.cues.intro_end_ms);
        match intro_end.zip(self.next_position_ms.get()) {
            Some((end, position)) if position < end => countdown(end - position),
            _ => String::new(),
        }
    }

    pub fn recording_elapsed_text(&self) -> String {
        elapsed(self.recording_elapsed.get().total_milliseconds() as i32)
    }

    pub(super) fn refresh(&self) {
        self.steps
            .with(|steps| flow::apply(steps, self.current_step().filter(|_| self.has_session.get())));
        self.refresh_timeline();
        self.refresh_counter();
    }

    /// Le gros compteur dit ce qu'il compte.
    fn refresh_counter(&self) {
        let launched = || match self.axis.next_start.get().zip(self.axis.record_start.get()) {
            Some((next, start)) => format!(" · B lancé à {} de voix", seconds((next - start).max(0))),
            None => String::new(),
        };
        let mut tone = VoiceTrackCounterTone::Normal;
        let remaining = self.previous_remaining_ms.get();
        let intro_end = self.of_next(|entry| entry.cues.intro_end_ms);
        let voice = self.recording_elapsed_text();
        let (label, text, secondary) = match self.state.get() {
            VoiceTrackState::Idle => match self.previous.get() {
                Some(previous) => {
                    let heard = (previous.next_start_ms() - previous.cue_in_ms()).max(0);
                    let text = countdown(self.options.preroll_ms.max(0).min(heard));
                    ("fin de A dans", text, "ce que vous entendrez avant l'enchaînement".to_owned())
                }
                None => ("prise", elapsed(0), "Espace ouvre le micro".to_owned()),
            },
            VoiceTrackState::Previewing => {
                if remaining.is_some_and(|remaining| remaining <= COUNTER_WARNING_MS) {
                    tone = VoiceTrackCounterTone::Warning;
                }
                ("fin de A dans", countdown(remaining.unwrap_or(0)), String::new())
            }
            VoiceTrackState::Recording => {
                let secondary = match remaining {
                    Some(left) if left > 0 => format!("fin de A dans {}", seconds(left)),
                    _ if self.has_next() => "B en attente".to_owned(),
                    _ => String::new(),
                };
                ("voix", voice, secondary)
            }
            VoiceTrackState::RecordingWithNext => match intro_end.zip(self.next_position_ms.get()) {
                Some((intro_end, position)) => {
                    let remaining = intro_end - position;
                    let secondary = if remaining <= 0 {
                        tone = VoiceTrackCounterTone::Critical;
                        "vous parlez sur le chant".to_owned()
                    } else {
                        if remaining <= COUNTER_WARNING_MS {
                            tone = VoiceTrackCounterTone::Warning;
                        }
                        format!("voix {voice}{}", launched())
                    };
                    ("intro restante", countdown(remaining), secondary)
                }
                None => {
                    let what = if intro_end.is_none() { "B lancé, sans intro" } else { "B lancé" };
                    ("voix", voice, format!("{what}{}", launched()))
                }
            },
            VoiceTrackState::Done => match self.plan.get() {
                Some(plan) => {
                    let kept = plan.voice_track.cue_out_ms() - plan.voice_track.cue_in_ms();
                    let next = match plan.timeline.next_start_offset_in_recording_ms {
                        _ if !self.has_next() => String::new(),
                        Some(offset) => format!(" · B lancé à {} de voix", seconds(offset)),
                        None => " · B part à la fin de la voix".to_owned(),
                    };
                    let secondary = format!("voix de {} après rognage{next}", seconds(kept));
                    ("prise", elapsed(plan.timeline.recording_duration_ms), secondary)
                }
                None => ("prise", voice, String::new()),
            },
            VoiceTrackState::Cancelled => ("", "—".to_owned(), String::new()),
        };
        self.counter_label.set(label);
        self.counter_text.set(text);
        self.counter_tone.set(tone);
        self.counter_secondary_text.set(secondary);
    }

    fn refresh_timeline(&self) {
        let timeline = &self.timeline;
        let (previous, next, plan) = (self.previous.get(), self.next.get(), self.plan.get());
        let (a, b, plan) = (previous.as_deref(), next.as_deref(), plan.as_ref());
        let axis = &self.axis;
        let is_recording = self.is_recording();

        // A : ecoute, il est a sa position de depart a l'axe 0 ; sinon son enchainement tombe au debut de la prise.
        let preview_start = axis.preview_start_file_ms.get();
        let previous_offset = a.map_or(0, |a| {
            preview_start.unwrap_or_else(|| a.next_start_ms() - axis.record_start.get().unwrap_or(0))
        });
        let placed = plan
            .and_then(|plan| plan.timeline.previous_position_at_record_start_ms)
            .filter(|_| a.is_some());
        let voice_start = placed.map(|at| at - previous_offset).or_else(|| axis.record_start.get());

        let (mut next_start, mut next_ghost) = (None, None);
        if b.is_some() {
            if let Some((plan, voice)) = plan.zip(voice_start) {
                let offset = plan.timeline.next_start_offset_in_recording_ms;
                next_start = Some(voice + offset.unwrap_or(plan.voice_track.cue_out_ms()));
            } else if let Some(at) = axis.next_start.get() {
                next_start = Some(at);
            } else if is_recording {
                next_ghost = Some(axis.now());
            } else {
                next_ghost = Some(a.map_or(0, |a| a.next_start_ms() - previous_offset));
            }
        }

        // Fondu de A sous la voix : la ou elle a commence pendant la prise, d'apres les marqueurs du plan ensuite.
        let mut fade_start = None;
        let mut fade_ms = self.options.previous_fade_out_ms.max(0);
        if let Some(a) = a {
            if let Some(cues) = plan.and_then(|plan| plan.previous_cues.as_ref()) {
                if let Some(segue) = cues.segue_ms.filter(|segue| *segue < a.next_start_ms()) {
                    fade_start = Some(segue);
                    fade_ms = cues.fade_out_ms.unwrap_or(a.fade_out_ms);
                }
            } else if is_recording && let Some((start, recorded)) = preview_start.zip(axis.record_start.get()) {
                let at = start + recorded;
                if at < a.next_start_ms() {
                    fade_start = Some(at);
                    if at >= a.cue_out_ms() - voice_track_planner::PREVIOUS_CUT_TOLERANCE_MS {
                        fade_ms = a.fade_out_ms;
                    }
                }
            }
        }

        let playhead = if self.is_previewing() || is_recording {
            Some(axis.now())
        } else if self.is_done() && self.is_replaying.get() && !self.orders.is_working() {
            let take = self.take.borrow();
            let replay = take.as_ref().and_then(|take| take.replay.as_ref());
            replay.and_then(|replay| {
                let voice = replay.voice_position_ms().zip(voice_start).map(|(at, start)| start + at);
                let before = || Some(replay.previous_position_ms().filter(|_| a.is_some())? - previous_offset);
                let after = || Some(next_start? + (replay.next_position_ms()? - b?.cue_in_ms()));
                voice.or_else(before).or_else(after)
            })
        } else {
            None
        };

        let history = self.history.borrow();
        let voice_length = plan.map_or(history.duration_ms(), |plan| plan.timeline.recording_duration_ms);
        let intro = b.and_then(|b| Some((b.cues.intro_end_ms? - b.cue_in_ms()).max(0))).unwrap_or(0);

        // La fin de A avant son enchainement (3 s avant la voix sans A), au moins 45 s, etendue a ce qui se passe.
        let zero = a.map_or(voice_start.unwrap_or(0), |a| a.next_start_ms() - previous_offset);
        let view_start = zero - if a.is_some() { TAIL_VIEW_MS } else { 3000 };
        let view_end = [
            playhead.map(|at| at + VIEW_MARGIN_MS),
            voice_start.map(|at| at + voice_length + 4000),
            next_start.map(|at| at + intro + 4000),
            next_ghost.filter(|_| !is_recording).map(|at| at + intro + 2000),
        ]
        .into_iter()
        .flatten()
        .fold(view_start + MIN_VIEW_MS, i32::max);
        timeline.view_start_ms.set(view_start);
        timeline.view_length_ms.set((view_end - view_start).max(1000));
        timeline.ruler_zero_ms.set(zero);

        let waves = self.waves.borrow();
        timeline.has_previous.set(a.is_some());
        if let Some(a) = a {
            timeline.previous_peaks.set(waves.0.as_ref().map(|(peaks, _)| peaks.clone()));
            timeline.previous_ms_per_column.set(waves.0.as_ref().map_or(20, |(_, step)| *step));
            timeline.previous_duration_ms.set(a.duration_ms);
            timeline.previous_offset_ms.set(previous_offset);
            timeline.previous_cue_in_ms.set(a.cue_in_ms());
            timeline.previous_cue_out_ms.set(a.cue_out_ms());
            timeline.previous_segue_ms.set(a.next_start_ms());
            timeline.previous_fade_start_ms.set(fade_start);
            timeline.previous_fade_ms.set(fade_ms);
        }

        timeline.voice_peaks.set(Some(history.peaks()));
        timeline.voice_columns.set(history.count() as i32);
        timeline.voice_ms_per_column.set(history.ms_per_column());
        timeline.voice_gate.set(Some(history.gate()));
        timeline.voice_version.set(history.version());
        timeline.voice_start_ms.set(voice_start);
        timeline.voice_length_ms.set(voice_length);
        timeline.voice_trim_in_ms.set(plan.map_or(0, |plan| plan.voice_track.cue_in_ms()));
        timeline
            .voice_trim_out_ms
            .set(plan.map_or(voice_length, |plan| plan.voice_track.cue_out_ms()));
        timeline.is_recording_live.set(is_recording);

        timeline.has_next.set(b.is_some());
        if let Some(b) = b {
            timeline.next_peaks.set(waves.1.as_ref().map(|(peaks, _)| peaks.clone()));
            timeline.next_ms_per_column.set(waves.1.as_ref().map_or(20, |(_, step)| *step));
            timeline.next_duration_ms.set(b.duration_ms);
            timeline.next_start_ms.set(next_start);
            timeline.next_ghost_ms.set(next_ghost);
            timeline.next_cue_in_ms.set(b.cue_in_ms());
            timeline.next_intro_end_ms.set(b.cues.intro_end_ms);
            timeline.next_cue_out_ms.set(b.cue_out_ms());
        }

        timeline.playhead_ms.set(playhead);
        timeline
            .is_ducking
            .set(is_recording && fade_start.is_some() && self.previous_position_ms.get().is_some());
        timeline.can_move_voice.set(self.can_nudge_voice());
        timeline.can_move_next.set(self.can_nudge_next());
    }

    /// Ou la voix commence par rapport a l'enchainement de A.
    pub fn voice_offset_text(&self) -> String {
        let cues = self
            .plan
            .with(|plan| plan.as_ref()?.previous_cues.clone())
            .filter(|_| self.is_done());
        let Some((previous, cues)) = self.previous.get().zip(cues) else {
            return String::new();
        };
        let before = previous.next_start_ms() - cues.segue_ms.unwrap_or(previous.next_start_ms());
        if before > 0 {
            format!("voix {} avant l'enchaînement de A", flow::seconds(before))
        } else {
            "voix à l'enchaînement de A".to_owned()
        }
    }

    pub fn next_offset_text(&self) -> String {
        let Some(voice) = self
            .plan
            .with(|plan| plan.as_ref().map(|plan| plan.voice_track.clone()))
            .filter(|_| self.is_done() && self.has_next())
        else {
            return String::new();
        };
        let segue = voice.cues.segue_ms.unwrap_or(voice.cue_out_ms());
        if segue >= voice.cue_out_ms() {
            "B part à la fin de la voix".to_owned()
        } else {
            format!("B part à {} de voix", flow::seconds((segue - voice.cue_in_ms()).max(0)))
        }
    }
}
