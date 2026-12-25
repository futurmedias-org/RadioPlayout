//! Onglet HORLOGES du poste : touches, noms, glisser, choix d'un element ou d'une categorie, aller-retour vers un autre ecran.

use std::{cell::RefCell, rc::Rc};

use radio_client_core::log_store::LogStore as _;
use radio_client_presentation::{
    programming::ProgrammingTab,
    view_models::{
        CategoryTreePickerViewModel, ClockEditorViewModel, ClockSlotViewModel, MediaItemPicker, MediaItemRow, clock_planner, item_title,
    },
};
use radio_contracts::{ClockSlotDto, ClockSlotKind, LogListDto, MusicTemplateDto, sync_domains};

use crate::{
    harness::{wait, wait_until},
    rig::Rig,
    support::{cat, find, run, run_with, template_slot},
};

type Slot = Rc<ClockSlotViewModel>;

fn snapshot(clocks: &ClockEditorViewModel) -> Vec<ClockSlotDto> {
    let slots = clocks.slots.to_vec();
    slots.iter().enumerate().map(|(index, slot)| slot.to_dto(index)).collect()
}

fn starts(clocks: &ClockEditorViewModel) -> Vec<String> {
    clocks.slots.with(|slots| slots.iter().map(|slot| slot.start_text()).collect())
}

fn at(clocks: &ClockEditorViewModel, slot: &Slot) -> usize {
    clocks.slots.index_of(slot).unwrap()
}

/// Premier titre tire sur une categorie.
fn drawn(clocks: &ClockEditorViewModel) -> Slot {
    find(&clocks.slots, |slot| {
        slot.kind.get() == ClockSlotKind::Pick && slot.category.with(Option::is_some)
    })
}

#[test]
fn clock_slots_are_added_duplicated_moved_and_removed_with_the_keyboard() {
    let rig = Rig::open(ProgrammingTab::Clocks);
    let clocks = &rig.clocks;
    rig.open_clock(2);
    assert_eq!(clocks.code.get(), "MATIN");
    let count = clocks.slots.len();
    clocks.set_selected_slot(clocks.slots.get(1));
    rig.press("Insert");
    assert_eq!(clocks.slots.len(), count + 1, "Inser ajoute un titre tire apres le creneau choisi");
    let added = clocks.selected_slot().unwrap();
    assert_eq!((added.kind.get(), at(clocks, &added)), (ClockSlotKind::Pick, 2));
    added.set_kind_choice(Some(Rc::new(clock_planner::info(ClockSlotKind::Item))));
    assert_eq!(added.kind.get(), ClockSlotKind::Item);
    rig.press("Ctrl+D");
    assert_eq!(clocks.slots.len(), count + 2, "Ctrl+D duplique");
    let copy = clocks.selected_slot().unwrap();
    let place = at(clocks, &copy);
    rig.press("Ctrl+Up");
    assert_eq!(at(clocks, &copy), place - 1);
    rig.press("Delete");
    assert_eq!(clocks.slots.len(), count + 1);
    assert!(clocks.is_dirty.get());
    assert_eq!(rig.prog.unsaved_text(), "Non enregistré : l'horloge MATIN");
    assert!(!clocks.segments().is_empty());
    run(&clocks.revert_command);
    assert_eq!(clocks.slots.len(), count);
}

#[test]
fn clock_names_are_written_in_full_and_the_slot_count_is_one_vocabulary() {
    let rig = Rig::open(ProgrammingTab::Clocks);
    let clocks = &rig.clocks;
    rig.open_clock(1);
    assert!(
        clocks.clocks.to_vec().iter().any(|clock| clock.name().chars().count() > 24),
        "des noms longs"
    );
    let (count, markers) = (
        clocks.slots.len(),
        clocks.slots.with(|slots| slots.iter().filter(|s| s.is_marker()).count()),
    );
    assert!(markers > 0);
    let plural = if markers > 1 { "s" } else { "" };
    assert_eq!(
        clocks.slot_count_text.get(),
        format!("{count} créneaux dont {markers} repère{plural}")
    );
    clocks.set_selected_slot(clocks.slots.get(0));
    assert_eq!(clocks.selected_slot_header(), format!("Créneau 1 sur {count}"));
    let std = find(&clocks.clocks, |clock| clock.code() == "STD");
    assert!(std.summary.starts_with(&format!("{count} créneaux")), "{}", std.summary);
}

