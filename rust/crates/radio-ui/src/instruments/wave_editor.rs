//! Editeur d'onde (`WaveformEditor.cs`) : tout le fichier en haut, la partie montree dessous, et les marqueurs a tirer.

use super::{
    CueMarker, MarkerMove, ZoomRequest,
    draw::{
        GRAB_HALF_WIDTH, Instrument, RULER_HEIGHT, draw_text, faded, fill, grab_band, outline, playhead, precise, round, time_badge, tint,
        vertical_line,
    },
    redraw_over, show_cursor,
    waveform::{self, Wave},
};
use crate::{
    input::{Event, EventKind, FocusMethod, Modifiers, PointerButton},
    model::ToValue,
    render::{Painter, Pen, RoundedRect},
    tree::{ElementId, Tree},
    value::{Brush, CornerRadius, Point, Rect, Size, Value},
};

const OVERVIEW: f64 = 30.0;
const LABEL_HEIGHT: f64 = 18.0;
const LABEL_LANES: usize = 2;
/// Haut de l'onde, sous la vue d'ensemble et les etiquettes.
const WAVE_TOP: f64 = OVERVIEW + LABEL_HEIGHT * LABEL_LANES as f64;
const HANDLE: Size = Size { width: 14.0, height: 16.0 };

/// Ce que la souris fait dans l'editeur.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Drag {
    #[default]
    None,
    Marker(CueMarker),
    /// Ecoute au passage, depuis cette abscisse, une fois que la souris a bouge.
    Scrub {
        from: f64,
        has_moved: bool,
    },
    Overview,
    /// Deplace la vue ; derniere abscisse.
    Pan(f64),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct State {
    drag: Drag,
    hover: Option<Point>,
    /// Marqueur sous la souris, dont la prise est allumee.
    marker: Option<CueMarker>,
}

/// Un marqueur : son instant, son nom et sa couleur.
struct Marker {
    kind: CueMarker,
    ms: i64,
    label: &'static str,
    key: &'static str,
}

/// Un marqueur visible, avec la place de son etiquette.
struct Flag {
    marker: Marker,
    x: f64,
    label: Rect,
}

struct Editor<'a> {
    own: Instrument<'a>,
    state: State,
    size: Size,
    start: i64,
    length: i64,
    duration: i64,
}

impl<'a> Editor<'a> {
    fn new(tree: &'a Tree, id: ElementId) -> Self {
        let own = Instrument { tree, id };
        let duration = own.int("DurationMs");
        Self {
            own,
            state: tree.behaviours.instruments.editors.get(&id).copied().unwrap_or_default(),
            size: tree.bounds(id).size(),
            start: own.int("ViewStartMs"),
            length: view_length(&own),
            duration,
        }
    }

    fn at(&self, ms: i64) -> f64 {
        (ms - self.start) as f64 / self.length as f64 * self.size.width
    }

    fn ms(&self, x: f64) -> i64 {
        self.start + round(x / self.size.width.max(1.0) * self.length as f64) as i64
    }

    fn overview_at(&self, ms: i64) -> f64 {
        if self.duration > 0 {
            ms as f64 / self.duration as f64 * self.size.width
        } else {
            0.0
        }
    }

    fn overview_ms(&self, x: f64) -> i64 {
        round((x / self.size.width.max(1.0)).clamp(0.0, 1.0) * self.duration as f64) as i64
    }

    fn ruler_top(&self) -> f64 {
        (self.size.height - RULER_HEIGHT).max(WAVE_TOP + 10.0)
    }

