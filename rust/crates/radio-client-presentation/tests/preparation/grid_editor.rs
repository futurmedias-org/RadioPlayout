//! Onglet GRILLE : selection, pinceau, copier-coller, clavier, rotations, exceptions, palette, enregistrement.

use std::{rc::Rc, sync::Arc};

use chrono::Datelike;
use radio_client_core::Error;
use radio_client_presentation::{
    services::{StubDialogService, local_now},
    view_models::{
        ClockItem, ClockLegendItem, DayValue, GridCellViewModel, GridEditorViewModel, GridExceptionRowViewModel, RotationChoice,
        SequenceChoice, is_light_on, time_text,
    },
};
use radio_contracts::{ClockDto, ClockSlotDto, ClockSlotKind, GridExceptionDto, grid_rotation};

use crate::{
    harness::{settle, wait, wait_until},
    support::{ProgrammingStore, can, clock, clock_slot, date, dialogs, find, key, run, run_with, seen, template_slot},
};

type Cell = Rc<GridCellViewModel>;

struct Bench {
    vm: Rc<GridEditorViewModel>,
    store: Arc<ProgrammingStore>,
    dialogs: Rc<StubDialogService>,
}

impl Bench {
    fn with(store: Arc<ProgrammingStore>) -> Self {
        let dialogs = dialogs();
        let vm = GridEditorViewModel::new(store.clone(), dialogs.clone(), 1);
        load(&vm);
        Self { vm, store, dialogs }
    }

    fn new() -> Self {
        Self::with(ProgrammingStore::new())
    }

    fn cell(&self, day: i32, hour: i32) -> Cell {
        self.vm.cell(day, hour)
    }

    fn clock(&self, code: &str) -> Rc<ClockItem> {
        find(&self.vm.clocks, |clock| clock.code() == code)
    }

    fn take_clock(&self, code: &str) {
        self.vm.selected_clock.set(Some(self.clock(code)));
    }

    fn sequence(&self, code: &str) -> Rc<SequenceChoice> {
        find(&self.vm.sequences, |sequence| sequence.code == code)
    }

    fn take_sequence(&self, code: &str) {
        self.vm.set_selected_sequence(Some(self.sequence(code)));
    }

    fn sequence_code(&self) -> String {
        self.vm.selected_sequence().code.clone()
    }

    fn rotation(&self, key: &str) -> Rc<RotationChoice> {
        self.vm.rotations.iter().find(|rotation| rotation.key == key).unwrap().clone()
    }

    fn show_rotation(&self, key: &str) {
        self.vm.set_selected_rotation(Some(self.rotation(key)));
    }

    fn show_list(&self, index: usize) {
        self.vm.selected_list.set(self.vm.lists.get(index));
    }

    fn legend(&self, code: &str) -> Rc<ClockLegendItem> {
        find(&self.vm.clock_legend, |item| item.code() == code)
    }

    fn counts(&self) -> Vec<(String, usize)> {
        self.vm
            .clock_legend
            .with(|items| items.iter().map(|item| (item.code().to_owned(), item.cell_count)).collect())
    }

    fn selected(&self) -> usize {
        self.vm.selected_count.get()
    }

    fn dirty(&self) -> usize {
        self.vm.dirty_count.get()
    }

    fn status(&self) -> String {
        self.vm.status.get()
    }

    fn stored(&self, day: i32, hour: i32, rotation: &str) -> Option<i32> {
        self.store.state().grid.get(&key(0, day, hour, rotation)).copied()
    }

    fn stored_sequence(&self, day: i32, hour: i32) -> Option<i32> {
        self.store.state().grid_sequences.get(&key(0, day, hour, "default")).copied()
    }
}

fn load(vm: &Rc<GridEditorViewModel>) {
    let vm = vm.clone();
    wait(async move { vm.load().await });
}

fn toggle(vm: &GridEditorViewModel, cell: &Cell) {
    run_with(&vm.toggle_cell_command, Some(cell.clone()));
}

fn select_only(vm: &GridEditorViewModel, cell: &Cell) {
    run_with(&vm.select_only_command, Some(cell.clone()));
}

fn paint(vm: &GridEditorViewModel, cell: &Cell) {
    run_with(&vm.paint_command, Some(cell.clone()));
}

