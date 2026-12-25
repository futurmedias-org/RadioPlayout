//! En-tetes de colonnes : clic pour trier, bord tire pour redimensionner, en-tete tire pour deplacer. Portage de `DataGridColumnHeader`.

use super::DataGrid;
use crate::{
    input::{Event, EventKind, PointerButton},
    loader,
    reactive::Role,
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    value::{Point, Value},
};

use super::columns::Width;

/// Largeur de la zone, de chaque cote d'un bord, qui redimensionne une colonne.
const EDGE: f64 = 5.0;

/// Distance au-dela de laquelle un en-tete enfonce se deplace.
const DRAG_THRESHOLD: f64 = 5.0;

/// Curseur montre sur un bord qui se tire (`StandardCursorType.SizeWestEast`).
const EDGE_CURSOR: &str = "SizeWestEast";

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Mode {
    #[default]
    None,
    /// L'en-tete est enfonce, ici dans le repere des en-tetes.
    Pressed(Point),
    Resizing {
        column: usize,
        start: f64,
        width: f64,
        /// Le defilement ne bouge pas pendant le geste.
        horizontal: f64,
    },
    Moving {
        /// Point de l'en-tete par lequel on le tient.
        grip: f64,
    },
}

/// Geste en cours sur les en-tetes.
#[derive(Debug, Default)]
pub(super) struct Gesture {
    mode: Mode,
    header: Option<ElementId>,
    /// Copie de l'en-tete qui suit la souris, et marque de l'endroit ou il ira.
    indicator: Option<(ElementId, f64)>,
    drop: Option<(ElementId, f64)>,
    /// Faux jusqu'au deuxieme mouvement.
    is_placed: bool,
}

impl Gesture {
    /// Comme dans Avalonia, ils n'ont encore aucune taille au premier mouvement : ils apparaissent centres sur leur bord, jusqu'au suivant.
    pub fn is_placed(&self) -> bool {
        self.is_placed
    }

    pub fn indicator(&self) -> Option<ElementId> {
        self.indicator.map(|(element, _)| element)
    }

    pub fn drop_indicator(&self) -> Option<ElementId> {
        self.drop.map(|(element, _)| element)
    }

    pub fn offsets(&self) -> (f64, f64) {
        let offset = |indicator: Option<(ElementId, f64)>| indicator.map_or(0.0, |(_, offset)| offset);
        (offset(self.indicator), offset(self.drop))
    }

    pub fn dragged_header(&self) -> Option<ElementId> {
        self.indicator.and(self.header)
    }
}

impl DataGrid {
    fn column_of_header(&self, header: ElementId) -> Option<usize> {
        self.columns.list.iter().position(|column| column.header == Some(header))
    }

    /// Colonne dont le bord est sous la souris, a `left` du bord gauche d'un en-tete.
    fn edge_at(&self, column: usize, left: f64, width: f64) -> Option<usize> {
        let visible = self.columns.visible();
        let place = visible.iter().position(|index| *index == column)?;
        if width - left <= EDGE {
            return self.columns.can_drag_edge(column).then_some(column);
        }
        let previous = *visible.get(place.checked_sub(1)?)?;
        (left <= EDGE && self.columns.can_drag_edge(previous)).then_some(previous)
    }
}

