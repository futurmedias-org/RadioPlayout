//! HORLOGES : menu d'ajout, creneaux qui se glissent par leur poignee, champs dont la saisie s'applique a la sortie ou a Entrée, clavier du volet.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use radio_client_presentation::view_models::{
    ClockBranchViewModel, ClockEditorViewModel, ClockSlotViewModel, MediaItemPicker, MediaItemRow, clock_planner, parse_time,
};
use radio_contracts::{ClockSlotKind, clock_conditions};
use radio_ui::{
    input::{Event, EventKind, FocusMethod, Key, Modifiers, Phase},
    model::{ToValue, Watch, watch},
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    ui::Ui,
    value::{Value, enums::PlacementMode},
};

use crate::views::{
    bound, data, descendants, focus_later, focus_list, is_grip, items, line, model, on_event,
    shell::list_row_drag::{ListRowDrag, RowRules},
};

pub(super) fn install(ui: &Ui) {
    ui.set_code("ClocksPage", |tree, view| {
        add_menu(tree, view);
        if let Some(slots) = tree.find_name(view, "SlotList") {
            ListRowDrag::attach(tree, slots, Slots { view });
        }
        let Some(editor) = tree.find_name(view, "SlotEditor") else { return };
        let search: Rc<RefCell<Option<Search>>> = Rc::default();
        let running = search.clone();
        tree.add_handler(editor, EventKind::KeyDown, Phase::Tunnel, false, move |tree, _, event| {
            let is_running = |picker: &Rc<MediaItemPicker>| running.borrow().as_ref().is_some_and(|search| search.is_running(picker));
            key_down(tree, view, event, &is_running);
        });
        let pending: Rc<RefCell<Vec<Typed>>> = Rc::default();
        let kept = pending.clone();
        tree.on(editor, EventKind::LostFocus, move |tree, _, event| {
            if is_commit_box(tree, event.source) {
                apply(tree, view, event.source);
                kept.replace(refresh_pending(tree, view));
            }
        });
        // A chaque frappe, l'editeur sait qu'une saisie attend.
        let (kept, typed) = (pending.clone(), search.clone());
        tree.on(editor, EventKind::TextChanged, move |tree, _, event| {
            if is_commit_box(tree, event.source) {
                kept.replace(refresh_pending(tree, view));
            } else if let Some(picker) = item_panel(tree, event.source).and_then(|panel| item_picker(tree, panel)) {
                typed.replace(Some(Search::follow(picker)));
            }
        });
        bound::<ClockEditorViewModel>(tree, view, move |tree, view, editor, keep| {
            on_event(tree, view, keep, &editor.rename_requested, |tree, view, ()| {
                if let Some(props) = tree.find_name(view, "Props") {
                    tree.set_current(props, p::IS_EXPANDED, Value::Bool(true));
                }
                tree.post(move |tree| crate::views::focus_field(tree, view, "NameBox"));
            });
            on_event(tree, view, keep, &editor.focus_slot_editor_requested, |tree, view, ()| {
                focus_later(tree, view, "KindBox", FocusMethod::Tab);
            });
            // L'editeur applique les saisies en cours avant d'enregistrer ou de changer de creneau : il le demande sans l'arbre, d'ou les textes gardes a
            // chaque frappe. Les champs relisent leur valeur au tour suivant.
            let show = tree.asked(view, show_kept);
            let pending = pending.clone();
            editor.set_pending_input_committer(Some(Rc::new(move || {
                let mut refusal = None;
                for typed in pending.take() {
                    typed.field.write(typed.text);
                    refusal = refusal.or_else(|| typed.field.refusal());
                }
                show();
                refusal
            })));
            let editor = Rc::downgrade(editor);
            keep.add(OnDrop(move || {
                if let Some(editor) = editor.upgrade() {
                    editor.set_pending_input_committer(None);
                }
            }));
        });
    });
}

fn editor_of(tree: &Tree, view: ElementId) -> Option<Rc<ClockEditorViewModel>> {
    model(tree, view)
}

/// Fait quelque chose quand la vue lache son ViewModel.
struct OnDrop<F: Fn()>(F);

