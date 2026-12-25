//! L'ecran : la grille (tri, etat des lignes, colonnes gardees), l'arbre au clavier, le focus, et les glisser de lignes, de dossiers et de fichiers.

use std::{cell::RefCell, rc::Rc};

use radio_client_presentation::{
    abstractions::{Keep, start},
    library::MediaLibraryScreenViewModel,
    services::media_browser_settings::MediaColumnLayout,
    view_models::{MediaNodeViewModel, MediaRowViewModel, PlaylistItemViewModel},
};
use radio_contracts::DateTime;
use radio_ui::{
    input::{DragData, DragEffects, Event, EventKind, FocusMethod, Key, Modifiers, Phase, PointerButton},
    media_columns::{self, ColumnLayout},
    model::ToValue,
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    ui::Ui,
    value::{Point, Value},
};

use crate::views::{
    MEDIA_ROWS, MOVE_ROWS, bound, container_of, data, descendant, descendants, focus_field, line, model, on_event, on_values,
    shell::list_row_drag::THRESHOLD, show_item,
};

/// Un dossier glisse dans l'arbre : son numero.
const FOLDER: &str = "application/x-radio-media-folder";
/// Bords de l'arbre qui le font defiler pendant un glisser, et de combien a chaque survol.
const SCROLL_EDGE: f64 = 28.0;
const SCROLL_STEP: f64 = 14.0;

type Row = Rc<MediaRowViewModel>;
type Node = Rc<MediaNodeViewModel>;

/// Appui en cours, dans la grille ou dans l'arbre.
#[derive(Default)]
struct Press {
    row: Option<Row>,
    /// Ligne d'une selection multiple : si rien n'est glisse, elle reste seule choisie au relachement.
    collapse: Option<Row>,
    folder: Option<Node>,
    at: Point,
}

struct Library {
    view: ElementId,
    grid: ElementId,
    nodes: ElementId,
    pane: Option<ElementId>,
    titles: Vec<(ElementId, Rc<str>)>,
    press: RefCell<Press>,
    /// Lignes du glisser en cours : le survol les redemande plusieurs fois par seconde.
    dragged: RefCell<Option<(Rc<str>, Vec<Row>)>>,
    columns: Rc<SavedColumns>,
}

/// Colonnes telles que l'operateur les laisse : gardees quand l'ecran se ferme.
#[derive(Default)]
struct SavedColumns {
    screen: RefCell<Option<Rc<MediaLibraryScreenViewModel>>>,
    shown: RefCell<Vec<ColumnLayout>>,
}

impl SavedColumns {
    fn save(&self) {
        let Some(screen) = self.screen.borrow().clone() else { return };
        let shown = self.shown.borrow();
        if !shown.is_empty() {
            let column = |column: &ColumnLayout| MediaColumnLayout {
                key: column.key.clone(),
                width: column.width,
            };
            screen.save_columns(shown.iter().map(column).collect());
        }
    }
}

impl Drop for SavedColumns {
    fn drop(&mut self) {
        self.save();
    }
}

pub(super) fn install(ui: &Ui) {
    ui.set_code("MediaLibraryScreenView", |tree, view| {
        if let Some(library) = Library::new(tree, view) {
            library.attach(tree);
        }
    });
    // Un clic sur « En suivant » ou « En fin » : la selection part comme avec Entrée ou Maj+Entrée.
    ui.set_handler("MediaLibraryScreenView.OnZonePressed", |tree, id, _| {
        let Some(screen) = model::<MediaLibraryScreenViewModel>(tree, id) else {
            return;
        };
        let zone = tree.value(id, p::TAG);
        let rows = screen.browser.selected_rows();
        screen.drop_on_zone(&rows, zone.as_text() == Some("end"));
    });
    ui.set_handler("MediaLibraryScreenView.OnSheetScrimPressed", |tree, id, _| {
        if let Some(screen) = model::<MediaLibraryScreenViewModel>(tree, id) {
            screen.close_sheet_command.execute(&Value::Null);
        }
    });
    ui.set_handler("MediaLibraryScreenView.OnMoveScrimPressed", |tree, id, _| {
        let picker = model::<MediaLibraryScreenViewModel>(tree, id).and_then(|screen| screen.move_picker.get());
        if let Some(picker) = picker {
            picker.cancel_command.execute(&Value::Null);
        }
    });
}

