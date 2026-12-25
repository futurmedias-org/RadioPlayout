//! Programmation a la souris et au clavier : creneaux, champs appliques, recherche d'element, categories en arbre, lignes du LOG.

use std::rc::Rc;

use radio_client_presentation::{
    programming::{LogRow, ProgrammingScreenViewModel, ProgrammingTab},
    view_models::{
        ClockEditorViewModel, ClockSlotViewModel, ItemType, LogEditorViewModel, LogEntryViewModel, MediaRowViewModel,
        SequenceEditorViewModel,
    },
};
use radio_contracts::ClockSlotKind;
use radio_ui::{model::Bindable, model::ToValue, tree::ElementId, value::Point};

use crate::harness::Post;

struct Programming {
    post: Post,
    screen: Rc<ProgrammingScreenViewModel>,
}

impl Programming {
    fn open(tab: ProgrammingTab) -> Self {
        let post = Post::demo();
        post.shell().navigate("programmation");
        let screen: Rc<ProgrammingScreenViewModel> = post.shell().screen("programmation").unwrap();
        screen.selected_tab.set(tab);
        post.tick(10);
        Self { post, screen }
    }

    fn clocks(&self) -> Rc<ClockEditorViewModel> {
        downcast(self.screen.clocks())
    }

    fn sequences(&self) -> Rc<SequenceEditorViewModel> {
        downcast(self.screen.sequences())
    }

    /// L'horloge STD : 13 creneaux, tous a l'ecran.
    fn standard_clock() -> (Self, Rc<ClockEditorViewModel>, ElementId) {
        let programming = Self::open(ProgrammingTab::Clocks);
        let clocks = programming.clocks();
        programming.post.wait("les horloges", |_| clocks.has_clocks());
        clocks.select_clock(1);
        programming.post.tick(3);
        assert_eq!(clocks.code.get(), "STD");
        let list = programming.post.window().named("SlotList");
        (programming, clocks, list)
    }

    fn grip(&self, list: ElementId, slot: &Rc<ClockSlotViewModel>) -> Point {
        let window = self.post.window();
        let grip = window.within(window.row(list, slot), "grip").unwrap();
        window.at(grip, 0.5, 0.5)
    }

    /// Haut ou bas d'une ligne.
    fn over(&self, list: ElementId, slot: &Rc<ClockSlotViewModel>, after: bool) -> Point {
        let window = self.post.window();
        window.at(window.row(list, slot), 0.5, if after { 0.9 } else { 0.1 })
    }
}

fn downcast<T: Bindable>(page: Option<radio_ui::model::Data>) -> Rc<T> {
    page.unwrap().downcast().unwrap()
}

fn position(clocks: &ClockEditorViewModel, slot: &Rc<ClockSlotViewModel>) -> usize {
    clocks.slots.to_vec().iter().position(|other| Rc::ptr_eq(other, slot)).unwrap()
}

#[test]
fn a_dragged_slot_lands_where_the_bar_shows() {
    let (programming, clocks, list) = Programming::standard_clock();
    let post = &programming.post;
    for (from, over, after, expected) in [
        (1, 5, false, 4),
        (1, 4, true, 4),
        (2, 12, true, 12),
        (9, 3, false, 3),
        (9, 2, true, 3),
        (10, 0, false, 0),
    ] {
        clocks.revert_command.execute(&radio_ui::value::Value::Null);
        post.tick(3);
        let slots = clocks.slots.to_vec();
        let (slot, target) = (&slots[from], &slots[over]);
        let to = programming.over(list, target, after);
        post.window().drag(programming.grip(list, slot), to);
        post.tick(1);
        let class = if after { "dropafter" } else { "dropbefore" };
        assert_eq!(
            post.window().drop_marks(list),
            [(over, class)],
            "un seul trait, la ou le creneau tombera"
        );
        post.window().release(to);
        post.tick(1);
        assert_eq!(position(&clocks, slot), expected, "{from} → {over}");
        assert_eq!(clocks.status.get(), format!("Créneau déplacé en position {}", expected + 1));
        assert!(clocks.is_dirty.get());
        assert!(post.window().drop_marks(list).is_empty(), "le trait disparait au lacher");
    }
}

