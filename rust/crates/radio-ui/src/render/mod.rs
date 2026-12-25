//! Dessin de l'arbre dans Skia : portage de `ServerCompositionVisual` (transformations, decoupes, opacite) et de `DrawingContextImpl`
//! (pinceaux, rectangles, ombres), avec les memes appels a Skia, dans le meme ordre et a la meme precision.

mod border;
mod damage;
mod marks;
mod painter;

use skia_safe::{Canvas, ClipOp, Color as SkColor, IRect};

pub(crate) use damage::Damage;
use marks::Mark;
pub(crate) use painter::{Painter, Pen, RoundedRect, fill_paint, transformed};

use crate::{
    instruments,
    layout::{adorned_size, content_scale, defining_geometry, geometry_transform, text_top},
    reactive::Role,
    registry::{properties as p, types as t},
    text::{CaretHit, TextLayout},
    tree::{ElementId, Tree},
    value::{Brush, Color, CornerRadius, Geometry, Matrix, Point, Rect, RelativePoint, Value},
};

/// Opacite cumulee sous laquelle Avalonia ne dessine plus un element.
const INVISIBLE: f32 = 0.003;

/// Ce qui place un element et ses enfants a l'ecran, sans ce qu'il dessine lui-meme.
#[derive(Debug, Clone, PartialEq)]
struct Composition {
    is_visible: bool,
    opacity: f32,
    /// Transformation dans le parent.
    matrix: Matrix,
    clip: Option<(Rect, CornerRadius)>,
    geometry_clip: Option<Geometry>,
}

impl Default for Composition {
    fn default() -> Self {
        Self {
            is_visible: false,
            opacity: 1.0,
            matrix: Matrix::IDENTITY,
            clip: None,
            geometry_clip: None,
        }
    }
}

/// Ce qu'un element recoit de ses parents.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Surroundings {
    /// Du parent vers l'ecran.
    matrix: Matrix,
    opacity: f32,
    /// Partie de l'ecran que ses parents laissent voir.
    clip: Rect,
}

/// Dernier dessin d'un element.
#[derive(Debug, Default)]
pub(crate) struct Painted {
    composition: Composition,
    /// Enfants, dans l'ordre du dessin.
    children: Vec<ElementId>,
    /// Ce que l'element dessine lui-meme, sans ses enfants ni les decoupes, et la transformation pour laquelle cette place vaut.
    own: Rect,
    own_matrix: Option<Matrix>,
    /// Les traces de ce dessin, quand il y en a plusieurs.
    marks: Vec<Mark>,
    /// Place de l'element et de ses enfants a l'ecran.
    extent: Rect,
    around: Option<Surroundings>,
    /// Ce que ses enfants, et le cadre qui l'entoure, recoivent de lui.
    inside: Option<Surroundings>,
    /// Faux s'il n'est pas a l'ecran.
    is_drawn: bool,
    /// Un calcul est a refaire quelque part sous cet element.
    is_dirty: bool,
}

impl Tree {
    /// Dessine tout l'arbre deja mis en page. Le fond du canevas reste a la charge de l'appelant.
    pub fn draw(&mut self, canvas: &mut Canvas) {
        self.update_drawing();
        if let Some(root) = self.root() {
            self.draw_all(canvas, root);
        }
    }

    /// Redessine seulement ce qui a change depuis le dernier dessin, sur un canevas qui a garde celui-ci. Rend les rectangles redessines.
    pub fn redraw(&mut self, canvas: &mut Canvas, background: SkColor) -> Vec<IRect> {
        self.update_drawing();
        self.root()
            .map_or_else(Vec::new, |root| self.redraw_areas(root, canvas, background))
    }

    fn redraw_areas(&mut self, root: ElementId, canvas: &mut Canvas, background: SkColor) -> Vec<IRect> {
        let size = canvas.image_info().dimensions();
        let areas = self.damage_of(root).take(size.width, size.height);
        for area in &areas {
            canvas.save();
            canvas.reset_matrix();
            canvas.clip_rect(skia_safe::Rect::from_irect(area), ClipOp::Intersect, false);
            canvas.clear(background);
            self.draw_within(canvas, root, Some(*area));
            canvas.restore();
        }
        if !areas.is_empty() {
            self.window_drawn(root);
        }
        areas
    }

    fn draw_within(&self, canvas: &mut Canvas, root: ElementId, area: Option<IRect>) {
        let area = area.map(|area| Rect::new(area.left.into(), area.top.into(), area.width().into(), area.height().into()));
        let screen = Matrix::scale(self.scale(), self.scale());
        draw(self, &mut Painter::new(Some(canvas)), root, screen, area);
    }