impl Library {
    fn new(tree: &mut Tree, view: ElementId) -> Option<Rc<Self>> {
        let (grid, nodes) = (tree.find_name(view, "Grid")?, tree.find_name(view, "Tree")?);
        let columns = tree.grid_columns(grid);
        let titles = columns.into_iter().filter_map(|column| {
            let title = tree.value(column, p::COLUMN_HEADER);
            Some((column, Rc::from(title.as_text()?)))
        });
        Some(Rc::new(Self {
            view,
            grid,
            nodes,
            pane: tree.find_name(view, "PlaylistPane"),
            titles: titles.collect(),
            press: RefCell::default(),
            dragged: RefCell::default(),
            columns: Rc::default(),
        }))
    }

    fn screen(&self, tree: &Tree) -> Option<Rc<MediaLibraryScreenViewModel>> {
        model(tree, self.view)
    }

    fn attach(self: &Rc<Self>, tree: &mut Tree) {
        type Step = fn(&Rc<Library>, &mut Tree, &mut Event);
        let (grid, nodes, view) = (self.grid, self.nodes, self.view);
        let steps: [(ElementId, EventKind, Phase, bool, Step); 15] = [
            (grid, EventKind::Sorting, Phase::Bubble, false, Self::sorting),
            (grid, EventKind::LoadingRow, Phase::Bubble, false, |_, tree, event| {
                mark_row(tree, event)
            }),
            (grid, EventKind::SelectionChanged, Phase::Bubble, false, Self::selection_changed),
            (grid, EventKind::DoubleTapped, Phase::Bubble, false, Self::row_double_tapped),
            (grid, EventKind::PointerPressed, Phase::Tunnel, true, Self::row_pressed),
            (grid, EventKind::PointerMoved, Phase::Tunnel, true, Self::row_moved),
            (grid, EventKind::PointerReleased, Phase::Tunnel, true, Self::row_released),
            (grid, EventKind::KeyDown, Phase::Tunnel, false, Self::grid_key),
            (nodes, EventKind::KeyDown, Phase::Tunnel, false, Self::tree_key),
            (nodes, EventKind::PointerPressed, Phase::Tunnel, true, Self::folder_pressed),
            (nodes, EventKind::PointerMoved, Phase::Tunnel, true, Self::folder_moved),
            (nodes, EventKind::DoubleTapped, Phase::Bubble, false, Self::node_double_tapped),
            (view, EventKind::DragOver, Phase::Bubble, false, Self::drag_over),
            (view, EventKind::DragLeave, Phase::Bubble, false, Self::drag_left),
            (view, EventKind::Drop, Phase::Bubble, false, Self::dropped),
        ];
        for (id, kind, phase, even_handled, step) in steps {
            let library = self.clone();
            tree.add_handler(id, kind, phase, even_handled, move |tree, _, event| step(&library, tree, event));
        }
        let library = self.clone();
        tree.add_handler(nodes, EventKind::PointerReleased, Phase::Tunnel, true, move |_, _, _| {
            library.press.borrow_mut().folder = None;
        });
        self.follow_focus(tree);
        // Un clic sur l'en-tete trie : la grille ne le croit pas possible, faute de trouver ces cles de tri sur les lignes.
        for column in tree.grid_columns(grid) {
            let sorts = tree.value(column, p::COLUMN_TAG).as_text().is_some_and(is_sort_key);
            if sorts {
                tree.set_value(column, p::COLUMN_CAN_SORT, Source::Value(Value::Bool(true)));
            }
        }
        let columns = self.columns.clone();
        tree.on_layout(grid, move |tree, grid| {
            if columns.screen.borrow().is_some() && tree.bounds(grid).width > 0.0 {
                columns.shown.replace(media_columns::layout(tree, grid));
            }
        });
        let columns = self.columns.clone();
        tree.on(grid, EventKind::ColumnReordered, move |tree, grid, _| {
            columns.shown.replace(media_columns::layout(tree, grid));
            columns.save();
        });
        let library = self.clone();
        bound::<MediaLibraryScreenViewModel>(tree, view, move |tree, view, screen, keep| {
            library.connect(tree, view, screen, keep)
        });
    }

