//! Listes du log, passage d'un jour a l'autre, export et import d'une heure.

use std::{cell::RefCell, rc::Rc};

use chrono::NaiveDate;

use super::{
    harness::{Scratch, settle},
    support::{Desk, FakeLogStore, at, at_time, can, can_with, run, run_with},
};

fn desk() -> Desk {
    Desk::of(FakeLogStore::with_screen())
}

#[test]
fn lists_load_once_and_switching_list_shows_its_own_hours() {
    let desk = desk();
    let vm = &desk.vm;
    assert_eq!(vm.lists.len(), 2);
    assert!(vm.selected_list.get().unwrap().0.is_main());
    assert_eq!(vm.entries.len(), 2);
    assert_eq!(vm.hour_summary.get(), "2 éléments · total 6:40");
    assert_eq!(desk.store.calls_of("lists").len(), 1);

    vm.selected_list.set(Some(at(&vm.lists, 1)));
    settle();
    assert!(!desk.store.calls_of("get-list-7").is_empty());
    assert_eq!(vm.entries.len(), 1);
    assert_eq!(desk.entry(0).title(), "Spot");
    assert_eq!(vm.hour_summary.get(), "1 élément · total 3:20");
    assert_eq!(desk.store.calls_of("lists").len(), 1, "les listes ne sont pas rechargees");
}

#[test]
fn hour_navigation_crosses_days_and_go_to_now_returns_to_the_current_hour() {
    let desk = desk();
    let vm = &desk.vm;
    let selected = || vm.selected_hour.get().unwrap().hour_start_utc;
    assert_eq!(selected(), at_time(10, 0));
    run(&vm.previous_hour_command);
    assert_eq!(selected(), at_time(9, 0));
    desk.select_hour(0);
    run(&vm.previous_hour_command);
    assert_eq!(vm.date.get(), NaiveDate::from_ymd_opt(2026, 9, 20).unwrap());
    assert_eq!(selected().hour(), 23);
    run(&vm.next_hour_command);
    assert_eq!(selected(), at_time(0, 0));
    run(&vm.go_to_now_command);
    assert_eq!(selected(), at_time(10, 0));
}

#[test]
fn export_writes_the_file_and_import_replaces_the_hour_after_confirmation() {
    let desk = desk();
    let vm = &desk.vm;
    let scratch = Scratch::new();
    let path = scratch.dir().join("export.xml").to_string_lossy().into_owned();
    desk.dialogs.file_to_save.replace(Some(path.clone()));
    run_with(&vm.export_hour_command, "xml");
    assert!(std::fs::read_to_string(&path).unwrap().contains("<LogHour"));
    assert_eq!(desk.dialogs.asked.borrow().last().unwrap(), "save:log-RADIO1-20260921-10h.xml");
    assert_eq!(desk.store.calls_of("export"), ["export:10:xml:0"]);
    assert!(desk.status().contains("exportée"), "{}", desk.status());

    desk.dialogs.file_to_pick.replace(Some(path));
    desk.dialogs.answer.set(false);
    run(&vm.import_hour_command);
    assert!(desk.store.calls_of("import").is_empty());
    desk.dialogs.answer.set(true);
    run(&vm.import_hour_command);
    assert_eq!(desk.store.calls_of("import:10:0:").len(), 1);
    assert_eq!(vm.entries.len(), 1);
    assert_eq!(desk.entry(0).title(), "Orté");
    assert!(vm.selected_hour.get().unwrap().is_generated());

    desk.select_hour(11);
    assert!(!can_with(&vm.export_hour_command, "xml"), "heure non generee");
    assert!(can(&vm.import_hour_command), "on peut importer dans une heure vide");
}

#[test]
fn the_generate_dialog_is_requested_with_the_current_list() {
    let desk = desk();
    let vm = &desk.vm;
    let requested = Rc::new(RefCell::new(None));
    let seen = requested.clone();
    vm.generate_requested.on(&Rc::downgrade(vm), move |_, dialog| {
        seen.replace(Some(dialog.clone()));
    });
    vm.selected_list.set(Some(at(&vm.lists, 1)));
    settle();
    run(&vm.open_generate_command);
    let dialog = requested.take().expect("aucun dialogue");
    assert_eq!(dialog.selected_list.get().0.code, "PUB15");
    assert_eq!(dialog.from_date.get().0, NaiveDate::from_ymd_opt(2026, 9, 21).unwrap());
}
