//! Listes ou l'on choisit : portage de `SelectingItemsControl`, `ListBox`, `ComboBox` et `TabControl`.

use std::{collections::HashMap, rc::Rc, time::Duration};

use super::navigation::Move;
use crate::{
    controls,
    input::{Event, EventKind, FocusMethod, Key, Modifiers, PointerButton, TimerId},
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    value::Value,
};

/// Drapeaux de `SelectionMode`.
const MULTIPLE: i32 = 1;
const TOGGLE: i32 = 2;

/// Temps sans frappe au bout duquel une recherche au clavier repart de zero.
const SEARCH_PAUSE: Duration = Duration::from_secs(1);

/// Ce qu'une liste montrait au dernier passage.
#[derive(Debug)]
struct Known {
    items: Option<Rc<[Value]>>,
    selected: Value,
    index: Option<usize>,
}

#[derive(Default)]
pub(crate) struct Lists {
    known: Vec<(ElementId, Known)>,
    /// Depart d'une selection etendue, par liste.
    anchors: HashMap<ElementId, usize>,
    search: Option<(ElementId, String, TimerId)>,
}

impl Lists {
    pub fn add(&mut self, id: ElementId) {
        let known = Known {
            items: None,
            selected: Value::Null,
            index: None,
        };
        self.known.push((id, known));
    }

    pub fn forget(&mut self, id: ElementId) {
        self.anchors.remove(&id);
    }
}

/// Facon de choisir un element (`UpdateSelection`).
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Choice {
    /// Etend la selection depuis son depart (Maj).
    pub extends: bool,
    /// Ajoute ou retire (Ctrl).
    pub toggles: bool,
    /// Clic droit : un element deja choisi garde les autres.
    pub right: bool,
}

impl Choice {
    fn of(event: &Event) -> Self {
        Self {
            extends: event.modifiers.contains(Modifiers::SHIFT),
            toggles: event.modifiers.contains(Modifiers::COMMAND),
            right: event.is_down(PointerButton::Right),
        }
    }
}

impl Tree {
    fn selection_mode(&self, owner: ElementId) -> i32 {
        if self.is_a(owner, t::LIST_BOX) {
            self.enumeration(owner, p::SELECTION_MODE)
        } else {
            0
        }
    }

    /// Change le depart de la selection etendue. C'est aussi par lui que la tabulation entre dans la liste.
    pub(super) fn set_anchor(&mut self, owner: ElementId, index: usize) {
        self.behaviours.lists.anchors.insert(owner, index);
        let container = self.container_at(owner, index);
        self.set_tab_entry(owner, container);
    }

    /// `KeyboardNavigation.TabOnceActiveElement`.
    pub(super) fn set_tab_entry(&mut self, owner: ElementId, entry: Option<ElementId>) {
        // Une liste deroulante reprend elle-meme le focus.
        if !self.is_a(owner, t::COMBO_BOX) {
            let entry = entry.map_or(Value::Null, Value::Element);
            self.set_value(owner, p::TAB_ONCE_ACTIVE_ELEMENT, Source::Value(entry));
        }
    }

    /// Un conteneur vient d'etre construit : la tabulation entre par celui du depart de la selection.
    pub(crate) fn container_realized(&mut self, owner: ElementId, container: ElementId, index: usize) {
        if self.behaviours.lists.anchors.get(&owner) == Some(&index) {
            self.set_tab_entry(owner, Some(container));
        }
    }

    /// Element d'ou partent les fleches et la selection etendue.
    pub(super) fn selection_anchor(&self, owner: ElementId) -> Option<usize> {
        let anchor = self.behaviours.lists.anchors.get(&owner).copied();
        anchor.or_else(|| controls::selected_index(self, owner))
    }

    /// Elements choisis d'une liste.
    pub fn selected_items(&self, owner: ElementId) -> Vec<Value> {
        if self.is_a(owner, t::DATA_GRID) {
            return self.grid_selection(owner);
        }
        if let Value::List(items) = self.value(owner, p::SELECTED_ITEMS) {
            return items.to_vec();
        }
        let items = controls::items(self, owner);
        let selected = controls::selected_index(self, owner).and_then(|index| items.get(index).cloned());
        selected.into_iter().collect()
    }

    /// Choisit exactement ces elements, dans une liste qui en accepte plusieurs.
    pub fn select_items(&mut self, owner: ElementId, selected: Vec<Value>) {
        if self.is_a(owner, t::DATA_GRID) {
            self.select_grid_items(owner, &selected);
            return;
        }
        let first = selected.first().cloned().unwrap_or(Value::Null);
        let current = self.selected_items(owner);
        // L'element principal le reste tant qu'il est choisi.
        let main = controls::selected_index(self, owner)
            .and_then(|index| controls::items(self, owner).get(index).cloned())
            .filter(|main| selected.contains(main));
        self.set_current(owner, p::SELECTED_ITEMS, Value::List(selected.clone().into()));
        self.set_main_item(owner, main.unwrap_or(first));
        if current != selected {
            self.raise(&mut Event::new(EventKind::SelectionChanged, owner));
        }
    }

