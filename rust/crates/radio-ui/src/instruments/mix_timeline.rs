//! Transition de l'editeur de mix (`MixTimeline.cs`) : la fin du precedent en haut, le debut du suivant en bas, pose sous l'enchainement.

use std::rc::Rc;

use super::{
    MixHandle, MixHandleMove,
    draw::{
        self, FlagLabel, GRAB_HALF_WIDTH, Instrument, RULER_HEIGHT, draw_text, faded, fill, flag_label, grab_band, outline, playhead,
        polygon, round, tint, vertical_line,
    },
    redraw_over, show_cursor,
    wave_editor::{scroll, zoom},
    waveform::Wave,
};
use crate::{
    input::{Event, EventKind, FocusMethod, Modifiers, PointerButton},
    model::ToValue,
    render::{Painter, RoundedRect},
    tree::{ElementId, Tree},
    value::{CornerRadius, Point, Rect, Size, Value},
};

const LANE_GAP: f64 = 8.0;
const GRIP: Size = Size { width: 12.0, height: 14.0 };

#[derive(Debug, Clone, Copy, Default)]
pub struct State {
    /// Poignee tiree, et l'instant ou etait la souris.
    drag: Option<(MixHandle, i64)>,
    hover: Option<MixHandle>,
}

/// Piste d'une poignee.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lane {
    Previous,
    Next,
    Both,
}

struct Handle {
    kind: MixHandle,
    x: f64,
    label: &'static str,
    key: &'static str,
    lane: Lane,
    /// Languette en haut de sa piste, ou en bas.
    is_top: bool,
}

struct Timeline<'a> {
    own: Instrument<'a>,
    state: State,
    size: Size,
    start: i64,
    length: i64,
    segue: i64,
}

impl<'a> Timeline<'a> {
    fn new(tree: &'a Tree, id: ElementId) -> Self {
        let own = Instrument { tree, id };
        Self {
            own,
            state: tree.behaviours.instruments.mixes.get(&id).copied().unwrap_or_default(),
            size: tree.bounds(id).size(),
            start: own.int("ViewStartMs"),
            length: own.int("ViewLengthMs").max(1000),
            segue: own.int("SegueMs"),
        }
    }

    fn at(&self, ms: i64) -> f64 {
        (ms - self.start) as f64 / self.length as f64 * self.size.width
    }

    fn ms(&self, x: f64) -> i64 {
        self.start + round(x / self.size.width.max(1.0) * self.length as f64) as i64
    }

    fn handles(&self) -> [Handle; 5] {
        let own = &self.own;
        let handle = |kind, ms, label, key, lane, is_top| Handle {
            kind,
            x: self.at(ms),
            label,
            key,
            lane,
            is_top,
        };
        let (previous, next) = (Lane::Previous, Lane::Next);
        [
            handle(MixHandle::PrevCueOut, own.int("PrevCueOutMs"), "fin", "Brush.OnAir", previous, true),
            handle(
                MixHandle::PrevFadeEnd,
                own.int("PrevFadeEndMs"),
                "fin du fondu de sortie",
                "Brush.Mode.Assist",
                previous,
                false,
            ),
            handle(
                MixHandle::NextFadeEnd,
                own.int("NextFadeEndMs"),
                "fin du fondu d'entrée",
                "Brush.Mode.Auto",
                next,
                true,
            ),
            handle(MixHandle::NextCueIn, self.segue, "début du suivant", "Brush.Ready", next, false),
            handle(MixHandle::Segue, self.segue, "enchaînement", "Brush.Warning", Lane::Both, true),
        ]
    }

    /// La poignee la plus proche dans la piste visee ; la languette departage deux poignees confondues.
    fn hit(&self, point: Point) -> Option<MixHandle> {
        let [previous, next] = lanes(self.size);
        let (lane, area) = if point.y < previous.height + LANE_GAP / 2.0 {
            (Lane::Previous, previous)
        } else if point.y < next.bottom() {
            (Lane::Next, next)
        } else {
            return None;
        };
        let is_upper = point.y - area.y < area.height / 2.0;
        let (mut best, mut lowest) = (None, f64::MAX);
        for handle in self.handles() {
            let is_both = handle.lane == Lane::Both;
            if handle.lane != lane && !(is_both && lane == Lane::Previous) {
                continue;
            }
            let distance = (point.x - handle.x).abs();
            let penalty = if is_both {
                3.0
            } else if is_upper == handle.is_top {
                0.0
            } else {
                6.0
            };
            if distance <= GRAB_HALF_WIDTH && distance + penalty < lowest {
                (best, lowest) = (Some(handle.kind), distance + penalty);
            }
        }
        best
    }
}

/// Places des deux ondes : le precedent, puis le suivant.
pub fn lanes(size: Size) -> [Rect; 2] {
    let height = ((size.height - RULER_HEIGHT - LANE_GAP) / 2.0).max(10.0);
    [0.0, height + LANE_GAP].map(|top| Rect::new(0.0, top, size.width, height))
}