#[test]
fn clock_slot_is_dragged_by_its_grip_to_a_new_place() {
    a_dragged_slot_lands(0, 3, false, 2);
}

/// Position finale exacte, en descendant et en montant, trait au-dessus (`after` faux) ou en dessous de la ligne visee.
#[test]
fn a_dragged_slot_lands_exactly_where_the_insertion_bar_shows() {
    a_dragged_slot_lands(1, 5, false, 4);
    a_dragged_slot_lands(1, 4, true, 4);
    a_dragged_slot_lands(2, 12, true, 12);
    a_dragged_slot_lands(9, 3, false, 3);
    a_dragged_slot_lands(9, 2, true, 3);
    a_dragged_slot_lands(10, 0, false, 0);
}

fn a_dragged_slot_lands(from: usize, over: usize, after: bool, expected: usize) {
    let rig = Rig::open(ProgrammingTab::Clocks);
    let clocks = &rig.clocks;
    rig.open_clock(1);
    let (slot, target) = (rig.slot(from), rig.slot(over));
    let others = || -> Vec<Slot> { clocks.slots.to_vec().into_iter().filter(|other| *other != slot).collect() };
    let before = others();
    clocks.move_slot_beside(&slot, &target, after);
    assert_eq!(at(clocks, &slot), expected, "{from} → {over}");
    let beside = if after { expected - 1 } else { expected + 1 };
    assert!(rig.slot(beside) == target && others() == before);
    assert!(clocks.selected_slot() == Some(slot.clone()));
    assert!(clocks.is_dirty.get());
    assert_eq!(clocks.status.get(), format!("Créneau déplacé en position {}", expected + 1));
    let numbers: Vec<_> = clocks.slots.to_vec().iter().map(|slot| slot.number()).collect();
    assert_eq!(numbers, (1..=clocks.slots.len()).collect::<Vec<_>>());
}

/// Aucun trait juste au-dessus ou juste sous le creneau lui-meme.
#[test]
fn the_bar_follows_the_half_row_and_hides_where_nothing_would_move() {
    let rig = Rig::open(ProgrammingTab::Clocks);
    let clocks = &rig.clocks;
    rig.open_clock(1);
    let before = clocks.slots.to_vec();
    let place = |row: usize, after| clocks.drop_index_for(&before[5], &before[row], after);
    assert_eq!((place(8, false), place(8, true)), (Some(7), Some(8)));
    assert_eq!(
        (place(6, false), place(4, true), place(5, true), place(5, false)),
        (None, None, None, None)
    );
    assert_eq!(place(2, false), Some(2));
    clocks.move_slot_beside(&before[5], &before[6], false);
    assert!(clocks.slots.to_vec() == before);
    assert!(!clocks.is_dirty.get());
}

#[test]
fn switching_clock_with_unsaved_changes_asks_in_the_window() {
    let rig = Rig::open(ProgrammingTab::Clocks);
    let clocks = &rig.clocks;
    rig.open_clock(2);
    clocks.name.set("Matinale bis");
    let other = find(&clocks.clocks, |clock| clock.id() == 3);
    clocks.selected.set(Some(other.clone()));
    assert_eq!(rig.question().question, "Abandonner les modifications de l'horloge MATIN ?");
    assert_eq!(
        clocks.code.get(),
        "MATIN",
        "en attendant la reponse, l'horloge affichee ne change pas"
    );
    rig.answer(false);
    assert_eq!((clocks.code.get().as_str(), clocks.name.get().as_str()), ("MATIN", "Matinale bis"));

    clocks.selected.set(Some(other));
    rig.question();
    rig.answer(true);
    assert_eq!(clocks.code.get(), "NUIT");
    assert!(!clocks.is_dirty.get());
}

// ---- un aller-retour ne change rien

