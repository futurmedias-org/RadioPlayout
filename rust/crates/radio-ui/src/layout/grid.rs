//! Mesure et placement d'une grille : portage de `Grid.cs`, y compris l'ordre dans lequel les groupes de cellules se mesurent et la repartition
//! des pixels d'arrondi.

use std::rc::Rc;

use crate::{
    math::{Rounding, are_close, is_zero, sort_like_dotnet},
    reactive::Role,
    registry::properties as p,
    tree::{ElementId, Tree},
    value::{GridDefinition, GridLength, GridUnit, Rect, Size, Value},
};

/// Nombre maximal de tours quand largeur et hauteur dependent l'une de l'autre.
const MAX_LOOPS: usize = 5;

/// Etat d'une colonne ou d'une ligne pendant la mise en page.
#[derive(Debug, Clone)]
struct Definition {
    user: GridDefinition,
    /// Nature retenue pour la mesure : une etoile sans limite de place se comporte en `Auto`.
    kind: GridUnit,
    min: f64,
    /// Ce que demandent les cellules de cette grille, sans celles des autres grilles du meme groupe.
    own: f64,
    measured: f64,
    size: f64,
    offset: f64,
}

/// Taille d'une colonne ou d'une ligne qui partage la sienne avec d'autres grilles (`SharedSizeGroup`).
#[derive(Debug, Clone)]
pub(crate) struct SharedSize {
    group: Rc<str>,
    grid: ElementId,
    /// Ce que demande cette grille, et la taille qu'elle a prise.
    asked: f64,
    used: f64,
}

/// Place d'un enfant dans la grille.
#[derive(Debug, Clone, Copy)]
struct Cell {
    child: ElementId,
    column: usize,
    row: usize,
    column_span: usize,
    row_span: usize,
    star_u: bool,
    auto_u: bool,
    star_v: bool,
    auto_v: bool,
}

/// Definitions et cellules, gardees entre la mesure et le placement.
#[derive(Debug, Clone, Default)]
pub struct Grid {
    columns: Vec<Definition>,
    rows: Vec<Definition>,
    cells: Vec<Cell>,
    column_spacing: f64,
    row_spacing: f64,
}

impl Definition {
    fn new(user: &GridDefinition, star_as_auto: bool) -> Self {
        let kind = match user.length.unit {
            GridUnit::Star if star_as_auto => GridUnit::Auto,
            unit => unit,
        };
        let (mut min, mut size) = (user.min, f64::INFINITY);
        if kind == GridUnit::Pixel {
            size = user.length.value;
            min = min.max(size.min(user.max));
        }
        Self {
            user: user.clone(),
            kind,
            min,
            own: min,
            measured: min.max(size.min(user.max)),
            size: 0.0,
            offset: 0.0,
        }
    }

    fn grow(&mut self, min: f64) {
        self.min = self.min.max(min);
        self.own = self.own.max(min);
    }

    fn preferred(&self) -> f64 {
        if self.kind == GridUnit::Auto {
            self.min
        } else {
            self.min.max(self.measured)
        }
    }

    fn is_auto(&self) -> bool {
        self.user.length.unit == GridUnit::Auto
    }
}

