//! SÉQUENCES : une seule categorie choisie sur l'ensemble des blocs ; une categorie du volet, ou une case d'un bloc par sa poignee, se glisse dans un bloc a
//! la place du trait, ou sur « Ajouter un bloc ».

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use radio_client_presentation::view_models::{CategoryTreeRow, SequenceBlockViewModel, SequenceEditorViewModel, SequenceSlotViewModel};
use radio_contracts::CategoryDto;
use radio_ui::{
    input::{Event, EventKind, FocusMethod, Key, Modifiers, Phase, PointerButton},
    model::ToValue,
    registry::{PropertyId, properties as p, types as t},
    tree::{ElementId, Source, Tree},
    ui::Ui,
    value::{Brush, Color, Point, Rect, Value},
};

use crate::views::{
    bound, brush, container_of, data, descendants, is_grip, model, on_event, on_values, shell::list_row_drag::THRESHOLD, show_item,
};

pub(super) fn install(ui: &Ui) {
    ui.set_code("SequencesPage", |tree, view| {
        selection(tree, view);
        picker_focus(tree, view);
        SlotDrag::attach(tree, view);
        if let Some(scrim) = tree.find_name(view, "AddScrim") {
            tree.on(scrim, EventKind::PointerPressed, move |tree, _, event| {
                if let Some(editor) = editor_of(tree, view) {
                    editor.close_add_command.execute(&Value::Null);
                }
                event.handled = true;
            });
        }
        bound::<SequenceEditorViewModel>(tree, view, |tree, view, editor, keep| {
            on_event(tree, view, keep, &editor.slot_added, |tree, view, slot| {
                slot_added(tree, view, slot)
            });
            let picker = editor.add_picker.clone();
            on_values(
                tree,
                view,
                keep,
                move || picker.is_open.get(),
                |tree, view| {
                    // Fenetre fermee : les touches de l'ecran visent de nouveau la categorie choisie.
                    if let Some(editor) = editor_of(tree, view).filter(|editor| !editor.add_picker.is_open.get()) {
                        editor.picker_has_focus.set(false);
                    }
                },
            );
        });
    });
}

fn editor_of(tree: &Tree, view: ElementId) -> Option<Rc<SequenceEditorViewModel>> {
    model(tree, view)
}

/// Listes des blocs.
fn slot_lists(tree: &Tree, view: ElementId) -> Vec<ElementId> {
    let Some(blocks) = tree.find_name(view, "BlockList") else {
        return Vec::new();
    };
    let is_list = |id: &ElementId| tree.is_a(*id, t::LIST_BOX) && tree.has_class(*id, "blockslots");
    descendants(tree, blocks).filter(is_list).collect()
}

fn slot_list(tree: &Tree, view: ElementId, block: &Rc<SequenceBlockViewModel>) -> Option<ElementId> {
    let is_of_block = |list: &ElementId| model::<SequenceBlockViewModel>(tree, *list).is_some_and(|other| Rc::ptr_eq(&other, block));
    slot_lists(tree, view).into_iter().find(is_of_block)
}

fn selection(tree: &mut Tree, view: ElementId) {
    let Some(blocks) = tree.find_name(view, "BlockList") else { return };
    let is_syncing = Cell::new(false);
    tree.on(blocks, EventKind::SelectionChanged, move |tree, _, event| {
        let list = event.source;
        let selected = tree.selected_items(list).first().and_then(data::<SequenceSlotViewModel>);
        let Some(slot) = selected.filter(|_| !is_syncing.get() && tree.has_class(list, "blockslots")) else {
            return;
        };
        // Les autres blocs perdent leur choix.
        is_syncing.set(true);
        for other in slot_lists(tree, view).into_iter().filter(|other| *other != list) {
            tree.select_index(other, None);
        }
        is_syncing.set(false);
        if let Some(editor) = editor_of(tree, view) {
            editor.set_current_slot(Some(slot));
        }
    });
    // De retour dans un bloc, sa categorie choisie redevient la cible du clavier.
    tree.on(blocks, EventKind::GotFocus, move |tree, _, event| {
        let list = tree
            .closest(event.source, t::LIST_BOX)
            .filter(|list| tree.has_class(*list, "blockslots"));
        let slot = list.and_then(|list| data::<SequenceSlotViewModel>(&tree.value(list, p::SELECTED_ITEM)));
        if let Some((editor, slot)) = editor_of(tree, view).zip(slot) {
            editor.set_current_slot(Some(slot));
        }
    });
}

