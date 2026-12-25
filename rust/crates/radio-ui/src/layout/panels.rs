//! Panneaux et glissieres : portages de `StackPanel`, `DockPanel`, `WrapPanel`, `UniformGrid`, `Canvas` et `Track`.

use super::{arrange, measure};
use crate::{
    math::{greater_than, less_than_or_close},
    registry::{PropertyId, properties as p},
    tree::{ElementId, Tree},
    value::{
        Rect, Size, Value,
        enums::{Dock, Orientation, WrapItemsAlignment},
    },
};

/// Largeur et hauteur, vues dans le sens d'un empilement (`u`) et en travers (`v`).
#[derive(Debug, Clone, Copy)]
pub(super) struct Axis {
    pub horizontal: bool,
}

impl Axis {
    pub fn of(tree: &Tree, id: ElementId, property: PropertyId) -> Self {
        Self {
            horizontal: tree.enumeration(id, property) == Orientation::Horizontal as i32,
        }
    }

    pub fn uv(self, size: Size) -> (f64, f64) {
        if self.horizontal {
            (size.width, size.height)
        } else {
            (size.height, size.width)
        }
    }

    pub fn size(self, u: f64, v: f64) -> Size {
        if self.horizontal { Size::new(u, v) } else { Size::new(v, u) }
    }

    pub fn rect(self, u: f64, v: f64, length: f64, thickness: f64) -> Rect {
        let size = self.size(length, thickness);
        let origin = self.size(u, v);
        Rect::new(origin.width, origin.height, size.width, size.height)
    }
}

pub(super) fn measure_stack(tree: &mut Tree, id: ElementId, children: &[ElementId], available: Size) -> Size {
    let axis = Axis::of(tree, id, p::ORIENTATION);
    let spacing = tree.double(id, p::SPACING);
    let slot = axis.size(f64::INFINITY, axis.uv(available).1);
    let (mut length, mut thickness, mut any_visible) = (0.0, 0.0_f64, false);
    for child in children {
        let (u, v) = axis.uv(measure(tree, *child, slot));
        if tree.is_visible(*child) {
            any_visible = true;
            length += spacing;
        }
        length += u;
        thickness = thickness.max(v);
    }
    if any_visible {
        length -= spacing;
    }
    axis.size(length, thickness)
}

pub(super) fn arrange_stack(tree: &mut Tree, id: ElementId, children: &[ElementId], size: Size) {
    let axis = Axis::of(tree, id, p::ORIENTATION);
    let spacing = tree.double(id, p::SPACING);
    let thickness = axis.uv(size).1;
    let mut position = 0.0;
    for child in children {
        if tree.is_visible(*child) {
            let (u, v) = axis.uv(tree.desired(*child));
            arrange(tree, *child, axis.rect(position, 0.0, u, thickness.max(v)));
            position += u + spacing;
        }
    }
}

fn dock(tree: &Tree, id: ElementId) -> Dock {
    Dock::from_value(tree.enumeration(id, p::DOCK))
}

/// Enfants ranges contre un bord, et le dernier s'il prend le reste.
fn docked<'a>(tree: &Tree, id: ElementId, children: &'a [ElementId]) -> (&'a [ElementId], Option<ElementId>) {
    match children.split_last() {
        Some((last, docked)) if tree.bool(id, p::LAST_CHILD_FILL) => (docked, Some(*last)),
        _ => (children, None),
    }
}

pub(super) fn measure_dock(tree: &mut Tree, id: ElementId, children: &[ElementId], available: Size) -> Size {
    let (between_x, between_y) = (
        tree.double(id, p::DOCK_HORIZONTAL_SPACING),
        tree.double(id, p::DOCK_VERTICAL_SPACING),
    );
    let (docked, last) = docked(tree, id, children);
    let (mut parent, mut used) = (Size::default(), Size::default());
    let (mut spaced_x, mut spaced_y) = (false, false);
    let room = |used: Size| Size::new((available.width - used.width).max(0.0), (available.height - used.height).max(0.0));
    for child in docked {
        let desired = measure(tree, *child, room(used));
        let visible = tree.is_visible(*child);
        match dock(tree, *child) {
            Dock::Left | Dock::Right => {
                parent.height = parent.height.max(used.height + desired.height);
                if visible {
                    used.width += between_x;
                    spaced_x = true;
                }
                used.width += desired.width;
            }
            Dock::Top | Dock::Bottom => {
                parent.width = parent.width.max(used.width + desired.width);
                if visible {
                    used.height += between_y;
                    spaced_y = true;
                }
                used.height += desired.height;
            }
        }
    }
    if let Some(last) = last {
        let desired = measure(tree, last, room(used));
        used = Size::new(used.width + desired.width, used.height + desired.height);
    } else {
        if spaced_x {
            used.width -= between_x;
        }
        if spaced_y {
            used.height -= between_y;
        }
    }
    parent.max(used)
}

