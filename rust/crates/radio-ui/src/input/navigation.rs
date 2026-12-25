//! Tabulation : portage de `TabNavigation` et de `KeyboardNavigationHandler`.

use crate::{
    controls,
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
};

/// Sens d'un deplacement du focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Next,
    Previous,
    First,
    Last,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
}

/// `KeyboardNavigationMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Continue,
    Cycle,
    Contained,
    Once,
    None,
    Local,
}

impl Tree {
    /// Element que la touche de tabulation atteint depuis un autre.
    pub fn next_tab_stop(&self, from: ElementId, backwards: bool) -> Option<ElementId> {
        let tabs = Tabs(self);
        if !backwards {
            return tabs.next_tab(Some(from), tabs.group_parent(from), false);
        }
        tabs.previous_tab(Some(from), None, false)
    }
}

/// Parcours de l'arbre visuel, dans l'ordre de la tabulation. Les noms sont ceux d'Avalonia.
struct Tabs<'a>(&'a Tree);

impl Tabs<'_> {
    fn next_tab(&self, from: Option<ElementId>, container: ElementId, down_only: bool) -> Option<ElementId> {
        let mode = self.mode(container);
        match from {
            None => {
                if self.is_tab_stop(container) {
                    return Some(container);
                }
                if let Some(active) = self.active(container) {
                    return self.next_tab(None, active, true);
                }
            }
            Some(from) => {
                if matches!(mode, Mode::Once | Mode::None) && container != from {
                    if down_only {
                        return None;
                    }
                    return self.next_tab(Some(container), self.group_parent(container), down_only);
                }
            }
        }
        let mut first = None;
        let mut next = from;
        let mut current = mode;
        while let Some(found) = self.next_in_group(next, container, current) {
            // Un groupe en boucle est revenu a son debut.
            if first == Some(found) {
                break;
            }
            first = first.or(Some(found));
            if let Some(inside) = self.next_tab(None, found, true) {
                return Some(inside);
            }
            if current == Mode::Once {
                current = Mode::Contained;
            }
            next = Some(found);
        }
        if !down_only && current != Mode::Contained && self.parent(container).is_some() {
            return self.next_tab(Some(container), self.group_parent(container), false);
        }
        None
    }

    fn previous_tab(&self, from: Option<ElementId>, container: Option<ElementId>, down_only: bool) -> Option<ElementId> {
        let container = container.or_else(|| from.map(|from| self.group_parent(from)))?;
        let mode = self.mode(container);
        match from {
            None => {
                if let Some(active) = self.active(container) {
                    return self.previous_tab(None, Some(active), true);
                }
                if mode == Mode::Once {
                    return match self.next_in_group(None, container, mode) {
                        Some(first) => self.previous_tab(None, Some(first), true),
                        None if self.is_tab_stop(container) => Some(container),
                        None if down_only => None,
                        None => self.previous_tab(Some(container), None, false),
                    };
                }
            }
            Some(from) => {
                if matches!(mode, Mode::Once | Mode::None) {
                    if down_only || container == from {
                        return None;
                    }
                    if self.is_tab_stop(container) {
                        return Some(container);
                    }
                    return self.previous_tab(Some(container), None, false);
                }
            }
        }
        let mut first = None;
        let mut next = from;
        while let Some(found) = self.previous_in_group(next, container, mode) {
            if found == container && mode == Mode::Local {
                break;
            }
            if self.is_tab_stop(found) && !self.is_group(found) {
                return Some(found);
            }
            if first == Some(found) {
                break;
            }
            first = first.or(Some(found));
            if let Some(inside) = self.previous_tab(None, Some(found), true) {
                return Some(inside);
            }
            next = Some(found);
        }
        if mode == Mode::Contained {
            return None;
        }
        if from != Some(container) && self.is_tab_stop(container) {
            return Some(container);
        }
        if !down_only && self.parent(container).is_some() {
            return self.previous_tab(Some(container), None, false);
        }
        None
    }

    fn first_child(&self, id: ElementId) -> Option<ElementId> {
        if !self.is_visible_and_enabled(id) {
            return None;
        }
        let mut children = self.0.element(id).visual_children.iter();
        children.find_map(|child| {
            if self.is_visible_and_enabled(*child) {
                Some(*child)
            } else {
                self.first_child(*child)
            }
        })
    }

    fn last_child(&self, id: ElementId) -> Option<ElementId> {
        if !self.is_visible_and_enabled(id) {
            return None;
        }
        let mut children = self.0.element(id).visual_children.iter().rev();
        children.find_map(|child| {
            if self.is_visible_and_enabled(*child) {
                Some(*child)
            } else {
                self.last_child(*child)
            }
        })
    }

    fn first_tab_in_group(&self, container: ElementId) -> Option<ElementId> {
        self.in_tree(container)
            .filter(|id| self.is_tab_stop_or_group(*id))
            .min_by_key(|id| self.index(*id))
    }

    /// Descendance d'un groupe, dans l'ordre, sans entrer dans les groupes qu'il contient.
    fn in_tree(&self, container: ElementId) -> impl Iterator<Item = ElementId> + '_ {
        std::iter::successors(self.next_in_tree(container, container), move |id| self.next_in_tree(*id, container))
    }

    fn last_in_tree(&self, container: ElementId) -> ElementId {
        let mut last = container;
        while let Some(child) = self.last_child(last) {
            last = child;
            if self.is_group(child) {
                break;
            }
        }
        last
    }

    fn last_tab_in_group(&self, container: ElementId) -> Option<ElementId> {
        let mut found: Option<ElementId> = None;
        let mut current = Some(self.last_in_tree(container));
        while let Some(id) = current.filter(|id| *id != container) {
            if self.is_tab_stop_or_group(id) && found.is_none_or(|found| self.index(id) > self.index(found)) {
                found = Some(id);
            }
            current = self.previous_in_tree(id, container);
        }
        found
    }

    fn next_in_tree(&self, id: ElementId, container: ElementId) -> Option<ElementId> {
        let child = if id == container || !self.is_group(id) {
            self.first_child(id)
        } else {
            None
        };
        if child.is_some() || id == container {
            return child;
        }
        let mut parent = id;
        loop {
            if let Some(sibling) = self.next_sibling(parent) {
                return Some(sibling);
            }
            parent = self.parent(parent).filter(|parent| *parent != container)?;
        }
    }

    fn next_sibling(&self, id: ElementId) -> Option<ElementId> {
        let siblings = &self.0.element(self.parent(id)?).visual_children;
        let position = siblings.iter().position(|sibling| *sibling == id)?;
        siblings.get(position + 1).copied()
    }

    fn next_in_group(&self, from: Option<ElementId>, container: ElementId, mode: Mode) -> Option<ElementId> {
        if mode == Mode::None {
            return None;
        }
        let Some(from) = from.filter(|from| *from != container) else {
            return self.first_tab_in_group(container);
        };
        if mode == Mode::Once {
            return None;
        }
        let index = self.index(from);
        let same = std::iter::successors(self.next_in_tree(from, container), |id| self.next_in_tree(*id, container))
            .find(|id| self.is_tab_stop_or_group(*id) && self.index(*id) == index);
        same.or_else(|| {
            let stops = || self.in_tree(container).filter(|id| self.is_tab_stop_or_group(*id));
            let next = stops().filter(|id| self.index(*id) > index).min_by_key(|id| self.index(*id));
            next.or_else(|| {
                let first = stops().min_by_key(|id| self.index(*id));
                first.filter(|_| mode == Mode::Cycle)
            })
        })
    }

    fn previous_in_group(&self, from: Option<ElementId>, container: ElementId, mode: Mode) -> Option<ElementId> {
        if mode == Mode::None {
            return None;
        }
        let Some(from) = from else {
            return self.last_tab_in_group(container);
        };
        if mode == Mode::Once || from == container {
            return None;
        }
        let index = self.index(from);
        let mut current = self.previous_in_tree(from, container);
        while let Some(id) = current {
            if id != container && self.is_tab_stop_or_group(id) && self.index(id) == index {
                return Some(id);
            }
            current = self.previous_in_tree(id, container);
        }
        let mut previous: Option<ElementId> = None;
        let mut last: Option<ElementId> = None;
        let mut current = Some(self.last_in_tree(container));
        while let Some(id) = current {
            if id != container && self.is_tab_stop_or_group(id) {
                let own = self.index(id);
                if own < index && previous.is_none_or(|previous| own > self.index(previous)) {
                    previous = Some(id);
                }
                if last.is_none_or(|last| own > self.index(last)) {
                    last = Some(id);
                }
            }
            current = self.previous_in_tree(id, container);
        }
        previous.or(last.filter(|_| mode == Mode::Cycle))
    }

    fn previous_in_tree(&self, id: ElementId, container: ElementId) -> Option<ElementId> {
        if id == container {
            return None;
        }
        match self.previous_sibling(id) {
            Some(sibling) if self.is_group(sibling) => Some(sibling),
            Some(sibling) => Some(self.last_in_tree(sibling)),
            None => self.parent(id),
        }
    }

    fn previous_sibling(&self, id: ElementId) -> Option<ElementId> {
        let siblings = &self.0.element(self.parent(id)?).visual_children;
        let before = siblings.iter().take_while(|sibling| **sibling != id);
        before.copied().filter(|sibling| self.is_visible_and_enabled(*sibling)).last()
    }

    /// Element d'un groupe ou la tabulation entre d'abord : la ligne choisie d'une liste.
    fn active(&self, id: ElementId) -> Option<ElementId> {
        let owner = self.tabs_of(id).unwrap_or(id);
        let active = self.0.value(owner, p::TAB_ONCE_ACTIVE_ELEMENT).as_element()?;
        self.0.get(active).map(|_| active)
    }

    /// Onglets dont ce panneau porte les entetes : la tabulation n'y entre qu'une fois (`TabControl.OnApplyTemplate`).
    fn tabs_of(&self, panel: ElementId) -> Option<ElementId> {
        let presenter = self.parent(panel).filter(|parent| self.0.is_a(*parent, t::ITEMS_PRESENTER))?;
        let owner = self.0.element(presenter).templated_parent?;
        self.0.is_a(owner, t::TAB_CONTROL).then_some(owner)
    }

    fn group_parent(&self, id: ElementId) -> ElementId {
        let mut last = id;
        while let Some(parent) = self.parent(last) {
            last = parent;
            if self.is_group(parent) {
                break;
            }
        }
        last
    }

    fn parent(&self, id: ElementId) -> Option<ElementId> {
        self.0.element(id).visual_parent
    }

    fn mode(&self, id: ElementId) -> Mode {
        match self.0.enumeration(id, p::TAB_NAVIGATION) {
            1 => Mode::Cycle,
            2 => Mode::Contained,
            3 => Mode::Once,
            4 => Mode::None,
            5 => Mode::Local,
            _ if self.tabs_of(id).is_some() => Mode::Once,
            _ => Mode::Continue,
        }
    }

    fn index(&self, id: ElementId) -> i64 {
        self.0.value(id, p::TAB_INDEX).as_int().unwrap_or(i64::from(i32::MAX))
    }

    fn is_group(&self, id: ElementId) -> bool {
        self.mode(id) != Mode::Continue
    }

    fn is_tab_stop(&self, id: ElementId) -> bool {
        self.0.bool(id, p::FOCUSABLE) && self.0.bool(id, p::IS_TAB_STOP) && self.is_visible_and_enabled(id)
    }

    fn is_tab_stop_or_group(&self, id: ElementId) -> bool {
        self.is_tab_stop(id) || self.is_group(id)
    }

    fn is_visible_and_enabled(&self, id: ElementId) -> bool {
        self.0.is_visible(id) && controls::is_effectively_enabled(self.0, id)
    }
}
