//! Grille de donnees : portage du paquet `Avalonia.Controls.DataGrid` (11.3.13), pour ce que l'application en emploie : colonnes a gabarit, en lecture
//! seule, lignes de hauteur fixe, en-tetes de colonnes sans en-tetes de lignes ni quadrillage, sans groupes ni details.
//!
//! Le tri est celui du ViewModel : l'evenement `Sorting` le lui demande, la grille ne trie jamais elle-meme.

mod columns;
mod header;
mod items;
mod keys;
mod layout;
mod scrolling;
mod selection;

use std::{
    collections::{BTreeSet, HashMap},
    rc::Rc,
};

use columns::{Column, Columns};
use header::Gesture;
pub(crate) use layout::{
    arrange_cells, arrange_headers, arrange_row, arrange_rows, invalidate_cells, invalidate_parts, measure_cells, measure_headers,
    measure_row, measure_rows,
};

use crate::{
    input::{Event, EventKind},
    reactive::Role,
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    value::{GridLength, GridUnit, Size, Value},
};

/// Hauteur d'une ligne si la grille n'en donne pas (`DATAGRID_defaultRowHeight`). Le paquet C# mesure alors ses lignes ; l'application donne toujours la
/// sienne.
const DEFAULT_ROW_HEIGHT: f64 = 22.0;

/// Ligne construite.
#[derive(Debug, Clone, Copy)]
struct Row {
    index: usize,
    element: ElementId,
}

/// Ce qu'une colonne demandait au dernier passage : une difference vient du code d'une vue ou d'une liaison.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Asked {
    length: GridLength,
    is_visible: bool,
    display_index: Option<usize>,
}

#[derive(Debug, Default)]
struct DataGrid {
    columns: Columns,
    asked: Vec<Asked>,
    headers: Option<ElementId>,
    rows_presenter: Option<ElementId>,
    /// En-tete de la place qui reste a droite des colonnes.
    filler: Option<ElementId>,
    items: Option<Rc<[Value]>>,
    rows: Vec<Row>,
    /// Lignes sorties de l'ecran, cachees, qui serviront a d'autres elements.
    spare: Vec<ElementId>,
    row_height: f64,
    /// Place offerte aux lignes a leur derniere mesure.
    viewport: Size,
    /// Defilement, en pixels.
    vertical: f64,
    horizontal: f64,
    /// Rangs des elements choisis, depart d'une selection etendue, et cellule courante (ligne, colonne).
    selected: BTreeSet<usize>,
    anchor: Option<usize>,
    current: Option<(usize, usize)>,
    /// `SelectedItem` et `SelectedIndex`, tels que la grille les a laisses.
    written: (Value, i64),
    gesture: Gesture,
    /// Vrai s'il reste a accorder les lignes et les barres a la place offerte.
    is_stale: bool,
}

#[derive(Default)]
pub(crate) struct DataGrids(HashMap<ElementId, DataGrid>);

impl DataGrids {
    pub fn add(&mut self, id: ElementId) {
        let grid = DataGrid {
            row_height: DEFAULT_ROW_HEIGHT,
            written: (Value::Null, -1),
            ..DataGrid::default()
        };
        self.0.insert(id, grid);
    }

    pub fn forget(&mut self, id: ElementId) {
        self.0.remove(&id);
    }

    /// Grilles dont les lignes et les barres sont a accorder a une nouvelle place.
    fn stale(&self) -> Vec<ElementId> {
        self.0.iter().filter(|(_, grid)| grid.is_stale).map(|(id, _)| *id).collect()
    }
}

impl Tree {
    /// Etat d'une grille. Elle en a un des sa creation.
    fn grid(&self, id: ElementId) -> &DataGrid {
        &self.behaviours.grids.0[&id]
    }

    fn grid_mut(&mut self, id: ElementId) -> &mut DataGrid {
        self.behaviours.grids.0.entry(id).or_default()
    }

    /// Grille a laquelle une partie appartient.
    fn grid_of(&self, part: ElementId) -> Option<ElementId> {
        self.closest(part, t::DATA_GRID)
    }