    /// Le clavier dans l'arbre ou dans son filtre change ce que font certaines touches de l'ecran.
    fn follow_focus(&self, tree: &mut Tree) {
        type Mark = fn(&MediaLibraryScreenViewModel, bool);
        let filter = tree.find_name(self.view, "TreeFilterBox");
        let zones: [(Option<ElementId>, Mark); 2] = [
            (Some(self.nodes), |screen, is_inside| screen.focus_in_tree.set(is_inside)),
            (filter, |screen, is_inside| screen.focus_in_tree_filter.set(is_inside)),
        ];
        for (zone, mark) in zones {
            let Some(zone) = zone else { continue };
            for (kind, is_inside) in [(EventKind::GotFocus, true), (EventKind::LostFocus, false)] {
                tree.on(zone, kind, move |tree, zone, _| {
                    if let Some(screen) = model::<MediaLibraryScreenViewModel>(tree, zone) {
                        mark(&screen, is_inside);
                    }
                });
            }
        }
    }

    fn connect(self: &Rc<Self>, tree: &mut Tree, view: ElementId, screen: &Rc<MediaLibraryScreenViewModel>, keep: &Keep) {
        let of = |library: &Rc<Self>, run: fn(&Self, &mut Tree)| {
            let library = library.clone();
            move |tree: &mut Tree, _: ElementId, (): ()| run(&library, tree)
        };
        on_event(tree, view, keep, &screen.focus_search_requested, |tree, view, ()| {
            focus_field(tree, view, "SearchBox")
        });
        on_event(tree, view, keep, &screen.focus_results_requested, of(self, Self::focus_results));
        on_event(tree, view, keep, &screen.focus_tree_requested, of(self, Self::focus_tree));
        on_event(tree, view, keep, &screen.focus_move_picker_requested, |tree, view, ()| {
            focus_move_picker(tree, view)
        });
        for (event, field) in [
            (&screen.focus_folder_name_requested, "FolderNameBox"),
            (&screen.focus_category_code_requested, "CategoryCodeBox"),
        ] {
            on_event(tree, view, keep, event, move |tree, view, ()| {
                crate::views::focus_later(tree, view, field, FocusMethod::Unspecified)
            });
        }
        let library = self.clone();
        on_event(tree, view, keep, &screen.browser.reveal_requested, move |tree, _, row: Row| {
            show_item(tree, library.grid, &row.to_value());
        });

        // « Déplacer vers… » ou un nom refermes : le clavier revient ou il etait, pour enchainer sur la ligne suivante.
        let (library, shown) = (self.clone(), Rc::downgrade(screen));
        let is_open = move || shown.upgrade().map(|screen| screen.move_picker.get().is_some());
        on_values(tree, view, keep, is_open, move |tree, _| {
            let is_idle =
                |screen: &Rc<MediaLibraryScreenViewModel>| screen.move_picker.get().is_none() && !screen.is_folder_prompt_open.get();
            if library.screen(tree).is_some_and(|screen| is_idle(&screen)) {
                library.focus_results(tree);
            }
        });
        let (library, shown) = (self.clone(), Rc::downgrade(screen));
        let is_open = move || shown.upgrade().map(|screen| screen.is_folder_prompt_open.get());
        on_values(tree, view, keep, is_open, move |tree, view| {
            let Some(screen) = library.screen(tree).filter(|screen| !screen.is_folder_prompt_open.get()) else {
                return;
            };
            if screen.is_move_picker_open() {
                focus_move_picker(tree, view);
            } else {
                library.focus_results(tree);
            }
        });
        // « Nouvelle catégorie » refermee : le clavier va a l'arbre, sur la categorie creee ou celle qui etait choisie.
        let (library, shown) = (self.clone(), Rc::downgrade(screen));
        let is_open = move || shown.upgrade().map(|screen| screen.is_category_prompt_open.get());
        on_values(tree, view, keep, is_open, move |tree, _| {
            if library.screen(tree).is_some_and(|screen| !screen.is_category_prompt_open.get()) {
                library.focus_tree(tree);
            }
        });

        let settings = screen.settings.get();
        let columns = settings.columns().iter().map(|column| ColumnLayout {
            key: column.key.clone(),
            width: column.width,
        });
        media_columns::let_grow(tree, self.grid);
        media_columns::apply_layout(tree, self.grid, &columns.collect::<Vec<_>>());
        self.columns.screen.replace(Some(screen.clone()));

        let (library, shown) = (self.clone(), Rc::downgrade(screen));
        let sort = move || {
            shown
                .upgrade()
                .map(|screen| (screen.browser.sort_key.get(), screen.browser.sort_descending.get()))
        };
        on_values(tree, view, keep, sort, move |tree, _| library.show_sort(tree));
        self.show_sort(tree);
        screen.ensure_loaded();
        // Le clavier sert tout de suite : sur la ligne deja choisie, sinon a la recherche.
        let library = self.clone();
        tree.post(move |tree| library.arrived(tree));
    }

