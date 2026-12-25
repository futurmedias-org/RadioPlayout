//! Defilement de la grille, a la molette, par ses barres et vers une ligne ou une colonne.

use super::DataGrid;
use crate::{
    input::{Event, EventKind, Modifiers},
    math::{Rounding, greater_than, is_zero},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::Point,
};

/// Longueur que defile un cran de molette.
const WHEEL_STEP: f64 = 50.0;

impl DataGrid {
    /// Nombre de lignes entierement a l'ecran (`NumTotallyDisplayedScrollingElements`).
    pub fn fully_shown(&self) -> usize {
        let bottom = self.vertical + self.viewport.height;
        let is_whole = |index: usize| {
            let top = index as f64 * self.row_height;
            !greater_than(self.vertical, top) && !greater_than(top + self.row_height, bottom)
        };
        self.rows.iter().filter(|row| is_whole(row.index)).count()
    }

    /// Premiere ligne a l'ecran, meme en partie, et la longueur qu'on n'en voit pas (`NegVerticalOffset`).
    fn first_row(&self) -> (usize, f64) {
        let first = (self.vertical / self.row_height).floor();
        (first as usize, self.vertical - first * self.row_height)
    }

    /// `ScrollSlotIntoView` : defilement vertical qui montre une ligne.
    fn offset_showing(&self, row: usize) -> f64 {
        let (first, hidden) = self.first_row();
        let height = self.viewport.height;
        let shown = self.rows.last().map_or(first, |row| row.index);
        let top = row as f64 * self.row_height;
        if first < row && row < shown {
            self.vertical
        } else if row < first || row == first && hidden > 0.0 {
            top
        } else if row == first && row != shown {
            self.vertical
        } else if self.row_height >= height {
            top
        } else {
            (top + self.row_height - height).max(self.vertical.min(top))
        }
    }

    /// `ScrollColumnIntoView` : defilement horizontal qui montre une colonne.
    fn offset_showing_column(&self, column: usize) -> f64 {
        let left = self.columns.left_of(column);
        let right = left + self.columns.list[column].actual();
        let width = self.columns.cells_width();
        if greater_than(self.horizontal, left) || right - left > width {
            left
        } else if greater_than(right, self.horizontal + width) {
            right - width
        } else {
            self.horizontal
        }
    }
}

impl Tree {
    /// Defilement d'une grille, en pixels.
    pub fn grid_offset(&self, id: ElementId) -> Point {
        let state = self.grid(id);
        Point::new(state.horizontal, state.vertical)
    }

    /// Fait defiler une grille, dans les limites de son contenu. Rend vrai si elle a bouge.
    pub fn set_grid_offset(&mut self, id: ElementId, offset: Point) -> bool {
        let state = self.grid_mut(id);
        let vertical = offset.y.min(state.hidden_height()).max(0.0);
        let horizontal = offset.x.min(state.columns.hidden_width()).max(0.0);
        if (state.vertical, state.horizontal) == (vertical, horizontal) {
            return false;
        }
        (state.vertical, state.horizontal) = (vertical, horizontal);
        self.realize_rows(id);
        self.update_grid_bars(id);
        self.invalidate_grid(id);
        true
    }

    /// Montre une ligne et une colonne, l'une ou l'autre pouvant manquer (`DataGrid.ScrollIntoView`).
    pub(super) fn show_grid_cell(&mut self, id: ElementId, row: Option<usize>, column: Option<usize>) {
        let state = self.grid(id);
        if state.rows_presenter.is_none() || state.viewport.height <= 0.0 {
            return;
        }
        let vertical = row.map_or(state.vertical, |row| state.offset_showing(row));
        let horizontal = column.map_or(state.horizontal, |column| state.offset_showing_column(column));
        self.set_grid_offset(id, Point::new(horizontal, vertical));
    }

    /// Montre une ligne.
    pub(crate) fn scroll_grid_to(&mut self, id: ElementId, row: usize) {
        self.settle();
        if row < self.grid(id).count() {
            self.show_grid_cell(id, Some(row), None);
        }
    }

    /// `DataGrid.UpdateScroll`.
    pub(super) fn grid_wheel(&mut self, id: ElementId, event: &Event) -> bool {
        let mut delta = event.delta;
        if event.modifiers == Modifiers::SHIFT && is_zero(delta.x) {
            delta = Point::new(delta.y, delta.x);
        }
        let old = self.grid_offset(id);
        self.set_grid_offset(id, Point::new(old.x - delta.x * WHEEL_STEP, old.y - delta.y * WHEEL_STEP))
    }

    /// Grille dont cette barre est une partie.
    pub(crate) fn grid_of_bar(&self, bar: ElementId) -> Option<ElementId> {
        self.element(bar).templated_parent.filter(|id| self.is_a(*id, t::DATA_GRID))
    }

    /// Une barre a ete tiree.
    pub(crate) fn scroll_grid_bar(&mut self, id: ElementId, bar: ElementId, value: f64) {
        let mut offset = self.grid_offset(id);
        if self.enumeration(bar, p::RANGE_ORIENTATION) == 0 {
            offset.x = value;
        } else {
            offset.y = value;
        }
        self.set_grid_offset(id, offset);
    }

    /// Les fleches d'une barre avancent d'une ligne ou d'une colonne, les zones autour de sa poignee d'une page.
    pub(crate) fn grid_bar_event(&mut self, id: ElementId, bar: ElementId, event: &mut Event) {
        if event.kind != EventKind::Click {
            return;
        }
        let is_horizontal = self.enumeration(bar, p::RANGE_ORIENTATION) == 0;
        let value = self.double(bar, p::RANGE_VALUE);
        let large = self.double(bar, p::LARGE_CHANGE);
        let state = self.grid(id);
        let next = match self.get(event.source).and_then(|button| button.name.as_deref()) {
            Some("PART_PageUpButton") => value - large,
            Some("PART_PageDownButton") => value + large,
            Some("PART_LineUpButton") if is_horizontal => state.previous_column_edge(),
            Some("PART_LineDownButton") if is_horizontal => state.next_column_edge(),
            Some("PART_LineUpButton") => match state.first_row() {
                (_, hidden) if hidden > 0.0 => state.vertical - hidden,
                _ => state.vertical - state.row_height,
            },
            Some("PART_LineDownButton") => state.vertical + state.row_height - state.first_row().1,
            _ => return,
        };
        self.scroll_grid_bar(id, bar, next);
        event.handled = true;
    }

    /// Arrondit la hauteur des lignes comme la mise en page.
    pub(super) fn rounded_row_height(&self, id: ElementId, height: f64) -> f64 {
        self.rounding(id).map_or(height, |rounding: Rounding| rounding.up(height))
    }
}

impl DataGrid {
    /// Bord gauche de chaque colonne visible.
    fn edges(&self) -> Vec<f64> {
        let mut left = 0.0;
        let place = |index: usize| {
            let edge = left;
            left += self.columns.list[index].actual();
            edge
        };
        self.columns.visible().into_iter().map(place).collect()
    }

    fn previous_column_edge(&self) -> f64 {
        let before = self.edges().into_iter().rfind(|edge| *edge < self.horizontal);
        before.unwrap_or(0.0)
    }

    fn next_column_edge(&self) -> f64 {
        let after = self.edges().into_iter().find(|edge| greater_than(*edge, self.horizontal));
        after.unwrap_or(self.horizontal)
    }
}
