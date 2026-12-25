//! Mesure et placement des en-tetes, des lignes et des cellules (`DataGridColumnHeadersPresenter`, `DataGridRowsPresenter`, `DataGridCellsPresenter`).
//!
//! Les lignes sont construites hors de la mesure : au defilement, dont la place est connue, et apres une mise en page qui a change cette place.

use super::{DataGrid, HIDDEN, VISIBLE};
use crate::{
    layout::{arrange, measure},
    loader,
    math::{greater_than, less_than_or_close},
    reactive::Role,
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    value::{Geometry, Matrix, Point, Rect, Size, Value, enums::ScrollBarVisibility},
};

pub(crate) fn measure_headers(tree: &mut Tree, id: ElementId, available: Size) -> Size {
    let Some(grid) = tree.grid_of(id) else { return Size::default() };
    let rounding = tree.rounding(id);
    let state = tree.grid_mut(grid);
    state.is_stale = true;
    let columns = &mut state.columns;
    let total = columns.prepare(rounding, 0.0);
    let rest = if available.width.is_infinite() {
        columns.cells_width()
    } else {
        available.width - total
    };
    columns.share(rounding, rest);
    let visible = columns.visible();
    let mut height: f64 = 0.0;
    for (place, index) in visible.iter().enumerate() {
        let column = &tree.grid(grid).columns.list[*index];
        let width = column.rounded;
        let Some(header) = column.header else { continue };
        if place + 1 < visible.len() {
            tree.update_value(header, p::HEADER_SEPARATORS_VISIBLE, Value::Bool(true));
        }
        height = height.max(measure(tree, header, Size::new(width, f64::INFINITY)).height);
    }
    let state = tree.grid(grid);
    let others = [state.filler, state.gesture.indicator(), state.gesture.drop_indicator()];
    for other in others.into_iter().flatten() {
        measure(tree, other, Size::INFINITE);
    }
    let columns = &mut tree.grid_mut(grid).columns;
    columns.ensure();
    Size::new(columns.total, height)
}

pub(crate) fn arrange_headers(tree: &mut Tree, id: ElementId, size: Size) {
    let Some(grid) = tree.grid_of(id) else { return };
    tree.grid_mut(grid).columns.fill(size.width);
    let state = tree.grid(grid);
    let filler = state.columns.filler;
    let headers: Vec<(ElementId, f64, f64)> = state
        .columns
        .visible()
        .into_iter()
        .map(|index| &state.columns.list[index])
        .filter_map(|column| Some((column.header?, column.rounded, column.actual())))
        .collect();
    let dragged = state.gesture.dragged_header();
    let mut left = -state.horizontal;
    let mut dragged_left = 0.0;
    for (header, rounded, width) in &headers {
        arrange(tree, *header, Rect::new(left, 0.0, *rounded, size.height));
        if Some(*header) == dragged {
            dragged_left = left;
        }
        left += width;
    }
    place_indicators(tree, grid, size.height, dragged_left);
    if let Some(element) = tree.grid(grid).filler {
        tree.update_value(element, p::IS_VISIBLE, Value::Bool(filler > 0.0));
        if filler > 0.0 {
            arrange(tree, element, Rect::new(left, 0.0, filler, size.height));
        }
    }
    if let Some((last, ..)) = headers.last() {
        tree.update_value(*last, p::HEADER_SEPARATORS_VISIBLE, Value::Bool(filler > 0.0));
    }
}

