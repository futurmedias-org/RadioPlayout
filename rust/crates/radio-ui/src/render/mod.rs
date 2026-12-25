//! Dessin de l'arbre dans Skia : portage de `ServerCompositionVisual` (transformations, decoupes, opacite) et de `DrawingContextImpl`
//! (pinceaux, rectangles, ombres), avec les memes appels a Skia, dans le meme ordre et a la meme precision.

mod border;
mod custom;
mod instruments;
mod painter;
mod waveform;
mod waveform_sampler;

use skia_safe::Canvas;

pub(crate) use painter::fill_paint;

use crate::{
    layout::{content_scale, defining_geometry, geometry_transform, text_top},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::{CornerRadius, Matrix, Point, Rect, RelativePoint, Value},
};
use painter::{Painter, Pen, RoundedRect};

/// Opacite cumulee sous laquelle Avalonia ne dessine plus un element.
const INVISIBLE: f32 = 0.003;

impl Tree {
    /// Dessine l'arbre deja mis en page. Le fond du canevas reste a la charge de l'appelant.
    pub fn draw(&self, canvas: &mut Canvas) {
        let Some(root) = self.root() else { return };
        let screen = Matrix::scale(self.scale(), self.scale());
        draw(self, &mut Painter::new(canvas), root, screen, 1.0);
    }
}

/// Transformation d'un element dans son parent : la sienne, autour de son origine, puis sa position.
fn transform(tree: &Tree, id: ElementId, bounds: Rect) -> Matrix {
    let mut own = Matrix::IDENTITY;
    if let Value::Transform(matrix) = tree.value(id, p::RENDER_TRANSFORM) {
        let origin = match tree.value(id, p::RENDER_TRANSFORM_ORIGIN) {
            Value::RelativePoint(origin) => origin,
            _ => RelativePoint::CENTER,
        };
        let origin = origin.to_pixels(bounds.size());
        own = Matrix::translation(-origin.x, -origin.y)
            .then(matrix)
            .then(Matrix::translation(origin.x, origin.y));
    }
    if let Some(scale) = content_scale(tree, id) {
        own = own.then(scale);
    }
    own.then(Matrix::translation(bounds.x, bounds.y))
}

fn draw(tree: &Tree, painter: &mut Painter, id: ElementId, parent: Matrix, parent_opacity: f32) {
    let opacity = tree.double(id, p::OPACITY) as f32;
    let effective = opacity * parent_opacity;
    if !tree.is_visible(id) || effective <= INVISIBLE {
        return;
    }
    let bounds = tree.element(id).layout.bounds;
    let matrix = transform(tree, id, bounds).then(parent);
    let local = Rect::from_size(bounds.size());
    painter.set_transform(matrix);

    let saved = painter.opacity;
    if opacity != 1.0 {
        painter.opacity *= f64::from(opacity);
    }
    let clips = tree.bool(id, p::CLIP_TO_BOUNDS);
    if clips {
        // Seul `Border` arrondit sa decoupe comme son fond.
        let radius = if tree.is_a(id, t::BORDER) {
            corner_radius(tree, id)
        } else {
            CornerRadius::default()
        };
        painter.push_clip(RoundedRect::new(local, radius));
    }
    let clip = match tree.value(id, p::CLIP) {
        Value::Geometry(clip) => Some(clip),
        _ => None,
    };
    if let Some(clip) = &clip {
        painter.push_geometry_clip(clip.path());
    }

    draw_own(tree, painter, id, local);
    let mut children = tree.element(id).visual_children.clone();
    children.sort_by_key(|child| tree.value(*child, p::Z_INDEX).as_int().unwrap_or(0));
    for child in children {
        draw(tree, painter, child, matrix, effective);
    }

    if clip.is_some() {
        painter.pop_clip();
    }
    if clips {
        painter.pop_clip();
    }
    painter.opacity = saved;
}

fn corner_radius(tree: &Tree, id: ElementId) -> CornerRadius {
    match tree.value(id, p::CORNER_RADIUS) {
        Value::CornerRadius(radius) => radius,
        _ => CornerRadius::default(),
    }
}

/// Dessine l'element lui-meme, sans ses enfants.
fn draw_own(tree: &Tree, painter: &mut Painter, id: ElementId, local: Rect) {
    let is = |kind| tree.is_a(id, kind);
    if is(t::BORDER) || is(t::CONTENT_PRESENTER) {
        border::draw(tree, painter, id, local);
    } else if is(t::PANEL) {
        fill_background(tree, painter, id, local);
    } else if is(t::TEXT_BLOCK) || is(t::TEXT_PRESENTER) {
        fill_background(tree, painter, id, local);
        draw_text(tree, painter, id);
    } else if is(t::SHAPE) {
        draw_shape(tree, painter, id);
    } else {
        custom::draw(tree, painter, id, local);
    }
}

fn fill_background(tree: &Tree, painter: &mut Painter, id: ElementId, local: Rect) {
    if let Some(background) = tree.value(id, p::BACKGROUND).as_brush() {
        painter.rectangle(Some(&background), None, RoundedRect::new(local, CornerRadius::default()), &[]);
    }
}

fn draw_text(tree: &Tree, painter: &mut Painter, id: ElementId) {
    let Some(laid) = &tree.element(id).layout.text else { return };
    let left = if tree.is_a(id, t::TEXT_PRESENTER) {
        0.0
    } else {
        crate::math::Rounding(tree.scale()).round(tree.thickness(id, p::PADDING).left)
    };
    let top = text_top(tree, id, laid.layout.height);
    let opacity = painter.opacity;
    laid.layout.draw(painter.canvas(), left, top, opacity);
}

fn draw_shape(tree: &Tree, painter: &mut Painter, id: ElementId) {
    let Some(geometry) = defining_geometry(tree, id) else { return };
    let path = painter::transformed(geometry.path(), geometry_transform(tree, id, &geometry));
    let pen = tree.value(id, p::SHAPE_STROKE).as_brush().map(|brush| Pen {
        brush,
        thickness: tree.double(id, p::SHAPE_STROKE_THICKNESS),
        cap: tree.enumeration(id, p::SHAPE_LINE_CAP),
        join: tree.enumeration(id, p::SHAPE_LINE_JOIN),
        miter: tree.double(id, p::SHAPE_MITER_LIMIT),
    });
    painter.geometry(tree.value(id, p::SHAPE_FILL).as_brush().as_ref(), pen.as_ref(), &path);
}

/// Coin d'un rectangle, pour les traces.
fn at(x: f64, y: f64) -> Point {
    Point::new(x, y)
}