    fn markers(&self) -> Vec<Marker> {
        let own = &self.own;
        [
            (CueMarker::CueIn, Some(own.int("CueInMs")), "début", "Brush.Ready"),
            (CueMarker::IntroEnd, own.optional("IntroEndMs"), "intro", "Brush.Mode.Auto"),
            (CueMarker::Intro2, own.optional("Intro2Ms"), "intro 2", "Brush.Mode.Auto"),
            (CueMarker::Intro3, own.optional("Intro3Ms"), "intro 3", "Brush.Mode.Auto"),
            (CueMarker::HookIn, own.optional("HookInMs"), "extrait", "Brush.Type.Ad"),
            (CueMarker::HookOut, own.optional("HookOutMs"), "fin d'extrait", "Brush.Type.Ad"),
            (CueMarker::LoopIn, own.optional("LoopInMs"), "boucle", "Brush.Type.Bed"),
            (CueMarker::LoopOut, own.optional("LoopOutMs"), "fin de boucle", "Brush.Type.Bed"),
            (CueMarker::OutroStart, own.optional("OutroStartMs"), "outro", "Brush.Mode.Assist"),
            (CueMarker::Segue, own.optional("SegueMs"), "enchaînement", "Brush.Warning"),
            (CueMarker::Anchor, own.optional("AnchorMs"), "ancre", "Brush.Focus"),
            (CueMarker::CueOut, Some(own.int("CueOutMs")), "fin", "Brush.OnAir"),
        ]
        .into_iter()
        .filter_map(|(kind, ms, label, key)| Some(Marker { kind, ms: ms?, label, key }))
        .collect()
    }

    fn selected(&self) -> Option<CueMarker> {
        match self.own.value("SelectedMarker") {
            Value::Enum(index) => CueMarker::ALL.get(usize::try_from(index).ok()?).copied(),
            _ => None,
        }
    }

    /// Un marqueur survole ou tire.
    fn is_active(&self, marker: CueMarker) -> bool {
        self.state.marker == Some(marker) || self.state.drag == Drag::Marker(marker)
    }

    /// Marqueurs visibles, dans l'ordre du temps ; chaque etiquette va dans la premiere rangee libre.
    fn flags(&self) -> Vec<Flag> {
        let mut markers = self.markers();
        markers.sort_by_key(|marker| marker.ms);
        let selected = self.selected();
        let width = self.size.width;
        let mut lanes = [f64::NEG_INFINITY; LABEL_LANES];
        let mut flags = Vec::new();
        for marker in markers {
            let x = round(self.at(marker.ms)) + 0.5;
            if x < -GRAB_HALF_WIDTH || x > width + GRAB_HALF_WIDTH {
                continue;
            }
            let is_strong = selected == Some(marker.kind) || self.is_active(marker.kind);
            let brush = self.own.brush("Brush.Text.Inverse");
            let text = self.own.label(marker.label, if is_strong { 700 } else { 600 }, 10.5, brush);
            let length = text.width + 10.0;
            let left = if x + 2.0 + length > width { x - length - 2.0 } else { x + 2.0 };
            let is_free = |right: &f64| left >= *right + 4.0;
            let lane = lanes.iter().position(is_free).unwrap_or_else(|| {
                let earliest = lanes.iter().enumerate().min_by(|(_, a), (_, b)| a.total_cmp(b));
                earliest.map_or(0, |(lane, _)| lane)
            });
            lanes[lane] = left + length;
            let top = OVERVIEW + lane as f64 * LABEL_HEIGHT + 1.0;
            flags.push(Flag {
                marker,
                x,
                label: Rect::new(left, top, length, LABEL_HEIGHT - 2.0),
            });
        }
        flags
    }

    /// Marqueur saisi a un point : son etiquette, ou le plus proche dans la prise. A egalite, celui qui est deja choisi reste sous la main.
    fn hit(&self, point: Point) -> Option<CueMarker> {
        if point.y < OVERVIEW {
            return None;
        }
        let holds = |rect: Rect| (rect.x..=rect.right()).contains(&point.x) && (rect.y..=rect.bottom()).contains(&point.y);
        if let Some(flag) = self.flags().into_iter().find(|flag| holds(flag.label)) {
            return Some(flag.marker.kind);
        }
        let selected = self.selected();
        let (mut best, mut nearest) = (None, GRAB_HALF_WIDTH);
        for marker in self.markers() {
            let distance = (self.at(marker.ms) - point.x).abs();
            if distance < nearest || (distance == nearest && best != selected) {
                (best, nearest) = (Some(marker.kind), distance);
            }
        }
        best
    }
}