    fn arrived(&self, tree: &mut Tree) {
        let Some(screen) = self.screen(tree) else { return };
        if screen.is_sheet_open() || !tree.is_effectively_visible(self.view) {
            return;
        }
        let rows = screen.browser.selected_rows();
        if rows.len() > 1 {
            tree.select_items(self.grid, rows.iter().map(ToValue::to_value).collect());
        }
        if screen.browser.selected_item.get().is_some() {
            self.focus_results(tree);
        } else {
            focus_field(tree, self.view, "SearchBox");
        }
    }

    fn focus_results(&self, tree: &mut Tree) {
        let Some(screen) = self.screen(tree) else { return };
        let mut selected = tree.value(self.grid, p::GRID_SELECTED_ITEM);
        if selected.is_null() && !screen.browser.items.is_empty() {
            tree.select_index(self.grid, Some(0));
            selected = tree.value(self.grid, p::GRID_SELECTED_ITEM);
        }
        show_item(tree, self.grid, &selected);
        tree.focus(self.grid, FocusMethod::Tab, Modifiers::NONE);
    }

    fn focus_tree(&self, tree: &mut Tree) {
        let node = tree.value(self.nodes, p::SELECTED_ITEM);
        show_item(tree, self.nodes, &node);
        let line = container_of(tree, self.nodes, &node).unwrap_or(self.nodes);
        tree.focus(line, FocusMethod::Tab, Modifiers::NONE);
    }

    // ---- grille

    /// Le tri est celui du ViewModel, ou du serveur quand tout n'est pas charge : la grille ne trie jamais.
    fn sorting(self: &Rc<Self>, tree: &mut Tree, event: &mut Event) {
        event.handled = true;
        let key = event.data.as_element().map(|column| tree.value(column, p::COLUMN_TAG));
        let Some((screen, key)) = self.screen(tree).zip(key) else { return };
        if key.as_text().is_some_and(is_sort_key) {
            screen.browser.sort_command.execute(&key);
        }
    }

    /// Fleche de l'en-tete de la colonne triee.
    fn show_sort(&self, tree: &mut Tree) {
        let Some(screen) = self.screen(tree) else { return };
        let (key, arrow) = (
            screen.browser.sort_key.get(),
            if screen.browser.sort_descending.get() { "  ▼" } else { "  ▲" },
        );
        for (column, title) in &self.titles {
            let tag = tree.value(*column, p::COLUMN_TAG);
            let is_sorted = tag.as_text().is_some_and(|tag| tag.eq_ignore_ascii_case(&key));
            let title = if is_sorted { format!("{title}{arrow}") } else { title.to_string() };
            tree.set_value(*column, p::COLUMN_HEADER, Source::Value(Value::text(&title)));
        }
    }

    fn selection_changed(self: &Rc<Self>, tree: &mut Tree, _: &mut Event) {
        if let Some(screen) = self.screen(tree) {
            let rows: Vec<Row> = tree.selected_items(self.grid).iter().filter_map(data).collect();
            screen.browser.set_selected_rows(&rows);
        }
    }