    /// Choisit un element, ou aucun.
    pub fn select_index(&mut self, owner: ElementId, index: Option<usize>) {
        if self.is_a(owner, t::DATA_GRID) {
            self.select_grid_index(owner, index);
            return;
        }
        let items = controls::items(self, owner);
        let item = index.and_then(|index| items.get(index).cloned());
        if self.selection_mode(owner) & MULTIPLE != 0 {
            self.select_items(owner, item.into_iter().collect());
            return;
        }
        let bound = |tree: &Self, property| matches!(tree.own_source_of(owner, property), Some(Source::Binding(_)));
        if bound(self, p::SELECTED_ITEM) {
            self.set_current(owner, p::SELECTED_ITEM, item.unwrap_or(Value::Null));
            if !bound(self, p::SELECTED_INDEX) {
                return;
            }
        }
        self.set_current(owner, p::SELECTED_INDEX, Value::Int(index.map_or(-1, |index| index as i64)));
    }

    fn set_main_item(&mut self, owner: ElementId, item: Value) {
        self.set_current(owner, p::SELECTED_ITEM, item);
    }

    /// Change la selection au nom de l'operateur.
    pub(super) fn update_selection(&mut self, owner: ElementId, index: usize, choice: Choice) {
        let items = controls::items(self, owner);
        let Some(item) = items.get(index).cloned() else { return };
        let mode = self.selection_mode(owner);
        let is_multiple = mode & MULTIPLE != 0;
        let toggles = choice.toggles || mode & TOGGLE != 0;
        let mut selected = self.selected_items(owner);
        let is_selected = selected.contains(&item);
        if choice.right {
            if !is_selected {
                self.set_anchor(owner, index);
                self.select_index(owner, Some(index));
            }
            return;
        }
        if is_multiple && choice.extends {
            let anchor = self.selection_anchor(owner).unwrap_or(0).min(items.len() - 1);
            let range = &items[anchor.min(index)..=anchor.max(index)];
            if !choice.toggles {
                selected.clear();
            }
            selected.extend(range.iter().filter(|item| !selected.contains(item)).cloned().collect::<Vec<_>>());
            // L'ordre de la selection est celui de la liste.
            let ordered = items.iter().filter(|item| selected.contains(item)).cloned().collect();
            self.set_anchor(owner, anchor);
            self.select_items(owner, ordered);
            return;
        }
        self.set_anchor(owner, index);
        if !toggles {
            self.select_index(owner, Some(index));
        } else if is_multiple {
            if is_selected {
                selected.retain(|other| *other != item);
            } else {
                selected.push(item);
            }
            let ordered = items.iter().filter(|item| selected.contains(item)).cloned().collect();
            self.select_items(owner, ordered);
        } else {
            self.select_index(owner, (!is_selected).then_some(index));
        }
    }

    pub(super) fn list_item_event(&mut self, id: ElementId, event: &mut Event) {
        let Some(owner) = self.element(id).logical_parent else { return };
        if event.kind == EventKind::PointerPressed
            && self.is_a(owner, t::LIST_BOX)
            && matches!(event.button, Some(PointerButton::Left | PointerButton::Right))
            && let Some(index) = self.element(id).item_index
        {
            self.update_selection(owner, index, Choice::of(event));
            event.handled = true;
        } else if event.kind == EventKind::GotFocus && self.is_a(owner, t::COMBO_BOX) && self.bool(owner, p::IS_DROP_DOWN_OPEN) {
            self.bring_into_view(id, None);
        }
    }

    pub(super) fn list_event(&mut self, id: ElementId, event: &mut Event) {
        if event.kind != EventKind::KeyDown {
            return;
        }
        let ctrl = event.modifiers.contains(Modifiers::COMMAND);
        let is_multiple = self.selection_mode(id) & MULTIPLE != 0;
        if !ctrl && let Some(direction) = Move::of_key(event.key) {
            let extends = event.modifiers.contains(Modifiers::SHIFT);
            event.handled = self.move_selection(id, direction, self.bool(id, p::WRAP_SELECTION), extends);
        } else if is_multiple && event.key == Key::A && event.modifiers == Modifiers::COMMAND {
            let items = controls::items(self, id).to_vec();
            self.select_items(id, items);
            event.handled = true;
        } else if matches!(event.key, Key::Space | Key::Enter)
            && let Some(container) = self.container_of(id, event.source)
            && let Some(index) = self.element(container).item_index
        {
            self.update_selection(id, index, Choice::of(event));
        }
    }