/// Longueur montree : tout le fichier tant qu'aucune n'est donnee.
fn view_length(own: &Instrument<'_>) -> i64 {
    match own.int("ViewLengthMs") {
        length if length > 0 => length,
        _ => own.int("DurationMs").max(1000),
    }
}

/// Place de l'onde.
pub fn lane(size: Size) -> Rect {
    Rect::new(0.0, WAVE_TOP, size.width, (size.height - WAVE_TOP).max(10.0))
}

pub fn wave(own: &Instrument<'_>, _: usize) -> Wave {
    Wave {
        peaks: own.bytes("Peaks"),
        ms_per_peak: own.int("MsPerColumn"),
        view_start: own.int("ViewStartMs"),
        view_length: view_length(own),
        cue_in: own.int("CueInMs"),
        cue_out: own.int("CueOutMs"),
        is_normalized: own.is("Normalize"),
        shows_ruler: true,
        dims_outside: true,
        empty_text: "forme d'onde non disponible : élément non analysé".into(),
        ..Wave::of_editor("Editor")
    }
}

/// Fond, vue d'ensemble et bande des etiquettes.
pub fn draw(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    let editor = Editor::new(tree, id);
    let own = &editor.own;
    let Rect { width, height, .. } = bounds;
    if width < 2.0 || height < 2.0 {
        return;
    }
    fill(painter, &own.brush("Brush.Bg"), bounds, 0.0);
    fill(painter, &own.brush("Brush.Layer2"), Rect::new(0.0, 0.0, width, OVERVIEW), 0.0);
    if let Some(shapes) = waveform::whole(own, width, OVERVIEW) {
        let brush = own.brush("Brush.Wave.Idle");
        faded(painter, 0.6, |painter| painter.geometry(Some(&brush), None, &shapes.envelope));
    }
    let edge = |ms: i64| editor.overview_at(ms).clamp(0.0, width);
    let (from, to) = (edge(editor.start), edge(editor.start + editor.length));
    if to - from < width - 1.0 {
        let window = Rect::new(from, 0.0, (to - from).max(2.0), OVERVIEW);
        let cue = own.brush("Brush.Cue");
        faded(painter, 0.16, |painter| fill(painter, &cue, window, 0.0));
        let frame = Rect::new(round(from) + 0.5, 0.5, round(to - from).max(2.0), OVERVIEW - 1.0);
        outline(painter, own.brush("Brush.Text.Secondary"), 1.0, frame, 0.0);
    }
    for marker in editor.markers() {
        let x = editor.overview_at(marker.ms);
        vertical_line(painter, &own.brush(marker.key), x, 3.0, OVERVIEW - 3.0, 1.0);
    }
    fill(
        painter,
        &own.brush("Brush.Hairline"),
        Rect::new(0.0, OVERVIEW - 1.0, width, 1.0),
        0.0,
    );
    let labels = Rect::new(0.0, OVERVIEW, width, WAVE_TOP - OVERVIEW);
    fill(painter, &own.brush("Brush.Layer1"), labels, 0.0);
}