impl<F: Fn()> Drop for OnDrop<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

// ---------------------------------------------------------------------- menu « Ajouter un creneau »

/// Une entree par nature, refaite a chaque ouverture. Une nature grisee dit pourquoi dans son infobulle.
fn add_menu(tree: &mut Tree, view: ElementId) {
    let Some(button) = tree.find_name(view, "AddSlotButton") else {
        return;
    };
    let flyout = tree.create(t::MENU_FLYOUT);
    let placement = Value::Enum(PlacementMode::BottomEdgeAlignedRight as i32);
    tree.set_value(flyout, p::POPUP_PLACEMENT, Source::Value(placement));
    tree.on(flyout, EventKind::Opening, move |tree, flyout, _| fill_menu(tree, view, flyout));
    tree.set_value(button, p::BUTTON_FLYOUT, Source::Value(Value::Element(flyout)));
}

fn fill_menu(tree: &mut Tree, view: ElementId, flyout: ElementId) {
    let old = match tree.value(flyout, p::FLYOUT_ITEMS) {
        Value::List(items) => items,
        _ => Rc::default(),
    };
    let mut entries = Vec::new();
    for kind in editor_of(tree, view)
        .map(|editor| editor.choices.kinds.to_vec())
        .unwrap_or_default()
    {
        if kind.kind == ClockSlotKind::Condition {
            entries.push(tree.create(t::SEPARATOR));
        }
        let entry = tree.create(t::MENU_ITEM);
        for (property, value) in [
            (p::HEADER, Value::text(kind.label)),
            (p::IS_ENABLED, Value::Bool(kind.is_available())),
            (p::TOOL_TIP, Value::text(kind.tip())),
            (p::TOOL_TIP_SHOW_ON_DISABLED, Value::Bool(true)),
        ] {
            tree.set_value(entry, property, Source::Value(value));
        }
        tree.on(entry, EventKind::Click, move |tree, _, _| {
            if let Some(editor) = editor_of(tree, view).filter(|_| kind.is_available()) {
                editor.add_slot_command.execute(&kind.to_value());
            }
        });
        entries.push(entry);
    }
    for entry in &entries {
        tree.add_logical(flyout, *entry);
    }
    let entries: Rc<[Value]> = entries.into_iter().map(Value::Element).collect();
    tree.set_value(flyout, p::FLYOUT_ITEMS, Source::Value(Value::List(entries)));
    for entry in old.iter().filter_map(Value::as_element) {
        tree.remove(entry);
    }
}

// ---------------------------------------------------------------------- glisser un creneau

struct Slots {
    view: ElementId,
}

impl Slots {
    fn pair(item: &Value, target: &Value) -> Option<(Rc<ClockSlotViewModel>, Rc<ClockSlotViewModel>)> {
        data(item).zip(data(target))
    }
}

impl RowRules for Slots {
    fn is_grip(&self, tree: &Tree, under: ElementId) -> bool {
        is_grip(tree, under)
    }

    fn can_drag(&self, tree: &Tree, item: &Value) -> bool {
        editor_of(tree, self.view).is_some() && data::<ClockSlotViewModel>(item).is_some()
    }

    /// Le trait n'apparait que la ou le creneau bougerait.
    fn can_drop(&self, tree: &Tree, item: &Value, target: &Value, after: bool) -> bool {
        let pair = editor_of(tree, self.view).zip(Self::pair(item, target));
        pair.is_some_and(|(editor, (slot, target))| editor.drop_index_for(&slot, &target, after).is_some())
    }

    fn dropped(&self, tree: &mut Tree, item: &Value, target: &Value, after: bool) {
        if let Some((editor, (slot, target))) = editor_of(tree, self.view).zip(Self::pair(item, target)) {
            editor.move_slot_beside(&slot, &target, after);
        }
    }
}

// ---------------------------------------------------------------------- champs a saisie appliquee (classe `commit`)

