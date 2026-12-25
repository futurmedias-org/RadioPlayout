//! Lignes choisies et cellule courante : portage de `DataGrid.ProcessSelectionAndCurrency` et de `DataGridSelectedItemsCollection`.

use super::DataGrid;
use crate::{
    input::{Event, EventKind, FocusMethod, Modifiers, PointerButton},
    reactive::Role,
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::Value,
};

/// `DataGridSelectionMode.Single`.
const SINGLE: i32 = 1;

/// `DataGridSelectionAction` : ce qu'un geste fait de la selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    /// Ajoute la ligne, d'ou partira la prochaine selection etendue.
    Add,
    Remove,
    /// Ajoute les lignes depuis ce depart. La selection ne retrecit jamais.
    Extend,
    /// Choisit cette ligne seule.
    Select,
    /// Ne change que la cellule courante.
    Keep,
}

impl DataGrid {
    /// Nombre de lignes de la liste.
    pub fn count(&self) -> usize {
        self.items.as_ref().map_or(0, |items| items.len())
    }

    pub fn item(&self, index: usize) -> Value {
        let items = self.items.as_ref();
        items.and_then(|items| items.get(index).cloned()).unwrap_or(Value::Null)
    }

    pub fn position_of(&self, item: &Value) -> Option<usize> {
        self.items.as_ref()?.iter().position(|other| other == item)
    }

    /// `SelectedItem` : la ligne courante si elle est choisie, sinon la premiere.
    fn main_row(&self) -> Option<usize> {
        let current = self.current.map(|(row, _)| row).filter(|row| self.selected.contains(row));
        current.or_else(|| self.selected.first().copied())
    }

    fn select_only(&mut self, row: usize) {
        self.selected.clear();
        self.selected.insert(row);
        self.anchor = Some(row);
    }
}

impl Tree {
    fn grid_is_single(&self, id: ElementId) -> bool {
        self.enumeration(id, p::GRID_SELECTION_MODE) == SINGLE
    }

    /// Applique un geste a la selection, puis deplace la cellule courante. `shows` : elle est alors montree si elle a change.
    pub(super) fn act_on_grid(&mut self, id: ElementId, (row, column): (usize, Option<usize>), action: Action, shows: bool) {
        let is_single = self.grid_is_single(id);
        let state = self.grid_mut(id);
        if row >= state.count() {
            return;
        }
        let before = state.selected.clone();
        match (action, state.anchor) {
            (Action::Add, _) if !is_single => {
                state.selected.insert(row);
                state.anchor = Some(row);
            }
            (Action::Extend, Some(anchor)) if !is_single => {
                state.selected.extend(anchor.min(row)..=anchor.max(row));
            }
            (Action::Add | Action::Extend | Action::Select, _) => state.select_only(row),
            (Action::Remove, _) => {
                state.selected.remove(&row);
            }
            (Action::Keep, _) => {}
        }
        let is_changed = before != state.selected;
        let current = column.map(|column| (row, column));
        let is_moved = state.current != current;
        state.current = current;
        if is_moved && shows {
            self.show_grid_cell(id, Some(row), column);
        }
        self.write_grid_selection(id, is_changed);
    }

    /// Montre la selection, la rend au ViewModel et previent l'application.
    pub(super) fn write_grid_selection(&mut self, id: ElementId, is_changed: bool) {
        self.mark_rows(id);
        let state = self.grid(id);
        let main = state.main_row();
        let new = (main.map_or(Value::Null, |row| state.item(row)), main.map_or(-1, |row| row as i64));
        let old = std::mem::replace(&mut self.grid_mut(id).written, new.clone());
        if old.1 != new.1 {
            self.set_current(id, p::GRID_SELECTED_INDEX, Value::Int(new.1));
        }
        if old.0 != new.0 {
            self.set_current(id, p::GRID_SELECTED_ITEM, new.0);
        }
        if is_changed {
            self.raise_from_grid(id, EventKind::SelectionChanged, Value::Null);
        }
    }

    /// Relit `SelectedItem` et `SelectedIndex`, que le ViewModel ou une vue ont pu changer. Rend vrai s'ils ont change.
    pub(super) fn follow_selection(&mut self, id: ElementId) -> bool {
        let written = self.grid(id).written.clone();
        let item = self.value(id, p::GRID_SELECTED_ITEM);
        let index = self.value(id, p::GRID_SELECTED_INDEX).as_int().unwrap_or(-1);
        let wanted = if item != written.0 {
            self.grid(id).position_of(&item)
        } else if index != written.1 {
            usize::try_from(index).ok().filter(|index| *index < self.grid(id).count())
        } else {
            return false;
        };
        // Un element inconnu est rendu au ViewModel comme une absence de choix.
        self.grid_mut(id).written = (item, index);
        let column = self.grid(id).current.map(|(_, column)| column);
        match wanted {
            Some(row) => {
                let column = column.or_else(|| self.grid(id).columns.visible().first().copied());
                self.act_on_grid(id, (row, column), Action::Select, false);
            }
            None => {
                let state = self.grid_mut(id);
                let is_changed = !state.selected.is_empty();
                state.selected.clear();
                (state.anchor, state.current) = (None, None);
                self.write_grid_selection(id, is_changed);
            }
        }
        true
    }