/// Le volet et la fenetre d'ajout ont leurs propres touches tant que le clavier y est.
fn picker_focus(tree: &mut Tree, view: ElementId) {
    let zones: Vec<ElementId> = ["CategoryPanelHost", "AddOverlay"]
        .iter()
        .filter_map(|name| tree.find_name(view, name))
        .collect();
    for zone in zones.clone() {
        tree.on(zone, EventKind::GotFocus, move |tree, _, _| {
            if let Some(editor) = editor_of(tree, view) {
                editor.picker_has_focus.set(true);
            }
        });
        let zones = zones.clone();
        tree.on(zone, EventKind::LostFocus, move |tree, _, _| {
            if let Some(editor) = editor_of(tree, view) {
                editor.picker_has_focus.set(zones.iter().any(|zone| tree.is_focus_within(*zone)));
            }
        });
    }
}

/// La categorie ajoutee devient la categorie choisie ; le clavier va sur elle, sauf depuis le volet, ou l'on enchaine les ajouts.
fn slot_added(tree: &mut Tree, view: ElementId, slot: Rc<SequenceSlotViewModel>) {
    tree.post(move |tree| {
        let Some(list) = slot.block().and_then(|block| slot_list(tree, view, &block)) else {
            return;
        };
        let item = slot.to_value();
        tree.select_items(list, vec![item.clone()]);
        show_item(tree, list, &item);
        if let Some(editor) = editor_of(tree, view) {
            editor.set_current_slot(Some(slot));
        }
        let is_in_panel = tree
            .find_name(view, "CategoryPanelHost")
            .is_some_and(|panel| tree.is_focus_within(panel));
        if let Some(container) = container_of(tree, list, &item).filter(|_| !is_in_panel) {
            tree.focus(container, FocusMethod::Tab, Modifiers::NONE);
        }
    });
}

#[derive(Clone)]
enum Dragged {
    Category(CategoryDto),
    Slot(Rc<SequenceSlotViewModel>),
}

/// Place visee : la carte d'un bloc et le rang ou la categorie tomberait, ou « Ajouter un bloc ».
#[derive(Clone)]
struct Target {
    host: ElementId,
    block: Option<Rc<SequenceBlockViewModel>>,
    index: usize,
}

#[derive(Default)]
struct State {
    item: Option<Dragged>,
    press: Point,
    is_dragging: bool,
    container: Option<ElementId>,
    target: Option<Target>,
}

struct SlotDrag {
    view: ElementId,
    state: RefCell<State>,
}

impl SlotDrag {
    fn attach(tree: &mut Tree, view: ElementId) {
        let drag = Rc::new(Self {
            view,
            state: RefCell::default(),
        });
        type Step = fn(&SlotDrag, &mut Tree, &mut Event);
        let steps: [(EventKind, bool, Step); 4] = [
            (EventKind::PointerPressed, true, Self::pressed),
            (EventKind::PointerMoved, true, Self::moved),
            (EventKind::PointerReleased, true, Self::released),
            (EventKind::KeyDown, false, Self::key_down),
        ];
        for (kind, even_handled, step) in steps {
            let drag = drag.clone();
            tree.add_handler(view, kind, Phase::Tunnel, even_handled, move |tree, _, event| {
                step(&drag, tree, event)
            });
        }
        tree.on(view, EventKind::PointerCaptureLost, move |tree, _, _| {
            if drag.state.borrow().is_dragging {
                drag.reset(tree);
            }
        });
    }