    /// Accorde une grille a ses proprietes. Rend vrai si quelque chose a change.
    pub(crate) fn follow_data_grid(&mut self, id: ElementId) -> bool {
        if self.is_fresh(id, Role::Watch) {
            return false;
        }
        let (columns, titles, items, row_height) = self.run(id, Role::Watch, |tree| {
            let columns = match tree.value(id, p::GRID_COLUMNS) {
                Value::List(columns) => columns.iter().filter_map(Value::as_element).collect(),
                Value::Element(column) => vec![column],
                _ => Vec::new(),
            };
            let asked: Vec<(ElementId, Asked, (f64, f64, bool))> = columns.into_iter().map(|column| tree.asked_of(id, column)).collect();
            let titles: Vec<Value> = asked.iter().map(|(column, ..)| tree.value(*column, p::COLUMN_HEADER)).collect();
            let items: Option<Rc<[Value]>> = match tree.value(id, p::GRID_ITEMS_SOURCE) {
                Value::List(items) => Some(items),
                _ => None,
            };
            for property in [p::GRID_SELECTED_ITEM, p::GRID_SELECTED_INDEX] {
                tree.value(id, property);
            }
            (asked, titles, items, tree.double(id, p::GRID_ROW_HEIGHT))
        });
        let mut changed = self.follow_columns(id, &columns);
        for (index, title) in titles.into_iter().enumerate() {
            if let Some(header) = self.grid(id).columns.list[index].header {
                self.update_value(header, p::CONTENT, title);
            }
        }
        let row_height = if row_height.is_nan() { DEFAULT_ROW_HEIGHT } else { row_height };
        let row_height = self.rounded_row_height(id, row_height);
        if self.grid(id).row_height != row_height {
            self.grid_mut(id).row_height = row_height;
            self.grid_layout_changed(id);
            changed = true;
        }
        changed |= self.follow_items(id, items);
        changed |= self.follow_selection(id);
        changed
    }

    fn asked_of(&self, grid: ElementId, column: ElementId) -> (ElementId, Asked, (f64, f64, bool)) {
        let own = |property, grid_property| {
            self.value(column, property)
                .as_double()
                .unwrap_or_else(|| self.double(grid, grid_property))
        };
        let length = match self.value(column, p::COLUMN_WIDTH) {
            Value::GridLength(length) => length,
            _ => GridLength {
                value: 1.0,
                unit: GridUnit::Auto,
            },
        };
        let asked = Asked {
            length,
            is_visible: self.value(column, p::IS_VISIBLE) != Value::Bool(false),
            display_index: self
                .value(column, p::COLUMN_DISPLAY_INDEX)
                .as_int()
                .and_then(|index| usize::try_from(index).ok()),
        };
        let can_resize = self.bool(grid, p::GRID_CAN_RESIZE_COLUMNS) && self.value(column, p::COLUMN_CAN_RESIZE) != Value::Bool(false);
        let limits = (
            own(p::COLUMN_MIN_WIDTH, p::GRID_MIN_COLUMN_WIDTH),
            own(p::COLUMN_MAX_WIDTH, p::GRID_MAX_COLUMN_WIDTH),
            can_resize,
        );
        (column, asked, limits)
    }

    fn follow_columns(&mut self, id: ElementId, columns: &[(ElementId, Asked, (f64, f64, bool))]) -> bool {
        let is_new = !self
            .grid(id)
            .columns
            .list
            .iter()
            .map(|column| column.id)
            .eq(columns.iter().map(|(column, ..)| *column));
        if is_new {
            self.rebuild_columns(id, columns);
        }
        let mut changed = is_new;
        for (index, (_, asked, (min, max, can_resize))) in columns.iter().enumerate() {
            let column = &mut self.grid_mut(id).columns.list[index];
            if (column.min, column.max, column.can_resize) != (*min, *max, *can_resize) {
                (column.min, column.max, column.can_resize) = (*min, *max, *can_resize);
                self.grid_layout_changed(id);
                changed = true;
            }
            let before = std::mem::replace(&mut self.grid_mut(id).asked[index], *asked);
            if before.is_visible != asked.is_visible {
                self.show_column(id, index, asked.is_visible);
                changed = true;
            }
            if let Some(display_index) = asked.display_index.filter(|_| before.display_index != asked.display_index) {
                self.move_column(id, index, display_index);
                changed = true;
            }
            if before.length != asked.length {
                self.resize_column(id, index, asked.length);
                changed = true;
            }
        }
        changed
    }