pub fn wave(own: &Instrument<'_>, rank: usize) -> Wave {
    let is_previous = rank == 0;
    let mut wave = Wave {
        shows_ruler: false,
        dims_outside: true,
        empty_text: "forme d'onde non disponible".into(),
        ..Wave::of_editor(if is_previous { "Editor" } else { "Next" })
    };
    // Le client C# ne transmet la vue aux ondes qu'au premier changement d'une propriete : une frise jamais remplie garde leur vue d'origine.
    if !is_filled(own) {
        return wave;
    }
    wave.view_start = own.int("ViewStartMs");
    wave.view_length = own.int("ViewLengthMs").max(1000);
    if is_previous {
        wave.peaks = own.bytes("PrevPeaks");
        wave.ms_per_peak = own.int("PrevMsPerColumn");
        wave.cue_in = own.int("PrevCueInMs");
        wave.cue_out = own.int("PrevCueOutMs");
    } else {
        wave.peaks = own.bytes("NextPeaks");
        wave.ms_per_peak = own.int("NextMsPerColumn");
        wave.cue_in = own.int("NextCueInMs");
        wave.cue_out = own.int("NextCueOutMs");
        // Le suivant ne commence qu'a l'enchainement.
        wave.view_start -= own.int("SegueMs") - wave.cue_in;
        wave.visible_from = Some(wave.cue_in);
    }
    wave
}

/// Vrai si une propriete n'a plus sa valeur par defaut.
fn is_filled(own: &Instrument<'_>) -> bool {
    const NAMES: [&str; 16] = [
        "PrevPeaks",
        "PrevMsPerColumn",
        "PrevCueInMs",
        "PrevCueOutMs",
        "SegueMs",
        "PrevFadeEndMs",
        "NextPeaks",
        "NextMsPerColumn",
        "NextCueInMs",
        "NextCueOutMs",
        "NextFadeEndMs",
        "ViewStartMs",
        "ViewLengthMs",
        "PrevPlayheadMs",
        "NextPlayheadMs",
        "SelectedHandle",
    ];
    let registry = own.tree.registry();
    let kind = own.tree.element(own.id).type_id;
    NAMES.iter().any(|name| {
        registry
            .find_property(kind, name)
            .is_some_and(|property| own.tree.value(own.id, property) != own.tree.default_value(own.id, property))
    })
}

/// Fond des pistes.
pub fn draw(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    if bounds.width < 2.0 {
        return;
    }
    let own = Instrument { tree, id };
    fill(painter, &own.brush("Brush.Layer1"), bounds, 0.0);
    let background = own.brush("Brush.Bg");
    for lane in lanes(bounds.size()) {
        fill(painter, &background, lane, 0.0);
    }
}

/// Chevauchement, rampes des fondus, noms des pistes, regle, poignees et tetes de lecture.
pub fn draw_over(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    let timeline = Timeline::new(tree, id);
    let own = &timeline.own;
    let width = bounds.width;
    if width < 2.0 {
        return;
    }
    let [previous, next] = lanes(bounds.size());
    let handles = timeline.handles();
    let [cue_out, fade_end, next_fade_end, _, segue] = handles.each_ref().map(|handle| handle.x);
    let amber = own.brush("Brush.Warning");
    for lane in [previous, next] {
        tint(painter, &amber, 0.12, (segue, cue_out), (lane.y, lane.height), (0.0, width));
    }

    let ramp = own.brush("Brush.Text.Primary");
    faded(painter, 0.18, |painter| {
        if own.int("PrevFadeEndMs") > timeline.segue {
            let triangle = [(segue, 0.0), (fade_end.min(cue_out), previous.height), (segue, previous.height)];
            painter.geometry(Some(&ramp), None, &polygon(triangle));
        }
        if own.int("NextFadeEndMs") > timeline.segue {
            let triangle = [(segue, next.bottom()), (next_fade_end, next.y), (segue, next.y)];
            painter.geometry(Some(&ramp), None, &polygon(triangle));
        }
    });

    for (name, top) in [("PRÉCÉDENT", previous.y), ("SUIVANT", next.y)] {
        let text = own.label(name, 700, 10.0, own.brush("Brush.Text.Secondary"));
        let plate = Rect::new(6.0, top + 6.0, text.width + 10.0, text.height + 4.0);
        let background = own.brush("Brush.Layer2");
        faded(painter, 0.92, |painter| fill(painter, &background, plate, 3.0));
        draw_text(painter, &text, 11.0, top + 8.0);
    }

    let area = Rect::new(0.0, next.bottom(), width, RULER_HEIGHT);
    let view = (timeline.start, timeline.length);
    draw::ruler(own, painter, area, view, Some(timeline.segue), Some("depuis l'enchaînement"));

    for handle in &handles {
        draw_handle(&timeline, painter, handle, [previous, next]);
    }
    for (name, lane) in [("PrevPlayheadMs", previous), ("NextPlayheadMs", next)] {
        let x = own.optional(name).map(|ms| timeline.at(ms));
        if let Some(x) = x.filter(|x| (0.0..=width).contains(x)) {
            playhead(own, painter, x, lane.y, lane.bottom());
        }
    }
    if tree.focused() == Some(id) {
        let frame = Rect::new(1.0, 1.0, width - 2.0, bounds.height - 2.0);
        outline(painter, own.brush("Brush.Focus"), 2.0, frame, 0.0);
    }
}

