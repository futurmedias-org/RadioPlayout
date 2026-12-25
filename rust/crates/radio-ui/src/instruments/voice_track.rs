//! Voice track entre deux elements : la fin de l'element A, la voix, le debut de l'element B, sur un axe commun.

use std::rc::Rc;

use super::{
    VoiceTrackHandle, VoiceTrackHandleMove,
    draw::{Instrument, Members, clipped, faded},
    voices::{self, Lane, MOVABLE, RECORDING, Timeline},
    waveform::Wave,
};
use crate::{
    model::ToValue,
    render::{Painter, Pen},
    tree::{ElementId, Tree},
    value::{Point, Rect, Size},
};

/// Pistes montrees : A et B n'en ont une que s'ils existent.
struct Lanes {
    previous: Option<Lane>,
    voice: Lane,
    next: Option<Lane>,
}

impl Lanes {
    fn new(model: &Members, height: f64) -> Self {
        match (model.is("HasPrevious"), model.is("HasNext")) {
            (true, true) => {
                let [previous, voice, next] = voices::stacked(height);
                Self {
                    previous: Some(previous),
                    voice,
                    next: Some(next),
                }
            }
            (true, false) => {
                let [previous, voice] = voices::stacked(height);
                Self {
                    previous: Some(previous),
                    voice,
                    next: None,
                }
            }
            (false, true) => {
                let [voice, next] = voices::stacked(height);
                Self {
                    previous: None,
                    voice,
                    next: Some(next),
                }
            }
            (false, false) => {
                let [voice] = voices::stacked(height);
                Self {
                    previous: None,
                    voice,
                    next: None,
                }
            }
        }
    }
}

/// Places des trois ondes ; celle d'une piste absente est vide.
pub fn lanes(tree: &Tree, id: ElementId, size: Size) -> Vec<Rect> {
    let Some(model) = voices::model(&Instrument { tree, id }) else {
        return vec![Rect::default(); 3];
    };
    let lanes = Lanes::new(&model, size.height);
    [lanes.previous, Some(lanes.voice), lanes.next]
        .map(|lane| lane.map_or_else(Rect::default, |lane| lane.plot(size.width)))
        .to_vec()
}

pub fn wave(own: &Instrument<'_>, rank: usize) -> Wave {
    let Some(model) = voices::model(own) else {
        return Wave::of_editor("Editor");
    };
    let start = model.int("ViewStartMs");
    let length = model.int("ViewLengthMs").max(1);
    match rank {
        0 => Wave {
            peaks: model.bytes("PreviousPeaks"),
            ms_per_peak: model.int("PreviousMsPerColumn"),
            cue_in: model.int("PreviousCueInMs"),
            cue_out: model.int("PreviousCueOutMs"),
            view_start: start + model.int("PreviousOffsetMs"),
            view_length: length,
            ..voices::unset_element("Editor")
        },
        1 => {
            let has_peaks = model.bytes("VoicePeaks").is_some();
            let has_voice = has_peaks && has_voice(&model);
            voices::voice(&model, has_voice, "la voix se dessinera ici pendant la prise")
        }
        _ => {
            let place = next_start(&model);
            let cue_in = model.int("NextCueInMs");
            Wave {
                peaks: model.bytes("NextPeaks").filter(|_| place.is_some()),
                ms_per_peak: model.int("NextMsPerColumn"),
                cue_in,
                cue_out: model.int("NextCueOutMs"),
                view_start: cue_in + start - place.unwrap_or(0),
                view_length: length,
                visible_from: Some(cue_in),
                opacity: if model.optional("NextStartMs").is_none() { 0.38 } else { 1.0 },
                ..voices::unset_element("Next")
            }
        }
    }
}

pub fn has_voice(model: &Members) -> bool {
    model.optional("VoiceStartMs").is_some() && model.int("VoiceColumns") > 0
}

/// Ou commence B : la ou il a ete lance, ou en fantome la ou il le serait maintenant.
fn next_start(model: &Members) -> Option<i64> {
    model.optional("NextStartMs").or_else(|| model.optional("NextGhostMs"))
}