    /// Refait les colonnes : la grille vient d'etre lue, ou ses colonnes ont change.
    fn rebuild_columns(&mut self, id: ElementId, columns: &[(ElementId, Asked, (f64, f64, bool))]) {
        let old = std::mem::take(&mut self.grid_mut(id).columns);
        for header in old.list.iter().filter_map(|column| column.header) {
            self.remove(header);
        }
        self.drop_rows(id);
        let mut new = Columns {
            available: old.available,
            ..Columns::default()
        };
        for (column, asked, (min, max, can_resize)) in columns {
            new.push(Column {
                min: *min,
                max: *max,
                can_resize: *can_resize,
                is_visible: asked.is_visible,
                ..Column::new(*column, asked.length)
            });
        }
        let grid = self.grid_mut(id);
        grid.columns = new;
        grid.asked = columns
            .iter()
            .map(|(_, asked, _)| Asked {
                display_index: None,
                ..*asked
            })
            .collect();
        self.build_headers(id);
        self.set_class(id, ":empty-columns", columns.is_empty());
        self.grid_layout_changed(id);
    }

    /// Le gabarit de la grille vient d'etre construit.
    pub(crate) fn grid_template_changed(&mut self, id: ElementId) {
        self.follow_data_grid(id);
        self.drop_rows(id);
        let headers = self.template_part(id, "PART_ColumnHeadersPresenter");
        let rows = self.template_part(id, "PART_RowsPresenter");
        for name in ["PART_HorizontalScrollbar", "PART_VerticalScrollbar"] {
            if let Some(bar) = self.template_part(id, name) {
                self.set_value(bar, p::IS_TAB_STOP, Source::Value(Value::Bool(false)));
                self.set_value(bar, p::MAXIMUM, Source::Value(Value::Double(0.0)));
                self.set_value(bar, p::SCROLL_BAR_VISIBILITY, Source::Value(Value::Enum(HIDDEN)));
            }
        }
        let grid = self.grid_mut(id);
        grid.headers = headers;
        grid.rows_presenter = rows;
        grid.filler = None;
        for column in &mut grid.columns.list {
            column.header = None;
        }
        self.build_headers(id);
        self.grid_layout_changed(id);
    }

    /// `EnsureHorizontalLayout` : largeurs des colonnes, puis mesure des en-tetes et des cellules.
    fn grid_layout_changed(&mut self, id: ElementId) {
        let grid = self.grid_mut(id);
        grid.columns.ensure();
        grid.is_stale = true;
        self.invalidate_grid(id);
    }

    /// Demande la mesure des en-tetes, des lignes et de leurs cellules.
    fn invalidate_grid(&mut self, id: ElementId) {
        let grid = self.grid(id);
        let parts: Vec<ElementId> = grid.headers.into_iter().chain(grid.rows_presenter).collect();
        let rows: Vec<ElementId> = grid.rows.iter().map(|row| row.element).collect();
        for part in parts
            .into_iter()
            .chain(rows.iter().copied())
            .chain(rows.iter().filter_map(|row| self.cells_of(*row)))
        {
            self.invalidate(part, Role::Measure);
            self.invalidate(part, Role::Arrange);
        }
    }

    /// Colonnes d'une grille, dans l'ordre du fichier.
    pub fn grid_columns(&mut self, id: ElementId) -> Vec<ElementId> {
        self.follow_data_grid(id);
        self.grid(id).columns.list.iter().map(|column| column.id).collect()
    }

    /// Grille et rang d'une colonne.
    fn column_place(&self, column: ElementId) -> Option<(ElementId, usize)> {
        let id = self.get(column)?.logical_parent.filter(|id| self.is_a(*id, t::DATA_GRID))?;
        let index = self.grid(id).columns.list.iter().position(|known| known.id == column)?;
        Some((id, index))
    }

    /// Largeur demandee d'une colonne (`Width`), telle que l'operateur a pu la changer.
    pub fn column_width(&self, column: ElementId) -> Option<GridLength> {
        let (id, index) = self.column_place(column)?;
        let width = self.grid(id).columns.list[index].width;
        Some(GridLength {
            value: width.value,
            unit: width.unit,
        })
    }

    /// Largeur montree d'une colonne (`ActualWidth`).
    pub fn column_actual_width(&self, column: ElementId) -> f64 {
        self.column_place(column)
            .map_or(0.0, |(id, index)| self.grid(id).columns.list[index].actual())
    }

