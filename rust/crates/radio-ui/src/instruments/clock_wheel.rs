//! Cadran d'une horloge de programmation (`ClockWheel.cs`) : chaque creneau en arc a sa place et a sa duree, les reperes en traits, les trous en
//! pointilles, les debordements sur un anneau exterieur.

use std::f64::consts::{FRAC_PI_2, TAU};

use skia_safe::{Path, PathDirection, path::ArcSize};

use super::draw::{Instrument, Members, draw_text, duration, faded};
use crate::{
    input::{Event, EventKind},
    render::{Painter, Pen},
    tree::{ElementId, Tree},
    value::{Brush, Color, Point, Rect, Value, empty_path, enums::PenLineCap},
};

/// Epaisseur de l'anneau.
const RING: f64 = 26.0;

/// Un creneau, un repere, un trou ou un debordement (`ClockPlanner.Segment`).
struct Segment {
    kind: Value,
    slot: i64,
    start: f64,
    end: f64,
    color: Option<Color>,
    key: Value,
    is_estimated: bool,
}

impl Segment {
    fn is(&self, kind: &str) -> bool {
        self.kind.as_text() == Some(kind)
    }
}

fn segments(own: &Instrument<'_>) -> Vec<Segment> {
    let Value::List(segments) = own.value("Segments") else {
        return Vec::new();
    };
    let read = |segment: &Value| {
        let segment = Members(segment.clone());
        Segment {
            kind: segment.value("Type"),
            slot: segment.optional("SlotIndex").unwrap_or(-1),
            start: segment.int("StartMs") as f64,
            end: segment.int("EndMs") as f64,
            color: segment.value("ColorHex").as_text().and_then(|hex| Color::parse(hex).ok()),
            key: segment.value("BrushKey"),
            is_estimated: segment.is("IsEstimated"),
        }
    };
    segments.iter().map(read).collect()
}

/// Centre et rayon moyen de l'anneau.
fn ring(bounds: Rect) -> (Point, f64) {
    let center = Point::new(bounds.width / 2.0, bounds.height / 2.0);
    (center, bounds.width.min(bounds.height) / 2.0 - 44.0)
}

/// Duree d'un tour : la cible, ou le total planifie d'un ecran sans cible.
fn turn(own: &Instrument<'_>) -> f64 {
    let target = own.number("TargetMs");
    if target > 0.0 {
        target
    } else {
        own.number("PlannedMs").max(60_000.0)
    }
}

/// Un clic sur un arc le choisit.
pub fn event(tree: &Tree, id: ElementId, event: &mut Event) {
    if event.kind != EventKind::PointerPressed {
        return;
    }
    let own = Instrument { tree, id };
    let (center, radius) = ring(tree.bounds(id));
    let point = event.position_in(tree, id);
    let (dx, dy) = (point.x - center.x, point.y - center.y);
    let distance = (dx * dx + dy * dy).sqrt();
    if distance < radius - RING || distance > radius + RING {
        return;
    }
    let mut angle = dy.atan2(dx) + FRAC_PI_2;
    if angle < 0.0 {
        angle += TAU;
    }
    let ms = angle / TAU * turn(&own);
    let hit = segments(&own)
        .into_iter()
        .find(|segment| segment.is("Slot") && ms >= segment.start && ms < segment.end);
    let Some(slot) = hit.map(|segment| Value::Int(segment.slot)) else {
        return;
    };
    if let Value::Data(command) = own.value("SelectCommand")
        && command.can_execute(&slot) == Some(true)
    {
        command.execute(&slot);
        event.handled = true;
    }
}

/// Point d'un cercle.
fn around(center: Point, radius: f64, angle: f64) -> Point {
    Point::new(center.x + radius * angle.cos(), center.y + radius * angle.sin())
}

/// Couronne d'un angle a un autre, de rayon moyen `radius`.
fn band(center: Point, radius: f64, thickness: f64, from: f64, to: f64) -> Path {
    let to = if to - from >= TAU - 1e-4 { from + TAU - 1e-4 } else { to };
    let size = if to - from > std::f64::consts::PI {
        ArcSize::Large
    } else {
        ArcSize::Small
    };
    let point = |radius: f64, angle: f64| {
        let point = around(center, radius, angle);
        (point.x as f32, point.y as f32)
    };
    let (outer, inner) = (radius + thickness / 2.0, radius - thickness / 2.0);
    let radii = |radius: f64| (radius as f32, radius as f32);
    let mut path = empty_path();
    path.move_to(point(outer, from));
    path.arc_to_rotated(radii(outer), 0.0, size, PathDirection::CW, point(outer, to));
    path.line_to(point(inner, to));
    path.arc_to_rotated(radii(inner), 0.0, size, PathDirection::CCW, point(inner, from));
    path.close();
    path
}