impl Tree {
    /// Construit les en-tetes des colonnes et celui de la place qui reste.
    pub(super) fn build_headers(&mut self, id: ElementId) {
        let Some(presenter) = self.grid(id).headers else { return };
        let columns: Vec<(usize, ElementId, bool)> = self
            .grid(id)
            .columns
            .list
            .iter()
            .enumerate()
            .filter(|(_, column)| column.header.is_none())
            .map(|(index, column)| (index, column.id, column.is_visible))
            .collect();
        for (index, column, is_visible) in columns {
            let header = self.create(t::DATA_GRID_COLUMN_HEADER);
            let content = self.value(column, p::COLUMN_HEADER);
            self.set_value(header, p::CONTENT, Source::Value(content));
            self.set_value(header, p::IS_VISIBLE, Source::Value(Value::Bool(is_visible)));
            self.add_child(presenter, header);
            self.grid_mut(id).columns.list[index].header = Some(header);
        }
        if let Some(filler) = self.grid_mut(id).filler.take()
            && self.get(filler).is_some()
        {
            self.remove(filler);
        }
        let filler = self.create(t::DATA_GRID_COLUMN_HEADER);
        self.set_value(filler, p::HEADER_SEPARATORS_VISIBLE, Source::Value(Value::Bool(false)));
        self.set_value(filler, p::IS_VISIBLE, Source::Value(Value::Bool(false)));
        self.add_child(presenter, filler);
        self.grid_mut(id).filler = Some(filler);
    }

    pub(crate) fn grid_header_event(&mut self, header: ElementId, event: &mut Event) {
        let Some(id) = self.grid_of(header) else { return };
        let Some(headers) = self.grid(id).headers.filter(|_| self.is_grid_header(id, header)) else {
            return;
        };
        match event.kind {
            EventKind::PointerPressed if event.is_down(PointerButton::Left) => {
                self.set_class(header, ":pressed", true);
                self.press_header(id, headers, header, event);
            }
            EventKind::PointerMoved => {
                self.move_header(id, headers, header, event);
                self.update_edge_cursor(id, header, event);
            }
            EventKind::PointerEntered => self.update_edge_cursor(id, header, event),
            EventKind::PointerReleased if event.button == Some(PointerButton::Left) => {
                self.set_class(header, ":pressed", false);
                self.release_header(id, headers, header, event);
                self.capture(None);
                self.end_header_gesture(id);
                self.update_edge_cursor(id, header, event);
                event.handled = true;
            }
            EventKind::PointerCaptureLost => {
                self.set_class(header, ":pressed", false);
                self.end_header_gesture(id);
            }
            _ => {}
        }
    }

    /// Vrai pour l'en-tete d'une colonne ou celui de la place qui reste, faux pour la copie qui suit la souris.
    fn is_grid_header(&self, id: ElementId, header: ElementId) -> bool {
        let state = self.grid(id);
        state.filler == Some(header) || state.column_of_header(header).is_some()
    }

    fn press_header(&mut self, id: ElementId, headers: ElementId, header: ElementId, event: &mut Event) {
        let place = self.grid_point(headers, event);
        let left = self.grid_point(header, event).x;
        let width = self.bounds(header).width;
        let state = self.grid(id);
        let edge = state.column_of_header(header).and_then(|column| state.edge_at(column, left, width));
        let mode = match edge {
            Some(column) => Mode::Resizing {
                column,
                start: place.x,
                width: state.columns.list[column].actual(),
                horizontal: state.horizontal,
            },
            None => Mode::Pressed(place),
        };
        event.handled |= edge.is_some();
        let gesture = &mut self.grid_mut(id).gesture;
        gesture.mode = mode;
        gesture.header = Some(header);
    }

    fn move_header(&mut self, id: ElementId, headers: ElementId, header: ElementId, event: &mut Event) {
        if event.handled || self.grid(id).gesture.header != Some(header) {
            return;
        }
        let place = self.grid_point(headers, event);
        match self.grid(id).gesture.mode {
            Mode::None => {}
            Mode::Resizing {
                column,
                start,
                width,
                horizontal,
            } => {
                let state = self.grid_mut(id);
                let old = state.columns.list[column].width;
                let (min, max) = state.columns.list[column].limits();
                let display = (width + place.x - start).min(max).max(min);
                state.columns.resize(column, old, Width { display, ..old }, true);
                self.grid_layout_changed(id);
                self.set_grid_offset(id, Point::new(horizontal, self.grid(id).vertical));
                event.handled = true;
            }
            Mode::Pressed(start) => {
                if (place.x - start.x).hypot(place.y - start.y) > DRAG_THRESHOLD && self.can_move_header(id, header) {
                    let grip = self.grid_point(header, event).x;
                    self.lift_header(id, headers, header);
                    self.grid_mut(id).gesture.mode = Mode::Moving { grip };
                    self.carry_header(id, header, grip, event);
                }
            }
            Mode::Moving { grip } => {
                self.grid_mut(id).gesture.is_placed = true;
                self.carry_header(id, header, grip, event);
            }
        }
    }