#[test]
fn the_bar_hides_where_nothing_would_move_and_escape_cancels() {
    let (programming, clocks, list) = Programming::standard_clock();
    let post = &programming.post;
    let slots = clocks.slots.to_vec();
    let hover = |row: usize, after: bool| {
        let to = programming.over(list, &slots[row], after);
        post.window().move_mouse(to);
        post.tick(1);
        post.window().drop_marks(list)
    };
    post.window()
        .drag(programming.grip(list, &slots[5]), programming.over(list, &slots[8], false));
    assert_eq!(hover(8, false), [(8, "dropbefore")]);
    assert_eq!(hover(8, true), [(8, "dropafter")]);
    for (row, after) in [(6, false), (4, true), (5, true)] {
        assert!(hover(row, after).is_empty(), "{row} : rien ne bougerait");
    }
    assert_eq!(hover(2, false), [(2, "dropbefore")]);
    post.window().key("Escape");
    post.tick(1);
    assert!(post.window().drop_marks(list).is_empty());
    post.window().release(programming.over(list, &slots[2], false));
    post.tick(1);
    assert!(clocks.slots.to_vec() == slots, "rien ne bouge");
    assert!(!clocks.is_dirty.get());
}

#[test]
fn only_the_grip_drags_a_slot() {
    let (programming, clocks, list) = Programming::standard_clock();
    let post = &programming.post;
    let slots = clocks.slots.to_vec();
    let from = post.window().at(post.window().row(list, &slots[1]), 0.5, 0.5);
    let to = programming.over(list, &slots[6], false);
    post.window().drag(from, to);
    post.tick(1);
    assert!(post.window().drop_marks(list).is_empty());
    post.window().release(to);
    post.tick(1);
    assert!(clocks.slots.to_vec() == slots);
}

#[test]
fn the_add_menu_offers_every_kind_and_adds_the_one_chosen() {
    let (programming, clocks, _) = Programming::standard_clock();
    let post = &programming.post;
    let count = clocks.slots.len();
    post.window().click(post.window().named("AddSlotButton"));
    post.tick(2);
    let window = post.window();
    let labels = window.popup_texts();
    for kind in clocks.choices.kinds.to_vec() {
        assert!(labels.iter().any(|label| label == kind.label), "{} : {labels:?}", kind.label);
    }
    window.click_popup_text("Voice track");
    post.tick(2);
    assert_eq!(clocks.slots.len(), count + 1, "{labels:?}");
    assert_eq!(clocks.selected_slot().unwrap().kind.get(), ClockSlotKind::VoiceTrack);
}

/// Un creneau a heure dite, avec le clavier dans son champ d'heure.
fn timed_slot() -> (Programming, Rc<ClockEditorViewModel>, Rc<ClockSlotViewModel>, ElementId) {
    let (programming, clocks, _) = Programming::standard_clock();
    let slot = clocks
        .slots
        .to_vec()
        .into_iter()
        .find(|slot| slot.shows_offset() && slot.offset_ms.get() > 0)
        .expect("un créneau à heure dite");
    clocks.set_selected_slot(Some(slot.clone()));
    programming.post.tick(3);
    let window = programming.post.window();
    let field = window.named("OffsetBox");
    window.focus(field);
    window.tree.borrow_mut().select_all(field);
    (programming, clocks, slot, field)
}

#[test]
fn a_typed_time_waits_then_applies_on_enter() {
    let (programming, clocks, slot, field) = timed_slot();
    let (post, window) = (&programming.post, programming.post.window());
    let before = slot.offset_ms.get();
    window.write("7:30");
    post.tick(1);
    assert!(clocks.has_pending_input.get(), "une saisie attend");
    assert_eq!(slot.offset_ms.get(), before, "rien n'est applique a chaque frappe");
    window.key("Enter");
    post.tick(1);
    assert_eq!(slot.offset_ms.get(), 450_000);
    assert_eq!(window.text(field), "7:30");
    assert!(!clocks.has_pending_input.get());
}

#[test]
fn a_refused_time_gives_the_field_its_value_back_and_says_why() {
    let (programming, clocks, slot, field) = timed_slot();
    let (post, window) = (&programming.post, programming.post.window());
    let shown = slot.offset_text();
    window.write("abc");
    post.tick(1);
    window.focus(window.named("LabelBox"));
    post.tick(1);
    assert_eq!(window.text(field), shown);
    assert!(clocks.has_error.get());
    assert!(
        clocks.status.get().starts_with("« abc » n'est pas une heure"),
        "{}",
        clocks.status.get()
    );
}