fn draw_handle(timeline: &Timeline<'_>, painter: &mut Painter, handle: &Handle, [previous, next]: [Rect; 2]) {
    let own = &timeline.own;
    let (x, width) = (handle.x, timeline.size.width);
    if x < -GRAB_HALF_WIDTH || x > width + GRAB_HALF_WIDTH {
        return;
    }
    let State { drag, hover } = timeline.state;
    let is_selected = own.value("SelectedHandle") == Value::Enum(handle.kind as i32);
    let is_active = hover == Some(handle.kind) || drag.is_some_and(|(kind, _)| kind == handle.kind);
    let brush = own.brush(handle.key);
    let (top, bottom) = match handle.lane {
        Lane::Previous => (previous.y, previous.bottom()),
        Lane::Next => (next.y, next.bottom()),
        Lane::Both => (0.0, next.bottom()),
    };
    if is_active {
        grab_band(painter, &brush, x, top, bottom);
    }
    let thickness = if is_selected {
        3.0
    } else if is_active {
        2.5
    } else {
        1.5
    };
    vertical_line(painter, &brush, x, top, bottom, thickness);
    let grip = |top: f64| Rect::new(x - GRIP.width / 2.0, top, GRIP.width, GRIP.height);
    let label = |is_left| FlagLabel {
        text: handle.label,
        is_strong: is_selected || is_active,
        is_left,
    };
    // L'enchainement porte son nom au milieu de la piste du haut, a gauche du trait.
    if handle.lane == Lane::Both {
        let middle = previous.height / 2.0;
        fill(painter, &brush, grip(middle - GRIP.height / 2.0), 3.0);
        let place = (x - 4.0, middle + GRIP.height / 2.0 + 4.0);
        flag_label(own, painter, place, label(true), &brush, (0.0, width));
        return;
    }
    let (above, below) = if handle.is_top { (0.0, 3.0) } else { (3.0, 0.0) };
    let radius = CornerRadius {
        top_left: above,
        top_right: above,
        bottom_right: below,
        bottom_left: below,
    };
    let (grip, text_top) = if handle.is_top {
        (grip(top), top + GRIP.height + 4.0)
    } else {
        (grip(bottom - GRIP.height), bottom - GRIP.height - 22.0)
    };
    painter.rectangle(Some(&brush), None, RoundedRect::new(grip, radius), &[]);
    flag_label(own, painter, (x + 4.0, text_top), label(false), &brush, (0.0, width));
}

fn update(tree: &mut Tree, id: ElementId, change: impl FnOnce(&mut State)) {
    change(tree.behaviours.instruments.mixes.entry(id).or_default());
    redraw_over(tree, id);
}

pub fn event(tree: &mut Tree, id: ElementId, event: &mut Event) {
    let point = event.position_in(tree, id);
    match event.kind {
        EventKind::PointerPressed => {
            tree.focus(id, FocusMethod::Unspecified, Modifiers::NONE);
            if !event.is_down(PointerButton::Left) {
                return;
            }
            let timeline = Timeline::new(tree, id);
            let Some(handle) = timeline.hit(point) else { return };
            let ms = timeline.ms(point.x);
            timeline.own.execute("SelectHandleCommand", &handle.to_value());
            update(tree, id, |state| state.drag = Some((handle, ms)));
            tree.capture(Some(id));
            event.handled = true;
        }
        EventKind::PointerMoved => {
            let timeline = Timeline::new(tree, id);
            let State { drag, hover } = timeline.state;
            if let Some((handle, last)) = drag {
                let ms = timeline.ms(point.x);
                // Le debut du suivant glisse sous l'enchainement : il se deplace d'autant que la souris.
                let target = if handle == MixHandle::NextCueIn {
                    timeline.segue + (ms - last)
                } else {
                    ms
                };
                let moved = MixHandleMove {
                    handle,
                    timeline_ms: target as i32,
                };
                timeline.own.execute("HandleMovedCommand", &Rc::new(moved).to_value());
                update(tree, id, |state| state.drag = Some((handle, ms)));
                return;
            }
            let handle = timeline.hit(point);
            show_cursor(tree, id, if handle.is_some() { "SizeWestEast" } else { "Arrow" });
            if handle != hover {
                update(tree, id, |state| state.hover = handle);
            }
        }
        EventKind::PointerReleased if Timeline::new(tree, id).state.drag.is_some() => {
            update(tree, id, |state| state.drag = None);
            tree.capture(None);
        }
        EventKind::PointerExited => update(tree, id, |state| state.hover = None),
        EventKind::PointerWheelChanged => {
            let timeline = Timeline::new(tree, id);
            if event.modifiers.contains(Modifiers::SHIFT) {
                timeline.own.execute("ScrollCommand", &scroll(event.delta, timeline.length));
            } else {
                timeline.own.execute("ZoomCommand", &zoom(event.delta, timeline.ms(point.x)));
            }
            event.handled = true;
        }
        _ => {}
    }
}