fn name(cell: &Cell) -> String {
    cell.clock_name.get()
}

// ---------------------------------------------------------------------- selection et gestes

#[test]
fn click_shift_click_ctrl_click_and_drag_select_cells_and_arrows_move_or_extend_the_cursor() {
    let bench = Bench::new();
    let vm = &bench.vm;
    let mon8 = bench.cell(1, 8);
    select_only(vm, &mon8);
    assert_eq!(bench.selected(), 1);
    assert_eq!(vm.cursor_cell.get(), Some(mon8.clone()));
    assert!(mon8.is_cursor.get());

    // Maj+clic ou glisser : rectangle lundi..mercredi × 8 h..10 h.
    vm.select_range(&bench.cell(3, 10), false);
    assert_eq!(bench.selected(), 9);
    assert!(bench.cell(2, 9).is_selected.get());
    assert!(!bench.cell(4, 9).is_selected.get());
    assert_eq!(vm.cursor_cell.get(), Some(bench.cell(3, 10)));
    assert!(!mon8.is_cursor.get());

    // Ctrl+clic : ajoute et deplace l'ancre.
    toggle(vm, &bench.cell(5, 0));
    assert_eq!(bench.selected(), 10);
    // Ctrl+Maj+clic : rectangle ajoute (vendredi..samedi × 0 h..1 h).
    vm.select_range(&bench.cell(6, 1), true);
    assert_eq!(bench.selected(), 13);
    vm.select_range(&bench.cell(6, 1), false);
    assert_eq!(bench.selected(), 4);

    let go = |direction: &str| run_with(&vm.move_cursor_command, direction.to_owned());
    let extend = |direction: &str| run_with(&vm.extend_cursor_command, direction.to_owned());
    select_only(vm, &mon8);
    go("down");
    assert_eq!(bench.selected(), 1);
    assert!(bench.cell(1, 9).is_selected.get());
    extend("right");
    extend("right");
    assert_eq!(bench.selected(), 3);
    assert!(bench.cell(3, 9).is_cursor.get());
    go("left");
    assert_eq!(bench.selected(), 1);
    assert!(bench.cell(2, 9).is_selected.get());
    select_only(vm, &bench.cell(1, 0));
    go("up");
    assert!(bench.cell(1, 0).is_cursor.get(), "bord de grille : le curseur ne bouge pas");
    go("left");
    assert!(bench.cell(1, 0).is_cursor.get());
    assert_eq!(bench.selected(), 1);

    run(&vm.clear_selection_command);
    vm.cursor_cell.set(None);
    go("down");
    assert!(bench.cell(1, 1).is_selected.get(), "sans curseur on part du lundi 0 h");
}

#[test]
fn paint_mode_assigns_the_brush_cell_by_cell_without_touching_the_selection_and_enter_assigns_the_selection() {
    let bench = Bench::new();
    let vm = &bench.vm;
    bench.take_clock("MATIN");
    bench.take_sequence("NUIT");
    assert_eq!(vm.brush_text(), "MATIN + NUIT");
    assert_eq!(vm.paint_text(), "");
    run(&vm.toggle_paint_mode_command);
    assert!(vm.is_paint_mode.get());
    assert!(vm.paint_text().contains("PINCEAU : MATIN + NUIT"));

    paint(vm, &bench.cell(1, 8));
    paint(vm, &bench.cell(1, 9));
    paint(vm, &bench.cell(1, 9));
    assert_eq!(bench.dirty(), 2);
    assert_eq!(bench.selected(), 0, "peindre ne selectionne pas");
    let mon9 = bench.cell(1, 9);
    assert_eq!(name(&mon9), "Matinale");
    assert_eq!(mon9.sequence_code.get(), "NUIT");
    assert!(mon9.is_dirty.get());
    assert_eq!(vm.cursor_cell.get(), Some(mon9));
    assert!(bench.status().contains("peinte"));

    select_only(vm, &bench.cell(2, 8));
    run(&vm.assign_command);
    assert_eq!(name(&bench.cell(2, 8)), "Matinale");
    assert_eq!(bench.dirty(), 3);
    run(&vm.save_command);
    assert_eq!(bench.stored(1, 9, "default"), Some(2));
    assert_eq!(bench.stored_sequence(1, 9), Some(12));
}