/// Mesure d'une grille.
pub fn measure(tree: &mut Tree, id: ElementId, available: Size) -> Size {
    let children = tree.element(id).visual_children.clone();
    let definitions = |property| match tree.value(id, property) {
        Value::GridDefinitions(list) => Some(list),
        _ => None,
    };
    let (columns, rows) = (definitions(p::COLUMN_DEFINITIONS), definitions(p::ROW_DEFINITIONS));
    if columns.is_none() && rows.is_none() {
        tree.element_mut(id).layout.grid = None;
        return super::measure_overlay(tree, &children, available);
    }
    let build = |list: Option<&[GridDefinition]>, limit: f64| -> Vec<Definition> {
        let single = [GridDefinition::new(GridLength::STAR)];
        let list = list.filter(|list| !list.is_empty()).unwrap_or(&single);
        list.iter().map(|user| Definition::new(user, limit == f64::INFINITY)).collect()
    };
    let mut grid = Grid {
        columns: build(columns.as_deref(), available.width),
        rows: build(rows.as_deref(), available.height),
        cells: Vec::new(),
        column_spacing: tree.double(id, p::COLUMN_SPACING),
        row_spacing: tree.double(id, p::ROW_SPACING),
    };
    grid.place(tree, &children);
    let scope = grid.shared_scope(tree, id);
    if let Some(scope) = scope {
        grid.read_shared(tree, id, scope);
    }
    let desired = grid.measure(tree, available);
    if let Some(scope) = scope {
        grid.write_shared(tree, id, scope);
    }
    tree.element_mut(id).layout.grid = Some(Box::new(grid));
    desired
}

/// Placement d'une grille deja mesuree.
pub fn arrange(tree: &mut Tree, id: ElementId, size: Size) {
    let Some(mut grid) = tree.element_mut(id).layout.grid.take() else {
        for child in tree.element(id).visual_children.clone() {
            super::arrange(tree, child, Rect::from_size(size));
        }
        return;
    };
    let rounding = tree.rounding(id);
    let inner = |total: f64, spacing: f64, count: usize| total - spacing * (count - 1) as f64;
    let width = inner(size.width, grid.column_spacing, grid.columns.len());
    finish(&mut grid.columns, width, grid.column_spacing, rounding);
    let height = inner(size.height, grid.row_spacing, grid.rows.len());
    finish(&mut grid.rows, height, grid.row_spacing, rounding);
    for cell in &grid.cells {
        let rect = Rect::new(
            grid.columns[cell.column].offset,
            grid.rows[cell.row].offset,
            range_size(&grid.columns, cell.column, cell.column_span, grid.column_spacing, |d| d.size),
            range_size(&grid.rows, cell.row, cell.row_span, grid.row_spacing, |d| d.size),
        );
        super::arrange(tree, cell.child, rect);
    }
    tree.element_mut(id).layout.grid = Some(grid);
}

fn range_size(definitions: &[Definition], start: usize, count: usize, spacing: f64, size: impl Fn(&Definition) -> f64) -> f64 {
    definitions[start..start + count]
        .iter()
        .rev()
        .fold(-spacing, |total, definition| total + spacing + size(definition))
}

/// Taille offerte a une cellule qui n'est pas en `Auto`.
fn offered(definition: &Definition) -> f64 {
    if definition.kind == GridUnit::Auto {
        definition.min
    } else {
        definition.measured
    }
}

impl Grid {
    /// Element qui delimite les groupes de cette grille, si elle en a.
    fn shared_scope(&self, tree: &Tree, id: ElementId) -> Option<ElementId> {
        let is_shared = |definition: &Definition| definition.user.shared_group.is_some();
        if !self.columns.iter().chain(&self.rows).any(is_shared) {
            return None;
        }
        tree.visual_ancestors(id).find(|id| tree.bool(*id, p::GRID_IS_SHARED_SIZE_SCOPE))
    }

    /// Une taille partagee vaut au moins celle des autres grilles du groupe. Elle ne diminue donc pas quand l'une d'elles demande moins, comme dans
    /// Avalonia : un menu garde la largeur d'une coche retiree.
    fn read_shared(&mut self, tree: &Tree, id: ElementId, scope: ElementId) {
        let sizes = &tree.element(scope).layout.shared_sizes;
        for definition in self.columns.iter_mut().chain(&mut self.rows) {
            let Some(group) = &definition.user.shared_group else { continue };
            let others = sizes
                .iter()
                .filter(|size| size.grid != id && size.group == *group && tree.get(size.grid).is_some());
            definition.min = others.fold(definition.min, |min, size| min.max(size.used));
        }
    }

