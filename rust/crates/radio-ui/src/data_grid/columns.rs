//! Largeurs des colonnes : portage litteral de `DataGridColumn` et de `DataGridColumns`, dont le resultat depend de l'ordre des calculs.
//!
//! Une largeur a quatre parties : la valeur et l'unite demandees, la largeur voulue une fois l'etoile resolue, et celle qui est montree. Les parties
//! encore inconnues valent NaN, qui se propage comme dans .NET : `low` et `high` remplacent `f64::min` et `f64::max`, qui l'effaceraient.

use crate::{
    math::{Rounding, are_close, is_zero, less_than_or_close},
    tree::ElementId,
    value::{GridLength, GridUnit},
};

/// Largeurs extremes d'une colonne etoilee.
const SMALLEST_STAR: f64 = 0.001;
const LARGEST_STAR: f64 = 10_000.0;

/// Ecart sous lequel la place qui reste a droite n'est pas montree.
const FILLER_EPSILON: f64 = 0.000_001_53;

/// `Math.Min` : NaN l'emporte.
fn low(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.min(b) }
}

/// `Math.Max` : NaN l'emporte.
fn high(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) }
}

/// `DataGridLength`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Width {
    pub value: f64,
    pub unit: GridUnit,
    pub desired: f64,
    pub display: f64,
}

impl Width {
    pub fn new(length: GridLength) -> Self {
        let known = if length.unit == GridUnit::Pixel { length.value } else { f64::NAN };
        Self {
            value: length.value,
            unit: length.unit,
            desired: known,
            display: known,
        }
    }