/// Duree jouee de B.
fn next_length(model: &Members) -> i64 {
    (model.int("NextCueOutMs") - model.int("NextCueInMs")).max(0)
}

pub fn draw_lanes(timeline: &Timeline<'_>, painter: &mut Painter) {
    let model = &timeline.model;
    let width = timeline.size.width;
    let lanes = Lanes::new(model, timeline.size.height);
    let is_live = model.is("IsRecordingLive");
    if let Some(lane) = lanes.previous {
        clipped(painter, lane.plot(width), |painter| draw_previous(timeline, painter, lane));
        let has_faded = model.optional("PreviousFadeStartMs").is_some() && model.optional("VoiceStartMs").is_some();
        let state = if model.is("IsDucking") {
            "baisse sous la voix"
        } else if has_faded && !is_live {
            "coupé sous la voix"
        } else {
            ""
        };
        timeline.gutter(painter, lane, "A — fin", state);
    }

    let lane = lanes.voice;
    clipped(painter, lane.plot(width), |painter| draw_voice(timeline, painter, lane));
    let state = if is_live {
        RECORDING
    } else if model.is("CanMoveVoice") {
        MOVABLE
    } else {
        ""
    };
    timeline.gutter(painter, lane, "VOIX", state);

    if let Some(lane) = lanes.next {
        clipped(painter, lane.plot(width), |painter| draw_next(timeline, painter, lane));
        let state = if model.optional("NextStartMs").is_none() {
            "en attente"
        } else if model.is("CanMoveNext") {
            MOVABLE
        } else {
            ""
        };
        timeline.gutter(painter, lane, "B — intro", state);
    }
}

/// Fin de A : eteinte des que sa baisse sous la voix commence.
fn draw_previous(timeline: &Timeline<'_>, painter: &mut Painter, lane: Lane) {
    let model = &timeline.model;
    let at = |ms: i64| timeline.at(ms - model.int("PreviousOffsetMs"));
    let end = at(model.int("PreviousCueOutMs"));
    if let Some(fade) = model.optional("PreviousFadeStartMs") {
        let from = at(fade);
        let to = at(fade + model.int("PreviousFadeMs").max(0)).min(end);
        if to > from {
            timeline.dim(painter, 0.4, (from, to), lane);
            let ramp = Pen::new(timeline.own.brush("Brush.Text.Primary"), 1.5);
            let last = Point::new(to, lane.top + lane.height / 2.0);
            faded(painter, 0.7, |painter| {
                painter.line(&ramp, Point::new(from, lane.top + 2.0), last);
                painter.line(&ramp, Point::new(from, lane.top + lane.height - 2.0), last);
            });
        }
        timeline.dim(painter, 0.7, (from.max(to), end), lane);
    }
    let segue = at(model.int("PreviousSegueMs"));
    timeline.marker(painter, segue, lane, ("enchaînement", true), "Brush.Warning", 2.0);
    timeline.marker(painter, end, lane, ("fin", false), "Brush.OnAir", 1.5);
}

/// La prise : ses silences eteints, son debut nomme.
fn draw_voice(timeline: &Timeline<'_>, painter: &mut Painter, lane: Lane) {
    let model = &timeline.model;
    let Some(start) = model.optional("VoiceStartMs").filter(|_| has_voice(model)) else {
        return;
    };
    if let Some(gate) = model.bytes("VoiceGate") {
        let step = model.int("VoiceMsPerColumn").max(1);
        let written = usize::try_from(model.int("VoiceColumns")).unwrap_or(0).min(gate.len());
        let at = |column: usize| timeline.at(start + column as i64 * step);
        let mut from = 0;
        for run in gate[..written].chunk_by(|a, b| (*a == 0) == (*b == 0)) {
            let to = from + run.len();
            if run[0] == 0 {
                timeline.dim(painter, 0.5, (at(from), at(to)), lane);
            }
            from = to;
        }
    }
    let from = timeline.at(start + model.int("VoiceTrimInMs"));
    let to = timeline.at(start + model.int("VoiceTrimOutMs"));
    draw_voice_start(timeline, painter, (from, to), lane, is_selected(model, VoiceTrackHandle::Voice));
}