    /// Retient ce que demande cette grille, et fait remesurer celles du groupe qui n'ont plus la bonne taille.
    fn write_shared(&self, tree: &mut Tree, id: ElementId, scope: ElementId) {
        let mut sizes = std::mem::take(&mut tree.element_mut(scope).layout.shared_sizes);
        let count = sizes.len();
        let is_new = !sizes.iter().any(|size| size.grid == id);
        sizes.retain(|size| tree.get(size.grid).is_some());
        // Un groupe qui gagne ou perd une grille repart de ce que chacune demande.
        let is_reset = is_new || sizes.len() != count;
        sizes.retain(|size| size.grid != id);
        for definition in self.columns.iter().chain(&self.rows) {
            let Some(group) = &definition.user.shared_group else { continue };
            sizes.push(SharedSize {
                group: group.clone(),
                grid: id,
                asked: definition.own,
                used: definition.min,
            });
        }
        let before = sizes.clone();
        for size in &mut sizes {
            let group = before.iter().filter(|other| other.group == size.group);
            let largest = group.fold(0.0_f64, |largest, other| {
                largest.max(if is_reset { other.asked } else { other.used })
            });
            if are_close(size.used, largest) {
                continue;
            }
            tree.invalidate(size.grid, Role::Measure);
            if is_reset {
                size.used = size.asked;
            }
        }
        tree.element_mut(scope).layout.shared_sizes = sizes;
    }

    fn place(&mut self, tree: &Tree, children: &[ElementId]) {
        for child in children {
            let index = |property, default: i64| {
                let value = tree.value(*child, property).as_int().unwrap_or(default).max(default);
                usize::try_from(value).unwrap_or(0)
            };
            let column = index(p::GRID_COLUMN, 0).min(self.columns.len() - 1);
            let row = index(p::GRID_ROW, 0).min(self.rows.len() - 1);
            let column_span = index(p::GRID_COLUMN_SPAN, 1).min(self.columns.len() - column);
            let row_span = index(p::GRID_ROW_SPAN, 1).min(self.rows.len() - row);
            let has = |list: &[Definition], start: usize, span: usize, kind: GridUnit| {
                list[start..start + span].iter().any(|definition| definition.kind == kind)
            };
            self.cells.push(Cell {
                child: *child,
                column,
                row,
                column_span,
                row_span,
                star_u: has(&self.columns, column, column_span, GridUnit::Star),
                auto_u: has(&self.columns, column, column_span, GridUnit::Auto),
                star_v: has(&self.rows, row, row_span, GridUnit::Star),
                auto_v: has(&self.rows, row, row_span, GridUnit::Auto),
            });
        }
    }

