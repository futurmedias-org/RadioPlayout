//! Fond et bordure d'un `Border` ou d'un `ContentPresenter` : portage de `BorderRenderHelper` et de `GeometryBuilder`.

use skia_safe::{Path, PathDirection, PathOp, path::ArcSize};

use super::{
    at, corner_radius,
    painter::{Painter, Pen, RoundedRect},
};
use crate::{
    math::is_zero,
    registry::properties as p,
    tree::{ElementId, Tree},
    value::{CornerRadius, Point, Rect, Thickness, Value, empty_path, enums::BackgroundSizing},
};

/// Rayon sous lequel un coin est droit.
const EPSILON: f64 = 0.000_001_53;

pub fn draw(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    let mut thickness = tree.thickness(id, p::BORDER_THICKNESS);
    if let Some(rounding) = tree.rounding(id) {
        thickness = rounding.thickness(thickness);
    }
    let radius = corner_radius(tree, id);
    let sizing = BackgroundSizing::from_value(tree.enumeration(id, p::BACKGROUND_SIZING));
    let background = tree.value(id, p::BACKGROUND).as_brush();
    let brush = tree.value(id, p::BORDER_BRUSH).as_brush();

    // Bordure egale de tous les cotes : un seul rectangle, rempli puis trace.
    if thickness.is_uniform() && sizing == BackgroundSizing::CenterBorder {
        let shadows = match tree.value(id, p::BOX_SHADOW) {
            Value::BoxShadows(shadows) => shadows,
            _ => std::rc::Rc::new([]),
        };
        let mut rect = bounds;
        if !is_zero(thickness.top) {
            rect = rect.deflate(Thickness::uniform(thickness.top * 0.5));
        }
        let pen = brush.map(|brush| Pen::new(brush, thickness.top));
        painter.rectangle(background.as_ref(), pen.as_ref(), RoundedRect::new(rect, radius), &shadows);
        return;
    }
    let inside = bounds.deflate(thickness);
    if inside.width != 0.0 && inside.height != 0.0 {
        painter.geometry(background.as_ref(), None, &outline(bounds, thickness, radius, sizing));
    }
    if bounds.width != 0.0 && bounds.height != 0.0 {
        let outer = outline(bounds, thickness, radius, BackgroundSizing::OuterBorderEdge);
        let inner = outline(bounds, thickness, radius, BackgroundSizing::InnerBorderEdge);
        if let Some(ring) = outer.op(&inner, PathOp::Difference) {
            painter.geometry(brush.as_ref(), None, &ring);
        }
    }
}

/// Un coin : son rayon le long du bord horizontal et le long du bord vertical.
#[derive(Debug, Clone, Copy)]
struct Corner {
    x: f64,
    y: f64,
}

/// `GeometryBuilder.CalculateRoundedCornersRectangleWinUI` et `DrawRoundedCornersRectangle`. Le rayon donne est celui du milieu de la bordure.
fn outline(bounds: Rect, thickness: Thickness, radius: CornerRadius, sizing: BackgroundSizing) -> Path {
    let outside = sizing == BackgroundSizing::OuterBorderEdge;
    let half = Thickness::new(
        thickness.left * 0.5,
        thickness.top * 0.5,
        thickness.right * 0.5,
        thickness.bottom * 0.5,
    );
    let rect = match sizing {
        BackgroundSizing::InnerBorderEdge => bounds.deflate(thickness),
        BackgroundSizing::OuterBorderEdge => bounds,
        BackgroundSizing::CenterBorder => bounds.deflate(half),
    };
    let corner = |radius: f64, x: f64, y: f64| {
        if !outside {
            Corner {
                x: (radius - x).max(0.0),
                y: (radius - y).max(0.0),
            }
        } else if radius.abs() < EPSILON {
            Corner { x: 0.0, y: 0.0 }
        } else {
            Corner {
                x: radius + x,
                y: radius + y,
            }
        }
    };
    let top_left = corner(radius.top_left, half.left, half.top);
    let top_right = corner(radius.top_right, half.right, half.top);
    let bottom_right = corner(radius.bottom_right, half.right, half.bottom);
    let bottom_left = corner(radius.bottom_left, half.left, half.bottom);

    // Deux coins trop grands pour leur bord se le partagent en proportion.
    let share = |start: f64, end: f64, length: f64| {
        if start > length - end {
            let middle = start / (start + end) * length;
            (middle, middle)
        } else {
            (start, length - end)
        }
    };
    let (top_start, top_end) = share(top_left.x, top_right.x, rect.width);
    let (right_start, right_end) = share(top_right.y, bottom_right.y, rect.height);
    let (bottom_start, bottom_end) = share(bottom_left.x, bottom_right.x, rect.width);
    let (left_start, left_end) = share(top_left.y, bottom_left.y, rect.height);
    let (x, y) = (rect.x, rect.y);
    let start = at(x + top_start, y);
    let mut path = empty_path();
    path.move_to(f(start));
    path.line_to(f(at(x + top_end, y)));
    arc(&mut path, at(x + top_end, y), at(x + rect.width, y + right_start), true);
    path.line_to(f(at(x + rect.width, y + right_end)));
    arc(
        &mut path,
        at(x + rect.width, y + right_end),
        at(x + bottom_end, y + rect.height),
        false,
    );
    path.line_to(f(at(x + bottom_start, y + rect.height)));
    arc(&mut path, at(x + bottom_start, y + rect.height), at(x, y + left_end), false);
    path.line_to(f(at(x, y + left_start)));
    arc(&mut path, at(x, y + left_start), start, false);
    path.close();
    path
}

fn f(point: Point) -> (f32, f32) {
    (point.x as f32, point.y as f32)
}

/// Quart d'ellipse. Avalonia trace toujours celui du premier coin, meme sans rayon.
fn arc(path: &mut Path, from: Point, to: Point, always: bool) {
    let (x, y) = ((to.x - from.x).abs(), (to.y - from.y).abs());
    if always || x != 0.0 || y != 0.0 {
        path.arc_to_rotated((x as f32, y as f32), 0.0, ArcSize::Small, PathDirection::CW, f(to));
    }
}