#[test]
fn copy_and_paste_a_day_through_the_clipboard_the_context_menu_and_the_keyboard() {
    let bench = Bench::new();
    let vm = &bench.vm;
    assert!(!vm.has_clipboard());
    assert!(!can(&vm.paste_cursor_day_command));
    vm.paste_day_to(3);
    assert!(vm.has_error.get());

    let mon7 = bench.cell(1, 7);
    vm.open_context(&mon7);
    assert_eq!(vm.context_cell.get(), Some(mon7));
    assert_eq!(bench.selected(), 1, "une case non selectionnee devient la seule selectionnee");
    assert_eq!(vm.context_copy_text(), "Copier la journée · Lundi");
    assert!(vm.context_paste_text().contains("rien de copié"));
    assert_eq!(vm.context_edit_clock_text(), "Modifier l'horloge STD…");
    assert_eq!(vm.context_assign_text(), "Affecter : STD");
    assert_eq!(vm.context_sequence_text(), "Retirer la séquence (horloge gardée)");
    run(&vm.copy_context_day_command);
    assert!(vm.has_clipboard());
    assert_eq!(vm.clipboard_text.get(), "lundi");
    assert!(bench.status().contains("Lundi copié (25 cases"));

    vm.open_context(&bench.cell(3, 12));
    assert_eq!(vm.context_paste_text(), "Coller lundi sur Mercredi");
    assert!(can(&vm.paste_context_day_command));
    run(&vm.paste_context_day_command);
    assert_eq!(bench.dirty(), 1, "seule la case w1of2 du lundi 7 h differe du mercredi");
    bench.show_rotation("w1of2");
    assert_eq!(name(&bench.cell(3, 7)), "Matinale");
    assert!(!bench.cell(3, 7).is_inherited.get());
    bench.show_rotation("default");

    // Clavier : Ctrl+C sur la case courante, Ctrl+V sur une autre.
    select_only(vm, &bench.cell(6, 3));
    run(&vm.copy_cursor_day_command);
    assert_eq!(vm.clipboard_text.get(), "samedi");
    select_only(vm, &bench.cell(0, 3));
    run(&vm.paste_cursor_day_command);
    assert!(bench.status().contains("samedi collé sur dimanche"));
    assert_eq!(bench.dirty(), 1, "samedi et dimanche etaient identiques");
    run(&vm.save_command);
    assert_eq!(bench.stored(3, 7, "w1of2"), Some(2));

    let (requested, _guard) = seen(&vm.edit_clock_requested);
    run(&vm.edit_context_clock_command);
    bench.take_clock("MATIN");
    run(&vm.edit_selected_clock_command);
    assert_eq!(*requested.borrow(), [1, 2]);
}

#[test]
fn legend_counts_cells_per_clock_tooltips_carry_the_clock_summary_and_clocks_can_be_refreshed() {
    let bench = Bench::new();
    let vm = &bench.vm;
    let counts = |matin, std| vec![("MATIN".to_owned(), matin), ("STD".to_owned(), std)];
    assert_eq!(bench.counts(), counts(0, 168));
    assert_eq!(bench.legend("STD").count_text(), "168 cases");
    assert_eq!(bench.legend("MATIN").count_text(), "aucune case");
    assert_eq!(bench.legend("STD").summary, "6 créneaux · à l'heure");
    assert_eq!(
        bench.cell(1, 8).tooltip(),
        "Lundi 08:00 : STD · Standard · sans séquence\n6 créneaux · à l'heure"
    );
    bench.show_rotation("w1of2");
    assert_eq!(bench.counts(), counts(1, 167));
    bench.show_rotation("default");

    select_only(vm, &bench.cell(1, 8));
    run_with(&vm.pick_brush_command, Some(bench.legend("MATIN")));
    assert_eq!(vm.selected_clock.get().unwrap().code(), "MATIN", "la legende choisit le pinceau");
    assert_eq!(name(&bench.cell(1, 8)), "Matinale", "et affecte la selection");
    run(&vm.revert_command);

    {
        let mut state = bench.store.state();
        let old = state.clocks[1].clone();
        state.clocks[1] = ClockDto {
            name: "Matinale (nouvelle)".to_owned(),
            color: Some("#123456".to_owned()),
            slots: vec![ClockSlotDto {
                block: 1,
                ..clock_slot(9, 0, ClockSlotKind::Fill, "Tout")
            }],
            ..old
        };
    }
    let grid = vm.clone();
    wait(async move { grid.refresh_clocks().await });
    assert_eq!(
        vm.selected_clock.get().unwrap().name(),
        "Matinale (nouvelle)",
        "le pinceau est garde par identifiant"
    );
    assert_eq!(bench.legend("MATIN").summary, "1 créneau · à l'heure");
    bench.show_rotation("w1of2");
    assert_eq!(name(&bench.cell(1, 7)), "Matinale (nouvelle)");
    assert_eq!(bench.cell(1, 7).clock_color.get().as_deref(), Some("#123456"));
}