/// En-tete deplace et marque de l'endroit ou il ira.
fn place_indicators(tree: &mut Tree, grid: ElementId, height: f64, dragged_left: f64) {
    let state = tree.grid(grid);
    let right = state.columns.cells_width();
    let (offset, drop_offset) = state.gesture.offsets();
    let is_placed = state.gesture.is_placed();
    let moved = [
        (state.gesture.indicator(), dragged_left + offset),
        (state.gesture.drop_indicator(), drop_offset),
    ];
    for (indicator, left) in moved {
        let Some(indicator) = indicator else { continue };
        let mut size = tree.desired(indicator);
        if !is_placed {
            let is_header = tree.is_a(indicator, t::DATA_GRID_COLUMN_HEADER);
            size = Size::new(0.0, if is_header { size.height } else { 0.0 });
        }
        // `EnsureColumnReorderingClip` : rien ne depasse de la grille.
        let from = if left < 0.0 { size.width.min(-left) } else { 0.0 };
        let clip = if left + size.width >= right {
            Some(Rect::new(from, 0.0, (right - left - from).max(0.0), height))
        } else {
            (left < 0.0).then(|| Rect::new(from, 0.0, size.width - from, height))
        };
        set_clip(tree, indicator, clip);
        arrange(tree, indicator, Rect::new(left, 0.0, size.width, size.height));
    }
}

fn set_clip(tree: &mut Tree, id: ElementId, clip: Option<Rect>) {
    let clip = clip.map_or(Value::Null, |clip| Value::Geometry(Geometry::rectangle(clip, 0.0, 0.0)));
    tree.update_value(id, p::CLIP, clip);
}

pub(crate) fn measure_rows(tree: &mut Tree, id: ElementId, available: Size) -> Size {
    let Some(grid) = tree.grid_of(id) else { return Size::default() };
    let available = if available.height.is_infinite() {
        Size::new(available.width, tree.window_size().map_or(0.0, |size| size.height))
    } else {
        available
    };
    if available.height == 0.0 {
        return Size::default();
    }
    let state = tree.grid_mut(grid);
    let is_resized = state.columns.available != Some(available.width) && available.width.is_finite();
    state.columns.available = Some(available.width);
    state.viewport = available;
    state.is_stale = true;
    let rows: Vec<ElementId> = state.rows.iter().map(|row| row.element).collect();
    let total = state.columns.total;
    let first = state.row_height * state.rows.first().map_or(0.0, |row| row.index as f64);
    let mut height = first - state.vertical;
    for row in rows {
        if is_resized {
            tree.invalidate(row, Role::Measure);
        }
        height += measure(tree, row, Size::INFINITE).height;
    }
    Size::new(total, height.max(0.0))
}

pub(crate) fn arrange_rows(tree: &mut Tree, id: ElementId, size: Size) -> Size {
    let Some(grid) = tree.grid_of(id).filter(|_| size.height != 0.0) else {
        return size;
    };
    let state = tree.grid_mut(grid);
    state.columns.fill(size.width);
    let (left, width) = (-state.horizontal, state.columns.total + state.columns.filler);
    let first = state
        .rows
        .first()
        .map_or(0.0, |row| row.index as f64 * state.row_height - state.vertical);
    let rows: Vec<ElementId> = state.rows.iter().map(|row| row.element).collect();
    let mut top = first;
    for row in rows {
        let height = tree.desired(row).height;
        arrange(tree, row, Rect::new(left, top, width, height));
        top += height;
    }
    let height = (top - first).max(size.height);
    set_clip(tree, id, Some(Rect::new(0.0, 0.0, size.width, height)));
    Size::new(size.width, height)
}

/// La mesure d'une grille refait celle de ses en-tetes et de ses lignes : leurs largeurs dependent l'une de l'autre.
pub(crate) fn invalidate_parts(tree: &mut Tree, id: ElementId) {
    let state = tree.grid(id);
    if state.columns.total != 0.0 {
        for part in state.headers.into_iter().chain(state.rows_presenter) {
            tree.invalidate(part, Role::Measure);
        }
    }
}

pub(crate) fn invalidate_cells(tree: &mut Tree, row: ElementId) {
    if let Some(cells) = tree.cells_of(row) {
        tree.invalidate(cells, Role::Measure);
    }
}

