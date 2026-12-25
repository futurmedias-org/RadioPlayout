//! Médiathèque a la souris et au clavier : double clic, glisser, selection, « Déplacer vers », tri par l'en-tete.

use std::rc::Rc;

use radio_client_presentation::{
    library::MediaLibraryScreenViewModel,
    view_models::{MediaNodeViewModel, MediaRowViewModel},
};
use radio_ui::{
    model::{ToValue, watch},
    registry::properties as p,
    tree::{ElementId, Tree},
    value::Point,
};

use crate::harness::{HeadlessWindow, Post};

struct Library {
    post: Post,
    screen: Rc<MediaLibraryScreenViewModel>,
}

impl Library {
    fn open() -> Self {
        let post = Post::demo();
        post.shell().navigate("mediatheque");
        let screen: Rc<MediaLibraryScreenViewModel> = post.shell().screen("mediatheque").unwrap();
        post.wait("la médiathèque", |_| !screen.browser.items.is_empty());
        post.wait("les catégories", |_| {
            screen
                .browser
                .visible_nodes
                .to_vec()
                .iter()
                .any(|node| node.display_label() == "Gold")
        });
        post.tick(8);
        Self { post, screen }
    }

    fn window(&self) -> Rc<HeadlessWindow> {
        self.post.window()
    }

    fn grid(&self) -> ElementId {
        self.window().named("Grid")
    }

    fn rows(&self) -> Vec<Rc<MediaRowViewModel>> {
        let rows = self.screen.browser.items.to_vec();
        rows.into_iter().filter(|row| !row.is_missing() && !row.is_disabled()).collect()
    }

    fn at(&self, row: &Rc<MediaRowViewModel>) -> Point {
        let window = self.window();
        window.at(window.row(self.grid(), row), 0.4, 0.5)
    }

    fn select(&self, rows: &[Rc<MediaRowViewModel>]) {
        let (window, grid) = (self.window(), self.grid());
        window
            .tree
            .borrow_mut()
            .select_items(grid, rows.iter().map(ToValue::to_value).collect());
        self.post.tick(2);
        assert_eq!(self.screen.browser.selected_rows().len(), rows.len());
    }

    fn node(&self, label: &str) -> Rc<MediaNodeViewModel> {
        let nodes = self.screen.browser.visible_nodes.to_vec();
        nodes
            .into_iter()
            .find(|node| node.display_label() == label)
            .unwrap_or_else(|| panic!("{label}"))
    }

    fn open_node(&self, label: &str) {
        self.screen.browser.selected_node.set(Some(self.node(label)));
        self.post.tick(5);
        self.post.wait("la catégorie", |_| !self.screen.browser.is_busy.get());
        self.post.tick(3);
    }

    /// Compte les glisser partis.
    fn drags(&self) -> (Rc<std::cell::Cell<u32>>, radio_ui::model::Watch) {
        let count: Rc<std::cell::Cell<u32>> = Rc::default();
        let (screen, seen) = (self.screen.clone(), count.clone());
        let watch = watch(
            move || screen.is_dragging_rows.get(),
            move |is_dragging| seen.set(seen.get() + u32::from(*is_dragging)),
        );
        (count, watch)
    }
}

#[test]
fn a_double_click_opens_the_sheet_of_that_line_and_never_drags() {
    let library = Library::open();
    let (post, window) = (&library.post, library.window());
    let (drags, _watch) = library.drags();
    let rows = library.rows();
    library.screen.browser.selected_item.set(Some(rows[1].clone()));
    post.tick(1);
    let playlist = post.main().playlist.len();
    let at = library.at(&rows[0]);
    window.press(at);
    window.release(at);
    window.press(at);
    let moved = Point::new(at.x, at.y + 14.0);
    window.move_mouse(moved);
    post.tick(3);
    window.release(moved);
    post.tick(5);
    assert_eq!(library.screen.sheet.get().expect("la fiche").media_item_id, rows[0].id());
    assert_eq!(post.main().playlist.len(), playlist, "un double clic n'insère rien");
    assert_eq!(drags.get(), 0);
}

#[test]
fn enter_inserts_and_f2_opens_the_sheet() {
    let library = Library::open();
    let (post, window) = (&library.post, library.window());
    let row = library.rows().remove(0);
    library.screen.browser.selected_item.set(Some(row.clone()));
    window.focus(library.grid());
    post.tick(2);
    let playlist = post.main().playlist.len();
    window.key("Enter");
    post.wait("l'insertion", |post| post.main().playlist.len() == playlist + 1);
    assert!(library.screen.sheet.get().is_none());
    window.key("F2");
    post.tick(5);
    assert_eq!(library.screen.sheet.get().expect("la fiche").media_item_id, row.id());
}

#[test]
fn pressing_a_line_of_a_selection_keeps_it_until_the_release() {
    let library = Library::open();
    let (post, window) = (&library.post, library.window());
    let rows = library.rows()[..3].to_vec();
    let selected = || library.screen.browser.selected_rows().len();
    library.select(&rows);
    let at = library.at(&rows[1]);
    window.press(at);
    post.tick(2);
    assert_eq!(selected(), 3, "le glisser part avec toute la sélection");
    window.release(at);
    post.tick(2);
    assert_eq!(selected(), 1, "un simple clic revient à la ligne");

    library.select(&rows);
    let (drags, _watch) = library.drags();
    let at = Point::new(at.x + 60.0, at.y);
    window.press(at);
    window.move_mouse(Point::new(at.x, at.y + 12.0));
    post.tick(3);
    assert_eq!((drags.get(), selected()), (1, 3));
    window.release(Point::new(at.x, at.y + 12.0));
    post.tick(2);
    assert_eq!(selected(), 3, "après un glisser, la sélection reste");
}