#[test]
fn a_round_trip_keeps_the_category_of_the_shown_slot_and_the_clock_unmodified() {
    let rig = Rig::open(ProgrammingTab::Clocks);
    let clocks = &rig.clocks;
    rig.open_clock(2);
    let slot = drawn(clocks);
    clocks.set_selected_slot(Some(slot.clone()));
    let category = slot.category.get();
    let shown = CategoryTreePickerViewModel::choice_text(category.as_ref(), &clocks.choices.categories.get());
    let (before, times, planned) = (snapshot(clocks), starts(clocks), clocks.planned_ms());
    assert_eq!(slot.category_button_text(), shown);
    for _ in 0..2 {
        rig.round_trip();
        assert_eq!(slot.category.get(), category);
        assert_eq!(snapshot(clocks), before);
        assert_eq!((starts(clocks), clocks.planned_ms()), (times.clone(), planned));
        assert!(!clocks.is_dirty.get() && !rig.is_unsaved(ProgrammingTab::Clocks));
        assert_eq!((rig.prog.unsaved_text().as_str(), rig.badge().as_str()), ("", ""));
        assert!(clocks.selected_slot() == Some(slot.clone()));
        assert_eq!(slot.category_button_text(), shown);
    }
}

#[test]
fn every_list_of_the_slot_panel_survives_a_round_trip() {
    let rig = Rig::open(ProgrammingTab::Clocks);
    let clocks = &rig.clocks;
    rig.open_clock(1);
    // Une sequence imposee : la liste n'a pas que « Aucune séquence ».
    let imposed = find(&clocks.choices.sequences, |sequence| sequence.id.is_some());
    rig.slot_of(ClockSlotKind::Template).template.set(imposed);
    rig.run(&clocks.save_command);
    assert!(!clocks.is_dirty.get(), "{}", clocks.status.get());
    use ClockSlotKind::{Fill, ListInsert, Marker, Pick, Template};
    for kind in [Template, Fill, ListInsert, Pick, Marker] {
        let slot = rig.slot_of(kind);
        clocks.set_selected_slot(Some(slot.clone()));
        let before = snapshot(clocks);
        let choices = || (slot.category.get(), slot.template.get(), slot.screen_list.get(), slot.kind_choice());
        let kept = choices();
        rig.round_trip();
        assert_eq!(snapshot(clocks), before, "{kind:?}");
        assert_eq!(choices(), kept, "{kind:?}");
        assert!(!clocks.is_dirty.get(), "{kind:?}");
    }
    assert_eq!(rig.prog.unsaved_text(), "");
}

#[test]
fn leaving_programming_leaves_every_editor_untouched() {
    use ProgrammingTab::{Campaigns, Clocks, Grid, Log, Rules, Sequences};
    let rig = Rig::open(Clocks);
    let clocks = &rig.clocks;
    clocks.set_selected_slot(Some(drawn(clocks)));
    for tab in [Sequences, Rules, Campaigns, Grid, Log] {
        rig.show(tab);
    }
    let campaign = &rig.campaigns.campaign;
    let chosen = (campaign.selected_spot.get(), campaign.selected_list.get());
    assert!(chosen.0.is_some(), "la demonstration a une campagne avec son spot");
    let (slot, before) = (clocks.selected_slot(), snapshot(clocks));
    for tab in [Log, Sequences, Campaigns] {
        rig.show(tab);
        rig.round_trip();
        assert_eq!(rig.prog.selected_tab.get(), tab);
        assert!(clocks.selected_slot() == slot);
        assert_eq!(snapshot(clocks), before);
        assert_eq!((campaign.selected_spot.get(), campaign.selected_list.get()), chosen);
        assert!(!rig.prog.has_unsaved_changes(), "{}", rig.prog.unsaved_text());
        assert!(rig.prog.tabs.iter().all(|tab| !tab.has_unsaved()));
    }
}