#[test]
fn cells_write_the_clock_code_and_the_sequence_only_when_it_differs_from_the_usual_one() {
    let bench = Bench::new();
    let vm = &bench.vm;
    assert_eq!(vm.rows[0].label(), "00:00");
    assert_eq!(vm.rows[1].label(), "01:00");
    assert_eq!(vm.rows[23].label(), "23:00");
    let mon8 = bench.cell(1, 8);
    assert_eq!(mon8.clock_code.get(), "STD");
    assert_eq!(
        mon8.sequence_badge.get(),
        "",
        "toutes les cases STD sont sans sequence : rien a signaler"
    );
    assert_eq!(mon8.hour_text(), "08:00");
    assert_eq!(vm.coverage_text.get(), "168 cases sur 168 affectées · 0 avec séquence");
    assert!(!vm.is_grid_empty.get());

    bench.take_clock("STD");
    bench.take_sequence("NUIT");
    paint(vm, &bench.cell(2, 3));
    assert_eq!(bench.cell(2, 3).sequence_badge.get(), "NUIT");
    assert_eq!(bench.cell(2, 4).sequence_badge.get(), "");
    assert_eq!(
        bench.legend("STD").usual_sequence,
        "",
        "la sequence habituelle de STD reste « aucune »"
    );

    assert!(is_light_on(Some("#6C5CE7")), "violet fonce : texte clair");
    assert!(!is_light_on(Some("#E8A33D")), "orange : texte sombre");
    assert!(!is_light_on(None));

    run(&vm.select_all_command);
    run(&vm.clear_cells_command);
    assert!(vm.is_grid_empty.get());
    assert_eq!(bench.status(), "168 cases effacées");
}

#[test]
fn the_brush_takes_the_usual_sequence_of_its_clock() {
    let store = ProgrammingStore::new();
    {
        let mut state = store.state();
        let defaults: Vec<_> = state.grid.keys().filter(|key| key.3 == "default").cloned().collect();
        state.grid_sequences.extend(defaults.into_iter().map(|key| (key, 11)));
    }
    let bench = Bench::with(store);
    assert_eq!(bench.vm.selected_clock.get().unwrap().code(), "STD");
    assert_eq!(
        bench.sequence_code(),
        "JOURNEE",
        "a l'ouverture, le pinceau prend la sequence habituelle de son horloge"
    );
    assert!(bench.legend("STD").detail_text().contains("séquence JOURNEE"));
    bench.take_sequence("NUIT");
    run_with(&bench.vm.pick_brush_command, Some(bench.legend("STD")));
    assert_eq!(bench.sequence_code(), "JOURNEE", "choisir l'horloge reprend sa sequence habituelle");
    run_with(&bench.vm.pick_brush_command, Some(bench.legend("MATIN")));
    assert_eq!(
        bench.sequence_code(),
        "JOURNEE",
        "MATIN n'est posee nulle part : la sequence ne change pas"
    );
}