    /// La fiche de la ligne, comme F2 : rien ne part a l'antenne ni au casque.
    fn row_double_tapped(self: &Rc<Self>, tree: &mut Tree, event: &mut Event) {
        let Some((screen, row)) = self.screen(tree).zip(row_at(tree, event.source)) else {
            return;
        };
        self.forget_press();
        screen.browser.open_row_detail_command.execute(&row.to_value());
        event.handled = true;
    }

    fn forget_press(&self) {
        let mut press = self.press.borrow_mut();
        (press.row, press.collapse) = (None, None);
    }

    fn row_pressed(self: &Rc<Self>, tree: &mut Tree, event: &mut Event) {
        let row = row_at(tree, event.source);
        let selected = tree.selected_items(self.grid);
        let is_selected = row.as_ref().is_some_and(|row| selected.contains(&row.to_value()));
        if let Some(row) = row.as_ref().filter(|_| event.is_down(PointerButton::Right) && !is_selected) {
            // Clic droit : la ligne sous la souris devient la selection avant le menu.
            tree.select_items(self.grid, vec![row.to_value()]);
            return;
        }
        if !event.is_down(PointerButton::Left) {
            return;
        }
        // Le second appui d'un double clic ouvre la fiche : il ne commence pas un glisser.
        if event.clicks > 1 {
            self.forget_press();
            return;
        }
        {
            let mut press = self.press.borrow_mut();
            press.row.clone_from(&row);
            press.at = event.position;
        }
        // Dans une selection multiple, la grille ne garderait que cette ligne : la reduction attend le relachement, et un glisser emporte tout.
        if is_selected && event.modifiers == Modifiers::NONE && selected.len() > 1 {
            self.press.borrow_mut().collapse = row;
            tree.focus(self.grid, FocusMethod::Pointer, Modifiers::NONE);
            event.handled = true;
        }
    }

    fn row_released(self: &Rc<Self>, tree: &mut Tree, _: &mut Event) {
        let collapse = {
            let mut press = self.press.borrow_mut();
            press.row = None;
            press.collapse.take()
        };
        if let Some(row) = collapse {
            tree.select_items(self.grid, vec![row.to_value()]);
        }
    }

    fn row_moved(self: &Rc<Self>, tree: &mut Tree, event: &mut Event) {
        let (Some(screen), Some(row)) = (self.screen(tree), self.press.borrow().row.clone()) else {
            return;
        };
        if !event.is_down(PointerButton::Left) || !self.is_far(event) {
            return;
        }
        self.forget_press();
        let rows = screen.drag_rows(&row);
        // Un fichier manquant se range mais ne se programme pas ; une fiche hors diffusion, ni l'un ni l'autre.
        let ids = |keep: &dyn Fn(&Row) -> bool| {
            let ids: Vec<String> = rows.iter().filter(|row| keep(row)).map(|row| row.id().to_string()).collect();
            Some(ids.join(",")).filter(|ids| !ids.is_empty())
        };
        let playable = ids(&|row| !row.is_missing() && !row.is_disabled());
        let movable = ids(&|row| screen.browser.can_move() && !row.is_disabled());
        if playable.is_none() && movable.is_none() {
            return;
        }
        let formats = [(MEDIA_ROWS, playable), (MOVE_ROWS, movable)];
        let data = formats.into_iter().filter_map(|(format, ids)| Some((format, ids?)));
        let data = data.fold(DragData::new(), |data, (format, ids)| data.with(format, Value::text(&ids)));
        screen.is_dragging_rows.set(true);
        tree.set_class(self.view, "dragging", true);
        let library = self.clone();
        tree.start_drag(data, DragEffects::COPY | DragEffects::MOVE, move |tree, _| {
            screen.is_dragging_rows.set(false);
            if tree.get(library.view).is_some() {
                tree.set_class(library.view, "dragging", false);
                library.clear_marks(tree);
            }
        });
    }

    fn is_far(&self, event: &Event) -> bool {
        let from = self.press.borrow().at;
        (event.position.x - from.x).abs() >= THRESHOLD || (event.position.y - from.y).abs() >= THRESHOLD
    }