    /// Dessine une fenetre surgie, comme `draw` la fenetre principale.
    pub fn draw_window(&mut self, window: ElementId, canvas: &mut Canvas) {
        self.update_drawing();
        self.draw_all(canvas, window);
    }

    /// Dessine toute une fenetre.
    fn draw_all(&mut self, canvas: &mut Canvas, window: ElementId) {
        *self.damage_of(window) = Damage::default();
        self.draw_within(canvas, window, None);
        self.window_drawn(window);
    }

    /// Redessine ce qui a change dans une fenetre surgie.
    pub fn redraw_window(&mut self, window: ElementId, canvas: &mut Canvas, background: SkColor) -> Vec<IRect> {
        self.update_drawing();
        self.redraw_areas(window, canvas, background)
    }

    /// Refait les places et les dessins perimes, et note la partie de l'ecran qu'ils changent.
    fn update_drawing(&mut self) {
        let framed = self.input.focus.adorner.map(|(_, adorner)| (adorner, Role::Compose));
        // Le cadre du focus suit un element d'une autre branche : il est verifie a chaque fois.
        for (id, _) in self.take_draw_queue().into_iter().chain(framed) {
            let mut next = self.get(id).map(|_| id);
            while let Some(id) = next {
                let element = self.element(id);
                element.painted.borrow_mut().is_dirty = true;
                next = element.visual_parent;
            }
        }
        for window in self.windows() {
            let bounds = self.element(window).layout.bounds;
            let matrix = Matrix::scale(self.scale(), self.scale());
            let around = Surroundings {
                matrix,
                opacity: 1.0,
                clip: matrix.bounds(bounds),
            };
            // `update` note ce qui change dans `damage`, celui de la fenetre principale : la partie d'une fenetre surgie y passe le temps de son tour.
            if Some(window) == self.root() {
                update(self, window, around);
                continue;
            }
            let main = std::mem::take(&mut self.damage);
            self.damage = std::mem::take(self.damage_of(window));
            update(self, window, around);
            let damage = std::mem::replace(&mut self.damage, main);
            *self.damage_of(window) = damage;
        }
    }

    /// Partie a redessiner d'une fenetre.
    fn damage_of(&mut self, window: ElementId) -> &mut Damage {
        match self.behaviours.popups.open.iter_mut().find(|open| open.root == window) {
            Some(open) => &mut open.damage,
            None => &mut self.damage,
        }
    }

    /// Un element quitte l'ecran : sa place est a redessiner.
    pub(crate) fn erase(&mut self, id: ElementId) {
        let painted = std::mem::take(&mut *self.element(id).painted.borrow_mut());
        if painted.is_drawn {
            let window = self.window_of(id);
            self.damage_of(window).add(painted.extent);
        }
    }
}

/// Met a jour ce que l'ecran montre d'un element et de ses enfants.
fn update(tree: &mut Tree, id: ElementId, around: Surroundings) {
    let mut painted = std::mem::take(&mut *tree.element(id).painted.borrow_mut());
    let was_drawn = painted.is_drawn;
    let is_moved = painted.around != Some(around);
    if was_drawn && !is_moved && !painted.is_dirty {
        *tree.element(id).painted.borrow_mut() = painted;
        return;
    }
    let old_extent = painted.extent;
    painted.is_dirty = false;
    painted.around = Some(around);
    // Un element nouveau, deplace ou recompose change toute sa place ; sinon, seulement ce qui change dedans.
    let mut is_whole = is_moved || !was_drawn;
    if !tree.is_fresh(id, Role::Compose) {
        let (composition, children) = tree.run(id, Role::Compose, |tree| compose(tree, id));
        is_whole |= composition != painted.composition || !is_same_order(&painted.children, &children);
        painted.composition = composition;
        painted.children = children;
    }
    let composition = &painted.composition;
    let opacity = composition.opacity * around.opacity;
    painted.is_drawn = composition.is_visible && opacity > INVISIBLE;
    if !painted.is_drawn {
        painted.extent = Rect::default();
        *tree.element(id).painted.borrow_mut() = painted;
        if was_drawn {
            tree.damage.add(old_extent);
        }
        return;
    }

    let matrix = composition.matrix.then(around.matrix);
    let mut clip = around.clip;
    if let Some((rect, _)) = composition.clip {
        clip = clip.intersect(matrix.bounds(rect));
    }
    if let Some(geometry) = &composition.geometry_clip {
        clip = clip.intersect(matrix.bounds(geometry.bounds()));
    }
    let is_repainted = !tree.is_fresh(id, Role::Paint);
    if is_repainted || painted.own_matrix != Some(matrix) {
        let old_marks = std::mem::take(&mut painted.marks);
        (painted.own, painted.marks) = tree.run(id, Role::Paint, |tree| {
            let mut painter = Painter::new(None);
            painter.set_transform(matrix);
            let bounds = Rect::from_size(tree.bounds(id).size());
            draw_own(tree, &mut painter, id, bounds);
            (painter.extent, painter.marks)
        });
        painted.own_matrix = Some(matrix);
        if is_repainted && !is_whole {
            marks::compare(&old_marks, &painted.marks, clip, &mut tree.damage);
        }
    }

    let inside = Surroundings { matrix, opacity, clip };
    painted.inside = Some(inside);
    let mut extent = painted.own.intersect(clip);
    // Un element entierement redessine l'est avec ses enfants : leurs propres changements sont compris dedans.
    let before = is_whole.then(|| std::mem::take(&mut tree.damage));
    for child in &painted.children {
        update(tree, *child, surroundings(tree, *child).unwrap_or(inside));
        extent = extent.union(tree.element(*child).painted.borrow().extent);
    }
    if let Some(before) = before {
        tree.damage = before;
        tree.damage.add(old_extent);
        tree.damage.add(extent);
    }
    painted.extent = extent;
    *tree.element(id).painted.borrow_mut() = painted;
}