    pub(super) fn tab_control_event(&mut self, id: ElementId, event: &mut Event) {
        let is_asked = match event.kind {
            EventKind::PointerPressed => event.is_down(PointerButton::Left),
            EventKind::GotFocus => event.method == FocusMethod::Directional,
            EventKind::AccessKey => true,
            _ => false,
        };
        if is_asked
            && let Some(container) = self.container_of(id, event.source)
            && let Some(index) = self.element(container).item_index
        {
            self.update_selection(id, index, Choice::default());
            event.handled = true;
        }
    }

    pub(super) fn combo_event(&mut self, id: ElementId, event: &mut Event) {
        let is_open = self.bool(id, p::IS_DROP_DOWN_OPEN);
        // Ce qui se passe dans la liste ouverte remonte jusqu'ici.
        let is_inside = self.window_of(event.source) != self.window_of(id);
        match event.kind {
            EventKind::PointerPressed => {
                if is_inside {
                    event.handled = true;
                } else if is_open {
                    self.open_drop_down(id, false);
                    event.handled = true;
                } else {
                    self.set_class(id, ":pressed", true);
                }
            }
            EventKind::PointerReleased => {
                if is_inside {
                    if let Some(container) = self.container_of(id, event.source)
                        && let Some(index) = self.element(container).item_index
                    {
                        self.update_selection(id, index, Choice::default());
                        self.open_drop_down(id, false);
                        event.handled = true;
                    }
                } else if self.is_pressed(id) {
                    self.open_drop_down(id, !is_open);
                    event.handled = true;
                }
                self.set_class(id, ":pressed", false);
            }
            EventKind::PointerWheelChanged => {
                event.handled = if is_open {
                    true
                } else {
                    self.focused() == Some(id) && self.step_selection(id, if event.delta.y < 0.0 { 1 } else { -1 })
                };
            }
            EventKind::TextInput if self.bool(id, p::IS_TEXT_SEARCH_ENABLED) => {
                self.search(id, &event.text.clone());
                event.handled = true;
            }
            EventKind::KeyDown => {
                self.items_event(id, event);
                if !event.handled {
                    self.combo_key(id, is_open, event);
                }
            }
            _ => {}
        }
    }

    fn combo_key(&mut self, id: ElementId, is_open: bool, event: &mut Event) {
        let alt = event.modifiers.contains(Modifiers::ALT);
        match event.key {
            Key::F4 if !alt => self.open_drop_down(id, !is_open),
            Key::Down | Key::Up if alt => self.open_drop_down(id, !is_open),
            Key::Escape if is_open => self.open_drop_down(id, false),
            Key::Enter | Key::Space if !is_open => self.open_drop_down(id, true),
            Key::Enter | Key::Space => {
                let focused = self.focused().and_then(|focused| self.container_of(id, focused));
                if let Some(index) = focused.and_then(|container| self.element(container).item_index) {
                    self.select_index(id, Some(index));
                }
                self.open_drop_down(id, false);
            }
            Key::Tab if is_open => {
                self.open_drop_down(id, false);
                return;
            }
            Key::Down if !is_open => {
                event.handled = self.step_selection(id, 1);
                return;
            }
            Key::Up if !is_open => {
                event.handled = self.step_selection(id, -1);
                return;
            }
            Key::Down | Key::Up if is_open && controls::selected_index(self, id).is_none() && self.focused() == Some(id) => {
                if let Some(first) = self.next_container(id, Move::First, None, false) {
                    event.handled = self.focus(first, FocusMethod::Directional, event.modifiers);
                }
                return;
            }
            _ => return,
        }
        event.handled = true;
    }

    fn open_drop_down(&mut self, id: ElementId, is_open: bool) {
        self.set_current(id, p::IS_DROP_DOWN_OPEN, Value::Bool(is_open));
        self.settle();
        if is_open {
            self.focus_selected(id);
        }
    }

    /// `ComboBox.TryFocusSelectedItem`.
    fn focus_selected(&mut self, id: ElementId) {
        if self.get(id).is_none() || !self.bool(id, p::IS_DROP_DOWN_OPEN) {
            return;
        }
        let Some(index) = controls::selected_index(self, id) else { return };
        if self.container_at(id, index).is_none() {
            self.scroll_to_item(id, index);
        }
        if let Some(container) = self.container_at(id, index) {
            self.focus(container, FocusMethod::Unspecified, Modifiers::NONE);
        }
    }

    /// Element suivant ou precedent d'une liste deroulante fermee.
    fn step_selection(&mut self, id: ElementId, step: i64) -> bool {
        let items = controls::items(self, id);
        let start = controls::selected_index(self, id).map_or(-1, |index| index as i64);
        let is_selectable = |item: &Value| item.as_element().is_none_or(|item| self.bool(item, p::IS_ENABLED));
        let mut index = start + step;
        while let Some(item) = usize::try_from(index).ok().and_then(|index| items.get(index)) {
            if is_selectable(item) {
                self.select_index(id, Some(index as usize));
                return true;
            }
            index += step;
        }
        false
    }

