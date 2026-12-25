//! Suivi de la liste : ce qui reste garde sa ligne, sa selection et sa place a l'ecran.

use std::{collections::BTreeSet, rc::Rc};

use super::DataGrid;
use crate::{
    tree::{ElementId, Tree},
    value::Value,
};

/// Nombre de changements au-dela duquel la liste est tenue pour une autre : l'ecran garde alors sa position, pas ses lignes.
const MOST_CHANGES: usize = 60;

/// Correspondance entre les rangs d'avant et ceux d'apres.
struct Moves {
    old: Rc<[Value]>,
    new: Rc<[Value]>,
    /// Elements communs au debut et a la fin des deux listes.
    start: usize,
    end: usize,
}

impl Moves {
    fn between(old: Rc<[Value]>, new: Rc<[Value]>) -> Self {
        let start = old.iter().zip(new.iter()).take_while(|(old, new)| old == new).count();
        let most = old.len().min(new.len()) - start;
        let pairs = old.iter().rev().zip(new.iter().rev());
        let end = pairs.take(most).take_while(|(old, new)| old == new).count();
        Self { old, new, start, end }
    }

    /// Nouveau rang d'un element, s'il est encore dans la liste.
    fn after(&self, index: usize) -> Option<usize> {
        if index < self.start {
            Some(index)
        } else if index >= self.old.len() - self.end {
            Some(index + self.new.len() - self.old.len())
        } else {
            let item = &self.old[index];
            let middle = self.start..self.new.len() - self.end;
            middle.clone().find(|index| self.new[*index] == *item)
        }
    }

    /// Vrai si un nouvel element est arrive avant ce nouveau rang.
    fn has_new_before(&self, index: usize) -> bool {
        let old = &self.old[self.start..self.old.len() - self.end];
        let last = index.min(self.new.len() - self.end).max(self.start);
        self.new[self.start..last].iter().any(|item| !old.contains(item))
    }

    /// Vrai si des elements se sont seulement ajoutes ou retires, en petit nombre.
    fn is_small(&self) -> bool {
        let removed = self.old.len() - self.start - self.end;
        let added = self.new.len() - self.start - self.end;
        if removed + added > MOST_CHANGES || self.start + self.end == 0 {
            return false;
        }
        let kept: Vec<usize> = (self.start..self.start + removed).filter_map(|index| self.after(index)).collect();
        kept.is_sorted()
    }
}

impl DataGrid {
    /// Defilement qui garde a sa place la premiere ligne a l'ecran.
    fn anchored(&self, moves: &Moves) -> Option<f64> {
        let first = (self.vertical / self.row_height) as usize;
        if first == 0 || !moves.is_small() {
            return None;
        }
        let hidden = self.vertical - first as f64 * self.row_height;
        let before = (0..first.min(moves.old.len())).rev().find_map(|index| moves.after(index));
        let first = before.map_or(0, |before| before + 1);
        Some(first as f64 * self.row_height + hidden)
    }
}

