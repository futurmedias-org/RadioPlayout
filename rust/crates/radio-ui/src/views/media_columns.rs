//! Colonnes de la mediatheque (`MediaLibraryScreenView.axaml.cs`) : retrait selon la largeur, parts des colonnes etoilees, ordre et largeurs memorises.

use std::collections::{HashMap, HashSet};

use crate::{
    input::{EventKind, Phase},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::{GridLength, GridUnit},
};

/// Ordre dans lequel les colonnes secondaires se retirent quand la grille manque de largeur.
const DROP_ORDER: [&str; 7] = ["album", "playcount", "year", "lastplayed", "added", "category", "intro"];

/// Barre de defilement et marges des en-tetes.
const RESERVED: f64 = 44.0;

/// Largeur par defaut de « Ajouté » dans les anciennes versions : memorisee sans avoir ete choisie, elle cede la place a celle de la vue.
const LEGACY_ADDED_WIDTH: f64 = 104.0;

/// Bornes d'une largeur memorisee (`MediaBrowserSettings.MinColumnWidth`).
const MIN_SAVED_WIDTH: f64 = 40.0;
const MAX_SAVED_WIDTH: f64 = 2000.0;

/// Ce que le code de la vue garde d'une grille.
#[derive(Debug, Default)]
pub(crate) struct MediaColumns {
    /// Part de reference de chaque colonne etoilee, dans l'ordre du fichier.
    shares: Vec<(ElementId, f64)>,
    /// Colonnes etoilees reglees a la main.
    manual: HashSet<ElementId>,
    /// Largeurs des colonnes etoilees a l'appui sur un en-tete.
    pressed: Option<HashMap<ElementId, f64>>,
    dropped: usize,
    /// Vrai si les colonnes ecrasees par une grille vide doivent reprendre leur largeur.
    can_grow: bool,
}

/// La vue vient d'etre construite.
pub(super) fn opened(tree: &mut Tree, view: ElementId) {
    let Some(grid) = tree.find_name(view, "Grid").filter(|grid| tree.is_a(*grid, t::DATA_GRID)) else {
        return;
    };
    let columns = tree.grid_columns(grid);
    let stars = columns.into_iter().filter_map(|column| Some((column, tree.column_width(column)?)));
    let shares = stars
        .filter(|(_, width)| width.unit == GridUnit::Star)
        .map(|(column, width)| (column, width.value));
    let state = MediaColumns {
        shares: shares.collect(),
        ..MediaColumns::default()
    };
    tree.behaviours.media_columns.insert(grid, state);
    tree.add_view(grid);
    tree.add_handler(grid, EventKind::PointerPressed, Phase::Tunnel, true, |tree, grid, event| {
        let is_header = tree.closest(event.source, t::DATA_GRID_COLUMN_HEADER).is_some();
        let widths = is_header.then(|| {
            let columns: Vec<ElementId> = tree.media_columns(grid).shares.iter().map(|(column, _)| *column).collect();
            columns
                .into_iter()
                .map(|column| (column, tree.column_actual_width(column)))
                .collect()
        });
        tree.media_columns(grid).pressed = widths;
    });
    tree.add_handler(grid, EventKind::PointerReleased, Phase::Tunnel, true, |tree, grid, _| {
        if let Some(before) = tree.media_columns(grid).pressed.take() {
            tree.post(move |tree| keep_manual_widths(tree, grid, &before));
        }
    });
}

impl Tree {
    fn media_columns(&mut self, grid: ElementId) -> &mut MediaColumns {
        self.behaviours.media_columns.entry(grid).or_default()
    }
}

/// `DataGridColumn.Tag`, par lequel la vue nomme ses colonnes.
fn key_of(tree: &Tree, column: ElementId) -> String {
    let key = tree.value(column, p::COLUMN_TAG);
    key.as_text().unwrap_or_default().to_owned()
}