/// Un cadre se place et se decoupe comme l'element qu'il entoure, et non comme sa couche (`ServerCompositionVisual.AdornedVisual`).
fn surroundings(tree: &Tree, id: ElementId) -> Option<Surroundings> {
    let adorned = tree.value(id, p::ADORNED_ELEMENT).as_element()?;
    let inside = tree.get(adorned)?.painted.borrow().inside?;
    Some(Surroundings { opacity: 1.0, ..inside })
}

/// Vrai si les enfants gardes sont toujours dessines dans le meme ordre. Les nouveaux et les disparus notent eux-memes leur place.
fn is_same_order(old: &[ElementId], new: &[ElementId]) -> bool {
    let mut position = 0;
    new.iter().all(|child| match old.iter().position(|old| old == child) {
        Some(found) if found < position => false,
        Some(found) => {
            position = found;
            true
        }
        None => true,
    })
}

fn compose(tree: &Tree, id: ElementId) -> (Composition, Vec<ElementId>) {
    if !tree.is_visible(id) {
        return (Composition::default(), Vec::new());
    }
    let bounds = tree.bounds(id);
    let clip = tree.bool(id, p::CLIP_TO_BOUNDS).then(|| {
        // Seul `Border` arrondit sa decoupe comme son fond.
        let radius = if tree.is_a(id, t::BORDER) {
            corner_radius(tree, id)
        } else {
            CornerRadius::default()
        };
        (Rect::from_size(bounds.size()), radius)
    });
    let composition = Composition {
        is_visible: true,
        opacity: tree.double(id, p::OPACITY) as f32,
        matrix: transform(tree, id, bounds),
        clip,
        geometry_clip: match tree.value(id, p::CLIP) {
            Value::Geometry(clip) => Some(clip),
            // `AdornerLayer.UpdateClip` : la decoupe a la taille de l'element entoure, comptee depuis le coin du cadre.
            _ => adorned_size(tree, id)
                .filter(|_| tree.bool(id, p::IS_CLIP_ENABLED))
                .map(|size| Geometry::rectangle(Rect::from_size(size), 0.0, 0.0)),
        },
    };
    let mut children = tree.element(id).visual_children.clone();
    children.sort_by_key(|child| tree.value(*child, p::Z_INDEX).as_int().unwrap_or(0));
    (composition, children)
}