    /// ↑ sur la premiere ligne : retour a la recherche.
    fn grid_key(self: &Rc<Self>, tree: &mut Tree, event: &mut Event) {
        let is_first = || {
            tree.value(self.grid, p::GRID_SELECTED_INDEX)
                .as_int()
                .is_none_or(|index| index <= 0)
                && tree.selected_items(self.grid).len() <= 1
        };
        if event.key == Key::Up && event.modifiers == Modifiers::NONE && is_first() {
            focus_field(tree, self.view, "SearchBox");
            event.handled = true;
        }
    }

    // ---- arbre

    fn tree_key(self: &Rc<Self>, tree: &mut Tree, event: &mut Event) {
        let Some(screen) = self.screen(tree).filter(|_| event.modifiers == Modifiers::NONE) else {
            return;
        };
        match event.key {
            Key::Right => {
                if !screen.browser.tree_right() {
                    self.focus_results(tree);
                }
            }
            Key::Left => _ = screen.browser.tree_left(),
            _ => return,
        }
        event.handled = true;
    }

    fn folder_pressed(self: &Rc<Self>, tree: &mut Tree, event: &mut Event) {
        self.press.borrow_mut().folder = None;
        let can_move = |screen: Rc<MediaLibraryScreenViewModel>| screen.browser.can_move_folders();
        // Le chevron est un bouton.
        if !event.is_down(PointerButton::Left)
            || event.clicks > 1
            || !self.screen(tree).is_some_and(can_move)
            || is_in_button(tree, event.source, self.nodes)
        {
            return;
        }
        if let Some(node) = line::<MediaNodeViewModel>(tree, event.source).filter(|node| node.is_folder()) {
            let mut press = self.press.borrow_mut();
            press.folder = Some(node);
            press.at = event.position;
        }
    }

    fn folder_moved(self: &Rc<Self>, tree: &mut Tree, event: &mut Event) {
        let (Some(screen), Some(folder)) = (self.screen(tree), self.press.borrow().folder.clone()) else {
            return;
        };
        if !event.is_down(PointerButton::Left) || !self.is_far(event) {
            return;
        }
        self.press.borrow_mut().folder = None;
        let Some(id) = folder.dto().folder_id else { return };
        screen.is_dragging_folder.set(true);
        let library = self.clone();
        let data = DragData::new().with(FOLDER, Value::Int(i64::from(id)));
        tree.start_drag(data, DragEffects::MOVE, move |tree, _| {
            screen.is_dragging_folder.set(false);
            if tree.get(library.view).is_some() {
                library.clear_marks(tree);
            }
        });
    }

    fn node_double_tapped(self: &Rc<Self>, tree: &mut Tree, event: &mut Event) {
        let Some(screen) = self.screen(tree).filter(|_| !is_in_button(tree, event.source, self.nodes)) else {
            return;
        };
        if let Some(node) = line::<MediaNodeViewModel>(tree, event.source).filter(|node| node.is_expandable.get()) {
            screen.browser.set_expanded(&node, !node.is_expanded.get());
            event.handled = true;
        }
    }

    // ---- depot : lignes sur l'arbre ou la playlist, dossier sur l'arbre, fichiers du systeme

    fn rows_of(&self, screen: &MediaLibraryScreenViewModel, drag: &DragData) -> Vec<Row> {
        let Some(ids) = drag.get(MOVE_ROWS).or_else(|| drag.get(MEDIA_ROWS)).and_then(Value::as_text) else {
            return Vec::new();
        };
        if let Some((_, rows)) = self.dragged.borrow().as_ref().filter(|(known, _)| **known == *ids) {
            return rows.clone();
        }
        let wanted: Vec<i64> = ids.split(',').filter_map(|id| id.parse().ok()).collect();
        let rows: Vec<Row> = screen
            .browser
            .items
            .to_vec()
            .into_iter()
            .filter(|row| wanted.contains(&row.id()))
            .collect();
        self.dragged.replace(Some((ids.into(), rows.clone())));
        rows
    }