/// Listes de choix relues pendant que le volet montre un creneau : identiques, elles ne sont pas refaites ; changees, elles ne marquent jamais l'horloge modifiee.
#[test]
fn reloading_the_choice_lists_never_marks_the_clock_modified() {
    let rig = Rig::open(ProgrammingTab::Clocks);
    let clocks = &rig.clocks;
    rig.open_clock(2);
    clocks.set_selected_slot(Some(drawn(clocks)));
    let (index, before) = (clocks.selected_slot_index(), snapshot(clocks));
    let category = clocks.selected_slot().unwrap().category.get();
    let dirty: Rc<RefCell<Vec<bool>>> = Rc::default();
    let store = dirty.clone();
    clocks.is_dirty.changed(&Rc::downgrade(clocks), move |_, value| {
        store.borrow_mut().push(*value);
    });
    let sequences = clocks.sequences();
    let sync = &rig.post.session.sync;
    sync.notify([sync_domains::CATEGORIES, sync_domains::SEQUENCES, sync_domains::LISTS]);
    rig.rest();
    let same = clocks.sequences();
    assert!(
        same.len() == sequences.len() && same.iter().zip(&sequences).all(|(a, b)| Rc::ptr_eq(a, b)),
        "une liste identique n'est pas refaite"
    );
    assert_eq!(snapshot(clocks), before);

    let demo = rig.demo.clone();
    wait(async move {
        demo.save_template(&MusicTemplateDto {
            station_id: 1,
            code: "SOIR".to_owned(),
            name: "Soirée".to_owned(),
            slots: vec![template_slot(0, 0, "", 4, 1)],
            ..MusicTemplateDto::default()
        })
        .await
        .unwrap();
        demo.save_list(&LogListDto {
            station_id: 1,
            code: "PUB50".to_owned(),
            name: "Écran pub H50".to_owned(),
            insert_offset_min: Some(50),
            sort_order: 3,
            target_ms: Some(60_000),
            ..LogListDto::default()
        })
        .await
        .unwrap();
    });
    sync.notify([sync_domains::SEQUENCES, sync_domains::LISTS]);
    wait_until("les nouvelles listes", || {
        clocks.sequences().iter().any(|s| s.code == "SOIR") && clocks.screen_lists().iter().any(|list| list.0.code == "PUB50")
    });
    rig.rest();
    assert_eq!(snapshot(clocks), before);
    assert!(!dirty.borrow().contains(&true), "jamais modifiee, meme un instant");
    assert_eq!(clocks.selected_slot_index(), index);
    assert_eq!(clocks.selected_slot().unwrap().category.get(), category);
    assert_eq!(rig.prog.unsaved_text(), "");
}

// ---- choix d'un element, d'une categorie

/// Cherche dans le volet et rend les resultats.
fn search(rig: &Rig, picker: &Rc<MediaItemPicker>, text: &str) -> Vec<Rc<MediaItemRow>> {
    run(&picker.open_command);
    for end in 1..=text.len() {
        picker.text.set(&text[..end]);
    }
    rig.post.tick_until("les resultats", || !picker.results.is_empty());
    assert!(picker.results.len() > 1);
    picker.results.to_vec()
}

fn away_and_back(rig: &Rig, slot: &Slot) {
    let other = find(&rig.clocks.slots, |other| other != slot);
    rig.clocks.set_selected_slot(Some(other));
    rig.clocks.set_selected_slot(Some(slot.clone()));
    rig.show(ProgrammingTab::Grid);
    rig.show(ProgrammingTab::Clocks);
    rig.round_trip();
}

fn add_condition(rig: &Rig) -> Slot {
    let clocks = &rig.clocks;
    clocks.set_selected_slot(clocks.slots.get(0));
    let kind = find(&clocks.choices.kinds, |info| info.kind == ClockSlotKind::Condition);
    run_with(&clocks.add_slot_command, kind);
    clocks.selected_slot().unwrap()
}

#[test]
fn a_case_of_a_new_condition_takes_the_item_chosen_in_its_search() {
    for rank in [0, 1] {
        let rig = Rig::weekend();
        let clocks = &rig.clocks;
        let slot = add_condition(&rig);
        let case = slot.branches.get(0).unwrap();
        assert_eq!((case.content.get(), case.media_item_id.get()), (Some(ClockSlotKind::Item), None));
        let chosen = search(&rig, &case.picker, "sweeper")[rank].clone();
        run_with(&case.picker.pick_command, chosen.clone());
        assert_eq!(case.media_item_id.get(), Some(chosen.id()));
        assert_eq!(case.item_text(), item_title(&chosen));
        assert_eq!(case.to_dto().media_item_id, Some(chosen.id()));
        assert!(!case.picker.is_open.get(), "la recherche se referme");
        assert!(clocks.is_dirty.get());

        away_and_back(&rig, &slot);
        let case = clocks.selected_slot().unwrap().branches.get(0).unwrap();
        assert_eq!(case.media_item_id.get(), Some(chosen.id()), "le choix tient après un aller-retour");
        rig.run(&clocks.save_command);
        assert!(!clocks.has_error.get() && !clocks.is_dirty.get(), "{}", clocks.status.get());
        let stored = rig.stored_clock(4).slots.into_iter().filter_map(|slot| slot.branches);
        let mut firsts = stored.filter_map(|cases| cases.into_iter().next());
        assert!(firsts.any(|case| case.media_item_id == Some(chosen.id()) && case.kind == Some(ClockSlotKind::Item)));
    }
}