#[test]
fn the_palette_shows_the_clocks_of_the_displayed_list_and_marks_the_brush() {
    let store = ProgrammingStore::new();
    store.state().clocks.push(ClockDto {
        log_list_id: 7,
        ..clock(3, "PUB15", "Écran pub 15", "#D95F8B", Vec::new())
    });
    let bench = Bench::with(store);
    let brushes = || {
        bench.vm.clock_legend.with(|items| {
            let brushes = items.iter().filter(|item| item.is_brush);
            brushes.map(|item| item.code().to_owned()).collect::<Vec<_>>()
        })
    };
    assert!(bench.vm.shows_list_choice(), "deux listes : le choix est propose");
    let codes: Vec<_> = bench.counts().into_iter().map(|(code, _)| code).collect();
    assert_eq!(
        codes,
        ["MATIN", "STD"],
        "une horloge d'ecran ne se pose pas sur la liste principale"
    );
    assert_eq!(brushes(), [bench.vm.selected_clock.get().unwrap().code()]);
    run_with(&bench.vm.pick_brush_command, Some(bench.legend("MATIN")));
    assert_eq!(brushes(), ["MATIN"], "le pinceau suit le clic dans la palette");
    assert!(bench.legend("MATIN").detail_text().starts_with("aucune case"));
}

fn exception(id: i32, year: i32, month: u32, day: u32, hour: Option<i32>, note: Option<&str>) -> GridExceptionDto {
    GridExceptionDto {
        id,
        date: date(year, month, day),
        hour,
        clock_id: 1,
        note: note.map(str::to_owned),
        ..GridExceptionDto::default()
    }
}

#[test]
fn escape_leaves_the_paint_mode_first_and_exceptions_are_named_by_date_and_hour() {
    let bench = Bench::new();
    let vm = &bench.vm;
    select_only(vm, &bench.cell(1, 8));
    run(&vm.toggle_paint_mode_command);
    run(&vm.clear_selection_command);
    assert!(!vm.is_paint_mode.get(), "Echap arrete d'abord le pinceau");
    assert_eq!(bench.selected(), 1, "la selection est gardee");
    run(&vm.clear_selection_command);
    assert_eq!(bench.selected(), 0);

    let today = local_now().date();
    let year = today.year();
    let day = GridExceptionRowViewModel::new(exception(1, year, 12, 25, None, Some("Noël")), "Standard", "Nuit", today);
    assert_eq!(day.date_text, time_text::day(date(year, 12, 25)));
    assert_eq!(day.hour_text, "toute la journée");
    assert_eq!(day.what_text(), "Standard · Nuit");
    let hour = GridExceptionRowViewModel::new(exception(2, year + 1, 1, 1, Some(9), None), "Standard", "", today);
    assert_eq!(hour.hour_text, "09:00");
    assert!(
        hour.date_text.ends_with(&(year + 1).to_string()),
        "l'annee est ecrite quand ce n'est pas celle en cours"
    );

    let other = Bench::with(bench.store.clone());
    other.dialogs.answer.set(false);
    other.vm.exceptions.push(day.clone());
    run_with(&other.vm.remove_exception_command, Some(day.clone()));
    {
        let asked = other.dialogs.confirmations.borrow();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].question.starts_with("Supprimer l'exception du "));
        assert_eq!(asked[0].verb, "Supprimer l'exception");
    }
    assert_eq!(other.vm.exceptions.to_vec(), [day], "refus : rien n'est supprime");

    other.take_clock("MATIN");
    paint(&other.vm, &other.cell(1, 8));
    load(&other.vm);
    {
        let asked = other.dialogs.confirmations.borrow();
        let last = asked.last().unwrap();
        assert_eq!(last.question, "Abandonner les cases modifiées ?");
        assert_eq!(last.safe_choice, "Continuer l'édition");
    }
    assert_eq!(other.dirty(), 1, "refus : les cases modifiees restent");
}

// ---------------------------------------------------------------------- lecture et enregistrement

#[test]
fn grid_loads_168_cells_with_clock_names_and_colours_monday_first() {
    let bench = Bench::new();
    let vm = &bench.vm;
    assert_eq!(vm.rows.len(), 24);
    let days: Vec<_> = vm.rows[0].cells.iter().map(|cell| cell.day_of_week).collect();
    assert_eq!(days, [1, 2, 3, 4, 5, 6, 0]);
    assert_eq!(vm.day_headers(), ["LUN", "MAR", "MER", "JEU", "VEN", "SAM", "DIM"]);
    assert_eq!(vm.all_cells().count(), 168);
    assert!(
        vm.all_cells()
            .all(|cell| { name(cell) == "Standard" && cell.clock_color.get().as_deref() == Some("#4A90E2") && !cell.is_inherited.get() })
    );
    assert!(vm.coverage_text.get().starts_with("168 cases sur 168 affectées"));
    assert_eq!(vm.lists.len(), 2);
    assert!(vm.selected_list.get().unwrap().0.is_main());
    assert_eq!(vm.rotations.len(), grid_rotation::all().len());
    assert_eq!(vm.rotations[0].label, "Toutes les semaines");
}