    fn pressed(&self, tree: &mut Tree, event: &mut Event) {
        self.reset(tree);
        let is_editable = editor_of(tree, self.view).is_some_and(|editor| editor.is_editable());
        if !is_editable || !event.is_down(PointerButton::Left) || !event.modifiers.is_empty() {
            return;
        }
        if tree.closest(event.source, t::BUTTON).is_some() {
            return;
        }
        let Some(container) = tree.closest(event.source, t::LIST_BOX_ITEM) else {
            return;
        };
        let is_in_panel = tree
            .find_name(self.view, "CategoryPanel")
            .is_some_and(|panel| tree.contains(panel, container));
        let category = model::<CategoryTreeRow>(tree, container).filter(|row| is_in_panel && row.is_pickable.get());
        let slot = model::<SequenceSlotViewModel>(tree, container).filter(|_| is_grip(tree, event.source));
        let item = match (category, slot) {
            (Some(row), _) => Dragged::Category(row.category().clone()),
            (None, Some(slot)) => Dragged::Slot(slot),
            (None, None) => return,
        };
        self.state.replace(State {
            item: Some(item),
            press: event.position,
            container: Some(container),
            ..State::default()
        });
    }

    fn moved(&self, tree: &mut Tree, event: &mut Event) {
        let (item, press, is_dragging, container) = {
            let state = self.state.borrow();
            let Some(item) = state.item.clone() else { return };
            (item, state.press, state.is_dragging, state.container)
        };
        if !event.is_down(PointerButton::Left) {
            self.reset(tree);
            return;
        }
        let at = event.position;
        if !is_dragging {
            if (at.x - press.x).abs() < THRESHOLD && (at.y - press.y).abs() < THRESHOLD {
                return;
            }
            self.state.borrow_mut().is_dragging = true;
            tree.capture(Some(self.view));
            if let Some(container) = container.filter(|container| tree.get(*container).is_some()) {
                tree.set_class(container, "dragsource", true);
            }
            self.show_ghost(tree, &item);
        }
        event.handled = true;
        let origin = tree.window_bounds(self.view);
        self.put(
            tree,
            "DragGhost",
            &[
                (p::CANVAS_LEFT, Value::Double(at.x - origin.x + 14.0)),
                (p::CANVAS_TOP, Value::Double(at.y - origin.y + 10.0)),
            ],
        );
        let target = self.target_at(tree, at);
        self.show_target(tree, target);
    }

    fn released(&self, tree: &mut Tree, event: &mut Event) {
        let (item, is_dragging) = {
            let state = self.state.borrow();
            let Some(item) = state.item.clone() else { return };
            (item, state.is_dragging)
        };
        let target = if is_dragging { self.target_at(tree, event.position) } else { None };
        self.reset(tree);
        if is_dragging {
            event.handled = true;
            tree.capture(None);
        }
        let Some((target, editor)) = target.zip(editor_of(tree, self.view)) else {
            return;
        };
        let placed = match (item, target.block) {
            (Dragged::Category(category), None) => editor.add_block_with(&category),
            (Dragged::Category(category), Some(block)) => editor.insert_category(&block, target.index, &category),
            (Dragged::Slot(slot), None) => {
                editor.add_block_command.execute(&Value::Null);
                let last = editor.blocks.with(|blocks| blocks.last().cloned());
                last.and_then(|block| editor.move_slot_to(&slot, &block, 0))
            }
            (Dragged::Slot(slot), Some(block)) => editor.move_slot_to(&slot, &block, target.index),
        };
        if let Some(placed) = placed {
            slot_added(tree, self.view, placed);
        }
    }

    fn key_down(&self, tree: &mut Tree, event: &mut Event) {
        if event.key == Key::Escape && self.state.borrow().is_dragging {
            self.reset(tree);
            event.handled = true;
        }
    }

    /// Dans la moitie haute d'une case : avant elle ; dans sa moitie basse : apres. Sous la derniere : en fin de bloc.
    fn target_at(&self, tree: &Tree, at: Point) -> Option<Target> {
        editor_of(tree, self.view)?;
        let blocks = tree.find_name(self.view, "BlockList")?;
        let holds =
            |bounds: Rect| at.x >= bounds.x && at.x < bounds.x + bounds.width && at.y >= bounds.y && at.y < bounds.y + bounds.height;
        let is_card = |id: &ElementId| tree.is_a(*id, t::BORDER) && tree.has_class(*id, "block") && holds(tree.window_bounds(*id));
        let card = descendants(tree, blocks)
            .filter(is_card)
            .find_map(|card| Some((card, model::<SequenceBlockViewModel>(tree, card)?)));
        if let Some((host, block)) = card {
            let list = slot_list(tree, self.view, &block);
            let count = block.slots.len();
            let is_above = |index: &usize| {
                let container = list.and_then(|list| tree.container_at(list, *index));
                container
                    .map(|container| tree.window_bounds(container))
                    .is_some_and(|slot| at.y < slot.y + slot.height / 2.0)
            };
            let index = (0..count).find(is_above).unwrap_or(count);
            return Some(Target {
                host,
                block: Some(block),
                index,
            });
        }
        let button = tree.find_name(self.view, "AddBlockButton")?;
        (tree.is_effectively_visible(button) && holds(tree.window_bounds(button))).then_some(Target {
            host: button,
            block: None,
            index: 0,
        })
    }