    /// Ligne de l'arbre sous la souris, si elle est dans l'arbre.
    fn node_line(&self, tree: &Tree, event: &Event) -> Option<ElementId> {
        let line = tree.closest(event.source, t::LIST_BOX_ITEM)?;
        tree.contains(self.nodes, line).then_some(line)
    }

    fn drag_over(self: &Rc<Self>, tree: &mut Tree, event: &mut Event) {
        let Some((screen, drag)) = self.screen(tree).zip(event.drag.clone()) else {
            return;
        };
        self.clear_marks(tree);
        event.handled = true;
        let line = self.node_line(tree, event);
        let node = line.and_then(|line| model::<MediaNodeViewModel>(tree, line));
        if let Some(folder) = folder_of(&drag) {
            if line.is_some() {
                self.scroll_near_edges(tree, event);
            }
            let can_drop = screen.preview_folder_drop(folder, node.as_ref());
            event.effects = if can_drop { DragEffects::MOVE } else { DragEffects::NONE };
            mark(tree, line.filter(|_| can_drop), "dropover");
        } else if drag.contains(MEDIA_ROWS) || drag.contains(MOVE_ROWS) {
            if tree.contains(self.nodes, event.source) {
                // Ranger : le survol d'un dossier replie le deplie, et la phrase dit ce que le depot ferait.
                self.scroll_near_edges(tree, event);
                let also = adds(event.modifiers);
                let can_drop = screen.preview_drop_on_node(&self.rows_of(&screen, &drag), node.as_ref(), DateTime::utc_now(), also);
                event.effects = match can_drop {
                    false => DragEffects::NONE,
                    true if also && screen.browser.can_also_add() => DragEffects::COPY,
                    true => DragEffects::MOVE,
                };
                mark(tree, line.filter(|_| can_drop), "dropover");
            } else {
                let is_on_pane = self.is_on_pane(tree, event);
                event.effects = if is_on_pane { DragEffects::COPY } else { DragEffects::NONE };
                if is_on_pane {
                    mark_target(tree, event.source);
                }
                screen.drop_hint.set(screen.default_drop_hint());
            }
        } else if !drag.files().is_empty() {
            screen.is_dragging_files.set(true);
            event.effects = if screen.browser.can_upload() {
                DragEffects::COPY
            } else {
                DragEffects::NONE
            };
            mark(tree, line.filter(|_| node.is_some()), "dropover");
        }
    }

    fn drag_left(self: &Rc<Self>, tree: &mut Tree, event: &mut Event) {
        self.clear_marks(tree);
        if let Some(screen) = self.screen(tree).filter(|_| !tree.contains(self.view, event.source)) {
            screen.is_dragging_files.set(false);
        }
    }

    fn dropped(self: &Rc<Self>, tree: &mut Tree, event: &mut Event) {
        let Some((screen, drag)) = self.screen(tree).zip(event.drag.clone()) else {
            return;
        };
        self.clear_marks(tree);
        event.handled = true;
        screen.is_dragging_files.set(false);
        let node = self.node_line(tree, event).and_then(|line| model::<MediaNodeViewModel>(tree, line));
        if let Some(folder) = folder_of(&drag) {
            if let Some(node) = node {
                start(async move { _ = screen.drop_folder_on_node(folder, &node).await });
            }
        } else if drag.contains(MEDIA_ROWS) || drag.contains(MOVE_ROWS) {
            let rows = self.rows_of(&screen, &drag);
            self.dragged.take();
            if tree.contains(self.nodes, event.source) {
                let also = adds(event.modifiers);
                if let Some(node) = node {
                    start(async move { _ = screen.drop_on_node(&rows, &node, also).await });
                }
            } else if let Some(zone) = zone_at(tree, event.source) {
                let zone = tree.value(zone, p::TAG);
                screen.drop_on_zone(&rows, zone.as_text() == Some("end"));
            } else if self.is_on_pane(tree, event) {
                let before = line::<PlaylistItemViewModel>(tree, event.source);
                start(async move { _ = screen.drop_at(&rows, before.as_ref()).await });
            }
        } else if !drag.files().is_empty() {
            let files = drag.files().to_vec();
            start(async move { _ = screen.drop_files(files, node.as_deref()).await });
        }
    }