    /// Elements choisis d'une grille, dans l'ordre de la liste (`DataGrid.SelectedItems`).
    pub(crate) fn grid_selection(&self, id: ElementId) -> Vec<Value> {
        let state = self.grid(id);
        state.selected.iter().map(|row| state.item(*row)).collect()
    }

    /// Choisit exactement ces elements : le premier devient la ligne courante, les autres s'y ajoutent.
    pub(crate) fn select_grid_items(&mut self, id: ElementId, items: &[Value]) {
        self.follow_data_grid(id);
        let rows: Vec<usize> = items.iter().filter_map(|item| self.grid(id).position_of(item)).collect();
        let column = self.grid(id).current.map(|(_, column)| column);
        let column = column.or_else(|| self.grid(id).columns.visible().first().copied());
        let is_single = self.grid_is_single(id);
        let state = self.grid_mut(id);
        let before = std::mem::take(&mut state.selected);
        match rows.first() {
            Some(first) => {
                state.select_only(*first);
                state.current = column.map(|column| (*first, column));
                if !is_single {
                    state.selected.extend(rows.iter().copied());
                }
            }
            None => (state.anchor, state.current) = (None, None),
        }
        let is_changed = before != state.selected;
        self.write_grid_selection(id, is_changed);
    }

    pub(crate) fn select_grid_index(&mut self, id: ElementId, index: Option<usize>) {
        self.follow_data_grid(id);
        let item = index.map(|index| self.grid(id).item(index)).filter(|item| !item.is_null());
        self.select_grid_items(id, item.as_slice());
    }

    /// Classes d'etat des lignes et des cellules construites.
    pub(super) fn mark_rows(&mut self, id: ElementId) {
        for row in self.grid(id).rows.clone() {
            self.mark_row(id, row.element);
        }
    }

    /// Colonne de la cellule courante, si elle est dans cette ligne.
    pub(super) fn current_cell_of(&self, id: ElementId, element: ElementId) -> Option<usize> {
        let (row, column) = self.grid(id).current?;
        let is_here = self
            .grid(id)
            .rows
            .iter()
            .any(|known| known.element == element && known.index == row);
        is_here.then_some(column)
    }

    pub(super) fn mark_row(&mut self, id: ElementId, element: ElementId) {
        let state = self.grid(id);
        let Some(row) = state.rows.iter().find(|row| row.element == element) else {
            return;
        };
        let is_selected = state.selected.contains(&row.index);
        let current = state.current.filter(|(current, _)| *current == row.index).map(|(_, column)| column);
        let is_focused = self.focused() == Some(id);
        self.set_class(element, ":selected", is_selected);
        for column in 0..self.grid(id).columns.list.len() {
            if let Some(cell) = self.cell_at(element, column) {
                let is_current = current == Some(column);
                self.set_class(cell, ":selected", is_selected);
                self.set_class(cell, ":current", is_current);
                self.set_class(cell, ":focus", is_current && is_focused);
            }
        }
    }

    /// Ligne et colonne d'une cellule. La place qui reste a droite n'est la cellule d'aucune colonne.
    fn cell_place(&self, id: ElementId, cell: ElementId) -> Option<(usize, usize)> {
        let element = self.closest(cell, t::DATA_GRID_ROW)?;
        let row = self.grid(id).rows.iter().find(|row| row.element == element)?.index;
        let column = self
            .element(self.cells_of(element)?)
            .visual_children
            .iter()
            .position(|other| *other == cell)?;
        (column < self.grid(id).columns.list.len()).then_some((row, column))
    }

    /// `DataGridCell.OnPointerPressed`.
    pub(crate) fn grid_cell_event(&mut self, cell: ElementId, event: &mut Event) {
        if event.kind != EventKind::PointerPressed {
            return;
        }
        let Some(id) = self.grid_of(cell) else { return };
        let (is_left, is_right) = (event.is_down(PointerButton::Left), event.is_down(PointerButton::Right));
        if !is_left && !is_right {
            return;
        }
        self.focus(id, FocusMethod::Pointer, event.modifiers);
        let Some((row, column)) = self.cell_place(id, cell) else { return };
        let extends = event.modifiers.contains(Modifiers::SHIFT);
        let toggles = event.modifiers.contains(Modifiers::COMMAND);
        let is_selected = self.grid(id).selected.contains(&row);
        let action = if is_left {
            match (extends, toggles, is_selected) {
                (true, ..) => Action::Extend,
                (_, true, true) => Action::Remove,
                (_, true, false) => Action::Add,
                _ => Action::Select,
            }
        } else if !extends && !toggles && !is_selected {
            Action::Select
        } else {
            event.handled = true;
            return;
        };
        self.act_on_grid(id, (row, Some(column)), action, false);
        event.handled = true;
    }

    /// Le focus change l'aspect de la cellule courante.
    pub(super) fn grid_focus_changed(&mut self, id: ElementId) {
        self.mark_rows(id);
        self.invalidate(id, Role::Watch);
    }
}