    fn show_target(&self, tree: &mut Tree, target: Option<Target>) {
        let old = std::mem::replace(&mut self.state.borrow_mut().target, target.clone());
        let host = target.as_ref().map(|target| target.host);
        if let Some(old) = old.map(|old| old.host).filter(|old| Some(*old) != host && tree.get(*old).is_some()) {
            tree.set_class(old, "droptarget", false);
        }
        if let Some(host) = host {
            tree.set_class(host, "droptarget", true);
        }
        let place = target.as_ref().and_then(|target| Some((target, self.line_top(tree, target)?)));
        let Some((target, top)) = place else {
            self.put(tree, "DropLine", &[(p::IS_VISIBLE, Value::Bool(false))]);
            return;
        };
        let (origin, card) = (tree.window_bounds(self.view), tree.window_bounds(target.host));
        self.put(
            tree,
            "DropLine",
            &[
                (p::CANVAS_LEFT, Value::Double(card.x - origin.x + 10.0)),
                (p::CANVAS_TOP, Value::Double(top - origin.y - 1.0)),
                (p::WIDTH, Value::Double((card.width - 20.0).max(0.0))),
                (p::IS_VISIBLE, Value::Bool(true)),
            ],
        );
    }

    /// Hauteur du trait dans la fenetre : entre deux cases, au-dessus de la premiere, sous la derniere, ou en tete d'un bloc vide.
    fn line_top(&self, tree: &Tree, target: &Target) -> Option<f64> {
        let block = target.block.as_ref()?;
        let list = slot_list(tree, self.view, block)?;
        let slot = |index: usize| Some(tree.window_bounds(tree.container_at(list, index)?));
        let next = slot(target.index)
            .filter(|_| target.index < block.slots.len())
            .map(|next| next.y - 2.0);
        let last = || slot(block.slots.len().checked_sub(1)?).map(|last| last.y + last.height);
        next.or_else(last).or_else(|| Some(tree.window_bounds(list).y + 2.0))
    }

    fn show_ghost(&self, tree: &mut Tree, item: &Dragged) {
        let (text, color) = match item {
            Dragged::Category(category) => (format!("{} · {}", category.code, category.name), category.color.clone()),
            Dragged::Slot(slot) => (format!("{} · {}", slot.label, slot.name), slot.color().map(str::to_owned)),
        };
        let dot = match color.as_deref().and_then(|color| Color::parse(color).ok()) {
            Some(color) => Value::Brush(Brush::new(color)),
            None => brush(tree, self.view, "Brush.Type.Bed", 0xFF80_8080),
        };
        self.put(tree, "DragGhostText", &[(p::TEXT, Value::text(&text))]);
        self.put(tree, "DragGhostDot", &[(p::BACKGROUND, dot)]);
        self.put(tree, "DragGhost", &[(p::IS_VISIBLE, Value::Bool(true))]);
    }

    fn put(&self, tree: &mut Tree, name: &str, values: &[(PropertyId, Value)]) {
        let Some(id) = tree.find_name(self.view, name) else { return };
        for (property, value) in values {
            tree.set_value(id, *property, Source::Value(value.clone()));
        }
    }

    fn reset(&self, tree: &mut Tree) {
        let state = self.state.take();
        if !state.is_dragging {
            return;
        }
        let marks = [
            (state.target.map(|target| target.host), "droptarget"),
            (state.container, "dragsource"),
        ];
        for (id, class) in marks {
            if let Some(id) = id.filter(|id| tree.get(*id).is_some()) {
                tree.set_class(id, class, false);
            }
        }
        for name in ["DropLine", "DragGhost"] {
            self.put(tree, name, &[(p::IS_VISIBLE, Value::Bool(false))]);
        }
    }
}