    /// `Grid.MeasureOverride` : le commentaire de WPF y explique les quatre groupes de cellules et leur ordre.
    fn measure(&mut self, tree: &mut Tree, available: Size) -> Size {
        let group =
            |cells: &[Cell], test: &dyn Fn(&Cell) -> bool| -> Vec<usize> { (0..cells.len()).filter(|i| test(&cells[*i])).collect() };
        let first = group(&self.cells, &|c| !c.star_v && !c.star_u);
        let third = group(&self.cells, &|c| !c.star_v && c.star_u);
        let second = group(&self.cells, &|c| c.star_v && c.auto_u && !c.star_u);
        let fourth = group(&self.cells, &|c| c.star_v && !(c.auto_u && !c.star_u));
        let stars_u = self.cells.iter().any(|c| c.star_u);
        let stars_v = self.cells.iter().any(|c| c.star_v);
        let third_in_auto_rows = third.iter().any(|i| self.cells[*i].auto_v);

        let width = available.width - self.column_spacing * (self.columns.len() - 1) as f64;
        let height = available.height - self.row_spacing * (self.rows.len() - 1) as f64;
        self.measure_group(tree, &first, false, false);
        if !third_in_auto_rows {
            if stars_v {
                resolve_measure(&mut self.rows, height);
            }
            self.measure_group(tree, &second, false, false);
            if stars_u {
                resolve_measure(&mut self.columns, width);
            }
            self.measure_group(tree, &third, false, false);
        } else if second.is_empty() {
            if stars_u {
                resolve_measure(&mut self.columns, width);
            }
            self.measure_group(tree, &third, false, false);
            if stars_v {
                resolve_measure(&mut self.rows, height);
            }
        } else {
            // Largeur et hauteur dependent l'une de l'autre : on approche en quelques tours.
            let mins = |definitions: &[Definition], indices: Vec<usize>| -> Vec<(usize, f64)> {
                indices.into_iter().map(|i| (i, definitions[i].min)).collect()
            };
            let second_mins = mins(&self.columns, second.iter().map(|i| self.cells[*i].column).collect());
            let third_mins = mins(&self.rows, third.iter().map(|i| self.cells[*i].row).collect());
            self.measure_group(tree, &second, false, true);
            let mut changed = false;
            let mut count = 0;
            loop {
                if changed {
                    for (i, min) in &third_mins {
                        self.rows[*i].min = *min;
                    }
                }
                if stars_u {
                    resolve_measure(&mut self.columns, width);
                }
                self.measure_group(tree, &third, false, false);
                for (i, min) in &second_mins {
                    self.columns[*i].min = *min;
                }
                if stars_v {
                    resolve_measure(&mut self.rows, height);
                }
                changed = self.measure_group(tree, &second, count == MAX_LOOPS, false);
                count += 1;
                if !changed || count > MAX_LOOPS {
                    break;
                }
            }
        }
        self.measure_group(tree, &fourth, false, false);
        let total = |definitions: &[Definition], spacing: f64| {
            definitions.iter().map(|d| d.min).sum::<f64>() + spacing * (definitions.len() - 1) as f64
        };
        Size::new(total(&self.columns, self.column_spacing), total(&self.rows, self.row_spacing))
    }

    /// Mesure un groupe de cellules et agrandit leurs colonnes et leurs lignes. Rend vrai si une largeur demandee a change.
    fn measure_group(&mut self, tree: &mut Tree, group: &[usize], ignore_width: bool, infinite_height: bool) -> bool {
        let mut changed = false;
        // Les cellules sur plusieurs colonnes ou lignes, les plus exigeantes de chaque plage : (colonnes, debut, nombre), taille.
        let mut spans: Vec<((bool, usize, usize), f64)> = Vec::new();
        let mut register = |key: (bool, usize, usize), size: f64| match spans.iter_mut().find(|(k, _)| *k == key) {
            Some((_, old)) => *old = old.max(size),
            None => spans.push((key, size)),
        };
        for index in group {
            let cell = self.cells[*index];
            let old_width = tree.element(cell.child).layout.desired.width;
            let width = if cell.auto_u && !cell.star_u {
                f64::INFINITY
            } else {
                range_size(&self.columns, cell.column, cell.column_span, self.column_spacing, offered)
            };
            let height = if infinite_height || cell.auto_v && !cell.star_v {
                f64::INFINITY
            } else {
                range_size(&self.rows, cell.row, cell.row_span, self.row_spacing, offered)
            };
            let desired = super::measure(tree, cell.child, Size::new(width, height));
            changed |= !are_close(old_width, desired.width);
            if !ignore_width {
                if cell.column_span == 1 {
                    let definition = &mut self.columns[cell.column];
                    definition.grow(desired.width.min(definition.user.max));
                } else {
                    register((true, cell.column, cell.column_span), desired.width);
                }
            }
            if !infinite_height {
                if cell.row_span == 1 {
                    let definition = &mut self.rows[cell.row];
                    definition.grow(desired.height.min(definition.user.max));
                } else {
                    register((false, cell.row, cell.row_span), desired.height);
                }
            }
        }
        for ((is_column, start, count), size) in spans {
            let (definitions, spacing) = if is_column {
                (&mut self.columns, self.column_spacing)
            } else {
                (&mut self.rows, self.row_spacing)
            };
            ensure_range(&mut definitions[start..start + count], spacing, size);
        }
        changed
    }
}

