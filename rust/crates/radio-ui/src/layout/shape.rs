//! Figures : portage de `Shape` et de ses classes derivees.

use crate::{
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::{Geometry, Matrix, Point, Rect, Size, Thickness, Value, enums::Stretch},
};

/// Geometrie d'une figure avant son ajustement a la place donnee.
pub(crate) fn defining_geometry(tree: &Tree, id: ElementId) -> Option<Geometry> {
    if tree.is_a(id, t::PATH) {
        return match tree.value(id, p::PATH_DATA) {
            Value::Geometry(geometry) => Some(geometry),
            _ => None,
        };
    }
    if tree.is_a(id, t::LINE) {
        let point = |property| match tree.value(id, property) {
            Value::Point(point) => point,
            _ => Point::default(),
        };
        return Some(Geometry::line(point(p::LINE_START), point(p::LINE_END)));
    }
    let inside = Rect::from_size(tree.bounds(id).size()).deflate(Thickness::uniform(tree.double(id, p::SHAPE_STROKE_THICKNESS) / 2.0));
    if tree.is_a(id, t::ELLIPSE) {
        Some(Geometry::ellipse(inside))
    } else if tree.is_a(id, t::RECTANGLE) {
        let (x, y) = (tree.double(id, p::RECTANGLE_RADIUS_X), tree.double(id, p::RECTANGLE_RADIUS_Y));
        Some(Geometry::rectangle(inside, x, y))
    } else {
        None
    }
}

pub(super) fn measure(tree: &Tree, id: ElementId, available: Size) -> Size {
    defining_geometry(tree, id).map_or_else(Size::default, |geometry| fit(tree, id, available, geometry.bounds()).0)
}

/// Transformation qui ajuste la figure a la place qu'elle a recue.
pub(crate) fn geometry_transform(tree: &Tree, id: ElementId, geometry: &Geometry) -> Matrix {
    fit(tree, id, tree.bounds(id).size(), geometry.bounds()).1
}

/// `Shape.CalculateSizeAndTransform`.
fn fit(tree: &Tree, id: ElementId, available: Size, shape: Rect) -> (Size, Matrix) {
    let stretch = Stretch::from_value(tree.enumeration(id, p::SHAPE_STRETCH));
    if stretch == Stretch::None {
        return (Size::new(shape.right(), shape.bottom()), Matrix::IDENTITY);
    }
    let ratio = |room: f64, length: f64| {
        if length > 0.0 {
            if room.is_infinite() { 1.0 } else { room / length }
        } else {
            0.0
        }
    };
    let (mut x, mut y) = (ratio(available.width, shape.width), ratio(available.height, shape.height));
    let (free_x, free_y) = (available.width.is_infinite(), available.height.is_infinite());
    if stretch != Stretch::Fill {
        if free_x {
            x = y;
        }
        if free_y {
            y = x;
        }
        let scale = if stretch == Stretch::Uniform { x.min(y) } else { x.max(y) };
        (x, y) = (scale, scale);
    } else {
        if free_x {
            x = 1.0;
        }
        if free_y {
            y = 1.0;
        }
    }
    let transform = Matrix::translation(-shape.x, -shape.y).then(Matrix::scale(x, y));
    (Size::new(shape.width * x, shape.height * y), transform)
}