#[test]
fn rotation_layer_shows_inherited_cells_faded_and_edits_only_that_layer() {
    let bench = Bench::new();
    let vm = &bench.vm;
    bench.show_rotation("w1of2");
    let (mon7, mon8) = (bench.cell(1, 7), bench.cell(1, 8));
    assert_eq!(name(&mon7), "Matinale");
    assert!(!mon7.is_inherited.get());
    assert_eq!(name(&mon8), "Standard");
    assert!(mon8.is_inherited.get(), "aucune case w1of2 : « toutes les semaines » en filigrane");
    assert_eq!(vm.selected_rotation().label, "Semaine 1 sur 2");
    assert!(
        vm.coverage_text.get().starts_with("168 cases sur 168"),
        "les cases heritees comptent"
    );

    toggle(vm, &mon8);
    bench.take_clock("MATIN");
    run(&vm.assign_command);
    assert_eq!(name(&mon8), "Matinale");
    assert!(!mon8.is_inherited.get());
    assert!(mon8.is_dirty.get());
    assert_eq!(bench.dirty(), 1);
    assert_eq!(vm.dirty_text(), "1 case modifiée, non enregistrée");

    run(&vm.save_command);
    assert_eq!(bench.store.called("setgrid:1"), 1);
    assert_eq!(bench.stored(1, 8, "w1of2"), Some(2));
    assert_eq!(bench.stored(1, 8, "default"), Some(1), "la couche par defaut n'a pas bouge");
    assert_eq!(bench.dirty(), 0);

    assert!(mon8.is_selected.get(), "l'affectation ne deselectionne pas");
    run(&vm.clear_cells_command);
    assert!(mon8.is_inherited.get());
    run(&vm.save_command);
    assert_eq!(bench.stored(1, 8, "w1of2"), None);
}

#[test]
fn column_row_and_all_selection_toggle_and_assign_marks_only_changes() {
    let bench = Bench::new();
    let vm = &bench.vm;
    run_with(&vm.select_day_command, 0);
    assert_eq!(bench.selected(), 24);
    run_with(&vm.select_hour_command, 12);
    assert_eq!(bench.selected(), 24 + 6);
    run_with(&vm.select_hour_command, 12);
    assert_eq!(
        bench.selected(),
        24 - 1,
        "la ligne complete se deselectionne, dimanche 12 h compris"
    );
    run(&vm.clear_selection_command);
    assert_eq!(bench.selected(), 0);
    assert!(!can(&vm.assign_command), "rien de selectionne");

    run(&vm.select_all_command);
    vm.selected_clock.set(vm.clocks.get(0));
    run(&vm.assign_command);
    assert_eq!(bench.dirty(), 0, "affecter l'horloge deja en place ne change rien");
    run_with(&vm.assign_clock_command, vm.clocks.get(1));
    assert_eq!(bench.dirty(), 168);
    run(&vm.revert_command);
    assert_eq!(bench.dirty(), 0);
    assert!(vm.all_cells().all(|cell| name(cell) == "Standard"));
    assert_eq!(bench.store.called("setgrid"), 0);
}

#[test]
fn copy_day_copies_every_rotation_and_save_errors_keep_the_edits() {
    let bench = Bench::new();
    let vm = &bench.vm;
    vm.copy_from_day.set(1);
    vm.copy_to_day.set(3);
    run(&vm.copy_day_command);
    assert_eq!(bench.dirty(), 1, "seule la case w1of2 du lundi 7 h differe du mercredi");
    bench.store.state().fail_on_save = Some(Error::InvalidOperation("base injoignable".to_owned()));
    run(&vm.save_command);
    assert!(vm.has_error.get());
    assert!(bench.status().contains("injoignable"));
    assert_eq!(bench.dirty(), 1, "les modifications ne sont pas perdues");
    bench.store.state().fail_on_save = None;
    run(&vm.save_command);
    assert_eq!(bench.stored(3, 7, "w1of2"), Some(2));
}