/// Zones, marqueurs, tete de lecture et instant sous la souris.
pub fn draw_over(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    let editor = Editor::new(tree, id);
    let own = &editor.own;
    let width = bounds.width;
    let bottom = editor.ruler_top();
    if width < 2.0 || bottom - WAVE_TOP < 2.0 {
        return;
    }
    draw_zones(&editor, painter, bottom);

    let selected = editor.selected();
    for Flag { marker, x, label } in editor.flags() {
        let (is_selected, is_active) = (selected == Some(marker.kind), editor.is_active(marker.kind));
        let brush = own.brush(marker.key);
        if is_active {
            grab_band(painter, &brush, x, WAVE_TOP, bottom);
        }
        let thickness = if is_selected {
            3.0
        } else if is_active {
            2.5
        } else {
            1.0
        };
        vertical_line(painter, &brush, x, OVERVIEW, bottom, thickness);
        let color = if is_selected {
            fill(painter, &brush, label, 3.0);
            own.brush("Brush.Text.Inverse")
        } else {
            let plate = own.brush("Brush.Layer3");
            faded(painter, 0.95, |painter| fill(painter, &plate, label, 3.0));
            if is_active {
                outline(painter, brush.clone(), 1.0, label, 3.0);
            }
            brush.clone()
        };
        let weight = if is_selected || is_active { 700 } else { 600 };
        let text = own.label(marker.label, weight, 10.5, color);
        draw_text(painter, &text, label.x + 5.0, label.y + (label.height - text.height) / 2.0);
        draw_handle(own, painter, &brush, x, bottom);
        if is_active {
            time_badge(own, painter, (x, WAVE_TOP + 4.0), marker.ms, &brush, width);
        }
    }

    let head = own.brush("Brush.Playhead");
    let ms = own.int("PlayheadMs");
    let x = editor.at(ms);
    if (0.0..=width).contains(&x) {
        playhead(own, painter, x, WAVE_TOP, bottom);
        time_badge(own, painter, (x, WAVE_TOP + 12.0), ms, &head, width);
    }
    vertical_line(painter, &head, editor.overview_at(ms), 0.0, OVERVIEW, 2.0);
    draw_pointed(&editor, painter, bottom);

    if tree.focused() == Some(id) {
        let frame = Rect::new(1.0, 1.0, width - 2.0, bounds.height - 2.0);
        outline(painter, own.brush("Brush.Focus"), 2.0, frame, 0.0);
    }
}

/// La couleur situe les zones, le drapeau les nomme.
fn draw_zones(editor: &Editor<'_>, painter: &mut Painter, bottom: f64) {
    let own = &editor.own;
    let (width, height) = (editor.size.width, bottom - WAVE_TOP);
    let [cue_in, cue_out] = ["CueInMs", "CueOutMs"].map(|name| own.int(name));
    let segue = own.optional("SegueMs");
    let value = |name| own.optional(name);
    let zones = [
        (Some(cue_in), value("IntroEndMs"), "Brush.Mode.Auto", 0.10, 0.0, 1.0),
        (value("OutroStartMs"), segue.or(Some(cue_out)), "Brush.Mode.Assist", 0.09, 0.0, 1.0),
        (segue, Some(cue_out), "Brush.Warning", 0.11, 0.0, 1.0),
        (value("HookInMs"), value("HookOutMs"), "Brush.Type.Ad", 0.18, 0.62, 0.38),
        (value("LoopInMs"), value("LoopOutMs"), "Brush.Type.Bed", 0.18, 0.0, 0.38),
    ];
    for (from, to, key, opacity, top, part) in zones {
        if let (Some(from), Some(to)) = (from, to) {
            let across = (editor.at(from), editor.at(to));
            let down = (WAVE_TOP + height * top, height * part);
            tint(painter, &own.brush(key), opacity, across, down, (0.0, width));
        }
    }
    if let Some(fade) = value("FadeOutMs").filter(|fade| *fade > 0) {
        let segue = segue.unwrap_or(cue_out);
        let (from, to) = (editor.at(segue), editor.at(segue + fade));
        if to > from && to >= 0.0 && from <= width {
            let pen = Pen::new(own.brush("Brush.Text.Primary"), 1.5);
            let end = Point::new(to, WAVE_TOP + height / 2.0);
            faded(painter, 0.7, |painter| {
                painter.line(&pen, Point::new(from, WAVE_TOP + 2.0), end);
                painter.line(&pen, Point::new(from, WAVE_TOP + height - 2.0), end);
            });
        }
    }
}