/// `FitColumns` : retire les colonnes secondaires qui ne tiennent pas, au moins `least` d'entre elles.
pub(super) fn fit(tree: &mut Tree, grid: ElementId, least: usize) {
    if tree.get(grid).is_none() || !tree.behaviours.media_columns.contains_key(&grid) {
        return;
    }
    let width = tree.element(grid).layout.bounds.width;
    if width - RESERVED <= 0.0 {
        return;
    }
    let columns: Vec<(ElementId, String, GridLength, f64)> = tree
        .grid_columns(grid)
        .into_iter()
        .filter_map(|column| {
            Some((
                column,
                key_of(tree, column),
                tree.column_width(column)?,
                tree.double(column, p::COLUMN_MIN_WIDTH),
            ))
        })
        .collect();
    let state = tree.media_columns(grid);
    let need = |dropped: usize| -> f64 {
        let kept = columns.iter().filter(|(_, key, ..)| !DROP_ORDER[..dropped].contains(&&**key));
        kept.map(|(column, _, length, min)| {
            if length.unit != GridUnit::Star {
                length.value
            } else if state.manual.contains(column) {
                let share = state.shares.iter().find(|(star, _)| star == column);
                min.max(share.map_or(0.0, |(_, share)| *share))
            } else {
                *min
            }
        })
        .sum()
    };
    let mut dropped = least.min(DROP_ORDER.len());
    while dropped < DROP_ORDER.len() && need(dropped) > width - RESERVED {
        dropped += 1;
    }
    state.dropped = dropped;
    let shares = state.shares.clone();
    for (column, key, ..) in &columns {
        tree.set_column_visible(*column, !DROP_ORDER[..dropped].contains(&&**key));
    }
    // Les colonnes etoilees se repartissent a nouveau la largeur, depuis leurs parts de reference.
    let fixed: f64 = columns
        .iter()
        .filter(|(column, _, length, _)| tree.is_column_visible(*column) && length.unit != GridUnit::Star)
        .map(|(_, _, length, _)| length.value)
        .sum();
    let min_of = |column| columns.iter().find(|(other, ..)| *other == column).map_or(0.0, |(.., min)| *min);
    let stars: Vec<(f64, f64)> = shares.iter().map(|(column, share)| (*share, min_of(*column))).collect();
    for ((column, _), value) in shares.iter().zip(star_targets(&stars, width - fixed)) {
        let unit = GridUnit::Star;
        tree.set_column_width(*column, GridLength { value, unit });
    }
    tree.post(move |tree| drop_squeezed(tree, grid));
}

/// `StarTargets` : part de chaque colonne etoilee (part de reference, minimum) pour qu'aucune ne descende sous son minimum.
fn star_targets(stars: &[(f64, f64)], space: f64) -> Vec<f64> {
    let mut pinned = vec![false; stars.len()];
    loop {
        let sum = |wanted: bool, part: fn(&(f64, f64)) -> f64| -> f64 {
            let kept = stars.iter().zip(&pinned).filter(|(_, pinned)| **pinned == wanted);
            kept.map(|(star, _)| part(star)).sum()
        };
        let rest = space - sum(true, |star| star.1);
        let total = sum(false, |star| star.0);
        let is_under = |share: f64, min: f64| total <= 0.0 || rest * share / total < min;
        let under: Vec<bool> = stars
            .iter()
            .zip(&pinned)
            .map(|((share, min), pinned)| !pinned && is_under(*share, *min))
            .collect();
        let count = under.iter().filter(|under| **under).count();
        let is_full = pinned.iter().filter(|pinned| **pinned).count() + count == stars.len();
        if count == 0 || is_full && rest <= 0.0 {
            let target = |(((share, min), pinned), under): (((&f64, &f64), &bool), &bool)| {
                if *pinned || *under { *min } else { min.max(rest * share / total) }
            };
            let stars = stars.iter().map(|(share, min)| (share, min));
            return stars.zip(&pinned).zip(&under).map(target).collect();
        }
        for (pinned, under) in pinned.iter_mut().zip(&under) {
            *pinned |= under;
        }
        if is_full {
            return stars.iter().map(|(_, min)| *min).collect();
        }
    }
}

/// `DropSqueezed` : une colonne fixe rendue nettement plus etroite que sa largeur reglee en fait partir une autre.
fn drop_squeezed(tree: &mut Tree, grid: ElementId) {
    let Some(state) = tree.behaviours.media_columns.get(&grid) else {
        return;
    };
    let dropped = state.dropped;
    if state.can_grow
        && tree.get(grid).is_some()
        && tree.restore_columns(grid)
        && let Some(size) = tree.window_size()
    {
        tree.layout(size);
        // Les parts des colonnes etoilees, telles quelles : une erreur d'arrondi decalerait les suivantes d'un pixel.
        return fit(tree, grid, dropped);
    }
    // L'intro, utile a l'antenne, ne part jamais pour une colonne ecrasee.
    if tree.get(grid).is_none() || DROP_ORDER.get(dropped).is_none_or(|next| *next == "intro") {
        return;
    }
    let is_squeezed = tree.grid_columns(grid).into_iter().any(|column| {
        let shown = tree.column_actual_width(column);
        let length = tree.column_width(column).filter(|length| length.unit != GridUnit::Star);
        tree.is_column_visible(column) && shown > 0.0 && length.is_some_and(|length| shown < length.value - 2.0)
    });
    if is_squeezed {
        fit(tree, grid, dropped + 1);
    }
}