/// Transformation d'un element dans son parent : la sienne, autour de son origine, puis sa position.
pub(crate) fn transform(tree: &Tree, id: ElementId, bounds: Rect) -> Matrix {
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

/// Dessine un element et ses enfants, tels que `update` les a laisses. `area` borne ce qui est a redessiner.
fn draw(tree: &Tree, painter: &mut Painter, id: ElementId, parent: Matrix, area: Option<Rect>) {
    let element = tree.element(id);
    let painted = element.painted.borrow();
    let is_outside = |place: Rect| area.is_some_and(|area| area.intersect(outset(place)) == Rect::default());
    if !painted.is_drawn || is_outside(painted.extent) {
        return;
    }
    let composition = &painted.composition;
    let framed = painted.around.filter(|_| {
        tree.element(id)
            .visual_parent
            .is_some_and(|layer| tree.is_a(layer, t::ADORNER_LAYER))
    });
    if let Some(around) = framed {
        painter.set_transform(Matrix::IDENTITY);
        painter.push_clip(RoundedRect::new(around.clip, CornerRadius::default()));
    }
    let matrix = composition.matrix.then(framed.map_or(parent, |around| around.matrix));
    painter.set_transform(matrix);

    let saved = painter.opacity;
    if composition.opacity != 1.0 {
        painter.opacity *= f64::from(composition.opacity);
    }
    if let Some((rect, radius)) = composition.clip {
        painter.push_clip(RoundedRect::new(rect, radius));
    }
    if let Some(clip) = &composition.geometry_clip {
        painter.push_geometry_clip(clip.path());
    }

    if !is_outside(painted.own) {
        draw_own(tree, painter, id, Rect::from_size(element.layout.bounds.size()));
    }
    for child in &painted.children {
        draw(tree, painter, *child, matrix, area);
    }

    if composition.geometry_clip.is_some() {
        painter.pop_clip();
    }
    if composition.clip.is_some() {
        painter.pop_clip();
    }
    if framed.is_some() {
        painter.pop_clip();
    }
    painter.opacity = saved;
}

/// Vrai si l'element dessine quelque chose a cet endroit, dans son propre repere.
pub(crate) fn is_hit(tree: &Tree, id: ElementId, point: Point) -> bool {
    if tree.is_overlay(id) {
        return true;
    }
    let mut painter = Painter::probing(point);
    draw_own(tree, &mut painter, id, Rect::from_size(tree.bounds(id).size()));
    painter.is_hit
}

/// Place d'un dessin, avec le lissage de ses bords.
fn outset(place: Rect) -> Rect {
    if place == Rect::default() {
        return place;
    }
    Rect::new(place.x - 1.0, place.y - 1.0, place.width + 2.0, place.height + 2.0)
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
        instruments::draw(tree, painter, id, local);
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
    let editing = tree.editing(id);
    if let Some((start, end)) = editing.as_ref().and_then(|editing| editing.selection) {
        let is_presenter = tree.is_a(id, t::TEXT_PRESENTER);
        let property = if is_presenter {
            p::PRESENTER_SELECTION_BRUSH
        } else {
            p::SELECTION_BRUSH
        };
        if let Some(brush) = tree.value(id, property).as_brush() {
            for area in laid.layout.range(start, end) {
                // `PixelRect.FromRect(rect, 1)` : des pixels entiers, a l'echelle 1 meme sur un ecran plus fin.
                let (x, y) = (area.x.trunc(), area.y.trunc());
                let area = Rect::new(left + x, top + y, area.right().ceil() - x, area.bottom().ceil() - y);
                painter.rectangle(Some(&brush), None, RoundedRect::new(area, CornerRadius::default()), &[]);
            }
        }
    }
    painter.text(&laid.layout, left, top);
    if let Some(caret) = editing.and_then(|editing| editing.caret) {
        draw_caret(tree, painter, id, &laid.layout, caret);
    }
}

/// Trait du curseur d'un champ (`TextPresenter.GetCaretPoints`).
fn draw_caret(tree: &Tree, painter: &mut Painter, id: ElementId, layout: &TextLayout, caret: CaretHit) {
    let inverted = |background: Brush| {
        let Color { r, g, b, .. } = background.color();
        Brush::new(Color {
            a: 0xff,
            r: !r,
            g: !g,
            b: !b,
        })
    };
    let brush = tree.value(id, p::PRESENTER_CARET_BRUSH).as_brush();
    let brush = brush.or_else(|| tree.value(id, p::BACKGROUND).as_brush().map(inverted));
    let place = layout.caret(caret);
    let mut x = place.x.floor() + 0.5;
    // Au bout d'une ligne, le trait reste dans la place du texte.
    if place.x > 0.0 && layout.is_at_line_end(caret) {
        x -= 1.0;
    }
    let pen = Pen::new(brush.unwrap_or_else(|| Brush::new(Color::from_argb(0xff00_0000))), 1.0);
    painter.line(&pen, at(x, place.y.floor() + 0.5), at(x, place.bottom().ceil() - 0.5));
}

fn draw_shape(tree: &Tree, painter: &mut Painter, id: ElementId) {
    let Some(geometry) = defining_geometry(tree, id) else { return };
    let path = transformed(geometry.path(), geometry_transform(tree, id, &geometry));
    let pen = tree.value(id, p::SHAPE_STROKE).as_brush().map(|brush| Pen {
        brush,
        thickness: tree.double(id, p::SHAPE_STROKE_THICKNESS),
        cap: tree.enumeration(id, p::SHAPE_LINE_CAP),
        join: tree.enumeration(id, p::SHAPE_LINE_JOIN),
        miter: tree.double(id, p::SHAPE_MITER_LIMIT),
        dashes: None,
    });
    painter.geometry(tree.value(id, p::SHAPE_FILL).as_brush().as_ref(), pen.as_ref(), &path);
}

/// Coin d'un rectangle, pour les traces.
fn at(x: f64, y: f64) -> Point {
    Point::new(x, y)
}