#[test]
fn escape_drops_what_was_typed_then_goes_back_to_the_list() {
    let (programming, clocks, slot, field) = timed_slot();
    let (post, window) = (&programming.post, programming.post.window());
    let shown = slot.offset_text();
    window.write("9:99");
    post.tick(1);
    window.key("Escape");
    post.tick(1);
    assert_eq!(window.text(field), shown);
    assert!(!clocks.has_pending_input.get());
    window.key("Escape");
    post.tick(1);
    assert!(window.is_focus_within(window.named("SlotList")));
}

/// L'editeur applique une saisie en cours avant d'enregistrer (Ctrl+S depuis le champ), et le champ montre ce qui est garde.
#[test]
fn saving_applies_what_is_typed_first() {
    let (programming, clocks, slot, field) = timed_slot();
    let (post, window) = (&programming.post, programming.post.window());
    window.write("08:15");
    post.tick(1);
    window.key("Ctrl+S");
    post.tick(3);
    assert_eq!(slot.offset_ms.get(), 495_000, "{} {:?}", clocks.status.get(), window.text(field));
    assert_eq!(
        window.text(field),
        clocks.selected_slot().unwrap().offset_text(),
        "le champ montre le créneau choisi"
    );
    assert!(!clocks.has_pending_input.get());
}

#[test]
fn renaming_opens_the_properties_on_the_name() {
    let (programming, clocks, _) = Programming::standard_clock();
    clocks.rename_command.execute(&radio_ui::value::Value::Null);
    programming.post.tick(3);
    assert_eq!(programming.post.window().focused_name().as_deref(), Some("NameBox"));
}

#[test]
fn an_item_found_is_taken_with_the_keyboard() {
    let (programming, clocks, _) = Programming::standard_clock();
    let (post, window) = (&programming.post, programming.post.window());
    clocks.add_slot_command.execute(
        &clocks
            .choices
            .kinds
            .to_vec()
            .into_iter()
            .find(|kind| kind.kind == ClockSlotKind::Item)
            .unwrap()
            .to_value(),
    );
    post.tick(3);
    let slot = clocks.selected_slot().unwrap();
    slot.open_item_picker_command.execute(&radio_ui::value::Value::Null);
    post.tick(3);
    window.focus(window.named("ItemSearchBox"));
    window.write("sweeper");
    // Une recherche pas encore revenue ne prend rien.
    window.key("Enter");
    post.tick(1);
    assert!(slot.is_picking_item());
    let picker = slot.item_picker.clone();
    for _ in 0..20 {
        post.tick(1);
    }
    post.wait("les résultats", |_| picker.status.get().contains("élément"));
    post.tick(2);
    let results = picker.results.to_vec();
    assert!(results.len() > 1, "{}", picker.status.get());
    window.key("Down");
    post.tick(1);
    window.key("Down");
    post.tick(1);
    window.key("Enter");
    post.tick(3);
    assert!(!slot.is_picking_item());
    assert_eq!(slot.media_item_id.get(), Some(results[1].id()));
    let tree = window.tree.borrow();
    let focused = tree.focused().expect("le clavier ne tombe pas dans le vide");
    assert!(tree.has_class(focused, "choose"));
}

// ---------------------------------------------------------------------- sequences

/// La premiere sequence, et une categorie du volet qui se prend.
fn sequences() -> (Programming, Rc<SequenceEditorViewModel>) {
    let programming = Programming::open(ProgrammingTab::Sequences);
    let sequences = programming.sequences();
    programming
        .post
        .wait("les séquences", |_| sequences.loaded.get() && !sequences.blocks.is_empty());
    programming.post.tick(3);
    (programming, sequences)
}

fn block_list(programming: &Programming, block: usize) -> ElementId {
    let window = programming.post.window();
    let tree = window.tree.borrow();
    let blocks = tree.find_name(tree.root().unwrap(), "BlockList");
    drop(tree);
    let blocks = blocks.unwrap_or_else(|| window.named("BlockList"));
    let tree = window.tree.borrow();
    let lists: Vec<_> = radio_client_desktop::views::descendants(&tree, blocks)
        .filter(|id| tree.has_class(*id, "blockslots"))
        .collect();
    lists[block]
}

