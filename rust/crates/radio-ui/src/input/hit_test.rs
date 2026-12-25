//! Quel element est sous la souris : `CompositionTarget.HitTestCore`. Un element n'est touche que la ou il dessine quelque chose, meme transparent.

use crate::{
    controls,
    registry::{properties as p, types as t},
    render,
    tree::{ElementId, Tree},
    value::{Matrix, Point, Rect},
};

impl Tree {
    /// Transformation d'un element vers sa fenetre.
    pub fn to_window(&self, id: ElementId) -> Matrix {
        let mut matrix = Matrix::IDENTITY;
        let mut next = Some(id);
        while let Some(id) = next {
            matrix = matrix.then(render::transform(self, id, self.bounds(id)));
            next = self.element(id).visual_parent;
        }
        matrix
    }

    /// Fenetre ou se trouve un element.
    pub fn window_of(&self, id: ElementId) -> ElementId {
        self.visual_ancestors(id).last().unwrap_or(id)
    }

    /// Coin d'une fenetre sur l'ecran, en unites de mise en page.
    pub fn window_origin(&self, window: ElementId) -> Point {
        let popup = self.behaviours.popups.open.iter().find(|popup| popup.root == window);
        popup.map_or(self.input.screen.origin, |popup| popup.position)
    }

    /// Point d'une fenetre, vu d'un element ; sans fenetre, le point est deja dans la sienne.
    pub fn to_local(&self, id: ElementId, window: Option<ElementId>, position: Point) -> Point {
        let own = self.window_of(id);
        let mut point = position;
        if let Some(window) = window.filter(|window| *window != own && self.get(*window).is_some()) {
            let (from, to) = (self.window_origin(window), self.window_origin(own));
            point = Point::new(point.x + from.x - to.x, point.y + from.y - to.y);
        }
        self.to_window(id).inverted().map_or(point, |matrix| matrix.apply(point))
    }

    /// Rectangle d'un element dans sa fenetre.
    pub fn window_bounds(&self, id: ElementId) -> Rect {
        self.to_window(id).bounds(Rect::from_size(self.bounds(id).size()))
    }

    /// Element actif sous un point d'une fenetre (`InputHitTest`).
    pub fn hit_test(&self, window: ElementId, point: Point) -> Option<ElementId> {
        self.hit_first(window, point, Matrix::IDENTITY, &|id| {
            self.bool(id, p::IS_HIT_TEST_VISIBLE) && self.bool(id, p::IS_ENABLED) && !controls::lacks_command(self, id)
        })
    }

    /// Element visible sous un point, meme desactive.
    pub(crate) fn hit_test_any(&self, window: ElementId, point: Point) -> Option<ElementId> {
        self.hit_first(window, point, Matrix::IDENTITY, &|id| self.bool(id, p::IS_HIT_TEST_VISIBLE))
    }

    /// Element actif sous un point, sans la couche qui le recouvre.
    pub(crate) fn hit_test_below(&self, window: ElementId, point: Point, layer: ElementId) -> Option<ElementId> {
        self.hit_first(window, point, Matrix::IDENTITY, &|id| {
            id != layer && self.bool(id, p::IS_HIT_TEST_VISIBLE) && self.bool(id, p::IS_ENABLED) && !controls::lacks_command(self, id)
        })
    }

    fn hit_first(&self, id: ElementId, point: Point, parent: Matrix, accepts: &dyn Fn(ElementId) -> bool) -> Option<ElementId> {
        if !self.is_visible(id) || !accepts(id) {
            return None;
        }
        let matrix = render::transform(self, id, self.bounds(id)).then(parent);
        let local = matrix.inverted()?.apply(point);
        let size = self.bounds(id).size();
        if self.bool(id, p::CLIP_TO_BOUNDS) && (local.x < 0.0 || local.y < 0.0 || local.x > size.width || local.y > size.height) {
            return None;
        }
        if let crate::value::Value::Geometry(clip) = self.value(id, p::CLIP)
            && !clip.path().contains((local.x as f32, local.y as f32))
        {
            return None;
        }
        let mut children = self.element(id).visual_children.clone();
        children.sort_by_key(|child| self.value(*child, p::Z_INDEX).as_int().unwrap_or(0));
        (children.iter().rev())
            .find_map(|child| self.hit_first(*child, point, matrix, accepts))
            .or_else(|| render::is_hit(self, id, local).then_some(id))
    }

    /// Vrai si un element est un autre, ou l'un de ses parents visuels.
    pub fn contains(&self, ancestor: ElementId, id: ElementId) -> bool {
        ancestor == id || self.visual_ancestors(id).any(|other| other == ancestor)
    }

    /// Premier parent d'un type, l'element compris.
    pub fn closest(&self, id: ElementId, kind: crate::registry::TypeId) -> Option<ElementId> {
        std::iter::once(id).chain(self.visual_ancestors(id)).find(|id| self.is_a(*id, kind))
    }

    /// Vrai si l'element et tous ses parents sont visibles, dans une fenetre ouverte.
    pub fn is_effectively_visible(&self, id: ElementId) -> bool {
        self.is_attached(id) && self.is_visible(id) && self.visual_ancestors(id).all(|id| self.is_visible(id))
    }

    /// Element d'une fenetre surgie : son contenu ne se dessine pas, mais couvre toute la fenetre.
    pub(crate) fn is_overlay(&self, id: ElementId) -> bool {
        self.is_a(id, t::LIGHT_DISMISS_OVERLAY_LAYER)
    }
}