/// Une ligne est au moins aussi large que la grille.
pub(crate) fn measure_row(tree: &mut Tree, id: ElementId, desired: Size) -> Size {
    let width = tree.grid_of(id).map_or(0.0, |grid| tree.grid(grid).columns.cells_width());
    Size::new(desired.width.max(width), desired.height)
}

/// Les cellules restent dans la fenetre : la ligne entiere glisse, elles reviennent d'autant.
pub(crate) fn arrange_row(tree: &mut Tree, id: ElementId) {
    let Some(grid) = tree.grid_of(id) else { return };
    let offset = tree.grid(grid).horizontal.round_ties_even();
    if let Some(cells) = tree.cells_of(id) {
        let shift = if offset == 0.0 {
            Value::Null
        } else {
            Value::Transform(Matrix::translation(offset, 0.0))
        };
        tree.update_value(cells, p::RENDER_TRANSFORM, shift);
    }
}

pub(crate) fn measure_cells(tree: &mut Tree, id: ElementId) -> Size {
    let (Some(grid), Some(row)) = (tree.grid_of(id), tree.closest(id, t::DATA_GRID_ROW)) else {
        return Size::default();
    };
    if tree.element(id).visual_children.is_empty() {
        build_cells(tree, grid, id);
        tree.mark_row(grid, row);
    }
    let rounding = tree.rounding(id);
    let state = tree.grid_mut(grid);
    let is_first = state.rows.iter().any(|known| known.element == row && known.index == 0);
    let height = state.row_height;
    let total = state.columns.prepare(rounding, -state.horizontal);
    let cells = tree.element(id).visual_children.clone();
    let state = tree.grid(grid);
    let width = state.columns.cells_width();
    let mut left = -state.horizontal;
    let visible = state.columns.visible();
    let shown: Vec<bool> = visible
        .iter()
        .map(|index| {
            let right = left + state.columns.list[*index].actual();
            let is_shown = greater_than(right, 0.0) && less_than_or_close(left, width);
            left = right;
            is_shown || is_first
        })
        .collect();
    let current = tree.current_cell_of(grid, row);
    for (index, is_shown) in visible.iter().zip(shown) {
        // La cellule courante garde sa place : elle est seulement decoupee.
        let is_current = current == Some(*index);
        tree.update_value(cells[*index], p::IS_VISIBLE, Value::Bool(is_shown || is_current));
        set_clip(tree, cells[*index], (is_current && !is_shown).then(Rect::default));
    }
    tree.grid_mut(grid).columns.share(rounding, width - total);
    for index in visible {
        let width = tree.grid(grid).columns.list[index].rounded;
        measure(tree, cells[index], Size::new(width, height));
    }
    if let Some(filler) = cells.last() {
        measure(tree, *filler, Size::new(f64::INFINITY, height));
    }
    let columns = &mut tree.grid_mut(grid).columns;
    columns.ensure();
    Size::new(columns.total, height)
}

pub(crate) fn arrange_cells(tree: &mut Tree, id: ElementId, size: Size) {
    let Some(grid) = tree.grid_of(id) else { return };
    let cells = tree.element(id).visual_children.clone();
    let state = tree.grid_mut(grid);
    let mut left = -state.horizontal;
    let filler = state.columns.filler;
    for index in state.columns.visible() {
        let column = &mut tree.grid_mut(grid).columns.list[index];
        column.is_initialized = true;
        let (rounded, width) = (column.rounded, column.actual());
        arrange(tree, cells[index], Rect::new(left, 0.0, rounded, size.height));
        left += width;
    }
    if let Some(cell) = cells.last() {
        tree.update_value(*cell, p::IS_VISIBLE, Value::Bool(filler > 0.0));
        arrange(tree, *cell, Rect::new(left, 0.0, filler, size.height));
    }
}