/// Agrandit une plage de colonnes pour qu'elle contienne une taille (`EnsureMinSizeInDefinitionRange`).
fn ensure_range(definitions: &mut [Definition], spacing: f64, desired: f64) {
    let count = definitions.len();
    let requested = (desired - spacing * (count - 1) as f64).max(0.0);
    if is_zero(requested) {
        return;
    }
    let (mut min, mut preferred, mut max, mut largest) = (0.0, 0.0, 0.0, 0.0_f64);
    for definition in definitions.iter_mut() {
        let limit = definition.user.max.max(definition.min);
        min += definition.min;
        preferred += definition.preferred();
        max += limit;
        definition.size = limit;
        largest = largest.max(limit);
    }
    if requested <= min {
        return;
    }
    let autos = definitions.iter().filter(|d| d.is_auto()).count();
    let mut order: Vec<usize> = (0..count).collect();
    if requested <= preferred {
        // Les colonnes `Auto` gardent leur minimum, les autres se partagent le reste sans depasser ce qu'elles preferent.
        sort_like_dotnet(&mut order, |a, b| {
            let (a, b) = (&definitions[a], &definitions[b]);
            let by_size = if a.is_auto() {
                a.min.total_cmp(&b.min)
            } else {
                a.preferred().total_cmp(&b.preferred())
            };
            b.is_auto().cmp(&a.is_auto()).then(by_size)
        });
        let mut rest = requested;
        for i in &order[..autos] {
            rest -= definitions[*i].min;
        }
        for (position, i) in order.iter().enumerate().skip(autos) {
            let new = (rest / (count - position) as f64).min(definitions[*i].preferred());
            definitions[*i].grow(new);
            rest -= new;
        }
    } else if requested <= max {
        sort_like_dotnet(&mut order, |a, b| {
            let (a, b) = (&definitions[a], &definitions[b]);
            a.is_auto().cmp(&b.is_auto()).then(a.size.total_cmp(&b.size))
        });
        let mut rest = requested - preferred;
        let fixed = count - autos;
        for (position, i) in order.iter().enumerate() {
            let definition = &mut definitions[*i];
            let (old, sharing) = if position < fixed {
                (definition.preferred(), fixed - position)
            } else {
                (definition.min, count - position)
            };
            definition.grow((old + rest / sharing as f64).min(definition.size));
            rest -= definition.min - old;
        }
    } else {
        let equal = requested / count as f64;
        if equal < largest && !are_close(equal, largest) {
            let room = largest * count as f64 - max;
            let rest = requested - max;
            for definition in definitions {
                let share = (largest - definition.size) * rest / room;
                definition.grow(definition.size + share);
            }
        } else {
            for definition in definitions {
                definition.grow(equal);
            }
        }
    }
}

/// Taille des colonnes en etoile pendant la mesure.
fn resolve_measure(definitions: &mut [Definition], available: f64) {
    let fixed = definitions
        .iter()
        .map(|d| match d.kind {
            GridUnit::Auto => d.min,
            GridUnit::Pixel => d.measured,
            GridUnit::Star => 0.0,
        })
        .sum();
    let stars: Vec<usize> = (0..definitions.len()).filter(|i| definitions[*i].kind == GridUnit::Star).collect();
    for (i, size) in resolve_stars(definitions, &stars, fixed, available) {
        definitions[i].measured = size;
    }
}