/// Ce qu'edite un champ : la propriete que nomme son `Tag`.
#[derive(Clone)]
enum Field {
    From(Rc<ClockBranchViewModel>),
    To(Rc<ClockBranchViewModel>),
    Offset(Rc<ClockSlotViewModel>),
    FillUntil(Rc<ClockSlotViewModel>),
    MaxItems(Rc<ClockSlotViewModel>),
    Block(Rc<ClockSlotViewModel>),
    Duration(Rc<ClockSlotViewModel>),
}

/// Une saisie pas encore appliquee.
struct Typed {
    field: Field,
    text: String,
}

impl Field {
    fn of(tree: &Tree, field: ElementId) -> Option<Self> {
        let tag = tree.value(field, p::TAG);
        let tag = tag.as_text()?;
        if let Some(branch) = model(tree, field) {
            return match tag {
                "FromText" => Some(Self::From(branch)),
                "ToText" => Some(Self::To(branch)),
                _ => None,
            };
        }
        let slot = model(tree, field)?;
        Some(match tag {
            "OffsetText" => Self::Offset(slot),
            "FillUntilText" => Self::FillUntil(slot),
            "MaxItemsText" => Self::MaxItems(slot),
            "BlockText" => Self::Block(slot),
            "DurationText" => Self::Duration(slot),
            _ => return None,
        })
    }

    /// Ce que le champ doit montrer.
    fn shown(&self) -> String {
        match self {
            Self::From(branch) => branch.from_text(),
            Self::To(branch) => branch.to_text(),
            Self::Offset(slot) => slot.offset_text(),
            Self::FillUntil(slot) => slot.fill_until_text(),
            Self::MaxItems(slot) => slot.max_items_text(),
            Self::Block(slot) => slot.block_text(),
            Self::Duration(slot) => slot.duration_text(),
        }
    }

    fn write(&self, text: String) {
        match self {
            Self::From(branch) => branch.set_from_text(text),
            Self::To(branch) => branch.set_to_text(text),
            Self::Offset(slot) => slot.set_offset_text(text),
            Self::FillUntil(slot) => slot.set_fill_until_text(text),
            Self::MaxItems(slot) => slot.set_max_items_text(text),
            Self::Block(slot) => slot.set_block_text(text),
            Self::Duration(slot) => slot.set_duration_text(text),
        }
    }

    /// Le texte se lit comme la valeur deja en place (« 7:00 » pour 07:00) : une reformulation, pas une saisie en attente.
    fn is_same(&self, text: &str) -> bool {
        let is_blank = text.trim().is_empty();
        let number = || text.trim().parse::<i32>().ok();
        match self {
            Self::From(branch) => parse_time(text) == Some(branch.from_minute.get()),
            Self::To(branch) => {
                let minute = parse_time(text).map(|minute| if minute == 0 { clock_conditions::DAY_MINUTES } else { minute });
                minute == Some(branch.to_minute.get())
            }
            Self::Offset(slot) => clock_planner::parse_clock(text) == Some(slot.offset_ms.get()),
            Self::FillUntil(slot) if is_blank => slot.fill_until_ms.get().is_none(),
            Self::FillUntil(slot) => clock_planner::parse_clock(text).is_some_and(|ms| slot.fill_until_ms.get() == Some(ms)),
            Self::MaxItems(slot) if is_blank => slot.max_items.get().is_none(),
            Self::MaxItems(slot) => number().is_some_and(|max| slot.max_items.get() == Some(max)),
            Self::Block(slot) => number() == Some(slot.block.get()),
            Self::Duration(_) => false,
        }
    }

    /// Raison d'un refus ; un simple avertissement n'en est pas un.
    fn refusal(&self) -> Option<String> {
        let is_warning = |problem: &str| problem.contains("dépasse la cible") || problem.starts_with("Durée ramenée");
        match self {
            Self::From(branch) | Self::To(branch) => Some(branch.input_problem.get()).filter(|problem| !problem.is_empty()),
            Self::Offset(slot) | Self::FillUntil(slot) | Self::MaxItems(slot) | Self::Block(slot) | Self::Duration(slot) => {
                Some(slot.input_problem.get()).filter(|problem| !problem.is_empty() && !is_warning(problem))
            }
        }
    }
}