#[test]
fn a_category_of_the_panel_drops_into_a_block() {
    let (programming, sequences) = sequences();
    let (post, window) = (&programming.post, programming.post.window());
    let row = sequences
        .category_panel
        .rows
        .to_vec()
        .into_iter()
        .find(|row| row.is_pickable.get())
        .unwrap();
    let panel = window.named("CategoryPanel");
    let tree_list = {
        let tree = window.tree.borrow();
        tree.find_name(panel, "List").unwrap()
    };
    let from = window.at(window.row(tree_list, &row), 0.6, 0.5);
    let block = sequences.blocks.to_vec().remove(0);
    let before = block.slots.to_vec();
    let list = block_list(&programming, 0);
    let to = window.at(window.row(list, &before[1]), 0.5, 0.2);
    window.drag(from, to);
    post.tick(1);
    let is_visible = |name: &str| {
        let id = window.named(name);
        window.tree.borrow().is_effectively_visible(id)
    };
    assert!(is_visible("DropLine") && is_visible("DragGhost"));
    assert_eq!(
        window.text(window.named("DragGhostText")),
        format!("{} · {}", row.code(), row.name())
    );
    window.release(to);
    post.tick(3);
    let after = block.slots.to_vec();
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!(after[1].category.as_ref().unwrap().id, row.id(), "a la place du trait");
    assert!(!is_visible("DropLine") && !is_visible("DragGhost"));
    assert!(
        sequences.current_slot().is_some_and(|slot| Rc::ptr_eq(&slot, &after[1])),
        "elle devient la catégorie choisie"
    );
}

#[test]
fn a_slot_moves_to_another_block_by_its_grip_and_escape_cancels() {
    let (programming, sequences) = sequences();
    let (post, window) = (&programming.post, programming.post.window());
    let blocks = sequences.blocks.to_vec();
    let (first, second) = (blocks[0].slots.to_vec(), blocks[1].slots.to_vec());
    let grip = {
        let row = window.row(block_list(&programming, 0), &first[0]);
        window.at(window.within(row, "grip").unwrap(), 0.5, 0.5)
    };
    let to = window.at(window.row(block_list(&programming, 1), &second[0]), 0.5, 0.2);
    window.drag(grip, to);
    post.tick(1);
    window.key("Escape");
    window.release(to);
    post.tick(2);
    assert!(
        blocks[0].slots.to_vec() == first && blocks[1].slots.to_vec() == second,
        "Échap : rien ne bouge"
    );

    window.drag(grip, to);
    post.tick(1);
    window.release(to);
    post.tick(3);
    assert_eq!(blocks[0].slots.len(), first.len() - 1);
    assert_eq!(blocks[1].slots.to_vec()[0].id, first[0].id);
}

#[test]
fn a_single_category_is_chosen_over_all_the_blocks() {
    let (programming, sequences) = sequences();
    let (post, window) = (&programming.post, programming.post.window());
    let blocks = sequences.blocks.to_vec();
    for block in [0, 1] {
        let slot = blocks[block].slots.to_vec().remove(0);
        window.click(window.row(block_list(&programming, block), &slot));
        post.tick(1);
        assert!(sequences.current_slot().is_some_and(|current| Rc::ptr_eq(&current, &slot)));
        let selected = |block: usize| window.tree.borrow().selected_items(block_list(&programming, block)).len();
        assert_eq!((selected(block), selected(1 - block)), (1, 0));
    }
}