/// `KeepManualStarWidths` : l'operateur a tire le bord d'une colonne etoilee, la repartition rendue devient la reference.
fn keep_manual_widths(tree: &mut Tree, grid: ElementId, before: &HashMap<ElementId, f64>) {
    let Some(state) = tree.behaviours.media_columns.get(&grid) else {
        return;
    };
    let stars: Vec<ElementId> = state.shares.iter().map(|(column, _)| *column).collect();
    if tree.get(grid).is_none() {
        return;
    }
    let shown = |column: &ElementId| {
        tree.is_column_visible(*column)
            .then(|| (*column, tree.column_actual_width(*column)))
    };
    let widths: HashMap<ElementId, f64> = stars.iter().filter_map(shown).collect();
    let has_moved = |column: &&ElementId| {
        let old = before.get(column).copied().unwrap_or(0.0);
        widths.get(column).is_some_and(|width| (width - old).abs() > 2.0)
    };
    let moved: Vec<ElementId> = stars.iter().filter(has_moved).copied().collect();
    if moved.is_empty() {
        return;
    }
    let state = tree.media_columns(grid);
    for (column, share) in &mut state.shares {
        if let Some(width) = widths.get(column).filter(|width| **width > 0.0) {
            *share = *width;
        }
    }
    state.manual.extend(moved);
}

/// Colonne memorisee : son nom et sa largeur, dans l'ordre d'affichage.
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnLayout {
    pub key: String,
    pub width: f64,
}

/// Les colonnes ecrasees par une grille encore vide reprendront leur largeur. Le client C# ouvre la mediatheque avant l'arrivee des titres : ses colonnes
/// fixes tombent a 20 px, et ne retrouvent jamais leur place.
pub fn let_grow(tree: &mut Tree, grid: ElementId) {
    tree.media_columns(grid).can_grow = true;
}

/// Remet l'ordre et les largeurs memorises des colonnes de la mediatheque (`ApplyColumnLayout`).
pub fn apply_layout(tree: &mut Tree, grid: ElementId, saved: &[ColumnLayout]) {
    let columns: HashMap<String, ElementId> = tree
        .grid_columns(grid)
        .into_iter()
        .map(|column| (key_of(tree, column), column))
        .collect();
    let known = saved.iter().filter_map(|saved| Some((saved, *columns.get(&saved.key)?)));
    for (index, (saved, column)) in known.enumerate() {
        tree.set_column_display_index(column, index.min(columns.len() - 1));
        if saved.key == "added" && saved.width == LEGACY_ADDED_WIDTH {
            continue;
        }
        let mut length = GridLength {
            value: saved.width.max(MIN_SAVED_WIDTH),
            unit: GridUnit::Pixel,
        };
        if tree.column_width(column).is_some_and(|width| width.unit == GridUnit::Star) {
            length = GridLength {
                value: (length.value / 100.0).max(0.2),
                unit: GridUnit::Star,
            };
            let shares = &mut tree.media_columns(grid).shares;
            if let Some((_, share)) = shares.iter_mut().find(|(star, _)| *star == column) {
                *share = length.value;
            }
        }
        tree.set_column_width(column, length);
    }
}

/// Ordre et largeurs a memoriser (`SaveColumns`) : une colonne retiree faute de place garde sa largeur reglee.
pub fn layout(tree: &mut Tree, grid: ElementId) -> Vec<ColumnLayout> {
    let mut columns = tree.grid_columns(grid);
    columns.sort_by_key(|column| tree.column_display_index(*column));
    let saved = |column: ElementId| {
        let own = tree.column_width(column).filter(|length| length.unit == GridUnit::Pixel);
        let shown = tree.column_actual_width(column);
        let width = if !tree.is_column_visible(column) {
            own.map_or(100.0, |length| length.value)
        } else if shown > 0.0 {
            shown
        } else {
            100.0
        };
        ColumnLayout {
            key: key_of(tree, column),
            width: width.clamp(MIN_SAVED_WIDTH, MAX_SAVED_WIDTH),
        }
    };
    columns.into_iter().map(saved).collect()
}

#[cfg(test)]
mod tests {
    use super::star_targets;

    #[test]
    fn a_star_column_never_goes_under_its_minimum() {
        assert_eq!(star_targets(&[(1.0, 110.0), (1.5, 150.0)], 500.0), [200.0, 300.0]);
        assert_eq!(star_targets(&[(1.0, 110.0), (9.0, 150.0)], 500.0), [110.0, 390.0]);
        assert_eq!(star_targets(&[(1.0, 110.0), (1.5, 150.0)], 200.0), [110.0, 150.0]);
        assert_eq!(star_targets(&[(1.0, 110.0), (1.5, 150.0)], -20.0), [110.0, 150.0]);
    }
}
