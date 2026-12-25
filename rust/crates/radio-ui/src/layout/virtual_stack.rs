//! Pile qui ne construit que les elements visibles d'une liste : portage de `VirtualizingStackPanel`, sans l'ancrage du defilement.

use std::rc::Rc;

use super::{measure, panels::Axis};
use crate::{
    controls,
    math::{are_close, is_zero},
    reactive::Role,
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
    /// Conteneur par lequel la tabulation entre dans la liste, garde meme hors de vue : il peut avoir le focus.
    kept: Option<Realized>,
    estimate: f64,
    /// Portion visible de la derniere mesure, et derniere portion connue.
    measured: Span,
    known: Span,
    /// Element vers lequel on defile, et sa position : la mesure part de lui.
    target: Option<(usize, f64)>,
    /// Liste de la derniere mesure.
    items: Rc<[Value]>,
    /// Vrai des que la liste a eu un element : jusque-la, la pile n'occupe aucune place.
    started: bool,
}

impl Default for VirtualStack {
    fn default() -> Self {
        Self {
            realized: Vec::new(),
            kept: None,
            estimate: FIRST_ESTIMATE,
            measured: (0.0, 0.0),
            known: (0.0, 0.0),
            target: None,
            items: Rc::new([]),
            started: false,
        }
    }
}

impl VirtualStack {
    /// Suit les elements d'une liste qui a change. Rend les conteneurs de ceux qui n'y sont plus.
    fn follow(&mut self, items: &Rc<[Value]>) -> Vec<ElementId> {
        let old = std::mem::replace(&mut self.items, items.clone());
        if Rc::ptr_eq(&old, items) || *old == **items {
            return Vec::new();
        }
        let mut gone = Vec::new();
        let mut taken = vec![false; items.len()];
        // L'element garde a part suit la liste comme les autres.
        let kept = self.kept.take();
        self.realized.extend(kept);
        self.realized.retain_mut(|realized| {
            let item = old.get(realized.index);
            // Le plus souvent, l'element est reste pres de sa place.
            let near = |distance: usize| [realized.index.checked_sub(distance), Some(realized.index + distance)];
            let found = (0..=old.len().max(items.len()))
                .flat_map(near)
                .flatten()
                .find(|index| taken.get(*index) == Some(&false) && items.get(*index) == item);
            match found {
                Some(index) => {
                    taken[index] = true;
                    realized.index = index;
                }
                None => gone.push(realized.element),
            }
            found.is_some()
        });
        if let Some(kept) = kept {
            let at = self.realized.iter().position(|realized| realized.element == kept.element);
            self.kept = at.map(|at| self.realized.remove(at));
        }
        self.realized.sort_by_key(|realized| realized.index);
        // Les positions d'avant ne valent plus : la premiere est estimee, les autres s'en deduisent.
        let mut previous: Option<Realized> = None;
        for realized in &mut self.realized {
            realized.start = previous.map_or(realized.index as f64 * self.estimate, |before| {
                before.start + before.length + (realized.index - before.index - 1) as f64 * self.estimate
            });
            previous = Some(*realized);
        }
        gone
    }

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

