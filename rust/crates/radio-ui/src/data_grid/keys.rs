//! Clavier et molette de la grille : portage de `DataGrid.ProcessDataGridKey`.

use super::selection::Action;
use crate::{
    input::{Event, EventKind, FocusMethod, Key, Modifiers},
    tree::{ElementId, Tree},
};

/// Vers ou les fleches et les pages deplacent la ligne courante.
#[derive(Debug, Clone, Copy)]
enum Step {
    By(isize),
    First,
    Last,
}

impl Tree {
    pub(crate) fn data_grid_event(&mut self, id: ElementId, event: &mut Event) {
        match event.kind {
            EventKind::PointerWheelChanged => event.handled = self.grid_wheel(id, event),
            EventKind::GotFocus | EventKind::LostFocus => self.grid_focus_changed(id),
            EventKind::KeyDown if self.grid_key(id, event) => {
                event.handled = true;
                self.focus(id, FocusMethod::Unspecified, Modifiers::NONE);
            }
            EventKind::KeyUp if event.key == Key::Tab && event.source == id => self.entered_by_tab(id),
            _ => {}
        }
    }

    /// La tabulation entre dans la grille : la ligne courante se montre, et devient la selection s'il n'y en a pas.
    fn entered_by_tab(&mut self, id: ElementId) {
        let Some((row, column)) = self.grid(id).current else { return };
        self.show_grid_cell(id, Some(row), Some(column));
        if self.grid(id).selected.is_empty() {
            self.act_on_grid(id, (row, Some(column)), Action::Select, false);
        }
    }

    /// Rend vrai si la grille prend la touche.
    fn grid_key(&mut self, id: ElementId, event: &Event) -> bool {
        let extends = event.modifiers.contains(Modifiers::SHIFT);
        let is_command = event.modifiers.contains(Modifiers::COMMAND);
        let vertical = if extends { Action::Extend } else { Action::Select };
        let page = self.grid(id).fully_shown().max(1) as isize;
        match event.key {
            Key::Up if is_command => self.move_row(id, Step::First, vertical),
            Key::Down if is_command => self.move_row(id, Step::Last, vertical),
            Key::Up => self.move_row(id, Step::By(-1), vertical),
            Key::Down => self.move_row(id, Step::By(1), vertical),
            Key::Enter if !is_command => self.move_row(id, Step::By(1), Action::Select),
            Key::PageUp => self.move_row(id, Step::By(-page), vertical),
            Key::PageDown => self.move_row(id, Step::By(page), vertical),
            Key::Left if is_command => self.move_column_to_edge(id, false),
            Key::Right if is_command => self.move_column_to_edge(id, true),
            Key::Left => self.move_current_column(id, -1),
            Key::Right => self.move_current_column(id, 1),
            Key::Home | Key::End => {
                let is_end = event.key == Key::End;
                if !is_command {
                    return self.move_column_to_edge(id, is_end);
                }
                let visible = self.grid(id).columns.visible();
                let column = if is_end { visible.last() } else { visible.first() };
                let Some(last) = self.grid(id).count().checked_sub(1) else {
                    return false;
                };
                let row = if is_end { last } else { 0 };
                let Some(column) = column.copied() else { return false };
                self.act_on_grid(id, (row, Some(column)), vertical, true);
                true
            }
            Key::A if is_command => {
                self.select_all_rows(id);
                true
            }
            // Les colonnes a gabarit ne donnent aucun texte au presse-papiers, mais la grille prend le geste.
            Key::C | Key::Insert => is_command,
            _ => false,
        }
    }

    fn move_row(&mut self, id: ElementId, step: Step, action: Action) -> bool {
        let state = self.grid(id);
        let (Some(first_column), Some(last)) = (state.columns.visible().first().copied(), state.count().checked_sub(1)) else {
            return false;
        };
        let Some((row, column)) = state.current else {
            // Sans cellule courante, la premiere touche choisit la premiere ligne.
            let row = if matches!(step, Step::Last) { last } else { 0 };
            self.act_on_grid(id, (row, Some(first_column)), Action::Select, true);
            return true;
        };
        let wanted = match step {
            Step::First => 0,
            Step::Last => last,
            Step::By(rows) => row.saturating_add_signed(rows).min(last),
        };
        if wanted != row || matches!(step, Step::First | Step::Last) {
            self.act_on_grid(id, (wanted, Some(column)), action, true);
        }
        true
    }

    fn move_current_column(&mut self, id: ElementId, step: isize) -> bool {
        let state = self.grid(id);
        let visible = state.columns.visible();
        let (Some(first), true) = (visible.first().copied(), state.count() > 0) else {
            return false;
        };
        let Some((row, column)) = state.current else {
            self.act_on_grid(id, (0, Some(first)), Action::Select, true);
            return true;
        };
        let place = visible.iter().position(|index| *index == column).unwrap_or(0);
        if let Some(next) = place.checked_add_signed(step).and_then(|place| visible.get(place)) {
            self.act_on_grid(id, (row, Some(*next)), Action::Keep, true);
        }
        true
    }

    fn move_column_to_edge(&mut self, id: ElementId, is_end: bool) -> bool {
        let state = self.grid(id);
        let visible = state.columns.visible();
        let column = if is_end { visible.last() } else { visible.first() };
        let (Some(column), true) = (column.copied(), state.count() > 0) else {
            return false;
        };
        match state.current {
            Some((row, _)) => self.act_on_grid(id, (row, Some(column)), Action::Keep, true),
            None => self.act_on_grid(id, (0, Some(column)), Action::Select, true),
        }
        true
    }

    fn select_all_rows(&mut self, id: ElementId) {
        let is_single = self.enumeration(id, crate::registry::properties::GRID_SELECTION_MODE) != 0;
        let state = self.grid_mut(id);
        let count = state.count();
        if is_single || state.selected.len() == count {
            return;
        }
        state.selected = (0..count).collect();
        self.write_grid_selection(id, true);
    }
}
