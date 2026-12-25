//! Voix posee sur un element : l'element en haut, avec sa baisse sous la voix ; la voix en bas.

use super::{
    VoiceTrackHandle,
    draw::{FlagLabel, Instrument, Members, clipped, flag_label, polyline},
    voice_track::{draw_voice_start, has_voice},
    voices::{self, Lane, MOVABLE, RECORDING, Timeline},
    waveform::Wave,
};
use crate::{
    render::{Painter, Pen},
    value::{Point, Rect, Size, Value},
};

/// Places des deux ondes, l'element puis la voix.
pub fn lanes(size: Size) -> [Rect; 2] {
    voices::stacked(size.height).map(|lane| lane.plot(size.width))
}

pub fn wave(own: &Instrument<'_>, rank: usize) -> Wave {
    let is_host = rank == 0;
    let Some(model) = voices::model(own) else {
        return if is_host {
            voices::unset_element("Editor")
        } else {
            voices::unset_voice()
        };
    };
    if !is_host {
        let import = own.tree.ui().shortcut_text("Ctrl+I");
        let empty = format!("pas encore de voix : Espace écoute l'élément, M ouvre le micro, {import} importe un WAV");
        return voices::voice(&model, has_voice(&model), &empty);
    }
    let cue_in = model.int("HostCueInMs");
    Wave {
        peaks: model.bytes("HostPeaks"),
        ms_per_peak: model.int("HostMsPerColumn"),
        cue_in,
        cue_out: model.int("HostCueOutMs"),
        view_start: model.int("ViewStartMs") + cue_in,
        view_length: model.int("ViewLengthMs").max(1),
        ..voices::unset_element("Editor")
    }
}

/// Baisse de l'element sous la voix, en S comme celle du moteur.
struct Duck {
    /// Debut et fin audibles de la voix.
    start: i64,
    end: i64,
    gain: f64,
    down: i64,
    up: i64,
}

impl Duck {
    /// Rien sans baisse, sans prise ou pendant la prise.
    fn new(model: &Members) -> Option<Self> {
        let gain = model.number("DuckGain").unwrap_or(1.0);
        if gain >= 1.0 || !has_voice(model) || model.is("IsRecordingLive") {
            return None;
        }
        let start = model.int("VoiceStartMs");
        Some(Self {
            start: start + model.int("VoiceTrimInMs"),
            end: start + model.int("VoiceTrimOutMs"),
            gain: gain.clamp(0.0, 1.0),
            down: model.int("DuckDownMs"),
            up: model.int("DuckUpMs"),
        })
    }

    fn at(&self, ms: i64) -> f64 {
        let (distance, length) = if ms < self.start {
            (self.start - ms, self.down)
        } else {
            (ms - self.end, self.up)
        };
        if distance <= 0 {
            return self.gain;
        }
        if distance >= length {
            return 1.0;
        }
        let part = distance as f64 / length as f64;
        self.gain + (1.0 - self.gain) * part * part * (3.0 - 2.0 * part)
    }
}

pub fn draw_lanes(timeline: &Timeline<'_>, painter: &mut Painter) {
    let model = &timeline.model;
    let Size { width, height } = timeline.size;
    let [host, voice] = voices::stacked(height);
    let (has_voice, is_live) = (has_voice(model), model.is("IsRecordingLive"));

    clipped(painter, host.plot(width), |painter| draw_host(timeline, painter, host));
    let name = model.text("HostLabel").to_uppercase();
    let name = if name.is_empty() { "ÉLÉMENT" } else { &name };
    let is_ducked = model.number("DuckGain").is_some_and(|gain| gain < 1.0) && has_voice;
    timeline.gutter(painter, host, name, if is_ducked { "baisse sous la voix" } else { "" });

    if has_voice {
        clipped(painter, voice.plot(width), |painter| {
            let start = model.int("VoiceStartMs");
            let edge = |name| timeline.at(start + model.int(name));
            let across = (edge("VoiceTrimInMs"), edge("VoiceTrimOutMs"));
            let is_selected = model.is("IsVoiceSelected") || timeline.is_dragging();
            draw_voice_start(timeline, painter, across, voice, is_selected);
        });
    }
    let state = if is_live {
        RECORDING
    } else if model.is("CanMoveVoice") {
        MOVABLE
    } else {
        ""
    };
    timeline.gutter(painter, voice, "VOIX", state);

    if !has_voice && !is_live {
        draw_cursor(timeline, painter, host, voice);
    }
}