pub(super) fn arrange_dock(tree: &mut Tree, id: ElementId, children: &[ElementId], size: Size) {
    let (between_x, between_y) = (
        tree.double(id, p::DOCK_HORIZONTAL_SPACING),
        tree.double(id, p::DOCK_VERTICAL_SPACING),
    );
    let (docked, last) = docked(tree, id, children);
    let mut room = Rect::from_size(size);
    for child in docked {
        if !tree.is_visible(*child) {
            continue;
        }
        let desired = tree.desired(*child);
        let (width, height) = (desired.width.min(room.width), desired.height.min(room.height));
        let side = dock(tree, *child);
        let slot = match side {
            Dock::Left => Rect { width, ..room },
            Dock::Top => Rect { height, ..room },
            Dock::Right => Rect::new(room.x + room.width - width, room.y, width, room.height),
            Dock::Bottom => Rect::new(room.x, room.y + room.height - height, room.width, height),
        };
        arrange(tree, *child, slot);
        match side {
            Dock::Left | Dock::Right => {
                let used = width + between_x;
                room.width = (room.width - used).max(0.0);
                if side == Dock::Left {
                    room.x += used;
                }
            }
            Dock::Top | Dock::Bottom => {
                let used = height + between_y;
                room.height = (room.height - used).max(0.0);
                if side == Dock::Top {
                    room.y += used;
                }
            }
        }
    }
    if let Some(last) = last {
        arrange(tree, last, room);
    }
}

/// Reglages d'un `WrapPanel`, dans le sens de ses lignes.
struct Wrap {
    axis: Axis,
    item: Size,
    item_spacing: f64,
    line_spacing: f64,
}

/// Une ligne d'un `WrapPanel` : ses enfants, sa longueur et son epaisseur.
struct WrapLine {
    end: usize,
    length: f64,
    thickness: f64,
}

impl Wrap {
    fn of(tree: &Tree, id: ElementId) -> Self {
        Self {
            axis: Axis::of(tree, id, p::WRAP_ORIENTATION),
            item: Size::new(tree.double(id, p::WRAP_ITEM_WIDTH), tree.double(id, p::WRAP_ITEM_HEIGHT)),
            item_spacing: tree.double(id, p::WRAP_ITEM_SPACING),
            line_spacing: tree.double(id, p::WRAP_LINE_SPACING),
        }
    }

    /// Taille d'un enfant dans la ligne, avec les dimensions imposees par le panneau.
    fn child(&self, desired: Size) -> (f64, f64) {
        let or = |imposed: f64, own: f64| if imposed.is_nan() { own } else { imposed };
        self.axis
            .uv(Size::new(or(self.item.width, desired.width), or(self.item.height, desired.height)))
    }

    fn lines(&self, tree: &Tree, children: &[ElementId], room: f64) -> Vec<WrapLine> {
        let mut lines: Vec<WrapLine> = Vec::new();
        let mut line = WrapLine {
            end: 0,
            length: 0.0,
            thickness: 0.0,
        };
        let mut any_visible = false;
        for (index, child) in children.iter().enumerate() {
            let (u, v) = self.child(tree.desired(*child));
            let visible = tree.is_visible(*child);
            let spacing = if any_visible && visible { self.item_spacing } else { 0.0 };
            if greater_than(line.length + u + spacing, room) {
                line.end = index;
                lines.push(line);
                line = WrapLine {
                    end: 0,
                    length: u,
                    thickness: v,
                };
                any_visible = visible;
            } else {
                line.length += u + spacing;
                line.thickness = line.thickness.max(v);
                any_visible |= visible;
            }
        }
        line.end = children.len();
        lines.push(line);
        lines
    }
}

pub(super) fn measure_wrap(tree: &mut Tree, id: ElementId, children: &[ElementId], available: Size) -> Size {
    let wrap = Wrap::of(tree, id);
    let or = |imposed: f64, room: f64| if imposed.is_nan() { room } else { imposed };
    let slot = Size::new(or(wrap.item.width, available.width), or(wrap.item.height, available.height));
    for child in children {
        measure(tree, *child, slot);
    }
    let lines = wrap.lines(tree, children, wrap.axis.uv(available).0);
    let length = lines.iter().map(|line| line.length).fold(0.0, f64::max);
    let thickness: f64 = lines.iter().map(|line| line.thickness).sum();
    wrap.axis.size(length, thickness + wrap.line_spacing * (lines.len() - 1) as f64)
}