/// Debut de la voix, avec sa prise quand elle peut etre deplacee.
pub fn draw_voice_start(timeline: &Timeline<'_>, painter: &mut Painter, across: (f64, f64), lane: Lane, is_selected: bool) {
    let is_movable = timeline.model.is("CanMoveVoice");
    if is_movable {
        let is_active = is_selected || timeline.is_active(VoiceTrackHandle::Voice);
        timeline.grip(painter, across, lane, is_active);
    }
    let thickness = if is_movable { 2.0 } else { 1.5 };
    timeline.marker(painter, across.0, lane, ("voix", false), "Brush.Cue", thickness);
}

/// Debut de B, avec sa zone de parole.
fn draw_next(timeline: &Timeline<'_>, painter: &mut Painter, lane: Lane) {
    let model = &timeline.model;
    let Some(start) = next_start(model) else { return };
    let is_ghost = model.optional("NextStartMs").is_none();
    let from = timeline.at(start);
    if let Some(intro) = model.optional("NextIntroEndMs") {
        let end = timeline.at(start + (intro - model.int("NextCueInMs")).max(0));
        let brush = timeline.own.brush("Brush.Mode.Auto");
        timeline.tint(painter, &brush, if is_ghost { 0.05 } else { 0.10 }, (from, end), lane);
        timeline.marker(painter, end, lane, ("fin d'intro", false), "Brush.Mode.Auto", 2.0);
    }
    let is_movable = model.is("CanMoveNext");
    if is_movable {
        let is_active = is_selected(model, VoiceTrackHandle::Next) || timeline.is_active(VoiceTrackHandle::Next);
        let to = timeline.at(start + next_length(model));
        timeline.grip(painter, (from, to), lane, is_active);
    }
    let name = if is_ghost { "début (si lancé maintenant)" } else { "début de B" };
    let thickness = if is_movable { 2.0 } else { 1.5 };
    timeline.marker(painter, from, lane, (name, false), "Brush.Ready", thickness);
}

fn is_selected(model: &Members, block: VoiceTrackHandle) -> bool {
    model.value("SelectedHandle") == block.to_value()
}

/// Blocs que la souris peut saisir : piste, debut et fin.
pub fn blocks(timeline: &Timeline<'_>) -> Vec<(VoiceTrackHandle, Lane, i64, i64)> {
    let model = &timeline.model;
    let lanes = Lanes::new(model, timeline.size.height);
    let voice = timeline
        .movable_voice()
        .map(|(from, to)| (VoiceTrackHandle::Voice, lanes.voice, from, to));
    let next = model.optional("NextStartMs").filter(|_| model.is("CanMoveNext"));
    let next = lanes
        .next
        .zip(next)
        .map(|(lane, from)| (VoiceTrackHandle::Next, lane, from, from + next_length(model)));
    voice.into_iter().chain(next).collect()
}

pub fn select(timeline: &Timeline<'_>, block: VoiceTrackHandle) {
    timeline.own.execute("SelectHandleCommand", &block.to_value());
}

/// Le bloc doit commencer la : la voix, a son debut avant rognage.
pub fn moved(timeline: &Timeline<'_>, handle: VoiceTrackHandle, start: i64) {
    let trimmed = match handle {
        VoiceTrackHandle::Voice => timeline.model.int("VoiceTrimInMs"),
        VoiceTrackHandle::Next => 0,
    };
    let moved = VoiceTrackHandleMove {
        handle,
        axis_ms: (start - trimmed) as i32,
    };
    timeline
        .own
        .execute("HandleMovedCommand", &Rc::<VoiceTrackHandleMove>::new(moved).to_value());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Value as V;

    #[test]
    fn a_model_without_neighbours_has_one_lane() {
        let lanes = Lanes::new(&Members(V::Null), 300.0);
        assert!(lanes.previous.is_none() && lanes.next.is_none());
        assert_eq!((lanes.voice.top, lanes.voice.height), (0.0, 278.0));
    }
}