#[test]
fn the_add_window_takes_the_keyboard_and_gives_it_back_to_the_added_category() {
    let (programming, sequences) = sequences();
    let (post, window) = (&programming.post, programming.post.window());
    let block = sequences.blocks.to_vec().remove(0);
    let slot = block.slots.to_vec().remove(0);
    window.click(window.row(block_list(&programming, 0), &slot));
    post.tick(1);
    window.key("Insert");
    post.tick(3);
    assert!(sequences.add_picker.is_open.get());
    assert_eq!(window.focused_name().as_deref(), Some("SearchBox"));
    assert!(sequences.picker_has_focus.get());
    // Une recherche, puis Entrée prend le premier resultat.
    let wanted = sequences
        .add_picker
        .rows
        .to_vec()
        .into_iter()
        .find(|row| row.is_pickable.get())
        .unwrap();
    window.write(&wanted.name());
    post.tick(2);
    window.key("Enter");
    post.tick(4);
    assert!(!sequences.add_picker.is_open.get());
    assert_eq!(
        block.slots.to_vec()[1].category.as_ref().unwrap().id,
        wanted.id(),
        "apres la catégorie choisie"
    );
    assert!(!sequences.picker_has_focus.get());
    assert!(window.is_focus_within(block_list(&programming, 0)));
    // Échap efface la recherche puis ferme, et le clavier revient.
    window.key("Insert");
    post.tick(3);
    window.write("zzz");
    post.tick(1);
    window.key("Escape");
    post.tick(1);
    assert!(sequences.add_picker.is_open.get() && sequences.add_picker.search.get().is_empty());
    window.key("Escape");
    post.tick(3);
    assert!(!sequences.add_picker.is_open.get());
    assert!(window.is_focus_within(block_list(&programming, 0)));
}

// ---------------------------------------------------------------------- LOG

#[test]
fn the_selected_line_of_the_log_stays_in_sight() {
    let programming = Programming::open(ProgrammingTab::Log);
    let (post, window) = (&programming.post, programming.post.window());
    let (page, log) = (programming.screen.log_page.clone(), programming.screen.log.clone());
    post.wait("la journée", |_| !page.rows.is_empty() && log.selected_hour.get().is_some());
    post.tick(3);
    let days = window.named("DayList");
    let is_in_sight = |id: ElementId| {
        let tree = window.tree.borrow();
        let (row, list) = (tree.window_bounds(id), tree.window_bounds(days));
        row.y >= list.y - 1.0 && row.y + row.height <= list.y + list.height + 1.0
    };
    // A l'arrivee, l'heure choisie est deja en haut, son bloc deplie dessous.
    let header = |hour| {
        page.rows
            .to_vec()
            .into_iter()
            .find(|row| row.as_hour().is_some_and(|header| Rc::ptr_eq(&header.hour, hour)))
            .unwrap()
    };
    let current = log.selected_hour.get().unwrap();
    let top = window.at(window.row(days, &header(&current)), 0.0, 0.0).y - window.at(days, 0.0, 0.0).y;
    assert!(top < 10.0, "{} : {top}", current.label);
    // Une autre heure : son en-tete vient a l'ecran, et en haut si son bloc est plus grand que la liste.
    let hours = log.hours.to_vec();
    for hour in [&hours[20], &hours[3], &current] {
        log.selected_hour.set(Some(hour.clone()));
        post.tick(3);
        let rows = page.rows.to_vec();
        let start = rows
            .iter()
            .position(|row| row.as_hour().is_some_and(|header| Rc::ptr_eq(&header.hour, hour)))
            .unwrap();
        // La ligne choisie passe avant l'en-tete, qu'elle peut pousser dehors.
        let chosen = page
            .selected_row
            .get()
            .and_then(|chosen| rows.iter().position(|row| *row == chosen))
            .unwrap();
        assert!(is_in_sight(window.row(days, &rows[chosen])), "{}", hour.label);
        assert!(chosen > start + 10 || is_in_sight(window.row(days, &rows[start])), "{}", hour.label);
    }
}

#[test]
fn ctrl_and_shift_choose_several_lines_of_the_log() {
    use radio_ui::input::Modifiers;
    let programming = Programming::open(ProgrammingTab::Log);
    let (post, window) = (&programming.post, programming.post.window());
    let (page, log) = (programming.screen.log_page.clone(), programming.screen.log.clone());
    post.wait("la journée", |_| !page.rows.is_empty() && log.selected_hour.get().is_some());
    post.tick(3);
    let days = window.named("DayList");
    let rows = page.rows.to_vec();
    let start = rows
        .iter()
        .position(|row| {
            row.as_hour()
                .is_some_and(|header| Some(&header.hour) == log.selected_hour.get().as_ref())
        })
        .unwrap();
    let lines: Vec<_> = rows[start..]
        .iter()
        .filter(|row| row.as_line().is_some())
        .take(3)
        .cloned()
        .collect();
    let click = |row: usize, modifiers: Modifiers| {
        let at = window.at(window.row(days, &lines[row]), 0.4, 0.5);
        window.press_with(at, modifiers);
        window.release(at);
        post.tick(1);
    };
    click(0, Modifiers::NONE);
    click(2, Modifiers::CONTROL);
    assert_eq!(log.marked_count(), 2, "Ctrl ajoute");
    click(0, Modifiers::NONE);
    click(2, Modifiers::SHIFT);
    assert_eq!(log.marked_count(), 3, "Maj étend");
    click(1, Modifiers::NONE);
    assert!(log.marked_count() <= 1, "un clic simple revient à une ligne");
}