/// L'element : ce qui suit le depart du suivant est eteint, la voix y continue seule.
fn draw_host(timeline: &Timeline<'_>, painter: &mut Painter, lane: Lane) {
    let model = &timeline.model;
    let cue_in = model.int("HostCueInMs");
    let air = timeline.at((model.int("HostNextStartMs") - cue_in).max(0));
    let (left, right) = timeline.edges();
    timeline.dim(painter, 0.45, (air, right), lane);
    if let Some(intro) = model.optional("HostIntroEndMs") {
        let end = timeline.at(intro - cue_in);
        timeline.marker(painter, end, lane, ("fin d'intro", false), "Brush.Mode.Auto", 1.5);
    }
    timeline.marker(painter, air, lane, ("départ du suivant", false), "Brush.Warning", 2.0);
    let Some(duck) = Duck::new(model) else { return };
    let brush = timeline.own.brush("Brush.Cue");
    let across = (timeline.at(duck.start - duck.down), timeline.at(duck.end + duck.up));
    timeline.tint(painter, &brush, 0.08, across, lane);
    let steps = ((right - left) / 2.0).max(-1.0).floor() as i64;
    let curve = (0..=steps).map(|step| {
        let x = left + step as f64 * 2.0;
        (x, lane.top + 4.0 + (1.0 - duck.at(timeline.ms(x))) * (lane.height - 8.0))
    });
    painter.geometry(None, Some(&Pen::new(brush, 2.0)), &polyline(curve));
}

/// Tant qu'il n'y a pas de prise : ou la voix commencera.
fn draw_cursor(timeline: &Timeline<'_>, painter: &mut Painter, host: Lane, voice: Lane) {
    let x = timeline.at(timeline.model.int("CursorMs"));
    let (left, right) = timeline.edges();
    if x < left || x > right {
        return;
    }
    let brush = timeline.own.brush("Brush.Cue");
    let dashes = Pen {
        dashes: Some(([2.0, 2.0], 1.0)),
        ..Pen::new(brush.clone(), 1.5)
    };
    painter.line(&dashes, Point::new(x, host.top), Point::new(x, voice.top + voice.height));
    let label = FlagLabel {
        text: "la voix commencera ici",
        is_strong: false,
        is_left: false,
    };
    flag_label(&timeline.own, painter, (x, voice.top + 4.0), label, &brush, (left, right));
}

/// La voix, si elle peut etre deplacee : piste, debut et fin.
pub fn blocks(timeline: &Timeline<'_>) -> Vec<(VoiceTrackHandle, Lane, i64, i64)> {
    let [_, lane] = voices::stacked(timeline.size.height);
    let voice = timeline.movable_voice();
    voice
        .map(|(from, to)| (VoiceTrackHandle::Voice, lane, from, to))
        .into_iter()
        .collect()
}

pub fn select(timeline: &Timeline<'_>) {
    if let Value::Data(model) = &timeline.model.0 {
        model.assign("IsVoiceSelected", &Value::Bool(true));
    }
}

pub fn moved(timeline: &Timeline<'_>, start: i64) {
    timeline.own.execute("MoveVoiceCommand", &Value::Int(start));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_goes_down_in_an_s_around_the_voice() {
        let duck = Duck {
            start: 10_000,
            end: 20_000,
            gain: 0.2,
            down: 1000,
            up: 2000,
        };
        assert_eq!(duck.at(9000), 1.0);
        assert!((duck.at(9500) - 0.6).abs() < 1e-9);
        assert_eq!(duck.at(15_000), 0.2);
        assert!((duck.at(21_000) - 0.6).abs() < 1e-9);
        assert_eq!(duck.at(22_000), 1.0);
    }
}
