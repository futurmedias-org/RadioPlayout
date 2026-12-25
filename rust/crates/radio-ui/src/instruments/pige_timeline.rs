//! Frise d'une pige (`PigeTimeline.cs`) : l'heure en une bande, la partie ecoutee, l'extrait marque et la tete de lecture.

use super::draw::{Instrument, draw_text, fill};
use crate::{
    input::{Event, EventKind, PointerButton},
    render::{Painter, Pen, RoundedRect},
    tree::{ElementId, Tree},
    value::{Brush, CornerRadius, Point, Rect, Value},
};

const TOP: f64 = 6.0;
const HEIGHT: f64 = 18.0;
const PAD: f64 = 8.0;

/// Un clic ou un glisser va a cette position.
pub fn event(tree: &mut Tree, id: ElementId, event: &mut Event) {
    let is_held = tree.behaviours.instruments.dragged_pige == Some(id);
    match event.kind {
        EventKind::PointerPressed if event.is_down(PointerButton::Left) => {
            tree.behaviours.instruments.dragged_pige = Some(id);
            tree.capture(Some(id));
            seek(tree, id, event);
            event.handled = true;
        }
        EventKind::PointerMoved if is_held => seek(tree, id, event),
        EventKind::PointerReleased if is_held => {
            tree.behaviours.instruments.dragged_pige = None;
            tree.capture(None);
            event.handled = true;
        }
        _ => {}
    }
}

fn seek(tree: &Tree, id: ElementId, event: &Event) {
    let own = Instrument { tree, id };
    let width = (tree.bounds(id).width - 2.0 * PAD).max(1.0);
    let part = ((event.position_in(tree, id).x - PAD) / width).clamp(0.0, 1.0);
    own.execute("SeekCommand", &Value::Double(part * own.number("DurationMs").max(1.0)));
}

pub fn draw(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    if bounds.width < 20.0 {
        return;
    }
    let own = Instrument { tree, id };
    let duration = own.number("DurationMs");
    let width = (bounds.width - 2.0 * PAD).max(1.0);
    let at = |ms: f64| PAD + (ms / duration.max(1.0)).clamp(0.0, 1.0) * width;
    let bar = |from: f64, to: f64| Rect::new(from, TOP, to - from, HEIGHT);
    let vertical = |painter: &mut Painter, brush: &Brush, thickness: f64, x: f64, top: f64, bottom: f64| {
        painter.line(&Pen::new(brush.clone(), thickness), Point::new(x, top), Point::new(x, bottom));
    };

    let track = RoundedRect::new(bar(PAD, PAD + width), CornerRadius::uniform(4.0));
    let border = Pen::new(own.brush("Brush.Hairline.Strong"), 1.0);
    painter.rectangle(Some(&own.brush("Brush.Layer3")), Some(&border), track, &[]);
    let head = at(own.number("PositionMs"));
    if head > PAD {
        fill(painter, &own.brush("Brush.Cue.Soft"), bar(PAD, head), 4.0);
    }

    let (start, end) = (own.number("RangeStartMs"), own.number("RangeEndMs"));
    if start >= 0.0 {
        let amber = own.brush("Brush.Warning");
        let (from, to) = (at(start), if end >= 0.0 { at(end) } else { at(start) });
        if to > from {
            fill(painter, &own.brush("Brush.Warning.Soft"), bar(from, to), 0.0);
        }
        vertical(painter, &amber, 2.0, from, TOP - 3.0, TOP + HEIGHT + 3.0);
        if end >= 0.0 {
            vertical(painter, &amber, 2.0, to, TOP - 3.0, TOP + HEIGHT + 3.0);
        }
    }

    // Une graduation toutes les cinq minutes, ecrite tous les quarts d'heure ; une pige ne depasse pas quelques heures.
    let muted = own.brush("Brush.Text.Muted");
    let minutes = (duration / 60_000.0).clamp(0.0, 24.0 * 60.0) as u32;
    for minute in (0..=minutes).step_by(5) {
        let x = at(f64::from(minute) * 60_000.0);
        let is_major = minute % 15 == 0;
        let length = if is_major { 8.0 } else { 5.0 };
        vertical(painter, &muted, 1.0, x, TOP + HEIGHT + 2.0, TOP + HEIGHT + length);
        if is_major {
            let text = own.text(&format!("{minute}:00"), "Font.Mono", 400, 10.0, muted.clone());
            let left = (x - text.width / 2.0).min(bounds.width - text.width).max(0.0);
            draw_text(painter, &text, left, TOP + HEIGHT + 10.0);
        }
    }

    let cue = own.brush("Brush.Cue");
    vertical(painter, &cue, 2.0, head, TOP - 4.0, TOP + HEIGHT + 4.0);
    painter.ellipse(&cue, Rect::new(head - 4.0, TOP - 8.0, 8.0, 8.0));
}