/// Le LOG, son volet Médiathèque ouvert, et les titres qu'on y glisse.
struct LogAndMedia {
    programming: Programming,
    log: Rc<LogEditorViewModel>,
    days: ElementId,
    list: ElementId,
}

impl LogAndMedia {
    fn open() -> Self {
        let programming = Programming::open(ProgrammingTab::Log);
        let (page, log) = (programming.screen.log_page.clone(), programming.screen.log.clone());
        programming
            .post
            .wait("la journée", |_| !page.rows.is_empty() && log.selected_hour.get().is_some());
        assert!(programming.post.window().key("Ctrl+M"));
        let media = page.media.clone().unwrap();
        programming
            .post
            .wait("le volet", |_| page.show_media_pane() && !media.items.is_empty());
        programming.post.tick(5);
        let (days, list) = (
            programming.post.window().named("DayList"),
            programming.post.window().named("MediaList"),
        );
        Self {
            programming,
            log,
            days,
            list,
        }
    }

    fn rows(&self, count: usize) -> Vec<Rc<MediaRowViewModel>> {
        let media = self.programming.screen.log_page.media.clone().unwrap();
        let rows = media
            .items
            .to_vec()
            .into_iter()
            .filter(|row| !row.is_missing() && !row.is_disabled());
        rows.take(count).collect()
    }

    /// Amene une rangee a l'ecran, loin des bords : pres d'eux, la liste defile sous un glisser.
    fn bring(&self, index: usize) {
        for index in [index + 4, index - 4] {
            self.programming.post.window().tree.borrow_mut().scroll_to_item(self.days, index);
            self.programming.post.tick(2);
        }
    }

    /// La ligne du LOG, amenee a l'ecran.
    fn line(&self, line: &Rc<LogEntryViewModel>) -> LogRow {
        let rows = self.programming.screen.log_page.rows.to_vec();
        let index = rows
            .iter()
            .position(|row| row.as_line().is_some_and(|other| other.entry.dto.id == line.dto.id))
            .unwrap();
        self.bring(index);
        rows[index].clone()
    }

    fn drag(&self, media: &Rc<MediaRowViewModel>, over: &LogRow, after: bool) -> Point {
        let window = self.programming.post.window();
        let to = window.at(window.row(self.days, over), 0.4, if after { 0.8 } else { 0.2 });
        window.drag(window.at(window.row(self.list, media), 0.4, 0.5), to);
        self.programming.post.tick(1);
        to
    }

    fn drop(&self, media: &Rc<MediaRowViewModel>, over: &LogRow, after: bool) {
        let to = self.drag(media, over, after);
        self.programming.post.window().release(to);
        self.programming.post.tick(2);
    }

    fn position(&self, id: i64) -> i32 {
        self.log
            .entries
            .to_vec()
            .iter()
            .find(|line| line.dto.id == id)
            .unwrap()
            .dto
            .position
    }
}