    /// Change la largeur d'une colonne. Les autres s'y accordent aussitot, comme dans le client C#.
    pub fn set_column_width(&mut self, column: ElementId, length: GridLength) {
        self.set_value(column, p::COLUMN_WIDTH, Source::Value(Value::GridLength(length)));
        if let Some((id, index)) = self.column_place(column) {
            self.grid_mut(id).asked[index].length = length;
            self.resize_column(id, index, length);
        }
    }

    /// Rend leur largeur voulue aux colonnes fixes d'une grille sans ligne, une seule fois : les etoilees cedent la place a la mesure suivante. Rend vrai
    /// si une colonne a change.
    pub(crate) fn restore_columns(&mut self, id: ElementId) -> bool {
        let state = self.grid_mut(id);
        if state.items.as_ref().is_some_and(|items| !items.is_empty()) {
            return false;
        }
        let is_restored = state.columns.restore();
        if is_restored {
            layout::invalidate_parts(self, id);
        }
        is_restored
    }

    pub fn is_column_visible(&self, column: ElementId) -> bool {
        self.column_place(column)
            .is_some_and(|(id, index)| self.grid(id).columns.list[index].is_visible)
    }

    pub fn set_column_visible(&mut self, column: ElementId, is_visible: bool) {
        self.update_value(column, p::IS_VISIBLE, Value::Bool(is_visible));
        if let Some((id, index)) = self.column_place(column)
            && std::mem::replace(&mut self.grid_mut(id).asked[index].is_visible, is_visible) != is_visible
        {
            self.show_column(id, index, is_visible);
        }
    }

    /// Rang d'affichage d'une colonne, colonnes cachees comprises.
    pub fn column_display_index(&self, column: ElementId) -> Option<usize> {
        let (id, index) = self.column_place(column)?;
        Some(self.grid(id).columns.display_index(index))
    }

    pub fn set_column_display_index(&mut self, column: ElementId, display_index: usize) {
        self.set_value(column, p::COLUMN_DISPLAY_INDEX, Source::Value(Value::Int(display_index as i64)));
        if let Some((id, index)) = self.column_place(column) {
            self.grid_mut(id).asked[index].display_index = Some(display_index);
            self.move_column(id, index, display_index);
        }
    }

    fn resize_column(&mut self, id: ElementId, index: usize, length: GridLength) {
        self.grid_mut(id).columns.set_width(index, length);
        if self.grid(id).columns.list[index].is_visible {
            self.grid_layout_changed(id);
        }
    }

    fn show_column(&mut self, id: ElementId, index: usize, is_visible: bool) {
        // La cellule courante passe a une colonne voisine.
        if let Some((row, column)) = self.grid(id).current
            && column == index
            && !is_visible
        {
            let visible = self.grid(id).columns.visible();
            let place = visible.iter().position(|other| *other == index);
            let next = place.and_then(|place| visible.get(place + 1).or_else(|| visible.get(place.checked_sub(1)?)));
            self.grid_mut(id).current = next.map(|next| (row, *next));
        }
        self.grid_mut(id).columns.list[index].is_visible = is_visible;
        if let Some(header) = self.grid(id).columns.list[index].header {
            self.update_value(header, p::IS_VISIBLE, Value::Bool(is_visible));
        }
        for row in self.grid(id).rows.clone() {
            if let Some(cell) = self.cell_at(row.element, index) {
                self.update_value(cell, p::IS_VISIBLE, Value::Bool(is_visible));
            }
        }
        self.grid_layout_changed(id);
        self.mark_rows(id);
    }

    fn move_column(&mut self, id: ElementId, index: usize, display_index: usize) {
        let columns = &mut self.grid_mut(id).columns;
        if columns.display_index(index) != display_index {
            columns.place(index, display_index);
            self.grid_layout_changed(id);
        }
    }

    /// Previent l'application d'un evenement propre a la grille.
    fn raise_from_grid(&mut self, id: ElementId, kind: EventKind, data: Value) {
        let mut event = Event::new(kind, id);
        event.data = data;
        self.raise(&mut event);
    }
}

/// Valeurs de `ScrollBarVisibility`.
const HIDDEN: i32 = 2;
const VISIBLE: i32 = 3;