/// Languette a saisir au pied d'un marqueur, rayee comme une prise.
fn draw_handle(own: &Instrument<'_>, painter: &mut Painter, brush: &Brush, x: f64, bottom: f64) {
    let grip = Rect::new(x - HANDLE.width / 2.0, bottom - HANDLE.height, HANDLE.width, HANDLE.height);
    let radius = CornerRadius {
        top_left: 3.0,
        top_right: 3.0,
        ..CornerRadius::default()
    };
    painter.rectangle(Some(brush), None, RoundedRect::new(grip, radius), &[]);
    let ridge = own.brush("Brush.Text.Inverse");
    faded(painter, 0.55, |painter| {
        for side in [-2.0, 2.0] {
            let ridge_at = Rect::new(round(x) + side - 0.5, grip.y + 4.0, 1.0, HANDLE.height - 7.0);
            fill(painter, &ridge, ridge_at, 0.0);
        }
    });
}

/// Instant sous la souris, ecrit dans la regle.
fn draw_pointed(editor: &Editor<'_>, painter: &mut Painter, bottom: f64) {
    let State { drag, hover, marker } = editor.state;
    let is_free = marker.is_none() && !matches!(drag, Drag::Marker(_) | Drag::Overview);
    let Some(point) = hover.filter(|point| is_free && (WAVE_TOP..editor.size.height).contains(&point.y)) else {
        return;
    };
    let own = &editor.own;
    let dots = Pen {
        // Des points sans longueur : Avalonia n'en montre rien, et le trait reste invisible ici aussi.
        dashes: Some(([0.0, 2.0], 0.0)),
        ..Pen::new(own.brush("Brush.Text.Secondary"), 1.0)
    };
    let x = round(point.x) + 0.5;
    faded(painter, 0.6, |painter| {
        painter.line(&dots, Point::new(x, WAVE_TOP), Point::new(x, bottom))
    });
    let text = precise(editor.ms(point.x));
    let text = own.text(&text, "Font.Mono", 600, 11.0, own.brush("Brush.Text.Primary"));
    let is_last = x + 4.0 + text.width + 8.0 > editor.size.width;
    let left = if is_last { x - text.width - 12.0 } else { x + 4.0 };
    let plate = Rect::new(left, bottom + 2.0, text.width + 8.0, RULER_HEIGHT - 4.0);
    fill(painter, &own.brush("Brush.Layer4"), plate, 3.0);
    draw_text(painter, &text, left + 4.0, bottom + 4.0);
}

/// Change ce que fait la souris, et ce qu'elle montre.
fn update(tree: &mut Tree, id: ElementId, change: impl FnOnce(&mut State)) {
    change(tree.behaviours.instruments.editors.entry(id).or_default());
    redraw_over(tree, id);
}

pub fn event(tree: &mut Tree, id: ElementId, event: &mut Event) {
    let state = tree.behaviours.instruments.editors.get(&id).copied().unwrap_or_default();
    match event.kind {
        EventKind::PointerPressed => pressed(tree, id, event),
        EventKind::PointerMoved => moved(tree, id, event, state),
        EventKind::PointerReleased => {
            match state.drag {
                Drag::Marker(_) => {
                    Instrument { tree, id }.execute("DragEndedCommand", &Value::Null);
                    show_cursor(tree, id, "Cross");
                }
                Drag::Scrub { has_moved: true, .. } => {
                    let editor = Editor::new(tree, id);
                    let ms = editor.ms(event.position_in(tree, id).x);
                    editor.own.execute("SeekCommand", &Value::Int(ms));
                }
                _ => {}
            }
            update(tree, id, |state| state.drag = Drag::None);
            tree.capture(None);
        }
        EventKind::PointerExited => update(tree, id, |state| (state.hover, state.marker) = (None, None)),
        EventKind::PointerWheelChanged => {
            let editor = Editor::new(tree, id);
            let delta = event.delta;
            if event.modifiers.intersects(Modifiers::CONTROL | Modifiers::META) {
                let point = event.position_in(tree, id);
                let ms = if point.y < OVERVIEW {
                    editor.overview_ms(point.x)
                } else {
                    editor.ms(point.x)
                };
                editor.own.execute("ZoomCommand", &zoom(delta, ms));
            } else {
                editor.own.execute("ScrollCommand", &scroll(delta, editor.length));
            }
            event.handled = true;
        }
        _ => {}
    }
}