fn is_commit_box(tree: &Tree, id: ElementId) -> bool {
    tree.is_a(id, t::TEXT_BOX) && tree.has_class(id, "commit")
}

fn text_of(tree: &Tree, field: ElementId) -> String {
    tree.value(field, p::TEXT).as_text().unwrap_or_default().to_owned()
}

fn commit_boxes(tree: &Tree, view: ElementId) -> Vec<ElementId> {
    let Some(editor) = tree.find_name(view, "SlotEditor") else {
        return Vec::new();
    };
    descendants(tree, editor).filter(|id| is_commit_box(tree, *id)).collect()
}

/// Applique la saisie d'un champ ; il relit alors sa valeur, que le ViewModel a pu refuser ou reecrire : il montre exactement ce qui sera enregistre.
fn apply(tree: &mut Tree, view: ElementId, id: ElementId) {
    let Some(field) = Field::of(tree, id) else { return };
    let typed = text_of(tree, id);
    if typed == field.shown() {
        return;
    }
    field.write(typed);
    show_text(tree, id, &field.shown());
    if let Some((editor, refusal)) = editor_of(tree, view).zip(field.refusal()) {
        editor.report_input_refusal(&refusal);
    }
}

fn show_text(tree: &mut Tree, id: ElementId, text: &str) {
    if text_of(tree, id) != text {
        tree.set_current(id, p::TEXT, Value::text(text));
    }
}

/// Les champs relisent leur valeur.
fn show_kept(tree: &mut Tree, view: ElementId) {
    for id in commit_boxes(tree, view) {
        if let Some(field) = Field::of(tree, id) {
            show_text(tree, id, &field.shown());
        }
    }
}

fn refresh_pending(tree: &Tree, view: ElementId) -> Vec<Typed> {
    let typed = commit_boxes(tree, view).into_iter().filter_map(|id| {
        let (field, text) = (Field::of(tree, id)?, text_of(tree, id));
        (text != field.shown() && !field.is_same(&text)).then_some(Typed { field, text })
    });
    let typed: Vec<Typed> = typed.collect();
    if let Some(editor) = editor_of(tree, view) {
        editor.has_pending_input.set(!typed.is_empty());
    }
    typed
}

// ---------------------------------------------------------------------- clavier du volet

fn key_down(tree: &mut Tree, view: ElementId, event: &mut Event, is_running: &dyn Fn(&Rc<MediaItemPicker>) -> bool) {
    // L'arbre des categories garde ses touches.
    let is_in_tree = |id: ElementId| tree.registry().type_info(tree.element(id).type_id).name.as_ref() == "CategoryTreePicker";
    if is_in_tree(event.source) || tree.visual_ancestors(event.source).any(is_in_tree) || !event.modifiers.is_empty() {
        return;
    }
    let field = tree.closest(event.source, t::TEXT_BOX).filter(|field| is_commit_box(tree, *field));
    if let Some(field) = field.filter(|_| event.key == Key::Enter) {
        apply(tree, view, field);
        refresh_pending(tree, view);
        tree.select_all(field);
        event.handled = true;
        return;
    }
    if picker_key(tree, event, is_running) {
        event.handled = true;
        return;
    }
    let slot = editor_of(tree, view).and_then(|editor| editor.selected_slot());
    let Some(slot) = slot.filter(|_| event.key == Key::Escape) else {
        return;
    };
    event.handled = true;
    // Échap abandonne d'abord la saisie d'un champ, puis referme la recherche d'element, puis revient a la liste.
    let kept = field.and_then(|field| Some((field, Field::of(tree, field)?.shown())));
    if let Some((field, kept)) = kept.filter(|(field, kept)| text_of(tree, *field) != *kept) {
        show_text(tree, field, &kept);
        tree.select_all(field);
        refresh_pending(tree, view);
        return;
    }
    let open: Vec<_> = slot
        .branches
        .to_vec()
        .into_iter()
        .filter(|branch| branch.picker.is_open.get())
        .collect();
    if slot.is_picking_item() {
        slot.close_item_picker_command.execute(&Value::Null);
    } else if open.is_empty() {
        focus_list(tree, view, "SlotList");
    } else {
        for branch in open {
            branch.picker.close();
        }
    }
}