    /// Recherche au clavier : le premier element dont le texte commence par ce qui a ete tape.
    fn search(&mut self, id: ElementId, text: &str) {
        let mut term = String::new();
        if let Some((owner, before, timer)) = self.behaviours.lists.search.take() {
            self.cancel(timer);
            if owner == id {
                term = before;
            }
        }
        term.push_str(text);
        let wanted = term.to_lowercase();
        let items = controls::items(self, id);
        let label = |item: &Value| match item {
            Value::Element(item) => self.value(*item, p::CONTENT).display(),
            item => item.display(),
        };
        let found = items.iter().position(|item| label(item).to_lowercase().starts_with(&wanted));
        let timer = self.after(SEARCH_PAUSE, |tree| tree.behaviours.lists.search = None);
        self.behaviours.lists.search = Some((id, term, timer));
        if found.is_some() {
            self.select_index(id, found);
        }
    }

    /// Fait defiler une liste jusqu'a un de ses elements (`ItemsControl.ScrollIntoView`).
    pub fn scroll_to_item(&mut self, owner: ElementId, index: usize) {
        if self.is_a(owner, t::DATA_GRID) {
            self.scroll_grid_to(owner, index);
            return;
        }
        if self.container_at(owner, index).is_none() {
            let Some(panel) = self.items_panel(owner) else { return };
            let Some(place) = self.estimated_place(panel, index) else { return };
            self.bring_into_view(panel, Some(place));
            self.aim_stack(panel, Some((index, place)));
            self.settle();
            self.aim_stack(panel, None);
        }
        if let Some(container) = self.container_at(owner, index) {
            self.bring_into_view(container, None);
        }
    }

    /// Selection changee par un ViewModel, ou element choisi disparu de la liste.
    pub(super) fn follow_lists(&mut self) -> bool {
        let mut known = std::mem::take(&mut self.behaviours.lists.known);
        known.retain(|(id, _)| self.get(*id).is_some());
        let mut changed = Vec::new();
        for (id, known) in &mut known {
            let items = controls::items(self, *id);
            let is_same_list = known.items.as_ref().is_some_and(|old| Rc::ptr_eq(old, &items));
            let selected = self.value(*id, p::SELECTED_ITEM);
            if known.items.is_some() && !known.selected.is_null() && !selected.is_null() && !items.contains(&selected) {
                // Le ViewModel apprend que plus rien n'est choisi : son element a quitte la liste, ou n'y a jamais ete.
                self.set_current(*id, p::SELECTED_ITEM, Value::Null);
            }
            let index = controls::selected_index(self, *id);
            let selected = index.and_then(|index| items.get(index).cloned()).unwrap_or(Value::Null);
            let is_multiple = self.selection_mode(*id) & MULTIPLE != 0;
            if is_multiple && (selected != known.selected || !is_same_list) {
                let chosen = self.selected_items(*id);
                let mut kept: Vec<Value> = chosen.iter().filter(|item| items.contains(item)).cloned().collect();
                if selected != known.selected && !kept.contains(&selected) {
                    kept = Some(selected.clone()).filter(|item| !item.is_null()).into_iter().collect();
                }
                if kept != chosen {
                    self.set_current(*id, p::SELECTED_ITEMS, Value::List(kept.into()));
                }
            }
            let is_first = known.items.is_none();
            let is_new = selected != known.selected;
            if is_new || index != known.index {
                match index {
                    Some(index) if is_new => {
                        self.set_anchor(*id, index);
                    }
                    None => {
                        self.behaviours.lists.anchors.remove(id);
                    }
                    Some(_) => {}
                }
            }
            if is_new {
                changed.push((*id, index, is_first));
            }
            *known = Known {
                items: Some(items),
                selected,
                index,
            };
        }
        self.behaviours.lists.known.splice(0..0, known);
        for (id, index, is_first) in &changed {
            if !is_first && self.get(*id).is_some() {
                self.raise(&mut Event::new(EventKind::SelectionChanged, *id));
            }
            let Some(index) = index.filter(|_| self.get(*id).is_some()) else {
                continue;
            };
            if self.is_a(*id, t::COMBO_BOX) {
                self.focus_selected(*id);
            } else if self.bool(*id, p::AUTO_SCROLL_TO_SELECTED_ITEM) {
                let id = *id;
                self.post(move |tree| {
                    if tree.get(id).is_some() {
                        tree.scroll_to_item(id, index);
                    }
                });
            }
        }
        !changed.is_empty()
    }
}