/// Une cellule par colonne, puis celle de la place qui reste.
fn build_cells(tree: &mut Tree, grid: ElementId, presenter: ElementId) {
    let columns: Vec<(ElementId, bool)> = tree.grid(grid).columns.list.iter().map(|c| (c.id, c.is_visible)).collect();
    for (column, is_visible) in columns {
        let cell = tree.create(t::DATA_GRID_CELL);
        tree.set_value(cell, p::IS_VISIBLE, Source::Value(Value::Bool(is_visible)));
        tree.add_child(presenter, cell);
        let Value::Template(template) = tree.value(column, p::COLUMN_CELL_TEMPLATE) else {
            continue;
        };
        match loader::build_template(tree, &template, None) {
            Ok(Some(content)) => {
                tree.add_logical(cell, content);
                tree.set_value(cell, p::CONTENT, Source::Value(Value::Element(content)));
            }
            Ok(None) => {}
            Err(error) => tree.ui().clone().report_error(error),
        }
    }
    let filler = tree.create(t::DATA_GRID_CELL);
    tree.add_child(presenter, filler);
}

impl DataGrid {
    /// Plus grand defilement vertical.
    pub fn hidden_height(&self) -> f64 {
        (self.count() as f64 * self.row_height - self.viewport.height).max(0.0)
    }

    /// Rangs des lignes a l'ecran.
    fn shown_rows(&self) -> std::ops::Range<usize> {
        if self.row_height <= 0.0 || self.viewport.height <= 0.0 {
            return 0..0;
        }
        let first = (self.vertical / self.row_height) as usize;
        let last = ((self.vertical + self.viewport.height) / self.row_height).ceil() as usize;
        first.min(self.count())..last.min(self.count())
    }
}

impl Tree {
    /// `PART_CellsPresenter` d'une ligne dont le gabarit est construit.
    pub(super) fn cells_of(&self, row: ElementId) -> Option<ElementId> {
        self.template_part(row, "PART_CellsPresenter")
    }

    pub(super) fn cell_at(&self, row: ElementId, column: usize) -> Option<ElementId> {
        let cells = &self.element(self.cells_of(row)?).visual_children;
        cells.get(column).copied()
    }

    /// Accorde les lignes et les barres de defilement a la place que la mise en page vient de leur donner. Rend vrai s'il faut la refaire.
    pub(crate) fn update_data_grids(&mut self) -> bool {
        let stale: Vec<ElementId> = self.behaviours.grids.stale();
        let mut changed = false;
        for id in stale {
            self.grid_mut(id).is_stale = false;
            if self.grid(id).rows_presenter.is_none() {
                continue;
            }
            let state = self.grid_mut(id);
            let (vertical, horizontal) = (state.vertical, state.horizontal);
            state.vertical = vertical.min(state.hidden_height());
            state.horizontal = horizontal.min(state.columns.hidden_width());
            let is_moved = (state.vertical, state.horizontal) != (vertical, horizontal);
            if self.realize_rows(id) || is_moved {
                self.invalidate_grid(id);
                changed = true;
            }
            self.update_grid_bars(id);
        }
        changed
    }

    /// Construit les lignes a l'ecran, et met de cote les autres. Rend vrai si l'une d'elles a change.
    pub(super) fn realize_rows(&mut self, id: ElementId) -> bool {
        let Some(presenter) = self.grid(id).rows_presenter else {
            return false;
        };
        let shown = self.grid(id).shown_rows();
        let state = self.grid_mut(id);
        let old = std::mem::take(&mut state.rows);
        let (kept, gone): (Vec<_>, Vec<_>) = old.into_iter().partition(|row| shown.contains(&row.index));
        state.spare.extend(gone.iter().map(|row| row.element));
        state.rows = kept;
        let missing: Vec<usize> = shown.filter(|index| state.rows.iter().all(|row| row.index != *index)).collect();
        let changed = !missing.is_empty() || !gone.is_empty();
        let mut loaded = Vec::new();
        for index in missing {
            let item = self.grid(id).item(index);
            let spare = self.grid_mut(id).spare.pop();
            let element = spare.unwrap_or_else(|| self.create(t::DATA_GRID_ROW));
            self.update_value(element, p::DATA_CONTEXT, item);
            self.set_item_index(element, index);
            if spare.is_none() {
                self.add_child(presenter, element);
            } else {
                self.update_value(element, p::IS_VISIBLE, Value::Bool(true));
            }
            self.grid_mut(id).rows.push(super::Row { index, element });
            loaded.push(element);
        }
        self.grid_mut(id).rows.sort_by_key(|row| row.index);
        for spare in self.grid(id).spare.clone() {
            self.update_value(spare, p::IS_VISIBLE, Value::Bool(false));
        }
        for row in loaded {
            self.mark_row(id, row);
            self.raise_from_grid(id, crate::input::EventKind::LoadingRow, Value::Element(row));
        }
        changed
    }