#[test]
fn lines_dropped_on_a_category_move_there_and_ctrl_z_puts_them_back() {
    let library = Library::open();
    let (post, window) = (&library.post, library.window());
    library.open_node("Gold");
    let rows = library.rows()[..2].to_vec();
    library.select(&rows);
    let to = window.at(window.showing(&library.node("Nouveautés")), 0.5, 0.5);
    window.drag(library.at(&rows[0]), to);
    post.tick(2);
    window.move_mouse(to);
    post.tick(1);
    window.release(to);
    let gone = || {
        rows.iter()
            .all(|row| !library.screen.browser.items.to_vec().iter().any(|item| item.id() == row.id()))
    };
    post.wait("le déplacement", |_| gone());
    post.tick(3);
    let notice = library.screen.browser.move_notice.get();
    assert!(notice.contains("2 éléments déplacés vers « Nouveautés »"), "{notice}");
    window.focus(library.grid());
    window.key("Ctrl+Z");
    post.wait("l'annulation", |_| {
        rows.iter()
            .all(|row| library.screen.browser.items.to_vec().iter().any(|item| item.id() == row.id()))
    });
    assert!(library.screen.browser.move_notice.get().is_empty());
}

#[test]
fn f6_filters_at_the_keyboard_and_moves_on_enter() {
    let library = Library::open();
    let (post, window) = (&library.post, library.window());
    library.open_node("Gold");
    let row = library.rows().remove(0);
    library.screen.browser.selected_item.set(Some(row.clone()));
    window.focus(library.grid());
    post.tick(2);
    window.key("F6");
    post.tick(5);
    let picker = library.screen.move_picker.get().expect("F6 ouvre le choix");
    assert_eq!(window.focused_name().as_deref(), Some("FilterBox"));
    window.write("nouveau");
    post.tick(3);
    assert!(picker.selected.get().is_some(), "le filtre prépare la première destination");
    window.key("Enter");
    post.wait("le déplacement", |_| library.screen.move_picker.get().is_none());
    post.tick(5);
    assert!(window.is_focus_within(library.grid()), "le clavier revient à la liste");
    window.key("F6");
    post.tick(5);
    assert!(library.screen.move_picker.get().is_some());
    window.key("Escape");
    post.tick(2);
    assert!(library.screen.move_picker.get().is_none(), "Échap ferme sans rien déplacer");
}

#[test]
fn the_sorted_header_shows_its_arrow() {
    let library = Library::open();
    let titles = || {
        library
            .window()
            .texts()
            .into_iter()
            .filter(|text| text.contains('▲') || text.contains('▼'))
            .collect::<Vec<_>>()
    };
    library.screen.browser.sort_command.execute(&radio_ui::value::Value::text("title"));
    library.post.tick(5);
    assert_eq!(titles(), ["Titre  ▲"]);
    library.screen.browser.sort_command.execute(&radio_ui::value::Value::text("title"));
    library.post.tick(5);
    assert_eq!(titles(), ["Titre  ▼"]);
}

/// Dans le client C#, ce clic ne fait rien.
#[test]
fn a_click_on_a_header_sorts_and_a_second_one_reverses() {
    let library = Library::open();
    let (window, browser) = (library.window(), &library.screen.browser);
    let sorted = || (browser.sort_key.get(), browser.sort_descending.get());
    window.click_text("Titre");
    library.post.tick(5);
    assert_eq!(sorted(), ("title".to_owned(), false));
    window.click_text("Titre  ▲");
    library.post.tick(5);
    assert_eq!(sorted(), ("title".to_owned(), true));
    window.click_text("État");
    library.post.tick(5);
    assert_eq!(sorted(), ("title".to_owned(), true), "l'etat ne se trie pas");
}

/// Le client C# ecrase ces colonnes a 20 px quand les titres arrivent apres l'ouverture de l'ecran.
#[test]
fn the_columns_are_readable_even_when_the_titles_come_late() {
    let library = Library::open();
    let grid = library.grid();
    let window = library.window();
    let columns = radio_ui::media_columns::layout(&mut window.tree.borrow_mut(), grid);
    let width = |key: &str| columns.iter().find(|column| column.key == key).unwrap().width.round();
    assert_eq!(
        ["kind", "duration", "intro", "category", "state"].map(width),
        [74.0, 84.0, 76.0, 140.0, 124.0]
    );
    assert!(width("title") >= 110.0 && width("title") >= 150.0);
    let mut tree = window.tree.borrow_mut();
    let of_added = |tree: &Tree, column: &ElementId| tree.value(*column, p::COLUMN_TAG).as_text() == Some("added");
    let added = tree.grid_columns(grid).into_iter().find(|column| of_added(&tree, column)).unwrap();
    assert!(tree.is_column_visible(added), "aucune colonne ne part pour une place qui revient");
    assert_eq!(tree.column_actual_width(added).round(), 92.0);
}