    fn can_move_header(&self, id: ElementId, header: ElementId) -> bool {
        let state = self.grid(id);
        let Some(column) = state.column_of_header(header) else {
            return false;
        };
        let column = state.columns.list[column].id;
        self.bool(id, p::GRID_CAN_REORDER_COLUMNS) && self.value(column, p::COLUMN_CAN_REORDER) != Value::Bool(false)
    }

    /// `OnMouseMove_BeginReorder` : une copie de l'en-tete suivra la souris.
    fn lift_header(&mut self, id: ElementId, headers: ElementId, header: ElementId) {
        let size = self.bounds(header).size();
        let indicator = self.create(t::DATA_GRID_COLUMN_HEADER);
        let content = self.value(header, p::CONTENT);
        for (property, value) in [
            (p::CONTENT, content),
            (p::IS_ENABLED, Value::Bool(false)),
            (p::WIDTH, Value::Double(size.width)),
        ] {
            self.set_value(indicator, property, Source::Value(value));
        }
        self.set_class(indicator, ":dragIndicator", true);
        self.add_child(headers, indicator);
        let template = match self.value(id, p::GRID_DROP_INDICATOR_TEMPLATE) {
            Value::Template(template) => Some(template),
            _ => None,
        };
        let drop = template.and_then(|template| match loader::build_template(self, &template, None) {
            Ok(built) => built,
            Err(error) => {
                self.ui().clone().report_error(error);
                None
            }
        });
        if let Some(drop) = drop {
            if self.double(drop, p::HEIGHT).is_nan() {
                self.set_value(drop, p::HEIGHT, Source::Value(Value::Double(size.height)));
            }
            self.add_child(headers, drop);
        }
        let gesture = &mut self.grid_mut(id).gesture;
        gesture.indicator = Some((indicator, 0.0));
        gesture.drop = drop.map(|drop| (drop, 0.0));
    }

    fn carry_header(&mut self, id: ElementId, header: ElementId, grip: f64, event: &mut Event) {
        let headers = self.grid(id).headers.unwrap_or(header);
        let place = self.grid_point(headers, event).x;
        let left = self.grid_point(header, event).x;
        let scrolled = self.scroll_while_carrying(id, place);
        let state = self.grid(id);
        let target = state.target_at(place);
        let drop = match target {
            Some(column) => state.columns.left_of(column),
            None => state.columns.total,
        };
        let drop = drop - state.horizontal;
        let gesture = &mut self.grid_mut(id).gesture;
        if let Some((_, offset)) = &mut gesture.indicator {
            *offset = left - grip + scrolled;
        }
        if let Some((_, offset)) = &mut gesture.drop {
            *offset = drop;
        }
        self.invalidate(headers, Role::Arrange);
        event.handled = true;
    }

    /// Pres d'un bord, la grille defile. Rend la longueur parcourue.
    fn scroll_while_carrying(&mut self, id: ElementId, place: f64) -> f64 {
        let state = self.grid(id);
        let old = state.horizontal;
        let right = state.columns.cells_width();
        let beyond = if place < 0.0 { place } else { (place - right).max(0.0) };
        if beyond != 0.0 {
            self.set_grid_offset(id, Point::new(old + beyond, self.grid(id).vertical));
        }
        self.grid(id).horizontal - old
    }