    fn is_on_pane(&self, tree: &Tree, event: &Event) -> bool {
        self.pane.is_some_and(|pane| tree.contains(pane, event.source))
    }

    /// La plupart des dossiers d'une longue liste sont hors de l'ecran.
    fn scroll_near_edges(&self, tree: &mut Tree, event: &Event) {
        let Some(viewer) = descendant(tree, self.nodes, t::SCROLL_VIEWER) else {
            return;
        };
        let y = event.position_in(tree, self.nodes).y;
        let step = if y < SCROLL_EDGE {
            -SCROLL_STEP
        } else if y > tree.bounds(self.nodes).height - SCROLL_EDGE {
            SCROLL_STEP
        } else {
            return;
        };
        let (extent, viewport) = tree.scroll_sizes(viewer);
        let mut offset = tree.scroll_offset(viewer);
        offset.y = (offset.y + step).min(extent.height - viewport.height).max(0.0);
        tree.set_scroll_offset(viewer, offset);
    }

    fn clear_marks(&self, tree: &mut Tree) {
        let marked: Vec<ElementId> = [Some(self.nodes), self.pane]
            .into_iter()
            .flatten()
            .flat_map(|zone| descendants(tree, zone))
            .filter(|id| tree.has_class(*id, "dropover") || tree.has_class(*id, "dropbefore"))
            .collect();
        for id in marked {
            tree.set_class(id, "dropover", false);
            tree.set_class(id, "dropbefore", false);
        }
    }
}

/// Classes d'etat d'une ligne qui montre un titre.
fn mark_row(tree: &mut Tree, event: &Event) {
    let Some(line) = event.data.as_element() else { return };
    let row = model::<MediaRowViewModel>(tree, line);
    let is = |test: fn(&MediaRowViewModel) -> bool| row.as_deref().is_some_and(test);
    tree.set_class(line, "missing", is(MediaRowViewModel::is_missing));
    tree.set_class(line, "disabled", is(MediaRowViewModel::is_disabled));
    tree.set_class(line, "unanalyzed", is(|row| !row.is_analyzed()));
}

fn row_at(tree: &Tree, id: ElementId) -> Option<Row> {
    model(tree, tree.closest(id, t::DATA_GRID_ROW)?)
}

fn is_in_button(tree: &Tree, id: ElementId, within: ElementId) -> bool {
    tree.closest(id, t::BUTTON).is_some_and(|button| tree.contains(within, button))
}

fn folder_of(drag: &DragData) -> Option<i32> {
    i32::try_from(drag.get(FOLDER)?.as_int()?).ok()
}

/// Ctrl, ou Option sur un Mac : la categorie s'ajoute a celles du titre au lieu de remplacer.
fn adds(modifiers: Modifiers) -> bool {
    modifiers.intersects(Modifiers::CONTROL | Modifiers::ALT)
}

/// « En suivant » ou « En fin ».
fn zone_at(tree: &Tree, id: ElementId) -> Option<ElementId> {
    let border = tree.closest(id, t::BORDER)?;
    let tag = tree.value(border, p::TAG);
    matches!(tag.as_text(), Some("next" | "end")).then_some(border)
}

fn mark(tree: &mut Tree, id: Option<ElementId>, class: &str) {
    if let Some(id) = id {
        tree.set_class(id, class, true);
    }
}

fn mark_target(tree: &mut Tree, under: ElementId) {
    if let Some(zone) = zone_at(tree, under) {
        tree.set_class(zone, "dropover", true);
    } else if let Some(line) = tree.closest(under, t::LIST_BOX_ITEM) {
        let row = descendant(tree, line, t::GRID);
        mark(tree, row, "dropbefore");
    }
}

/// Le clavier va au filtre de « Déplacer vers… », tout son texte choisi.
fn focus_move_picker(tree: &mut Tree, view: ElementId) {
    tree.post(move |tree| {
        if let Some(picker) = tree.find_name(view, "MovePickerView") {
            focus_field(tree, picker, "FilterBox");
        }
    });
}

/// L'etat d'une ligne ne se trie pas.
fn is_sort_key(key: &str) -> bool {
    !key.is_empty() && key != "state"
}