/// Un cran de molette zoome d'une fois et demie autour de la souris.
pub fn zoom(delta: Point, ms: i64) -> Value {
    let factor = if delta.y > 0.0 { 1.5 } else { 1.0 / 1.5 };
    std::rc::Rc::new(ZoomRequest {
        factor,
        anchor_ms: ms as i32,
    })
    .to_value()
}

/// Un cran de molette deplace la vue d'un dixieme de sa longueur.
pub fn scroll(delta: Point, length: i64) -> Value {
    let turn = if delta.y != 0.0 { delta.y } else { delta.x };
    Value::Int((-turn * length as f64 * 0.1) as i64)
}

fn pressed(tree: &mut Tree, id: ElementId, event: &mut Event) {
    tree.focus(id, FocusMethod::Unspecified, Modifiers::NONE);
    let point = event.position_in(tree, id);
    if event.is_down(PointerButton::Middle) || event.is_down(PointerButton::Right) {
        update(tree, id, |state| state.drag = Drag::Pan(point.x));
    } else if event.is_down(PointerButton::Left) {
        let editor = Editor::new(tree, id);
        let drag = if point.y < OVERVIEW {
            editor.own.execute("CenterViewCommand", &Value::Int(editor.overview_ms(point.x)));
            Drag::Overview
        } else if let Some(marker) = editor.hit(point) {
            editor.own.execute("SelectMarkerCommand", &marker.to_value());
            show_cursor(tree, id, "SizeWestEast");
            Drag::Marker(marker)
        } else {
            editor.own.execute("SeekCommand", &Value::Int(editor.ms(point.x)));
            Drag::Scrub {
                from: point.x,
                has_moved: false,
            }
        };
        update(tree, id, |state| state.drag = drag);
    } else {
        return;
    }
    tree.capture(Some(id));
    event.handled = true;
}

fn moved(tree: &mut Tree, id: ElementId, event: &Event, state: State) {
    let point = event.position_in(tree, id);
    let editor = Editor::new(tree, id);
    match state.drag {
        Drag::Overview => editor.own.execute("CenterViewCommand", &Value::Int(editor.overview_ms(point.x))),
        Drag::Marker(marker) => {
            let moved = MarkerMove {
                marker,
                ms: editor.ms(point.x) as i32,
                continuing: true,
            };
            editor.own.execute("MarkerMovedCommand", &std::rc::Rc::new(moved).to_value());
        }
        Drag::Scrub { from, has_moved } => {
            let has_moved = has_moved || (point.x - from).abs() > 2.0;
            if has_moved {
                editor.own.execute("ScrubCommand", &Value::Int(editor.ms(point.x)));
            }
            update(tree, id, |state| state.drag = Drag::Scrub { from, has_moved });
        }
        Drag::Pan(from) => {
            let ms = round(-(point.x - from) / editor.size.width.max(1.0) * editor.length as f64) as i64;
            editor.own.execute("ScrollCommand", &Value::Int(ms));
            update(tree, id, |state| state.drag = Drag::Pan(point.x));
        }
        Drag::None => {
            let marker = editor.hit(point);
            let is_grip = marker.is_some() || point.y < OVERVIEW;
            show_cursor(tree, id, if is_grip { "SizeWestEast" } else { "Cross" });
            update(tree, id, |state| (state.hover, state.marker) = (Some(point), marker));
        }
    }
}