pub fn draw(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    let own = Instrument { tree, id };
    let (center, radius) = ring(bounds);
    if radius <= RING {
        return;
    }
    let scale = turn(&own);
    let angle = |ms: f64| -FRAC_PI_2 + TAU * (ms / scale);
    let track = band(center, radius, RING, -FRAC_PI_2, -FRAC_PI_2 + TAU - 1e-4);
    painter.geometry(Some(&own.brush("Brush.Layer3")), None, &track);

    let warning = own.brush("Brush.Warning");
    let error = own.brush("Brush.Error");
    let outer = |from: f64, to: f64| band(center, radius + RING / 2.0 + 7.0, 6.0, from, to);
    let chosen = own.optional("SelectedIndex").unwrap_or(-1);
    let segments = segments(&own);
    for segment in &segments {
        let length = (segment.end - segment.start).max(0.0);
        if segment.is("Marker") || length <= 0.0 {
            continue;
        }
        let (from, to) = (angle(segment.start.min(scale)), angle(segment.end.min(scale)));
        if segment.is("Overrun") || segment.start >= scale {
            // Ce qui depasse l'heure fixe ou la cible.
            let from = angle(segment.start % scale);
            painter.geometry(Some(&error), None, &outer(from, from + TAU * (length / scale).min(1.0)));
            continue;
        }
        if to - from < 0.004 {
            continue;
        }
        if segment.is("Gap") {
            let pen = Pen {
                dashes: Some(([2.0, 2.0], 0.0)),
                ..Pen::new(warning.clone(), 1.5)
            };
            let gap = band(center, radius, RING - 8.0, from + 0.004, to - 0.004);
            painter.geometry(Some(&own.brush("Brush.Warning.Soft")), Some(&pen), &gap);
            continue;
        }
        let brush = segment.color.map_or_else(
            || match segment.key.as_text() {
                None | Some("Brush.Alert") => warning.clone(),
                Some(key) => own.brush(key),
            },
            Brush::new,
        );
        let is_chosen = segment.slot == chosen;
        let thickness = if is_chosen { RING + 8.0 } else { RING };
        let arc = band(center, radius, thickness, from + 0.006, to - 0.006);
        let pen = is_chosen.then(|| Pen::new(own.brush("Brush.Focus"), 2.0));
        // Une duree estimee est un peu attenuee ; la liste l'ecrit « ≈ ».
        let opacity = if segment.is_estimated && !is_chosen { 0.72 } else { 1.0 };
        faded(painter, opacity, |painter| painter.geometry(Some(&brush), pen.as_ref(), &arc));
    }
    // La fin du dernier creneau deborde de la cible.
    let (target, planned) = (own.number("TargetMs"), own.number("PlannedMs"));
    if target > 0.0 && planned > target {
        painter.geometry(Some(&error), None, &outer(angle(0.0), angle((planned - target).min(target))));
    }
    let marker = Pen {
        cap: PenLineCap::Round as i32,
        ..Pen::new(warning, 3.0)
    };
    for segment in segments.iter().filter(|segment| segment.is("Marker")) {
        let angle = angle(segment.start.min(scale));
        let end = |side: f64| around(center, radius + side * (RING / 2.0 + 4.0), angle);
        painter.line(&marker, end(-1.0), end(1.0));
    }

    let muted = own.brush("Brush.Text.Muted");
    let pen = Pen::new(muted.clone(), 1.0);
    let edge = radius + RING / 2.0;
    for quarter in 0..4u8 {
        let angle = -FRAC_PI_2 + f64::from(quarter) * FRAC_PI_2;
        painter.line(&pen, around(center, edge + 2.0, angle), around(center, edge + 6.0, angle));
        // Le quart d'une cible est un nombre entier de ms.
        let part = if target > 0.0 { (scale / 4.0).trunc() } else { scale / 4.0 };
        let text = own.text(&duration(part * f64::from(quarter)), "Font.Mono", 400, 10.0, muted.clone());
        let place = around(center, edge + 22.0, angle);
        draw_text(painter, &text, place.x - text.width / 2.0, place.y - text.height / 2.0);
    }
}
