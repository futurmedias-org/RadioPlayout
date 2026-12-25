//! Instruments que l'application dessine : vumetre, frise d'une pige et cadran d'horloge.
//!
//! Les creneaux du cadran, les editeurs et les pistes de mixage dependent de donnees que seul l'etage `binding` apporte.

use std::f64::consts::{FRAC_PI_2, TAU};

use skia_safe::{Path, PathDirection, path::ArcSize};

use super::painter::{Painter, Pen, RoundedRect};
use crate::{
    text::{RunStyle, Span, TextLayout, TextOptions, Typeface},
    tree::{ElementId, Tree},
    value::{Brush, Color, CornerRadius, Point, Rect, Value, empty_path},
};

/// Ce qu'un instrument lit de son element.
pub(super) struct Instrument<'a> {
    pub tree: &'a Tree,
    pub id: ElementId,
}

impl Instrument<'_> {
    pub(super) fn value(&self, name: &str) -> Value {
        let property = self.tree.registry().find_property(self.tree.element(self.id).type_id, name);
        property.map_or(Value::Null, |property| self.tree.value(self.id, property))
    }

    /// Nombre d'une propriete, entiere ou non.
    pub(super) fn number(&self, name: &str) -> f64 {
        match self.value(name) {
            Value::Double(number) => number,
            Value::Int(number) => number as f64,
            _ => 0.0,
        }
    }

    pub(super) fn brush(&self, key: &str) -> Brush {
        let brush = self.tree.find_resource(self.id, key).and_then(|value| value.as_brush());
        brush.unwrap_or_else(|| Brush::new(Color::from_argb(0xff80_8080)))
    }

    /// Texte d'une police des jetons de design (`Font.Mono`, `Font.UI`).
    pub(super) fn text(&self, text: &str, font: &str, weight: i32, size: f64, brush: Brush) -> TextLayout {
        let family = self.tree.find_resource(self.id, font);
        let family = family.as_ref().and_then(Value::as_text).unwrap_or(crate::text::DEFAULT_FAMILY);
        let style = RunStyle {
            typeface: Typeface {
                family: family.into(),
                weight,
                italic: false,
            },
            size,
            brush: Some(brush),
        };
        let span = Span {
            text: text.into(),
            style: style.clone(),
        };
        TextLayout::new(self.tree.ui().fonts(), &[span], &TextOptions::free(style))
    }
}

pub(super) fn draw_text(painter: &mut Painter, text: &TextLayout, x: f64, y: f64) {
    let opacity = painter.opacity;
    text.draw(painter.canvas(), x, y, opacity);
}

pub(super) fn fill(painter: &mut Painter, brush: &Brush, rect: Rect, radius: f64) {
    painter.rectangle(Some(brush), None, RoundedRect::new(rect, CornerRadius::uniform(radius)), &[]);
}

/// Dessine sous une opacite, qui s'ajoute a celle en cours.
pub(super) fn faded(painter: &mut Painter, opacity: f64, draw: impl FnOnce(&mut Painter)) {
    let saved = painter.opacity;
    painter.opacity *= opacity;
    draw(painter);
    painter.opacity = saved;
}

/// Deviation d'un niveau en dBFS, de 0 a 1 (IEC 60268-18, par segments).
fn deflection(db: f64) -> f64 {
    if !db.is_finite() || db <= -60.0 {
        return 0.0;
    }
    let percent = match db {
        db if db < -50.0 => (db + 60.0) * 0.75,
        db if db < -40.0 => (db + 50.0) * 0.75 + 7.5,
        db if db < -30.0 => (db + 40.0) * 1.5 + 15.0,
        db if db < -20.0 => (db + 30.0) * 2.0 + 30.0,
        db if db < 0.0 => (db + 20.0) * 2.5 + 50.0,
        _ => 100.0,
    };
    (percent / 100.0).clamp(0.0, 1.0)
}

/// Zones ambre et rouge du vumetre, en dBFS.
const WARNING_DB: f64 = -9.0;
const HOT_DB: f64 = -3.0;

