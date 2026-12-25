//! Pile qui ne construit que les elements visibles d'une liste : portage de `VirtualizingStackPanel`, sans l'ancrage du defilement.

use super::{measure, panels::Axis};
use crate::{
    controls,
    math::{are_close, is_zero},
    registry::properties as p,
    tree::{ElementId, Tree},
    value::{Rect, Size, Value},
};

/// Longueur supposee d'un element tant qu'aucun n'a ete mesure.
const FIRST_ESTIMATE: f64 = 25.0;

/// Conteneur construit : son rang dans la liste, sa position et sa longueur le long de la pile.
#[derive(Debug, Clone, Copy)]
struct Realized {
    index: usize,
    element: ElementId,
    start: f64,
    length: f64,
}

/// Portion visible de la pile, le long de celle-ci.
type Span = (f64, f64);

/// Ce que la pile garde d'une mesure a l'autre.
#[derive(Debug)]
pub(crate) struct VirtualStack {
    /// Conteneurs construits, dans l'ordre de la liste.
    realized: Vec<Realized>,
    estimate: f64,
    /// Portion visible de la derniere mesure, et derniere portion connue.
    measured: Span,
    known: Span,
    /// Place et portion de la derniere mesure : l'estimation n'est refaite que si elles changent.
    inputs: Option<(Size, Span)>,
    /// Vrai des que la liste a eu un element : jusque-la, la pile n'occupe aucune place.
    started: bool,
}

impl Default for VirtualStack {
    fn default() -> Self {
        Self {
            realized: Vec::new(),
            estimate: FIRST_ESTIMATE,
            measured: (0.0, 0.0),
            known: (0.0, 0.0),
            inputs: None,
            started: false,
        }
    }
}

impl VirtualStack {
    /// Element d'ou partir pour remplir la portion visible, et sa position.
    fn anchor(&self, count: usize) -> (usize, f64) {
        let (start, end) = self.measured;
        if is_zero(start) {
            return (0, 0.0);
        }
        if let Some(found) = self.realized.iter().find(|r| r.start + r.length > start && r.start < end) {
            return (found.index, found.start);
        }
        let index = ((start / self.estimate) as usize).min(count - 1);
        (index, index as f64 * self.estimate)
    }
}

fn axis(tree: &Tree, id: ElementId) -> Axis {
    Axis::of(tree, id, p::ORIENTATION)
}

pub(super) fn measure_virtual(tree: &mut Tree, id: ElementId, available: Size) -> Size {
    let Some(owner) = tree.element(id).templated_parent else {
        return Size::default();
    };
    let items = controls::items(tree, owner);
    let mut state = tree.element_mut(id).layout.virtual_stack.take().unwrap_or_default();
    if items.is_empty() {
        recycle(tree, state.realized.drain(..).map(|r| r.element).collect());
        tree.element_mut(id).layout.virtual_stack = Some(state);
        return Size::default();
    }
    state.started = true;
    let axis = axis(tree, id);
    let inputs = Some((available, state.measured));
    if state.inputs != inputs {
        state.inputs = inputs;
        let total: f64 = state.realized.iter().map(|r| r.length).sum();
        if total != 0.0 {
            state.estimate = total / state.realized.len() as f64;
        }
    }
    let (anchor, anchor_start) = state.anchor(items.len());
    let mut thickness: f64 = 0.0;
    let mut realize = |tree: &mut Tree, index: usize, item: &Value| {
        let known = state.realized.iter().find(|r| r.index == index).map(|r| r.element);
        let element = known.unwrap_or_else(|| controls::realize_container(tree, owner, id, index, item));
        let (length, across) = axis.uv(measure(tree, element, available));
        thickness = thickness.max(across);
        (element, length)
    };

    let mut realized = Vec::new();
    let mut end = anchor_start;
    for (index, item) in items.iter().enumerate().skip(anchor) {
        let (element, length) = realize(tree, index, item);
        realized.push(Realized {
            index,
            element,
            start: end,
            length,
        });
        end += length;
        if end >= state.measured.1 {
            break;
        }
    }
    let last = realized.last().map_or(anchor, |r| r.index);
    let mut start = anchor_start;
    let mut before = Vec::new();
    for index in (0..anchor).rev() {
        if start <= state.measured.0 {
            break;
        }
        let (element, length) = realize(tree, index, &items[index]);
        start -= length;
        before.push(Realized {
            index,
            element,
            start,
            length,
        });
    }
    before.reverse();
    before.append(&mut realized);

    let gone = state
        .realized
        .iter()
        .map(|r| r.element)
        .filter(|old| before.iter().all(|new| new.element != *old));
    recycle(tree, gone.collect());
    state.realized = before;
    let length = end + (items.len() - last - 1) as f64 * state.estimate;
    tree.element_mut(id).layout.virtual_stack = Some(state);
    axis.size(length, thickness)
}

fn recycle(tree: &mut Tree, containers: Vec<ElementId>) {
    for container in containers {
        controls::recycle_container(tree, container);
    }
}

pub(super) fn arrange_virtual(tree: &mut Tree, id: ElementId, size: Size) -> Size {
    let axis = axis(tree, id);
    let thickness = axis.uv(size).1;
    let state = tree.element(id).layout.virtual_stack.as_ref();
    let Some(realized) = state.filter(|state| state.started).map(|state| state.realized.clone()) else {
        return Size::default();
    };
    let mut start = realized.first().map_or(0.0, |r| r.start);
    for Realized { element, length, .. } in realized {
        super::arrange(tree, element, axis.rect(start, 0.0, length, thickness));
        start += length;
    }
    size
}

/// Recalcule la portion visible de chaque pile. Rend vrai si l'une d'elles doit etre mesuree a nouveau.
pub(super) fn update_viewports(tree: &mut Tree) -> bool {
    let mut again = false;
    for id in tree.virtual_stacks() {
        let Some(viewport) = effective_viewport(tree, id) else { continue };
        let bounds = tree.element(id).layout.bounds;
        let viewport = viewport.intersect(Rect::from_size(bounds.size()));
        let new = if axis(tree, id).horizontal {
            (viewport.x, viewport.right())
        } else {
            (viewport.y, viewport.bottom())
        };
        let Some(state) = tree.element_mut(id).layout.virtual_stack.as_mut() else {
            continue;
        };
        let old = state.known;
        let moved = !are_close(old.0, new.0) || !are_close(old.1, new.1);
        let outgrown = new.0 < state.measured.0 || new.1 > state.measured.1;
        let needs_measure = moved && outgrown || new.0 < old.0 || new.1 > old.1;
        state.known = new;
        if needs_measure && state.measured != new {
            state.measured = new;
            again = true;
        }
    }
    again
}

/// Partie visible d'un element, dans son propre repere (`LayoutManager.CalculateEffectiveViewport`). `None` : il n'est plus dans l'arbre.
fn effective_viewport(tree: &Tree, id: ElementId) -> Option<Rect> {
    let mut chain: Vec<ElementId> = tree.visual_ancestors(id).collect();
    if chain.last().copied() != tree.root() {
        return None;
    }
    chain.reverse();
    let mut viewport = Rect::from_size(tree.element(*chain.first()?).layout.bounds.size());
    for ancestor in chain {
        let bounds = tree.element(ancestor).layout.bounds;
        if tree.bool(ancestor, p::CLIP_TO_BOUNDS) {
            viewport = bounds.intersect(viewport);
        }
        viewport = viewport.translate(-bounds.x, -bounds.y);
    }
    let bounds = tree.element(id).layout.bounds;
    Some(viewport.translate(-bounds.x, -bounds.y))
}