#[test]
fn exceptions_are_added_sorted_and_removed_after_confirmation() {
    let bench = Bench::new();
    let vm = &bench.vm;
    vm.new_exception_date.set(DayValue(date(2026, 12, 25)));
    vm.new_exception_hour.set(None);
    vm.new_exception_clock.set(vm.clocks.get(1));
    vm.new_exception_note.set("Noël");
    run(&vm.add_exception_command);
    vm.new_exception_date.set(DayValue(date(2026, 11, 11)));
    vm.new_exception_hour.set(Some(9));
    run(&vm.add_exception_command);
    let rows = vm.exceptions.to_vec();
    assert!(rows.is_sorted_by_key(|row| row.dto.date));
    assert_eq!(rows[0].hour_text, "09:00");
    assert_eq!(rows[1].hour_text, "toute la journée");
    assert_eq!(rows[1].note(), "Noël");
    assert_eq!(vm.exceptions_header(), "Exceptions de date (2)");
    assert!(bench.store.calls().contains(&"exception:2026-12-25::2".to_owned()));

    bench.dialogs.answer.set(false);
    run_with(&vm.remove_exception_command, Some(rows[0].clone()));
    assert_eq!(vm.exceptions.len(), 2);
    bench.dialogs.answer.set(true);
    run_with(&vm.remove_exception_command, Some(rows[0].clone()));
    assert_eq!(vm.exceptions.len(), 1);
    assert_eq!(bench.store.called(&format!("rmexception:{}", rows[0].dto.id)), 1);
}

#[test]
fn sequence_is_assigned_with_the_clock_or_alone_and_saved_on_the_cell() {
    let bench = Bench::new();
    let vm = &bench.vm;
    let labels: Vec<_> = vm.sequences.to_vec().iter().map(|sequence| sequence.label()).collect();
    assert_eq!(labels, ["Aucune séquence", "JOURNEE · Journée", "NUIT · Nuit"]);
    assert!(vm.coverage_text.get().contains("0 avec séquence"));
    let mon8 = bench.cell(1, 8);
    assert!(!mon8.has_sequence());
    assert!(mon8.tooltip().contains("sans séquence"));

    // « Affecter » : l'horloge et la sequence choisies.
    toggle(vm, &mon8);
    vm.selected_clock.set(vm.clocks.get(1));
    bench.take_sequence("JOURNEE");
    run(&vm.assign_command);
    assert_eq!(name(&mon8), "Matinale");
    assert_eq!(mon8.sequence_code.get(), "JOURNEE");
    assert!(mon8.tooltip().contains("séquence JOURNEE"));
    assert_eq!(bench.dirty(), 1);
    assert!(vm.coverage_text.get().contains("1 avec séquence"));

    // « Séquence seule » : l'horloge reste.
    run(&vm.clear_selection_command);
    let tue9 = bench.cell(2, 9);
    toggle(vm, &tue9);
    bench.take_sequence("NUIT");
    run(&vm.assign_sequence_command);
    assert_eq!(name(&tue9), "Standard");
    assert_eq!(tue9.sequence_code.get(), "NUIT");
    assert_eq!(bench.dirty(), 2);
    assert_eq!(vm.unsaved_cells_with(12), 1);

    run(&vm.save_command);
    assert_eq!(bench.stored_sequence(1, 8), Some(11));
    assert_eq!(bench.stored_sequence(2, 9), Some(12));
    assert_eq!(bench.stored(2, 9, "default"), Some(1), "l'horloge n'a pas change");
    assert_eq!(bench.dirty(), 0);

    // « Aucune séquence » la retire ; revenir a la valeur enregistree ne compte pas comme modification.
    vm.set_selected_sequence(vm.sequences.get(0));
    run(&vm.assign_sequence_command);
    assert!(!tue9.has_sequence());
    assert_eq!(bench.dirty(), 1);
    bench.take_sequence("NUIT");
    run(&vm.assign_sequence_command);
    assert_eq!(bench.dirty(), 0);

    vm.new_exception_date.set(DayValue(date(2026, 12, 24)));
    vm.new_exception_clock.set(vm.clocks.get(0));
    vm.set_new_exception_sequence(Some(bench.sequence("JOURNEE")));
    run(&vm.add_exception_command);
    assert!(bench.store.calls().contains(&"exception:2026-12-24::1:seq11".to_owned()));
    assert_eq!(vm.exceptions.len(), 1);
    assert_eq!(vm.exceptions.get(0).unwrap().sequence_text(), "· Journée");

    bench.store.state().templates.push(radio_contracts::MusicTemplateDto {
        id: 13,
        station_id: 1,
        code: "AFTER".to_owned(),
        name: "Après-midi".to_owned(),
        slots: vec![template_slot(0, 0, "HIT", 1, 1)],
        ..Default::default()
    });
    let grid = vm.clone();
    wait(async move { grid.refresh_sequences().await });
    assert_eq!(vm.sequences.len(), 4);
    assert_eq!(bench.sequence_code(), "NUIT", "le choix courant est garde");
}