/// `LevelMeter.cs`. Le maintien de crete, qui depend du temps, est au niveau de la crete : c'est a l'etage `input` de le faire retomber.
pub fn level_meter(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    const GAP: f64 = 2.0;
    let own = Instrument { tree, id };
    let vertical = matches!(own.value("Orientation"), Value::Enum(1));
    let shows_scale = own.value("ShowScale") == Value::Bool(true);
    let room = match (shows_scale, vertical) {
        (true, true) => 22.0,
        (true, false) => 14.0,
        _ => 0.0,
    };
    let (length, across) = if vertical {
        (bounds.height, bounds.width)
    } else {
        (bounds.width, bounds.height)
    };
    let thickness = (across - room - GAP) / 2.0;
    if thickness <= 0.0 || length <= 0.0 {
        return;
    }
    let [track, low, middle, high, hold] = ["Track", "Low", "Mid", "High", "Hold"].map(|zone| own.brush(&format!("Brush.Meter.{zone}")));
    let (warning, hot) = (deflection(WARNING_DB), deflection(HOT_DB));
    for (index, side) in ["Left", "Right"].into_iter().enumerate() {
        let offset = index as f64 * (thickness + GAP);
        let segment = |from: f64, to: f64| {
            if vertical {
                Rect::new(offset, length * (1.0 - to), thickness, length * (to - from))
            } else {
                Rect::new(length * from, offset, length * (to - from), thickness)
            }
        };
        fill(painter, &track, segment(0.0, 1.0), 2.0);
        let peak = deflection(own.number(&format!("Peak{side}Db")));
        let average = deflection(own.number(&format!("Rms{side}Db")));
        for (level, opacity) in [(peak, 0.38), (average.min(peak), 1.0)] {
            faded(painter, opacity, |painter| {
                if level > 0.0 {
                    fill(painter, &low, segment(0.0, level.min(warning)), 0.0);
                }
                if level > warning {
                    fill(painter, &middle, segment(warning, level.min(hot)), 0.0);
                }
                if level > hot {
                    fill(painter, &high, segment(hot, level), 0.0);
                }
            });
        }
        if peak > 0.004 {
            let mark = if vertical {
                Rect::new(offset, (length * (1.0 - peak) - 1.0).max(0.0), thickness, 2.0)
            } else {
                Rect::new((length * peak - 1.0).min(length - 2.0), offset, 2.0, thickness)
            };
            fill(painter, if peak >= hot { &high } else { &hold }, mark, 0.0);
        }
    }
    if !shows_scale {
        return;
    }
    let marks: &[i32] = if length > 220.0 {
        &[0, -3, -6, -9, -12, -18, -24, -36, -48]
    } else {
        &[0, -6, -12, -24, -48]
    };
    let end = 2.0 * thickness + GAP;
    for &db in marks {
        let label = db.to_string().replace('-', "−");
        let text = own.text(&label, "Font.Mono", 400, 9.0, own.brush("Brush.Text.Muted"));
        let place = deflection(f64::from(db));
        if vertical {
            let y = (length * (1.0 - place) - text.height / 2.0).min(length - text.height).max(0.0);
            draw_text(painter, &text, end + 3.0, y);
        } else {
            let x = (length * place - text.width / 2.0).min(length - text.width).max(0.0);
            draw_text(painter, &text, x, end + 1.0);
        }
    }
}

/// `PigeTimeline.cs` : l'heure en une bande, la partie ecoutee, l'extrait marque et la tete de lecture.
pub fn pige_timeline(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    const TOP: f64 = 6.0;
    const HEIGHT: f64 = 18.0;
    const PAD: f64 = 8.0;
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

/// `ClockWheel.cs`, sans les creneaux : la piste de l'heure et ses quatre graduations.
pub fn clock_wheel(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    const RING: f64 = 26.0;
    let own = Instrument { tree, id };
    let center = Point::new(bounds.width / 2.0, bounds.height / 2.0);
    let radius = bounds.width.min(bounds.height) / 2.0 - 44.0;
    if radius <= RING {
        return;
    }
    let track = band(center, radius, RING, -FRAC_PI_2, -FRAC_PI_2 + TAU - 1e-4);
    painter.geometry(Some(&own.brush("Brush.Layer3")), None, &track);

    let muted = own.brush("Brush.Text.Muted");
    let pen = Pen::new(muted.clone(), 1.0);
    let target = own.number("TargetMs");
    let scale = if target > 0.0 {
        target
    } else {
        own.number("PlannedMs").max(60_000.0)
    };
    let edge = radius + RING / 2.0;
    for quarter in 0..4u8 {
        let angle = -FRAC_PI_2 + f64::from(quarter) * FRAC_PI_2;
        painter.line(&pen, around(center, edge + 2.0, angle), around(center, edge + 6.0, angle));
        let text = own.text(&duration(scale / 4.0 * f64::from(quarter)), "Font.Mono", 400, 10.0, muted.clone());
        let place = around(center, edge + 22.0, angle);
        draw_text(painter, &text, place.x - text.width / 2.0, place.y - text.height / 2.0);
    }
}

/// Duree ecrite « 15:00 », ou « 1:15:00 » a partir d'une heure.
fn duration(ms: f64) -> String {
    let seconds = (ms / 1000.0) as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_follow_the_iec_scale() {
        assert_eq!(deflection(-60.0), 0.0);
        assert_eq!(deflection(-20.0), 0.5);
        assert_eq!(deflection(0.0), 1.0);
        assert_eq!(deflection(f64::NAN), 0.0);
    }

    #[test]
    fn durations_show_hours_only_when_needed() {
        assert_eq!(duration(0.0), "0:00");
        assert_eq!(duration(900_000.0), "15:00");
        assert_eq!(duration(4_500_000.0), "1:15:00");
    }
}