    fn release_header(&mut self, id: ElementId, headers: ElementId, header: ElementId, event: &Event) {
        let Some(column) = self.grid(id).column_of_header(header) else {
            return;
        };
        match self.grid(id).gesture.mode {
            Mode::Pressed(_) => {
                let element = self.grid(id).columns.list[column].id;
                // Le tri attend la fin du clic (`Dispatcher.Post`).
                self.post(move |tree| tree.sort_by_column(id, element));
            }
            Mode::Moving { .. } => {
                let place = self.grid_point(headers, event).x;
                let state = self.grid(id);
                let own = state.columns.display_index(column);
                let target = state.target_at(place).map(|target| state.columns.display_index(target));
                let target = match target {
                    Some(target) if target > own => target - 1,
                    Some(target) => target,
                    None => state.columns.list.len().saturating_sub(1),
                };
                let element = state.columns.list[column].id;
                self.set_column_display_index(element, target);
                self.raise_from_grid(id, EventKind::ColumnReordered, Value::Element(element));
            }
            _ => {}
        }
    }

    fn sort_by_column(&mut self, id: ElementId, column: ElementId) {
        if self.get(id).is_none() || self.get(column).is_none() {
            return;
        }
        if self.bool(id, p::GRID_CAN_SORT_COLUMNS) && self.can_sort_by(id, column) {
            self.raise_from_grid(id, EventKind::Sorting, Value::Element(column));
        }
    }

    /// `DataGridColumn.CanUserSort` : sans choix explicite, une colonne se trie si les lignes ont le membre que cite son `SortMemberPath`, majuscules
    /// comprises, et s'il se compare.
    fn can_sort_by(&self, id: ElementId, column: ElementId) -> bool {
        if let Value::Bool(can_sort) = self.value(column, p::COLUMN_CAN_SORT) {
            return can_sort;
        }
        let path = self.value(column, p::COLUMN_SORT_MEMBER);
        let Some(path) = path.as_text().filter(|path| !path.is_empty()) else {
            return false;
        };
        let member = path.split('.').try_fold(self.grid(id).item(0), |value, name| {
            let is_property = name.starts_with(|first: char| first.is_ascii_uppercase());
            match value {
                Value::Data(data) if is_property => data.member(name),
                Value::Record(members) if is_property => members.get(name).cloned(),
                _ => None,
            }
        });
        member.is_some_and(|value| !matches!(value, Value::Data(_) | Value::Record(_) | Value::List(_)))
    }

    fn end_header_gesture(&mut self, id: ElementId) {
        let gesture = std::mem::take(&mut self.grid_mut(id).gesture);
        for (element, _) in gesture.indicator.into_iter().chain(gesture.drop) {
            if self.get(element).is_some() {
                self.remove(element);
            }
        }
    }

    /// La souris montre qu'un bord se tire.
    fn update_edge_cursor(&mut self, id: ElementId, header: ElementId, event: &Event) {
        if self.grid(id).gesture.mode != Mode::None {
            return;
        }
        let left = self.grid_point(header, event).x;
        let width = self.bounds(header).width;
        let state = self.grid(id);
        let is_edge = state
            .column_of_header(header)
            .is_some_and(|column| state.edge_at(column, left, width).is_some());
        let cursor = if is_edge { Value::text(EDGE_CURSOR) } else { Value::Null };
        self.update_value(header, p::CURSOR, cursor);
    }
}

impl DataGrid {
    /// `GetReorderingTargetColumn` : colonne devant laquelle un en-tete irait. `None` : apres la derniere.
    fn target_at(&self, place: f64) -> Option<usize> {
        let place = place.min(self.columns.cells_width() - 1.0).max(0.0) + self.horizontal;
        let visible = self.columns.visible();
        let mut left = 0.0;
        for (rank, index) in visible.iter().enumerate() {
            let width = self.columns.list[*index].rounded;
            let within = place - left;
            if within >= 0.0 && within <= width / 2.0 {
                return Some(*index);
            }
            if within > width / 2.0 && within < width {
                return visible.get(rank + 1).copied();
            }
            left += self.columns.list[*index].actual();
        }
        None
    }
}