/// Partage une place entre des colonnes en etoile, bornes comprises (`ResolveStarMaxDiscrepancy`). A chaque tour, la colonne dont la borne s'ecarte
/// le plus de sa part est fixee a cette borne, et les autres se partagent le reste.
fn resolve_stars(definitions: &[Definition], stars: &[usize], fixed: f64, available: f64) -> Vec<(usize, f64)> {
    let weight = |i: usize| definitions[i].user.length.value;
    let maximum = |i: usize| definitions[i].min.max(definitions[i].user.max);
    let mut resolved: Vec<Option<f64>> = vec![None; definitions.len()];
    let mut taken;
    loop {
        taken = fixed + stars.iter().filter_map(|i| resolved[*i]).sum::<f64>();
        let mut left: Vec<usize> = stars.iter().copied().filter(|i| resolved[*i].is_none()).collect();
        let mut total: f64 = left.iter().map(|i| weight(*i)).sum();
        // Les colonnes bornees, de la moins a la plus pressante.
        let mut mins: Vec<(usize, f64)> = left
            .iter()
            .filter(|i| definitions[**i].min > 0.0)
            .map(|i| (*i, weight(*i) / definitions[*i].min))
            .collect();
        let mut maxs: Vec<(usize, f64)> = left
            .iter()
            .filter(|i| maximum(**i) != f64::INFINITY)
            .map(|i| (*i, weight(*i) / maximum(*i)))
            .collect();
        sort_like_dotnet(&mut mins, |a, b| b.1.total_cmp(&a.1));
        sort_like_dotnet(&mut maxs, |a, b| a.1.total_cmp(&b.1));
        let (mut at_min, mut at_max) = (Vec::new(), Vec::new());
        let mut taken_weight = 0.0;
        while (!mins.is_empty() || !maxs.is_empty()) && available - taken > 0.0 {
            if total - taken_weight < total / 256.0 {
                total = left.iter().map(|i| weight(*i)).sum();
                taken_weight = 0.0;
            }
            let min_ratio = mins.last().map_or(f64::INFINITY, |m| m.1);
            let max_ratio = maxs.last().map_or(-1.0, |m| m.1);
            let proportion = (total - taken_weight) / (available - taken);
            let Some(choose_min) = choose(min_ratio, max_ratio, proportion) else {
                break;
            };
            let popped = if choose_min { mins.pop() } else { maxs.pop() };
            let Some((i, _)) = popped else { break };
            let size = if choose_min { definitions[i].min } else { maximum(i) };
            if choose_min { &mut at_min } else { &mut at_max }.push(i);
            resolved[i] = Some(size);
            taken += size;
            taken_weight += weight(i);
            left.retain(|other| *other != i);
            while mins.last().is_some_and(|(i, _)| resolved[*i].is_some()) {
                mins.pop();
            }
            while maxs.last().is_some_and(|(i, _)| resolved[*i].is_some()) {
                maxs.pop();
            }
        }
        // Tout est borne et il reste de la place, ou il en manque : les bornes fixees trop tot sont liberees.
        let mut again = false;
        if left.is_empty() && taken < available {
            for i in &at_min {
                resolved[*i] = None;
                again = true;
            }
        }
        if taken > available {
            for i in &at_max {
                resolved[*i] = None;
                again = true;
            }
        }
        if !again {
            break;
        }
    }
    // Les colonnes libres, de la plus legere a la plus lourde ; la plus lourde est servie d'abord.
    let mut free: Vec<usize> = stars.iter().copied().filter(|i| resolved[*i].is_none()).collect();
    sort_like_dotnet(&mut free, |a, b| weight(a).total_cmp(&weight(b)));
    let mut totals = Vec::with_capacity(free.len());
    let mut total = 0.0;
    for i in &free {
        total += weight(*i);
        totals.push(total);
    }
    for (i, total) in free.iter().zip(&totals).rev() {
        let share = if weight(*i) > 0.0 {
            (available - taken).max(0.0) * (weight(*i) / total)
        } else {
            0.0
        };
        let size = share.min(definitions[*i].user.max).max(definitions[*i].min);
        resolved[*i] = Some(size);
        taken += size;
    }
    stars.iter().filter_map(|i| Some((*i, resolved[*i]?))).collect()
}