    /// Supprime toutes les lignes : les colonnes ou le gabarit ont change.
    pub(super) fn drop_rows(&mut self, id: ElementId) {
        let state = self.grid_mut(id);
        let rows: Vec<ElementId> = state.rows.drain(..).map(|row| row.element).chain(state.spare.drain(..)).collect();
        for row in rows {
            if self.get(row).is_some() {
                self.remove(row);
            }
        }
        self.grid_mut(id).is_stale = true;
    }

    /// `ComputeScrollBarsLayout` : dans ce theme, les barres passent par-dessus les cellules et ne leur prennent aucune place.
    pub(super) fn update_grid_bars(&mut self, id: ElementId) {
        let state = self.grid(id);
        let (width, height) = (state.columns.cells_width(), state.viewport.height);
        let horizontal = (state.columns.hidden_width(), width, state.horizontal);
        let vertical = (state.hidden_height(), height, state.vertical);
        let is_wide = !state.columns.visible().is_empty() && greater_than(state.columns.total, width);
        let is_high = height > 0.0 && !state.columns.list.is_empty() && state.fully_shown() < state.count();
        let bars = [
            ("PART_HorizontalScrollbar", p::GRID_HORIZONTAL_BAR, is_wide, horizontal),
            ("PART_VerticalScrollbar", p::GRID_VERTICAL_BAR, is_high, vertical),
        ];
        for (name, property, is_needed, (maximum, viewport, value)) in bars {
            let Some(bar) = self.template_part(id, name) else { continue };
            let visibility = ScrollBarVisibility::from_value(self.enumeration(id, property));
            let is_forced = visibility == ScrollBarVisibility::Visible;
            let is_needed = is_needed && (is_forced || visibility == ScrollBarVisibility::Auto);
            let is_shown = is_needed || is_forced;
            let mut wanted = vec![
                (p::MAXIMUM, Value::Double(if is_needed { maximum } else { 0.0 })),
                (p::RANGE_VALUE, Value::Double(if is_needed { value } else { 0.0 })),
                (p::SCROLL_BAR_VISIBILITY, Value::Enum(if is_shown { VISIBLE } else { HIDDEN })),
            ];
            if is_shown {
                let viewport = if is_needed { viewport } else { 0.0 };
                wanted.push((p::VIEWPORT_SIZE, Value::Double(viewport)));
                wanted.push((p::IS_ENABLED, Value::Bool(is_needed)));
                // Seule la barre horizontale avance d'une page ; l'autre garde son pas de 10 pixels.
                if property == p::GRID_HORIZONTAL_BAR && is_needed {
                    wanted.push((p::LARGE_CHANGE, Value::Double(viewport)));
                }
            }
            for (property, value) in wanted {
                self.update_value(bar, property, value);
            }
        }
        let has_both = is_wide && is_high;
        if let Some(corner) = self.template_part(id, "PART_BottomRightCorner") {
            self.update_value(corner, p::IS_VISIBLE, Value::Bool(has_both));
        }
    }

    /// Position d'un point de la fenetre dans une partie de la grille.
    pub(super) fn grid_point(&self, part: ElementId, event: &crate::input::Event) -> Point {
        event.position_in(self, part)
    }
}