#[test]
fn a_fixed_slot_takes_the_item_chosen_in_its_search() {
    for rank in [0, 1] {
        let rig = Rig::weekend();
        let clocks = &rig.clocks;
        let slot = rig.slot(0);
        assert_eq!(slot.kind.get(), ClockSlotKind::Item, "WEEKEND commence par un jingle fixe");
        clocks.set_selected_slot(Some(slot.clone()));
        let before = slot.media_item_id.get();
        let chosen = search(&rig, &slot.item_picker, "sweeper")[rank].clone();
        run_with(&slot.pick_item_command, chosen.clone());
        assert_eq!((slot.media_item_id.get(), slot.is_picking_item()), (Some(chosen.id()), false));
        assert_eq!(slot.item_text(), item_title(&chosen));
        assert_eq!(clocks.is_dirty.get(), before != Some(chosen.id()));
        away_and_back(&rig, &slot);
        assert_eq!(rig.slot(0).media_item_id.get(), Some(chosen.id()));
        rig.run(&clocks.save_command);
        assert!(!clocks.has_error.get(), "{}", clocks.status.get());
        assert_eq!(rig.stored_clock(4).slots[0].media_item_id, Some(chosen.id()));
    }
}

#[test]
fn a_case_drawing_a_title_keeps_the_category_chosen_in_its_list() {
    let rig = Rig::weekend();
    let clocks = &rig.clocks;
    let slot = add_condition(&rig);
    let case = slot.branches.get(0).unwrap();
    case.set_is_pick(true);
    let picker = case.category_picker();
    run(&picker.open_command);
    picker.search.set("deep");
    run(&picker.accept_active_command);
    let category = case.category.get().unwrap();
    assert_eq!(category.code, "DEEP");
    assert!(!picker.is_open.get());

    away_and_back(&rig, &slot);
    let case = clocks.selected_slot().unwrap().branches.get(0).unwrap();
    assert_eq!(case.category_button_text(), "DEEP · Genres › Électro › Deep house");
    rig.run(&clocks.save_command);
    assert!(!clocks.has_error.get(), "{}", clocks.status.get());
    let mut cases = rig.stored_clock(4).slots.into_iter().filter_map(|slot| slot.branches).flatten();
    assert!(cases.any(|case| case.kind == Some(ClockSlotKind::Pick) && case.source == Some(cat(category.id))));
}

#[test]
fn the_clock_editor_chooses_the_source_of_a_drawn_title_in_the_same_tree() {
    let rig = Rig::open(ProgrammingTab::Clocks);
    let clocks = &rig.clocks;
    rig.open_clock(2);
    let slot = drawn(clocks);
    clocks.set_selected_slot(Some(slot.clone()));
    let old = slot.category.get();
    let picker = slot.category_picker();
    run(&picker.open_command);
    let active = picker.selected.get().unwrap();
    assert_eq!(
        Some(active.category().clone()),
        old,
        "la catégorie actuelle est active, dossiers dépliés"
    );
    assert!(active.is_current.get());

    picker.search.set("electro");
    let names: Vec<_> = picker.rows.to_vec().iter().map(|row| row.name()).collect();
    assert_eq!(names, ["Genres", "Électro", "Club", "Deep house"]);
    run(&picker.accept_active_command);
    let chosen = slot.category.get().unwrap();
    assert_eq!(chosen.code, "ELECTRO");
    assert!(clocks.choices.categories.with(|all| all.contains(&chosen)));
    assert!(!picker.is_open.get() && clocks.is_dirty.get());
    assert_eq!(slot.category_button_text(), "ELECTRO · Genres › Électro");

    run(&picker.open_command);
    run(&picker.close_command);
    assert_eq!(slot.category.get().unwrap().code, "ELECTRO");
    rig.run(&clocks.save_command);
    assert!(!clocks.has_error.get(), "{}", clocks.status.get());
    let stored = rig.stored_clock(2);
    assert!(stored.slots.iter().any(|slot| slot.source.category_id == Some(chosen.id)));
}