impl Tree {
    /// La liste a pu changer. Rend vrai si c'est le cas.
    pub(super) fn follow_items(&mut self, id: ElementId, items: Option<Rc<[Value]>>) -> bool {
        let old = self.grid(id).items.clone();
        let Some(items) = items else {
            // Sans liste, la grille se vide ; la prochaine liste arrivera comme la premiere.
            let changed = old.is_some_and(|_| self.follow_items(id, Some(Rc::new([]))));
            self.set_class(id, ":empty-rows", true);
            self.grid_mut(id).items = None;
            return changed;
        };
        if old.as_ref().is_some_and(|old| Rc::ptr_eq(old, &items) || **old == *items) {
            self.grid_mut(id).items = Some(items);
            return false;
        }
        self.set_class(id, ":empty-rows", items.is_empty());
        let Some(old) = old else {
            // `MakeFirstDisplayedCellCurrentCell` : seule une liste deja remplie a son arrivee donne une cellule courante.
            let state = self.grid_mut(id);
            let first = state.columns.visible().first().copied().filter(|_| !items.is_empty());
            state.current = first.map(|column| (0, column));
            state.anchor = first.map(|_| 0);
            state.items = Some(items);
            state.is_stale = true;
            self.invalidate_grid(id);
            return true;
        };
        let moves = Moves::between(old, items.clone());
        let state = self.grid_mut(id);
        if let Some(vertical) = state.anchored(&moves) {
            state.vertical = vertical;
        }
        state.items = Some(items);
        let before = std::mem::take(&mut state.selected);
        let kept: BTreeSet<usize> = before.iter().filter_map(|row| moves.after(*row)).collect();
        let mut is_changed = kept.len() != before.len();
        state.selected = kept;
        state.anchor = state.anchor.and_then(|row| moves.after(row));
        let gone = state.current.filter(|(row, _)| moves.after(*row).is_none());
        let first = state.columns.visible().first().copied();
        let is_small = moves.is_small();
        state.current = state.current.and_then(|(row, column)| {
            let after = moves.after(row)?;
            // Une ligne inseree au-dessus ramene la cellule courante a la premiere colonne.
            let is_pushed = is_small && moves.has_new_before(after);
            Some((after, first.filter(|_| is_pushed).unwrap_or(column)))
        });
        // La ligne choisie est partie : celle qui a pris sa place l'est a son tour, sauf si le ViewModel en designe une autre.
        if let Some((row, column)) = gone
            && before.contains(&row)
            && self.value(id, crate::registry::properties::GRID_SELECTED_ITEM) == self.grid(id).written.0
        {
            let state = self.grid_mut(id);
            if let Some(last) = state.count().checked_sub(1) {
                let row = row.min(last);
                state.current = Some((row, column));
                if state.selected.is_empty() {
                    state.selected.insert(row);
                    state.anchor = Some(row);
                }
                is_changed = true;
            }
        }
        // Les lignes construites suivent leur element.
        let state = self.grid_mut(id);
        let rows = std::mem::take(&mut state.rows);
        let mut taken = BTreeSet::new();
        for mut row in rows {
            match moves.after(row.index).filter(|index| taken.insert(*index)) {
                Some(index) => {
                    row.index = index;
                    state.rows.push(row);
                }
                None => state.spare.push(row.element),
            }
        }
        state.rows.sort_by_key(|row| row.index);
        state.vertical = state.vertical.min(state.hidden_height());
        for row in self.grid(id).rows.clone() {
            self.set_item_index(row.element, row.index);
        }
        self.realize_rows(id);
        self.grid_mut(id).is_stale = true;
        self.invalidate_grid(id);
        self.follow_selection_after_list(id, is_changed);
        true
    }

    /// Rend la selection au ViewModel, sauf s'il vient lui-meme d'en designer une autre.
    fn follow_selection_after_list(&mut self, id: ElementId, is_changed: bool) {
        use crate::registry::properties as p;
        let written = self.grid(id).written.clone();
        let index = self.value(id, p::GRID_SELECTED_INDEX).as_int().unwrap_or(-1);
        if self.value(id, p::GRID_SELECTED_ITEM) == written.0 && index == written.1 {
            self.write_grid_selection(id, is_changed);
        } else {
            self.mark_rows(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[i64]) -> Rc<[Value]> {
        items.iter().map(|item| Value::Int(*item)).collect()
    }

    #[test]
    fn items_are_followed_from_one_list_to_the_next() {
        let moves = Moves::between(list(&[1, 2, 3, 4, 5]), list(&[1, 9, 2, 4, 5]));
        let after: Vec<Option<usize>> = (0..5).map(|index| moves.after(index)).collect();
        assert_eq!(after, [Some(0), Some(2), None, Some(3), Some(4)]);
        assert!(moves.is_small());
        assert!(!Moves::between(list(&[1, 2, 3, 4]), list(&[1, 3, 2, 4])).is_small());
        assert!(!Moves::between(list(&[1, 2]), list(&[3, 4])).is_small());
    }

    #[test]
    fn the_first_row_shown_stays_in_place() {
        let grid = DataGrid {
            row_height: 10.0,
            vertical: 25.0,
            ..DataGrid::default()
        };
        let old = list(&[1, 2, 3, 4, 5]);
        let anchored = |new: &[i64]| grid.anchored(&Moves::between(old.clone(), list(new)));
        assert_eq!(anchored(&[0, 1, 2, 3, 4, 5]), Some(35.0));
        assert_eq!(anchored(&[2, 3, 4, 5]), Some(15.0));
        assert_eq!(anchored(&[1, 2, 3, 4, 5, 6]), Some(25.0));
        assert_eq!(anchored(&[7, 8, 9]), None);
    }
}