pub(super) fn arrange_wrap(tree: &mut Tree, id: ElementId, children: &[ElementId], size: Size) {
    let wrap = Wrap::of(tree, id);
    let alignment = WrapItemsAlignment::from_value(tree.enumeration(id, p::WRAP_ITEMS_ALIGNMENT));
    let room = wrap.axis.uv(size).0;
    let (mut start, mut across) = (0, 0.0);
    for line in wrap.lines(tree, children, room) {
        let items: Vec<(ElementId, f64, f64)> = children[start..line.end]
            .iter()
            .map(|child| {
                let spacing = if tree.is_visible(*child) { wrap.item_spacing } else { 0.0 };
                (*child, wrap.child(tree.desired(*child)).0, spacing)
            })
            .collect();
        let total = items.iter().map(|(_, length, spacing)| length + spacing).sum::<f64>() - wrap.item_spacing;
        let mut along = match alignment {
            WrapItemsAlignment::Start => 0.0,
            WrapItemsAlignment::Center => (room - total) / 2.0,
            WrapItemsAlignment::End => room - total,
        };
        for (child, length, spacing) in items {
            arrange(tree, child, wrap.axis.rect(along, across, length, line.thickness));
            along += length + spacing;
        }
        start = line.end;
        across += line.thickness + wrap.line_spacing;
    }
}

/// Lignes, colonnes et premiere colonne occupee d'un `UniformGrid`.
fn uniform_cells(tree: &Tree, id: ElementId, children: &[ElementId]) -> (usize, usize, usize) {
    let read = |property| usize::try_from(tree.value(id, property).as_int().unwrap_or(0)).unwrap_or(0);
    let (mut rows, mut columns, mut first) = (read(p::UNIFORM_ROWS), read(p::UNIFORM_COLUMNS), read(p::UNIFORM_FIRST_COLUMN));
    if first >= columns {
        first = 0;
    }
    let count = first + children.iter().filter(|child| tree.is_visible(**child)).count();
    match (rows, columns) {
        (0, 0) => {
            rows = (count as f64).sqrt().ceil() as usize;
            columns = rows;
        }
        (0, _) => rows = count.div_ceil(columns),
        (_, 0) => columns = count.div_ceil(rows),
        _ => {}
    }
    (rows, columns, first)
}

/// Place d'une case, une fois les espaces retires.
fn cell(length: f64, count: usize, spacing: f64) -> f64 {
    (length - (count as f64 - 1.0) * spacing) / count as f64
}

pub(super) fn measure_uniform(tree: &mut Tree, id: ElementId, children: &[ElementId], available: Size) -> Size {
    let (rows, columns, _) = uniform_cells(tree, id, children);
    if rows == 0 || columns == 0 {
        return Size::default();
    }
    let (between_x, between_y) = (tree.double(id, p::UNIFORM_COLUMN_SPACING), tree.double(id, p::UNIFORM_ROW_SPACING));
    let slot = Size::new(
        cell(available.width, columns, between_x).max(0.0),
        cell(available.height, rows, between_y).max(0.0),
    );
    let mut largest = super::measure_overlay(tree, children, slot);
    if let Some(rounding) = tree.rounding(id) {
        largest = Size::new(rounding.round(largest.width), rounding.round(largest.height));
    }
    Size::new(
        (largest.width * columns as f64 + between_x * (columns - 1) as f64).max(0.0),
        (largest.height * rows as f64 + between_y * (rows - 1) as f64).max(0.0),
    )
}

pub(super) fn arrange_uniform(tree: &mut Tree, id: ElementId, children: &[ElementId], size: Size) {
    let (rows, columns, first) = uniform_cells(tree, id, children);
    if rows == 0 || columns == 0 {
        return;
    }
    let (between_x, between_y) = (tree.double(id, p::UNIFORM_COLUMN_SPACING), tree.double(id, p::UNIFORM_ROW_SPACING));
    let mut width = cell(size.width, columns, between_x).max(0.0);
    let mut height = cell(size.height, rows, between_y).max(0.0);
    if let Some(rounding) = tree.rounding(id) {
        (width, height) = (rounding.round(width), rounding.round(height));
    }
    let visible: Vec<ElementId> = children.iter().copied().filter(|child| tree.is_visible(*child)).collect();
    for (index, child) in visible.into_iter().enumerate() {
        let (row, column) = ((first + index) / columns, (first + index) % columns);
        let (x, y) = (column as f64 * (width + between_x), row as f64 * (height + between_y));
        arrange(tree, child, Rect::new(x, y, width, height));
    }
}

