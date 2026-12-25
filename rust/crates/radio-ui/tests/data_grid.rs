//! Ce que la grille fait de sa liste, au-dela de ce que `tests/input/grid.input` compare au client C#.

mod common;

use std::{cell::RefCell, rc::Rc, time::Duration};

use radio_ui::{
    bindable,
    input::{EventKind, Modifiers, PointerButton},
    model::{Data, ObservableList, ToValue},
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    value::{Point, Value},
};

struct Track {
    title: String,
}

bindable!(Track { title });

fn track(number: usize) -> Data {
    Data::new(Rc::new(Track {
        title: format!("Titre {number}"),
    }))
}

/// La grille de la scene `grid`, avec ses propres lignes.
struct Scene {
    tree: Tree,
    grid: ElementId,
    rows: ObservableList<Data>,
}

impl Scene {
    fn new(count: usize) -> Self {
        let ui = common::application_with("Input", "tests/input");
        let tree = common::open(&ui, "avares://Input/grid.axaml");
        let view = tree.root().unwrap();
        let grid = find(&tree, view, "Rows");
        let rows = ObservableList::new();
        rows.replace_all((0..count).map(track));
        let mut scene = Self { tree, grid, rows };
        scene.show();
        scene
    }

    fn show(&mut self) {
        let rows = self.rows.to_value();
        self.tree.set_value(self.grid, p::GRID_ITEMS_SOURCE, Source::Value(rows));
        self.tree.advance(Duration::ZERO);
    }

    fn selected(&self) -> Vec<usize> {
        let items = self.tree.selected_items(self.grid);
        let place = |item: &Value| self.rows.to_vec().iter().position(|row| Value::Data(row.clone()) == *item);
        items.iter().map(|item| place(item).unwrap()).collect()
    }

    fn click(&mut self, x: f64, y: f64) {
        let window = self.tree.root().unwrap();
        let at = Point::new(x, y);
        self.tree.pointer_moved(window, at, Modifiers::NONE);
        self.tree.pointer_pressed(window, at, PointerButton::Left, Modifiers::NONE);
        self.tree.pointer_released(window, at, PointerButton::Left, Modifiers::NONE);
        self.tree.advance(Duration::ZERO);
    }
}

fn find(tree: &Tree, from: ElementId, name: &str) -> ElementId {
    let mut pending = vec![from];
    while let Some(id) = pending.pop() {
        if tree.element(id).name.as_deref() == Some(name) {
            return id;
        }
        pending.extend(tree.element(id).logical_children.iter().copied());
    }
    panic!("{name} introuvable");
}

fn count(tree: &Tree, type_id: radio_ui::registry::TypeId) -> usize {
    let mut pending = vec![tree.root().unwrap()];
    let mut found = 0;
    while let Some(id) = pending.pop() {
        found += usize::from(tree.is_a(id, type_id));
        pending.extend(tree.element(id).visual_children.iter().copied());
    }
    found
}

#[test]
fn only_the_rows_on_screen_exist() {
    let mut scene = Scene::new(30_000);
    let built = count(&scene.tree, t::DATA_GRID_ROW);
    assert!(built <= 7, "{built} lignes pour 5 visibles");
    scene.tree.scroll_to_item(scene.grid, 20_000);
    scene.tree.advance(Duration::ZERO);
    let built = count(&scene.tree, t::DATA_GRID_ROW);
    assert!(built <= 8, "{built} lignes apres un defilement");
}

#[test]
fn the_selection_follows_a_moved_row() {
    let mut scene = Scene::new(20);
    scene.tree.select_index(scene.grid, Some(2));
    scene.rows.move_item(2, 0);
    scene.show();
    assert_eq!(scene.selected(), [0]);
    scene.rows.insert(0, track(100));
    scene.show();
    assert_eq!(scene.selected(), [1]);
}

#[test]
fn the_next_row_replaces_a_removed_selection() {
    let mut scene = Scene::new(4);
    scene.tree.select_index(scene.grid, Some(3));
    scene.rows.remove(3);
    scene.show();
    assert_eq!(scene.selected(), [2]);
    scene.rows.clear();
    scene.show();
    assert!(scene.selected().is_empty());
    assert_eq!(scene.tree.value(scene.grid, p::GRID_SELECTED_INDEX).as_int(), Some(-1));
}

/// La grille d'Avalonia cherche le membre avec ses majuscules : les colonnes de la mediatheque (`SortMemberPath="title"`) ne se trient donc pas.
#[test]
fn a_header_sorts_only_by_an_exact_member_name() {
    for (path, sorts) in [("Title", 1), ("title", 0), ("Absent", 0)] {
        let mut scene = Scene::new(5);
        let column = scene.tree.grid_columns(scene.grid)[1];
        scene
            .tree
            .set_value(column, p::COLUMN_SORT_MEMBER, Source::Value(Value::text(path)));
        let asked = Rc::new(RefCell::new(0));
        let counted = asked.clone();
        scene
            .tree
            .on(scene.grid, EventKind::Sorting, move |_, _, _| *counted.borrow_mut() += 1);
        scene.click(100.0, 26.0);
        assert_eq!(*asked.borrow(), sorts, "{path}");
    }
}