    /// Position d'un element, estimee s'il n'est pas construit (`GetOrEstimateElementU`).
    fn position(&self, index: usize) -> f64 {
        if let Some(known) = self.realized.iter().find(|realized| realized.index == index) {
            return known.start;
        }
        match (self.realized.first(), self.realized.last()) {
            (Some(first), _) if index < first.index => first.start - (first.index - index) as f64 * self.estimate,
            (_, Some(last)) if index > last.index => last.start + last.length + (index - last.index - 1) as f64 * self.estimate,
            _ => index as f64 * self.estimate,
        }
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
    let gone = state.follow(&items);
    recycle(tree, gone);
    if items.is_empty() {
        recycle(tree, state.realized.drain(..).chain(state.kept.take()).map(|r| r.element).collect());
        tree.element_mut(id).layout.virtual_stack = Some(state);
        return Size::default();
    }
    state.started = true;
    let axis = axis(tree, id);
    // `EstimateElementSizeU` : la moyenne de ceux dont la mesure vaut toujours.
    let measured = state
        .realized
        .iter()
        .map(|r| r.element)
        .filter(|id| tree.is_fresh(*id, Role::Measure));
    let lengths: Vec<f64> = measured.map(|id| axis.uv(tree.desired(id)).0).collect();
    let total: f64 = lengths.iter().sum();
    if total != 0.0 {
        state.estimate = total / lengths.len() as f64;
    }
    let target = state.target.filter(|(index, _)| *index < items.len());
    let (anchor, anchor_start) = target.unwrap_or_else(|| state.anchor(items.len()));
    let mut thickness: f64 = 0.0;
    let mut realize = |tree: &mut Tree, index: usize, item: &Value| {
        let known = state
            .realized
            .iter()
            .chain(&state.kept)
            .find(|r| r.index == index)
            .map(|r| r.element);
        let element = known.unwrap_or_else(|| controls::realize_container(tree, owner, id, index, item));
        tree.set_item_index(element, index);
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

    let known = state.realized.iter().chain(&state.kept);
    let mut gone: Vec<Realized> = known
        .filter(|old| before.iter().all(|new| new.element != old.element))
        .copied()
        .collect();
    let entry = tree.value(owner, p::TAB_ONCE_ACTIVE_ELEMENT).as_element();
    // Un conteneur ecrit dans le fichier n'est jamais garde (`s_itemIsItsOwnContainer`).
    let is_kept = |known: &Realized| Some(known.element) == entry && tree.element(known.element).name_scope.is_none();
    state.kept = gone.iter().position(is_kept).map(|index| gone.remove(index));
    recycle(tree, gone.into_iter().map(|known| known.element).collect());
    state.realized = before;
    if let Some(kept) = state.kept {
        measure(tree, kept.element, available);
    }
    let mut order: Vec<Realized> = state.realized.iter().chain(&state.kept).copied().collect();
    order.sort_by_key(|known| known.index);
    let order: Vec<ElementId> = order.iter().map(|known| known.element).collect();
    tree.sort_visual(id, &order);
    let length = end + (items.len() - last - 1) as f64 * state.estimate;
    tree.element_mut(id).layout.virtual_stack = Some(state);
    axis.size(length, thickness)
}

impl Tree {
    /// Place d'un element de liste dans sa pile, estimee s'il n'est pas construit.
    pub(crate) fn estimated_place(&self, panel: ElementId, index: usize) -> Option<Rect> {
        let state = self.element(panel).layout.virtual_stack.as_ref()?;
        let axis = axis(self, panel);
        let (_, thickness) = axis.uv(self.element(panel).layout.bounds.size());
        let known = state.realized.iter().find(|realized| realized.index == index);
        let (start, length) = known.map_or((index as f64 * state.estimate, state.estimate), |known| (known.start, known.length));
        (index < state.items.len()).then(|| axis.rect(start, 0.0, length, thickness))
    }

    /// Construit la pile autour d'un element, a sa place estimee, le temps qu'on defile jusqu'a lui (`_scrollToElement`). `None` : autour de ce qu'on voit.
    pub(crate) fn aim_stack(&mut self, panel: ElementId, target: Option<(usize, Rect)>) {
        let axis = axis(self, panel);
        let Some(state) = self.element_mut(panel).layout.virtual_stack.as_mut() else {
            return;
        };
        state.target = target.map(|(index, place)| (index, if axis.horizontal { place.x } else { place.y }));
        if target.is_some() {
            self.invalidate(panel, Role::Measure);
        }
    }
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
    let Some(state) = state.filter(|state| state.started) else {
        return Size::default();
    };
    let realized = state.realized.clone();
    let kept = state.kept.map(|kept| (kept.element, state.position(kept.index)));
    if let Some((element, start)) = kept {
        let length = axis.uv(tree.desired(element)).0;
        super::arrange(tree, element, axis.rect(start, 0.0, length, thickness));
    }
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
            tree.invalidate(id, Role::Measure);
            again = true;
        }
    }
    again
}

/// Partie visible d'un element, dans son propre repere (`LayoutManager.CalculateEffectiveViewport`). `None` : il n'est plus dans l'arbre.
fn effective_viewport(tree: &Tree, id: ElementId) -> Option<Rect> {
    let mut chain: Vec<ElementId> = tree.visual_ancestors(id).collect();
    if !chain.last().is_some_and(|root| tree.is_window(*root)) {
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