#[test]
fn switching_list_reloads_that_list_grid() {
    let bench = Bench::new();
    bench.show_list(1);
    wait_until("la grille de l'ecran", || bench.vm.is_grid_empty.get());
    assert!(bench.vm.all_cells().all(|cell| !cell.has_clock()), "la liste pub n'a pas de grille");
    assert!(bench.vm.coverage_text.get().starts_with("0 case sur 168"));
}

// ---------------------------------------------------------------------- defauts corriges

#[test]
fn refusing_to_drop_the_edits_goes_back_to_the_shown_list_and_saves_there() {
    let bench = Bench::new();
    let vm = &bench.vm;
    bench.take_clock("MATIN");
    paint(vm, &bench.cell(1, 8));
    bench.dialogs.answer.set(false);
    bench.show_list(1);
    settle();
    assert_eq!(bench.dirty(), 1);
    assert!(vm.selected_list.get().unwrap().0.is_main(), "la liste affichee reste choisie");
    run(&vm.save_command);
    assert_eq!(bench.stored(1, 8, "default"), Some(2));
    assert_eq!(
        bench.store.state().grid.keys().filter(|key| key.0 == 7).count(),
        0,
        "rien n'est ecrit dans l'autre liste"
    );
}

#[test]
fn a_list_chosen_during_a_load_shows_its_own_grid() {
    let bench = Bench::new();
    let gate = bench.store.hold("grid");
    let vm = bench.vm.clone();
    radio_client_presentation::abstractions::start(async move { vm.load().await });
    settle();
    bench.show_list(1);
    settle();
    gate.notify_one();
    settle();
    assert!(bench.vm.is_grid_empty.get(), "la reponse tardive de l'ancienne liste est ecartee");
    assert_eq!(bench.vm.clocks.len(), 2, "deux lectures ne doublent pas les horloges");
}

#[test]
fn a_cell_changed_while_saving_stays_modified() {
    let bench = Bench::new();
    let vm = &bench.vm;
    bench.take_clock("MATIN");
    paint(vm, &bench.cell(1, 7));
    vm.copy_day_of(1);
    let gate = bench.store.hold("setgrid");
    vm.save_command.execute(&radio_ui::value::Value::Null);
    settle();
    vm.paste_day_to(2);
    let pasted = bench.dirty();
    assert!(pasted > 1);
    gate.notify_one();
    wait_until("la fin de l'enregistrement", || !vm.save_command.is_running());
    assert_eq!(bench.dirty(), pasted - 1, "ce qui n'a pas ete envoye reste a enregistrer");
    run(&vm.save_command);
    assert_eq!(bench.stored(2, 7, "default"), Some(2));
    assert_eq!(bench.dirty(), 0);
}

#[test]
fn a_failed_read_keeps_the_shown_grid() {
    let bench = Bench::new();
    bench.store.state().fail_on_read.insert("grid");
    load(&bench.vm);
    assert!(bench.vm.has_error.get());
    assert!(bench.status().starts_with("Grille indisponible"));
    assert_eq!(bench.vm.clocks.len(), 2);
    assert_eq!(bench.counts().len(), 2);
    assert_eq!(name(&bench.cell(1, 8)), "Standard");
}

#[test]
fn a_closed_grid_is_freed() {
    let bench = Bench::new();
    paint(&bench.vm, &bench.cell(1, 8));
    let weak = Rc::downgrade(&bench.vm);
    drop(bench);
    assert!(weak.upgrade().is_none());
}