#[test]
fn titles_dragged_from_the_side_panel_enter_the_log_where_the_bar_shows() {
    let test = LogAndMedia::open();
    let (post, window) = (&test.programming.post, test.programming.post.window());
    let is_free = |line: &Rc<LogEntryViewModel>| line.type_ == ItemType::Music && !line.is_in_screen() && !line.has_overlay();
    let line = test.log.entries.to_vec().into_iter().filter(is_free).nth(1).unwrap();
    let media = test.rows(2);
    let row = test.line(&line);
    window
        .tree
        .borrow_mut()
        .select_items(test.list, media.iter().rev().map(ToValue::to_value).collect());
    post.tick(2);
    let count = test.log.entries.len();
    test.drop(&media[0], &row, true);
    post.wait("les deux titres", |_| test.log.entries.len() == count + 2);
    let after = test.position(line.dto.id);
    let entered: Vec<_> = test
        .log
        .entries
        .to_vec()
        .iter()
        .filter(|line| line.dto.position > after)
        .take(2)
        .map(|line| line.dto.media_item_id)
        .collect();
    assert_eq!(
        entered,
        [Some(media[0].id()), Some(media[1].id())],
        "dans l'ordre de la liste, sous la ligne visée"
    );
    assert!(
        test.log.status.get().starts_with("2 éléments ajoutés à l'heure"),
        "{}",
        test.log.status.get()
    );

    // Moitie haute : avant la ligne.
    post.tick(3);
    let row = test.line(&line);
    // Un autre titre : deux appuis au meme endroit font un double clic.
    let one = test.rows(3).remove(2);
    window.tree.borrow_mut().select_items(test.list, vec![one.to_value()]);
    post.tick(2);
    let at = test.position(line.dto.id);
    test.drop(&one, &row, false);
    post.wait("le titre", |_| test.log.entries.len() == count + 3);
    assert_eq!(test.position(line.dto.id), at + 1);
}

#[test]
fn a_title_dropped_inside_an_ad_screen_goes_to_its_edge() {
    let test = LogAndMedia::open();
    let lines = test.log.entries.to_vec();
    let first = lines.iter().position(|line| line.is_in_screen()).unwrap();
    let screen = lines[first].dto.screen_list_id;
    let inside: Vec<_> = lines
        .iter()
        .filter(|line| line.is_in_screen() && line.dto.screen_list_id == screen)
        .cloned()
        .collect();
    assert!(inside.len() >= 2);
    let row = test.line(&inside[1]);
    let (count, start) = (test.log.entries.len(), test.position(inside[0].dto.id));
    test.drop(&test.rows(1)[0], &row, false);
    test.programming.post.wait("le titre", |_| test.log.entries.len() == count + 1);
    for (rank, line) in inside.iter().enumerate() {
        assert_eq!(
            test.position(line.dto.id),
            start + 1 + rank as i32,
            "l'écran reste d'un seul tenant"
        );
    }
    assert!(test.log.status.get().contains("placé avant l'écran"), "{}", test.log.status.get());
}

#[test]
fn a_refused_drop_says_why_on_the_line_then_in_the_status_line() {
    let test = LogAndMedia::open();
    let (post, window) = (&test.programming.post, test.programming.post.window());
    let hours = test.log.hours.to_vec();
    let current = test.log.selected_hour.get().unwrap();
    let rank = hours.iter().position(|hour| Rc::ptr_eq(hour, &current)).unwrap();
    let day = test.log.day_entries.len();
    let media = test.rows(1).remove(0);
    let page = &test.programming.screen.log_page;
    for (hour, reason) in [
        (
            rank + 1,
            format!("autre heure : cliquez d'abord dans l'heure {}", hours[rank + 1].label),
        ),
        (rank - 1, format!("heure {} passée", hours[rank - 1].label)),
    ] {
        hours[hour].is_expanded.set(true);
        post.tick(5);
        // Amenee a l'ecran sans la choisir : l'heure en cours reste choisie.
        let line = hours[hour].lines().into_iter().find(|line| !line.is_in_screen()).unwrap();
        let rows = page.rows.to_vec();
        let index = rows
            .iter()
            .position(|row| row.as_line().is_some_and(|other| other.entry.dto.id == line.dto.id))
            .unwrap();
        test.bring(index);
        assert!(test.log.selected_hour.get().is_some_and(|hour| Rc::ptr_eq(&hour, &current)));
        let to = test.drag(&media, &rows[index], true);
        assert!(
            window.texts().iter().any(|text| text.contains(&reason)),
            "la raison s'écrit sur la ligne visée : {reason}"
        );
        window.release(to);
        post.tick(3);
        assert_eq!(test.log.status.get(), format!("Dépôt refusé : {reason}"));
        assert!(test.log.has_error.get());
        assert_eq!(test.log.day_entries.len(), day, "rien n'entre");
    }
}