/// Borne a fixer : la minimale (`true`), la maximale (`false`), ou aucune.
fn choose(min_ratio: f64, max_ratio: f64, proportion: f64) -> Option<bool> {
    match (min_ratio < proportion, max_ratio > proportion) {
        (true, true) => {
            let power = ((min_ratio.log2().floor() + max_ratio.log2().floor()) / 2.0).floor();
            let factor = 2f64.powf(power);
            Some((proportion / factor) * (proportion / factor) > (min_ratio / factor) * (max_ratio / factor))
        }
        (true, false) => Some(true),
        (false, true) => Some(false),
        (false, false) => None,
    }
}

/// Tailles et positions finales, arrondies aux pixels sans changer leur total (`SetFinalSizeMaxDiscrepancy`).
fn finish(definitions: &mut [Definition], available: f64, spacing: f64, rounding: Option<Rounding>) {
    let mut fixed = 0.0;
    for definition in definitions.iter_mut() {
        let wanted = match definition.user.length.unit {
            GridUnit::Pixel => definition.user.length.value,
            GridUnit::Auto => definition.min,
            GridUnit::Star => continue,
        };
        definition.size = definition.min.max(wanted.min(definition.user.max));
        fixed += definition.size;
    }
    let stars: Vec<usize> = (0..definitions.len())
        .filter(|i| definitions[*i].user.length.unit == GridUnit::Star)
        .collect();
    for (i, size) in resolve_stars(definitions, &stars, fixed, available) {
        definitions[i].size = size;
    }
    if let Some(rounding) = rounding {
        round(definitions, available, rounding);
    }
    let mut offset = 0.0;
    for definition in definitions {
        definition.offset = offset;
        offset += definition.size + spacing;
    }
}

fn round(definitions: &mut [Definition], available: f64, rounding: Rounding) {
    let mut errors = Vec::with_capacity(definitions.len());
    let mut total = 0.0;
    for definition in definitions.iter_mut() {
        let rounded = rounding.round(definition.size);
        errors.push(rounded - definition.size);
        definition.size = rounded;
        total += rounded;
    }
    if are_close(total, available) {
        return;
    }
    let mut order: Vec<usize> = (0..definitions.len()).collect();
    sort_like_dotnet(&mut order, |a, b| errors[a].total_cmp(&errors[b]));
    let pixel = 1.0 / rounding.0;
    // Trop : les colonnes les plus arrondies vers le haut rendent un pixel. Pas assez : les plus arrondies vers le bas en gagnent un.
    let (step, too_much) = if total > available { (-pixel, true) } else { (pixel, false) };
    if too_much {
        order.reverse();
    }
    for i in order {
        if are_close(total, available) || (total > available) != too_much {
            break;
        }
        let definition = &mut definitions[i];
        let size = (definition.size + step).max(definition.min);
        if (size < definition.size) == too_much && size != definition.size {
            total += step;
        }
        definition.size = size;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes(text: &str, available: f64, mins: &[f64]) -> Vec<f64> {
        let mut definitions: Vec<Definition> = GridDefinition::parse_list(text)
            .unwrap()
            .iter()
            .map(|user| Definition::new(user, false))
            .collect();
        for (definition, min) in definitions.iter_mut().zip(mins) {
            definition.grow(*min);
        }
        finish(&mut definitions, available, 0.0, Some(Rounding(1.0)));
        definitions.iter().map(|d| d.size).collect()
    }

    #[test]
    fn stars_share_what_is_left() {
        assert_eq!(sizes("*,2*", 90.0, &[]), [30.0, 60.0]);
        assert_eq!(sizes("*,*,*", 100.0, &[]), [34.0, 33.0, 33.0]);
        assert_eq!(sizes("Auto,*", 100.0, &[30.0]), [30.0, 70.0]);
        assert_eq!(sizes("*,*", 100.0, &[80.0]), [80.0, 20.0]);
        assert_eq!(sizes("50,*", 30.0, &[]), [50.0, 0.0]);
    }
}