    pub fn is_star(&self) -> bool {
        self.unit == GridUnit::Star
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Column {
    /// `DataGridColumn`, et l'en-tete qui la montre.
    pub id: ElementId,
    pub header: Option<ElementId>,
    pub width: Width,
    /// Largeur donnee a l'en-tete et aux cellules : elle finit sur un pixel de l'ecran.
    pub rounded: f64,
    /// Vrai une fois que des cellules ont ete placees : la colonne peut alors ceder de la place a une nouvelle.
    pub is_initialized: bool,
    pub min: f64,
    pub max: f64,
    pub can_resize: bool,
    pub is_visible: bool,
}

impl Column {
    pub fn new(id: ElementId, length: GridLength) -> Self {
        Self {
            id,
            header: None,
            width: Width::new(length),
            rounded: 0.0,
            is_initialized: false,
            min: 0.0,
            max: f64::INFINITY,
            can_resize: true,
            is_visible: true,
        }
    }

    fn min(&self) -> f64 {
        if self.width.is_star() {
            SMALLEST_STAR.max(self.min)
        } else {
            self.min
        }
    }

    /// `ActualWidth`.
    pub fn actual(&self) -> f64 {
        if self.width.display.is_nan() {
            self.min()
        } else {
            self.width.display
        }
    }

    /// Largeurs extremes de la colonne.
    pub fn limits(&self) -> (f64, f64) {
        (self.min(), self.max)
    }

    fn clamped(&self, width: f64) -> f64 {
        high(self.min(), low(self.max, width))
    }
}

/// Largeur vers laquelle on etire ou resserre une colonne.
#[derive(Debug, Clone, Copy)]
enum Target {
    Desired,
    Min,
    Max,
}

impl Target {
    fn of(self, column: &Column) -> f64 {
        match self {
            Self::Desired => column.width.desired,
            Self::Min => column.min(),
            Self::Max => column.max,
        }
    }
}

/// Colonnes d'une grille, dans l'ordre du fichier.
#[derive(Debug, Default)]
pub(crate) struct Columns {
    pub list: Vec<Column>,
    /// Rang dans `list` de chaque colonne, dans l'ordre d'affichage.
    pub order: Vec<usize>,
    /// Largeur offerte aux lignes a leur derniere mesure.
    pub available: Option<f64>,
    /// Largeur des colonnes visibles, et nombre de celles qui sont etoilees.
    pub total: f64,
    pub stars: usize,
    /// Place qui reste a droite de la derniere colonne.
    pub filler: f64,
}

impl Columns {
    pub fn push(&mut self, column: Column) {
        self.order.push(self.list.len());
        self.list.push(column);
    }

    /// Colonnes visibles, dans l'ordre d'affichage.
    pub fn visible(&self) -> Vec<usize> {
        self.order.iter().copied().filter(|index| self.list[*index].is_visible).collect()
    }

    pub fn display_index(&self, column: usize) -> usize {
        self.order.iter().position(|index| *index == column).unwrap_or(0)
    }

    /// `CellsWidth` : place des cellules a l'ecran.
    pub fn cells_width(&self) -> f64 {
        match self.available {
            Some(width) if width.is_finite() => width.max(0.0),
            _ => self.total,
        }
    }

    /// Longueur du defilement horizontal.
    pub fn hidden_width(&self) -> f64 {
        (self.total - self.cells_width()).max(0.0)
    }

    fn uses_stars(&self) -> bool {
        self.stars > 0 && self.available.is_none_or(f64::is_finite)
    }

    /// `CoerceWidth`.
    fn coerced(&self, index: usize, mut width: Width) -> Width {
        let column = &self.list[index];
        if width.desired.is_nan() {
            width.desired = match width.unit {
                GridUnit::Pixel => width.value,
                GridUnit::Auto => column.min(),
                GridUnit::Star => {
                    let (mut stars, mut desired, mut others) = (0.0, 0.0, 0.0);
                    for other in self.visible() {
                        let other_width = self.list[other].width;
                        if other == index || other_width.desired.is_nan() {
                            continue;
                        }
                        if other_width.is_star() {
                            stars += other_width.value;
                            desired += other_width.desired;
                        } else {
                            others += self.list[other].actual();
                        }
                    }
                    if stars == 0.0 {
                        high(column.min(), self.cells_width() - others)
                    } else {
                        desired * width.value / stars
                    }
                }
            };
        }
        if width.display.is_nan() {
            width.display = width.desired;
        }
        width.display = column.clamped(width.display);
        width
    }

    /// `EnsureVisibleEdgedColumnsWidth`.
    pub fn ensure(&mut self) {
        self.stars = 0;
        self.total = 0.0;
        for index in 0..self.list.len() {
            if self.list[index].is_visible {
                self.list[index].width = self.coerced(index, self.list[index].width);
                self.stars += usize::from(self.list[index].width.is_star());
                self.total += self.list[index].actual();
            }
        }
    }

    /// Les colonnes fixes ecrasees avant d'avoir montre une cellule reprennent leur largeur voulue. Rend vrai si l'une d'elles a change.
    pub fn restore(&mut self) -> bool {
        let mut is_restored = false;
        for column in self.list.iter_mut().filter(|column| column.is_visible) {
            let is_new = !std::mem::replace(&mut column.is_initialized, true);
            let wanted = column.clamped(column.width.desired);
            if is_new && !column.width.is_star() && column.width.display < wanted {
                column.width.display = wanted;
                is_restored = true;
            }
        }
        is_restored
    }

    /// `Width = ...`.
    pub fn set_width(&mut self, index: usize, length: GridLength) {
        let old = self.list[index].width;
        let width = self.coerced(index, Width::new(length));
        if width == old {
            return;
        }
        self.list[index].width = width;
        if width.is_star() == old.is_star() {
            self.resize(index, old, width, false);
        } else {
            self.list[index].is_initialized = false;
        }
        self.ensure();
    }

    /// `DataGridColumn.Resize` : les colonnes de droite cedent la place, ou la prennent.
    pub fn resize(&mut self, index: usize, old: Width, new: Width, by_user: bool) {
        let mut value = new.value;
        let mut unit = new.unit;
        let mut desired = new.desired;
        let mut display = self.list[index].clamped(new.display);
        let mut total = 0.0;
        let mut stars = 0;
        for other in self.visible() {
            self.list[other].width = self.coerced(other, self.list[other].width);
            total += self.list[other].actual();
            stars += usize::from(other != index && self.list[other].width.is_star());
        }
        let is_bounded = self.available.is_some_and(f64::is_finite);
        if is_bounded && (stars > 0 || unit == GridUnit::Star && by_user) {
            let next = self.display_index(index) + 1;
            let mut limited = old.display;
            let room = high(0.0, self.cells_width() - total);
            let change = display - old.display;
            if change > room {
                let change = change - room;
                limited += room + change + self.decrease(next, -change, by_user);
            } else if change > 0.0 {
                limited += change;
            } else {
                limited += change + self.increase(next, -change, by_user);
            }
            if self.list[index].can_resize || old.is_star() && !by_user {
                display = limited;
            }
        }
        if by_user {
            desired = display;
            if !self.list[index].width.is_star() {
                value = display;
                unit = GridUnit::Pixel;
            } else if stars > 0 && is_bounded {
                value = self.list[index].width.value * display / self.list[index].actual();
            }
        }
        // La largeur montree devient la valeur, jusqu'a la mesure suivante.
        let display = low(f64::MAX, value);
        self.list[index].width = Width {
            value: display,
            unit,
            desired,
            display,
        };
    }

    /// `AdjustColumnWidths` : repartit un manque ou un surplus de place. Rend ce qui n'a pas pu l'etre.
    fn adjust(&mut self, from: usize, amount: f64) -> f64 {
        if is_zero(amount) {
            amount
        } else if amount < 0.0 {
            self.decrease(from, amount, false)
        } else {
            self.increase(from, amount, false)
        }
    }

    fn decrease(&mut self, from: usize, amount: f64, by_user: bool) -> f64 {
        let amount = self.decrease_fixed(from, Target::Desired, amount, false, false);
        let amount = self.adjust_stars(from, amount, by_user);
        let amount = self.decrease_fixed(from, Target::Min, amount, true, false);
        self.decrease_fixed(from, Target::Min, amount, true, true)
    }

    fn increase(&mut self, from: usize, amount: f64, by_user: bool) -> f64 {
        let amount = self.increase_fixed(from, Target::Desired, amount, false);
        let amount = self.adjust_stars(from, amount, by_user);
        self.increase_fixed(from, Target::Max, amount, true)
    }

    /// Colonnes de largeur fixe que l'operateur peut redimensionner, a partir d'un rang d'affichage.
    fn fixed(&self, from: usize, backwards: bool, even_new: bool) -> Vec<usize> {
        let is_wanted = |index: &usize| {
            let column = &self.list[*index];
            column.is_visible && !column.width.is_star() && column.can_resize && (even_new || column.is_initialized)
        };
        let mut found: Vec<usize> = self.order.iter().skip(from).copied().filter(is_wanted).collect();
        if backwards {
            found.reverse();
        }
        found
    }

    fn decrease_fixed(&mut self, from: usize, target: Target, mut amount: f64, backwards: bool, even_new: bool) -> f64 {
        if amount > 0.0 || are_close(amount, 0.0) {
            return amount;
        }
        for index in self.fixed(from, backwards, even_new) {
            let column = &mut self.list[index];
            let shown = column.width.display;
            let target = high(column.min(), target.of(column));
            if !(target > shown || are_close(target, shown)) {
                let step = high(column.min() - shown, high(target - shown, amount));
                column.width.display = shown + step;
                amount -= step;
            }
            if is_zero(amount) {
                break;
            }
        }
        amount
    }

    fn increase_fixed(&mut self, from: usize, target: Target, mut amount: f64, backwards: bool) -> f64 {
        if less_than_or_close(amount, 0.0) {
            return amount;
        }
        for index in self.fixed(from, backwards, false) {
            let column = &mut self.list[index];
            let shown = column.width.display;
            let target = low(column.max, target.of(column));
            #[expect(clippy::neg_cmp_op_on_partial_ord, reason = "une largeur inconnue compte comme plus petite")]
            if !(target <= shown) {
                let step = low(column.max - shown, low(target - shown, amount));
                column.width.display = shown + step;
                amount -= step;
            }
            if is_zero(amount) {
                break;
            }
        }
        amount
    }

    /// Colonnes etoilees que ce changement peut toucher, dans l'ordre d'affichage.
    fn stars(&self, by_user: bool) -> Vec<usize> {
        let is_wanted = |index: &usize| {
            let column = &self.list[*index];
            column.width.is_star() && column.is_visible && (column.can_resize || !by_user)
        };
        self.order.iter().copied().filter(is_wanted).collect()
    }

    fn adjust_stars(&mut self, from: usize, amount: f64, by_user: bool) -> f64 {
        if is_zero(amount) {
            return amount;
        }
        let is_growing = amount > 0.0;
        let limit = if is_growing { Target::Max } else { Target::Min };
        let all = self.stars(by_user);
        let moved: Vec<usize> = all.iter().copied().filter(|index| self.display_index(*index) >= from).collect();
        let (mut width, mut widest, mut weights) = (0.0, 0.0, 0.0);
        for index in &moved {
            let column = &self.list[*index];
            weights += column.width.value;
            width += column.width.display;
            widest += limit.of(column);
        }
        let room = widest - width;
        let room = if is_growing { low(room, amount) } else { high(room, amount) };
        for index in &moved {
            let star = &mut self.list[*index].width;
            star.desired = (width + room) * star.value / weights;
        }
        let rest = self.move_stars(from, amount, by_user, Target::Desired);
        let rest = self.move_stars(from, rest, by_user, limit);
        // Des colonnes etoilees plus a gauche n'ont pas bouge : les parts des autres changent pour garder leurs largeurs.
        if moved.len() < all.len() {
            let ratio = (width + amount - rest) / width;
            for index in &moved {
                let star = &mut self.list[*index].width;
                star.value = low(f64::MAX, ratio * star.value);
            }
        }
        rest
    }

    /// Amene les colonnes etoilees vers leur but, en commencant par celle qui l'atteint la premiere.
    fn move_stars(&mut self, from: usize, mut amount: f64, by_user: bool, target: Target) -> f64 {
        if is_zero(amount) {
            return amount;
        }
        let is_growing = amount > 0.0;
        let mut weights = 0.0;
        let mut ordered: Vec<(usize, f64)> = Vec::new();
        for index in self.stars(by_user) {
            let column = &self.list[index];
            if self.display_index(index) < from || column.width.value <= 0.0 {
                continue;
            }
            let distance = low(column.max, high(target.of(column), column.min())) - column.width.display;
            let distance = if is_growing { high(0.0, distance) } else { low(0.0, distance) };
            let factor = distance / column.width.value;
            let is_after = |(_, other): &(usize, f64)| if is_growing { factor <= *other } else { factor >= *other };
            let place = ordered.iter().position(is_after).unwrap_or(ordered.len());
            ordered.insert(place, (index, factor));
            weights += column.width.value;
        }
        for (index, factor) in ordered {
            let star = &mut self.list[index].width;
            let distance = factor * star.value;
            let share = star.value * amount / weights;
            let step = if is_growing { low(distance, share) } else { high(distance, share) };
            amount -= step;
            weights -= star.value;
            star.display = high(SMALLEST_STAR, star.display + step);
        }
        amount
    }

    /// Avant la mesure des en-tetes ou des cellules : sans etoile, ou pour une colonne que rien ne redimensionne, la largeur montree est celle voulue.
    /// Rend la largeur de toutes les colonnes visibles.
    pub fn prepare(&mut self, rounding: Option<Rounding>, mut edge: f64) -> f64 {
        self.ensure();
        let uses_stars = self.uses_stars();
        let mut total = 0.0;
        for index in self.visible() {
            let column = &mut self.list[index];
            if !uses_stars || !column.can_resize && !column.width.is_star() {
                column.width.display = if column.width.is_star() {
                    low(column.max, LARGEST_STAR)
                } else {
                    column.clamped(column.width.desired)
                };
            }
            if !uses_stars {
                column.round(rounding, edge);
            }
            edge += column.actual();
            total += column.actual();
        }
        total
    }

    /// Partage la place qui reste entre les colonnes, si l'une d'elles est etoilee.
    pub fn share(&mut self, rounding: Option<Rounding>, amount: f64) {
        if !self.uses_stars() {
            return;
        }
        self.adjust(0, amount);
        let mut edge = 0.0;
        for index in self.visible() {
            let column = &mut self.list[index];
            column.round(rounding, edge);
            edge += column.actual();
        }
    }

    /// `OnFillerColumnWidthNeeded`.
    pub fn fill(&mut self, width: f64) {
        let rest = width - self.total;
        self.filler = if rest > FILLER_EPSILON { rest } else { 0.0 };
    }

    /// Change le rang d'affichage d'une colonne : celles qu'elle depasse se decalent.
    pub fn place(&mut self, column: usize, display_index: usize) {
        self.order.retain(|index| *index != column);
        self.order.insert(display_index.min(self.order.len()), column);
    }

    /// Bord gauche d'une colonne parmi les visibles, sans le defilement.
    pub fn left_of(&self, column: usize) -> f64 {
        let before = self.visible().into_iter().take_while(|index| *index != column);
        before.map(|index| self.list[index].actual()).sum()
    }

    /// `CanResizeColumn`.
    pub fn can_drag_edge(&self, column: usize) -> bool {
        let is_last = self.visible().last() == Some(&column);
        // Avec des colonnes etoilees, ce qu'une colonne perd va a celles de droite : la derniere n'en a pas.
        let gives_way = !is_last && are_close(self.total, self.cells_width());
        self.list[column].can_resize && (gives_way || !self.uses_stars())
    }
}

impl Column {
    /// `ComputeLayoutRoundedWidth`.
    fn round(&mut self, rounding: Option<Rounding>, edge: f64) {
        let actual = self.actual();
        self.rounded = rounding.map_or(actual, |rounding| rounding.up(edge + actual) - edge);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn columns(lengths: &[(f64, GridUnit, f64)], available: f64) -> Columns {
        let mut columns = Columns {
            available: Some(available),
            ..Columns::default()
        };
        for (value, unit, min) in lengths {
            let column = Column::new(
                ElementId::NONE,
                GridLength {
                    value: *value,
                    unit: *unit,
                },
            );
            columns.push(Column { min: *min, ..column });
        }
        fit(&mut columns);
        for column in &mut columns.list {
            column.is_initialized = true;
        }
        columns
    }

    /// Mesure des en-tetes.
    fn fit(columns: &mut Columns) {
        let total = columns.prepare(None, 0.0);
        columns.share(None, columns.cells_width() - total);
        columns.ensure();
    }

    fn widths(columns: &Columns) -> Vec<f64> {
        columns
            .list
            .iter()
            .map(|column| (column.actual() * 100.0).round() / 100.0)
            .collect()
    }

    const PIXEL: GridUnit = GridUnit::Pixel;
    const STAR: GridUnit = GridUnit::Star;

    #[test]
    fn star_columns_share_what_the_others_leave() {
        let mut columns = columns(&[(100.0, PIXEL, 0.0), (1.0, STAR, 50.0), (3.0, STAR, 50.0)], 500.0);
        assert_eq!(widths(&columns), [100.0, 100.0, 300.0]);
        columns.available = Some(260.0);
        fit(&mut columns);
        assert_eq!(widths(&columns), [100.0, 50.0, 110.0]);
    }

    #[test]
    fn a_fixed_column_yields_only_when_stars_are_at_their_minimum() {
        let mut columns = columns(&[(200.0, PIXEL, 20.0), (1.0, STAR, 80.0)], 400.0);
        columns.available = Some(180.0);
        fit(&mut columns);
        assert_eq!(widths(&columns), [100.0, 80.0]);
        columns.available = Some(400.0);
        fit(&mut columns);
        assert_eq!(widths(&columns), [200.0, 200.0]);
    }

    #[test]
    fn fixed_columns_squeezed_before_any_row_get_their_width_back() {
        let mut columns = columns(&[(200.0, PIXEL, 20.0), (1.0, STAR, 80.0)], 180.0);
        columns.list[0].is_initialized = false;
        columns.available = Some(400.0);
        fit(&mut columns);
        assert_eq!(widths(&columns), [100.0, 300.0]);
        assert!(columns.restore());
        fit(&mut columns);
        assert_eq!(widths(&columns), [200.0, 200.0]);
        assert!(!columns.restore());
    }

    #[test]
    fn a_dragged_edge_takes_its_room_from_the_right() {
        let mut columns = columns(&[(100.0, PIXEL, 20.0), (1.0, STAR, 50.0), (100.0, PIXEL, 20.0)], 400.0);
        let old = columns.list[0].width;
        columns.resize(0, old, Width { display: 180.0, ..old }, true);
        columns.ensure();
        assert_eq!(widths(&columns), [180.0, 120.0, 100.0]);
    }
}
