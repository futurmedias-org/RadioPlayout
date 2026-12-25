//! Fleches dans une liste : portage de `INavigableContainer` et de `ItemsControl.OnKeyDown`.

use crate::{
    controls,
    input::{Event, EventKind, FocusMethod, Key, Modifiers},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
};

/// Deplacement demande par une touche (`NavigationDirection`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Move {
    First,
    Last,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
}

impl Move {
    pub fn of_key(key: Key) -> Option<Self> {
        Some(match key {
            Key::Home => Self::First,
            Key::End => Self::Last,
            Key::Left => Self::Left,
            Key::Right => Self::Right,
            Key::Up => Self::Up,
            Key::Down => Self::Down,
            Key::PageUp => Self::PageUp,
            Key::PageDown => Self::PageDown,
            _ => return None,
        })
    }
}

impl Tree {
    /// Panneau qui porte les conteneurs d'une liste.
    pub(crate) fn items_panel(&self, owner: ElementId) -> Option<ElementId> {
        let presenter = self.template_part(owner, "PART_ItemsPresenter")?;
        self.element(presenter).visual_children.first().copied()
    }

    /// Conteneur construit d'un element de liste.
    pub(crate) fn container_at(&self, owner: ElementId, index: usize) -> Option<ElementId> {
        let panel = self.items_panel(owner)?;
        let children = &self.element(panel).visual_children;
        children
            .iter()
            .copied()
            .find(|child| self.element(*child).item_index == Some(index))
    }

    /// Conteneur d'une liste ou se trouve un element (`GetContainerFromEventSource`).
    pub(crate) fn container_of(&self, owner: ElementId, id: ElementId) -> Option<ElementId> {
        (self.event_route(id).into_iter())
            .find(|id| self.element(*id).logical_parent == Some(owner) && self.element(*id).item_index.is_some())
    }

    fn can_take_focus(&self, id: ElementId) -> bool {
        self.bool(id, p::FOCUSABLE) && controls::is_effectively_enabled(self, id) && self.is_effectively_visible(id)
    }

    /// Rang ou mene un deplacement depuis un autre, dans un panneau. `None` s'il en sort.
    fn target_of(&self, panel: ElementId, direction: Move, from: Option<usize>, count: usize, wraps: bool) -> Option<usize> {
        let is_virtual = self.is_a(panel, t::VIRTUALIZING_STACK_PANEL);
        let orientation = if self.is_a(panel, t::WRAP_PANEL) {
            p::WRAP_ORIENTATION
        } else {
            p::ORIENTATION
        };
        let is_horizontal = self.enumeration(panel, orientation) == 0;
        let step = match direction {
            Move::First => return (count > 0).then_some(0),
            Move::Last => return count.checked_sub(1),
            Move::Left if is_horizontal => -1,
            Move::Right if is_horizontal => 1,
            Move::Up if !is_horizontal => -1,
            Move::Down if !is_horizontal => 1,
            // La pile virtualisee reste sur place quand la fleche ne suit pas sa direction.
            _ => return from.filter(|_| is_virtual && !matches!(direction, Move::PageUp | Move::PageDown)),
        };
        let target = from? as i64 + step;
        if (0..count as i64).contains(&target) {
            return Some(target as usize);
        }
        if !wraps || count == 0 {
            return None;
        }
        Some(if target < 0 { count - 1 } else { 0 })
    }

    /// Prochain conteneur qui peut prendre le focus (`ItemsControl.GetNextControl`). Il est construit s'il etait hors de vue.
    pub(super) fn next_container(&mut self, owner: ElementId, direction: Move, from: Option<ElementId>, wraps: bool) -> Option<ElementId> {
        let panel = self.items_panel(owner)?;
        let count = controls::items(self, owner).len();
        let start = from.and_then(|from| self.element(from).item_index);
        let mut direction = direction;
        let mut current = start;
        for _ in 0..=count {
            let index = self.target_of(panel, direction, current, count, wraps)?;
            let container = match self.container_at(owner, index) {
                Some(container) => container,
                None => {
                    self.scroll_to_item(owner, index);
                    self.container_at(owner, index)?
                }
            };
            if self.can_take_focus(container) {
                return Some(container);
            }
            if Some(index) == start || Some(index) == current {
                return None;
            }
            current = Some(index);
            direction = match direction {
                Move::First => Move::Down,
                Move::Last => Move::Up,
                other => other,
            };
        }
        None
    }

    /// Une liste sans selection passe le focus d'un element a l'autre.
    pub(super) fn items_event(&mut self, id: ElementId, event: &mut Event) {
        if event.kind == EventKind::GotFocus && event.source != id {
            self.set_tab_entry(id, Some(event.source));
        }
        if event.kind != EventKind::KeyDown {
            return;
        }
        let Some(direction) = Move::of_key(event.key) else { return };
        let Some(panel) = self.items_panel(id) else { return };
        let navigable = [t::STACK_PANEL, t::WRAP_PANEL, t::VIRTUALIZING_STACK_PANEL];
        if !navigable.iter().any(|kind| self.is_a(panel, *kind)) {
            return;
        }
        let Some(focused) = self.focused() else { return };
        let current = std::iter::once(focused)
            .chain(self.visual_ancestors(focused))
            .find(|id| self.element(*id).visual_parent == Some(panel));
        let Some(current) = current else { return };
        if let Some(next) = self.next_container(id, direction, Some(current), false) {
            self.focus(next, FocusMethod::Directional, event.modifiers);
            event.handled = true;
        }
    }

    /// Deplace la selection d'une liste, et le focus avec elle (`SelectingItemsControl.MoveSelection`).
    pub(super) fn move_selection(&mut self, owner: ElementId, direction: Move, wraps: bool, extends: bool) -> bool {
        let focused = self.focused().and_then(|focused| self.container_of(owner, focused));
        let from = focused.or_else(|| self.container_at(owner, self.selection_anchor(owner)?));
        let direction = match direction {
            Move::Down | Move::Right if from.is_none() => Move::First,
            Move::Up | Move::Left if from.is_none() => Move::Last,
            direction => direction,
        };
        let Some(next) = self.next_container(owner, direction, from, wraps) else {
            return false;
        };
        let Some(index) = self.element(next).item_index else { return false };
        self.update_selection(
            owner,
            index,
            super::list::Choice {
                extends,
                ..Default::default()
            },
        );
        self.focus(next, FocusMethod::Unspecified, Modifiers::NONE);
        true
    }
}