/// Zone de recherche d'un element qui contient un controle.
fn item_panel(tree: &Tree, id: ElementId) -> Option<ElementId> {
    let is_panel = |id: &ElementId| tree.is_a(*id, t::STACK_PANEL) && tree.has_class(*id, "itempicker");
    std::iter::once(id).chain(tree.visual_ancestors(id)).find(is_panel)
}

fn item_picker(tree: &Tree, panel: ElementId) -> Option<Rc<MediaItemPicker>> {
    let of_slot = model::<ClockSlotViewModel>(tree, panel).map(|slot| slot.item_picker.clone());
    of_slot.or_else(|| Some(model::<ClockBranchViewModel>(tree, panel)?.picker.clone()))
}

/// La recherche d'un texte tape, finie quand son etat dit autre chose que « recherche… ».
struct Search {
    picker: Rc<MediaItemPicker>,
    is_done: Rc<Cell<bool>>,
    _status: Watch,
}

impl Search {
    fn follow(picker: Rc<MediaItemPicker>) -> Self {
        let (is_done, status) = (Rc::new(Cell::new(false)), picker.clone());
        let done = is_done.clone();
        Self {
            _status: watch(
                move || status.status.get(),
                move |status| {
                    if status != "recherche…" {
                        done.set(true);
                    }
                },
            ),
            picker,
            is_done,
        }
    }

    fn is_running(&self, picker: &Rc<MediaItemPicker>) -> bool {
        Rc::ptr_eq(&self.picker, picker) && picker.is_open.get() && !self.is_done.get()
    }
}

/// Recherche d'un element en ligne : la fleche descend sur le premier resultat, Entrée prend le resultat actif, a defaut le premier.
fn picker_key(tree: &mut Tree, event: &Event, is_running: &dyn Fn(&Rc<MediaItemPicker>) -> bool) -> bool {
    if !matches!(event.key, Key::Enter | Key::Down) {
        return false;
    }
    let Some(panel) = item_panel(tree, event.source) else {
        return false;
    };
    let is_list = |id: &ElementId| tree.is_a(*id, t::LIST_BOX) && tree.has_class(*id, "itemresults");
    let Some(list) = descendants(tree, panel).find(is_list) else {
        return false;
    };
    let is_in_list = tree.closest(event.source, t::LIST_BOX) == Some(list);
    let results = items(tree, list);
    if event.key == Key::Down {
        if is_in_list || results.is_empty() {
            return false;
        }
        let selected = tree.value(list, p::SELECTED_ITEM);
        let index = results.iter().position(|item| *item == selected).unwrap_or(0);
        tree.select_index(list, Some(index));
        tree.scroll_to_item(list, index);
        let target = tree.container_at(list, index).unwrap_or(list);
        tree.focus(target, FocusMethod::Directional, Modifiers::NONE);
        return true;
    }
    let Some(picker) = item_picker(tree, panel) else { return false };
    // La recherche tapee n'est pas revenue : ses resultats sont ceux d'avant.
    if !is_in_list && is_running(&picker) {
        return true;
    }
    let focused = line::<MediaItemRow>(tree, event.source).filter(|_| is_in_list);
    let item = focused
        .or_else(|| data(&tree.value(list, p::SELECTED_ITEM)))
        .or_else(|| results.first().and_then(data::<MediaItemRow>));
    let Some(item) = item else { return false };
    let area = tree.element(panel).visual_parent;
    let is_choose = |id: &ElementId| tree.is_a(*id, t::BUTTON) && tree.has_class(*id, "choose");
    let choose = area.and_then(|area| descendants(tree, area).find(is_choose));
    picker.pick_command.execute(&item.to_value());
    // La recherche se referme : le clavier revient au bouton « Choisir… ».
    if let Some(choose) = choose {
        tree.post(move |tree| _ = tree.focus(choose, FocusMethod::Tab, Modifiers::NONE));
    }
    true
}
