use std::rc::Rc;

use super::{GridCellViewModel, GridEditorViewModel};

impl GridEditorViewModel {
    pub fn all_cells(&self) -> impl Iterator<Item = &Rc<GridCellViewModel>> {
        self.rows.iter().flat_map(|row| &row.cells)
    }

    /// 0 : dimanche.
    pub fn cell(&self, day_of_week: i32, hour: i32) -> Rc<GridCellViewModel> {
        self.rows[hour as usize].cells[(day_of_week + 6) as usize % 7].clone()
    }

    pub(super) fn selected_cells(&self) -> Vec<Rc<GridCellViewModel>> {
        self.all_cells().filter(|cell| cell.is_selected.get()).cloned().collect()
    }

    fn recount_selection(&self) {
        let count = self.all_cells().filter(|cell| cell.is_selected.get()).count();
        self.selected_count.set(count);
    }

    /// Ctrl+clic : bascule la case, point de depart du prochain rectangle.
    pub fn toggle_cell(&self, cell: &Rc<GridCellViewModel>) {
        cell.is_selected.set(!cell.is_selected.get());
        self.start_from(cell);
    }

    fn start_from(&self, cell: &Rc<GridCellViewModel>) {
        self.anchor.replace(Some(cell.clone()));
        self.cursor_cell.set(Some(cell.clone()));
        self.recount_selection();
    }

    /// Clic simple : cette case seule.
    pub fn select_only(&self, cell: &Rc<GridCellViewModel>) {
        for other in self.all_cells() {
            other.is_selected.set(Rc::ptr_eq(other, cell));
        }
        self.start_from(cell);
    }

    /// Maj+clic ou glisser : le rectangle entre le point de depart et cette case. `add` : s'ajoute a la selection.
    pub fn select_range(&self, cell: &Rc<GridCellViewModel>, add: bool) {
        let from = self.anchor.borrow().clone().unwrap_or_else(|| cell.clone());
        let columns = from.column.min(cell.column)..=from.column.max(cell.column);
        let hours = from.hour.min(cell.hour)..=from.hour.max(cell.hour);
        for other in self.all_cells() {
            let is_inside = columns.contains(&other.column) && hours.contains(&other.hour);
            other.is_selected.set(is_inside || (add && other.is_selected.get()));
        }
        self.cursor_cell.set(Some(cell.clone()));
        self.recount_selection();
    }

    /// Choisit ces cases ; toutes choisies, les laisse.
    pub(super) fn toggle_cells(&self, wanted: impl Fn(&GridCellViewModel) -> bool) {
        let cells: Vec<_> = self.all_cells().filter(|cell| wanted(cell)).collect();
        let are_selected = cells.iter().all(|cell| cell.is_selected.get());
        for cell in cells {
            cell.is_selected.set(!are_selected);
        }
        self.recount_selection();
    }

    /// Échap : quitte d'abord le mode pinceau, sinon laisse toutes les cases.
    pub(super) fn clear_selection(&self) {
        if self.is_paint_mode.set(false) {
            return;
        }
        for cell in self.all_cells() {
            cell.is_selected.set(false);
        }
        self.recount_selection();
    }

    /// Case courante, ou la premiere choisie.
    pub(super) fn current_cell(&self) -> Option<Rc<GridCellViewModel>> {
        let cursor = self.cursor_cell.get();
        cursor.or_else(|| self.all_cells().find(|cell| cell.is_selected.get()).cloned())
    }

    /// Fleches (« up », « down », « left », « right ») : deplace la case courante, ou etend le rectangle.
    pub(super) fn step(&self, direction: &str, extend: bool) {
        let from = self.current_cell().unwrap_or_else(|| self.cell(1, 0));
        let (column, hour) = (from.column as i32, from.hour);
        let (column, hour) = match direction.to_ascii_lowercase().as_str() {
            "up" => (column, hour - 1),
            "down" => (column, hour + 1),
            "left" => (column - 1, hour),
            "right" => (column + 1, hour),
            _ => (column, hour),
        };
        if !(0..7).contains(&column) || !(0..24).contains(&hour) {
            if self.cursor_cell.with(Option::is_none) {
                self.select_only(&from);
            }
            return;
        }
        let to = self.rows[hour as usize].cells[column as usize].clone();
        if extend {
            self.select_range(&to, false);
        } else {
            self.select_only(&to);
        }
    }

    /// Clic droit : la case est celle du menu et, si elle n'est pas choisie, la seule choisie.
    pub fn open_context(&self, cell: &Rc<GridCellViewModel>) {
        self.context_cell.set(Some(cell.clone()));
        if cell.is_selected.get() {
            self.cursor_cell.set(Some(cell.clone()));
        } else {
            self.select_only(cell);
        }
    }
}