pub(super) fn arrange_canvas(tree: &mut Tree, children: &[ElementId], size: Size) {
    for child in children {
        let desired = tree.desired(*child);
        let place = |near, far, room: f64, length: f64| {
            let (near, far) = (tree.double(*child, near), tree.double(*child, far));
            match (near.is_nan(), far.is_nan()) {
                (false, _) => near,
                (true, false) => room - length - far,
                (true, true) => 0.0,
            }
        };
        let x = place(p::CANVAS_LEFT, p::CANVAS_RIGHT, size.width, desired.width);
        let y = place(p::CANVAS_TOP, p::CANVAS_BOTTOM, size.height, desired.height);
        arrange(tree, *child, Rect::new(x, y, desired.width, desired.height));
    }
}

/// Curseur et boutons d'une glissiere.
struct TrackParts {
    thumb: Option<ElementId>,
    increase: Option<ElementId>,
    decrease: Option<ElementId>,
}

impl TrackParts {
    fn of(tree: &Tree, id: ElementId) -> Self {
        let part = |property| tree.value(id, property).as_element();
        Self {
            thumb: part(p::TRACK_THUMB),
            increase: part(p::TRACK_INCREASE_BUTTON),
            decrease: part(p::TRACK_DECREASE_BUTTON),
        }
    }

    fn show(&self, tree: &mut Tree, visible: bool) {
        for part in [self.thumb, self.increase, self.decrease].into_iter().flatten() {
            tree.update_value(part, p::IS_VISIBLE, Value::Bool(visible));
        }
    }
}

pub(super) fn measure_track(tree: &mut Tree, id: ElementId, available: Size) -> Size {
    let thumb = TrackParts::of(tree, id).thumb;
    let desired = thumb.map_or_else(Size::default, |thumb| measure(tree, thumb, available));
    if tree.double(id, p::VIEWPORT_SIZE).is_nan() {
        return desired;
    }
    // La glissiere d'une barre de defilement peut se reduire a rien dans le sens du defilement.
    let axis = Axis::of(tree, id, p::RANGE_ORIENTATION);
    axis.size(0.0, axis.uv(desired).1)
}

/// Ramene la longueur d'une partie entre zero et celle de la glissiere.
fn coerce(length: f64, track: f64) -> f64 {
    if length < 0.0 {
        0.0
    } else if length > track || length.is_nan() {
        track
    } else {
        length
    }
}

pub(super) fn arrange_track(tree: &mut Tree, id: ElementId, size: Size) {
    let axis = Axis::of(tree, id, p::RANGE_ORIENTATION);
    let parts = TrackParts::of(tree, id);
    let (track, thickness) = axis.uv(size);
    let minimum = tree.double(id, p::MINIMUM);
    let range = (tree.double(id, p::MAXIMUM) - minimum).max(0.0);
    let offset = range.min(tree.double(id, p::RANGE_VALUE) - minimum);
    let viewport = tree.double(id, p::VIEWPORT_SIZE);
    let thumb = if viewport.is_nan() {
        coerce(parts.thumb.map_or(0.0, |thumb| axis.uv(tree.desired(thumb)).0), track)
    } else {
        let viewport = viewport.max(0.0);
        let minimum_length = if axis.horizontal { p::MIN_WIDTH } else { p::MIN_HEIGHT };
        let shortest = parts
            .thumb
            .filter(|thumb| tree.is_set(*thumb, minimum_length))
            .map_or(10.0, |thumb| tree.double(thumb, minimum_length));
        let thumb = coerce(track * viewport / (range + viewport), track).max(shortest);
        let room = !less_than_or_close(range, 0.0) && thumb <= track;
        parts.show(tree, room);
        if !room {
            return;
        }
        thumb
    };
    let left = track - thumb;
    let decrease = coerce(left * offset / range, left);
    let increase = coerce(left - decrease, left);
    let [thumb, decrease, increase] = [thumb, decrease, increase].map(|length| coerce(length, track));
    // La valeur monte vers la droite et vers le haut, sauf sens inverse.
    let decrease_first = axis.horizontal != tree.bool(id, p::IS_DIRECTION_REVERSED);
    let (first, second) = if decrease_first {
        (decrease, increase)
    } else {
        (increase, decrease)
    };
    let slot = |start: f64, length: f64| axis.rect(start, 0.0, length, thickness);
    let (at_start, at_end) = (slot(0.0, first), slot(first + thumb, second));
    let (decrease_slot, increase_slot) = if decrease_first { (at_start, at_end) } else { (at_end, at_start) };
    for (part, slot) in [
        (parts.decrease, decrease_slot),
        (parts.increase, increase_slot),
        (parts.thumb, slot(first, thumb)),
    ] {
        if let Some(part) = part {
            arrange(tree, part, slot);
        }
    }
}
