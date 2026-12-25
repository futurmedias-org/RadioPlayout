//! Onglet GRILLE du poste : touches, pinceau, exceptions, et ce qui passe d'un onglet a l'autre.

use radio_client_presentation::{programming::ProgrammingTab, view_models::DayValue};
use radio_contracts::sync_domains;

use crate::{
    harness::wait_until,
    rig::Rig,
    support::{find, run, run_with},
};

#[test]
fn grid_keyboard_selects_assigns_clears_copies_and_saves() {
    let rig = Rig::open(ProgrammingTab::Grid);
    let (page, grid) = (&rig.grid, &rig.grid.grid);
    assert_eq!((grid.rows.len(), grid.all_cells().count()), (24, 168));
    assert!(page.is_valid.get(), "la grille de demonstration est complete");

    run_with(&grid.select_only_command, grid.cell(1, 8));
    rig.press("Shift+Right");
    rig.press("Shift+Down");
    assert_eq!(grid.selected_count.get(), 4, "Maj+fleches etendent le rectangle");
    run_with(&grid.pick_brush_command, find(&grid.clock_legend, |item| item.code() == "STD"));
    assert_eq!(
        grid.cell(1, 8).clock_code.get(),
        "STD",
        "choisir le pinceau avec une selection l'affecte"
    );
    assert_eq!(grid.dirty_count.get(), 4);
    assert!(rig.is_unsaved(ProgrammingTab::Grid), "l'onglet porte « ● »");
    assert_eq!(rig.badge(), "●", "le rail aussi");
    assert_eq!(rig.prog.unsaved_text(), "Non enregistré : la grille (4 cases)");

    rig.press("Delete");
    assert!(!grid.cell(1, 8).has_clock(), "Suppr efface les cases choisies");
    assert!(!page.is_valid.get());
    let issues = page.issues.to_vec();
    assert!(
        issues
            .iter()
            .any(|issue| issue.is_error() && issue.text.starts_with("4 heures sans horloge"))
    );

    rig.press("Ctrl+C");
    assert!(grid.has_clipboard(), "Ctrl+C copie la journee de la case courante");
    run_with(&grid.select_only_command, grid.cell(3, 0));
    rig.press("Ctrl+V");
    assert!(!grid.cell(3, 8).has_clock(), "Ctrl+V colle la journee copiee");

    rig.press("Ctrl+B");
    assert!(grid.is_paint_mode.get());
    rig.press("Escape");
    assert!(!grid.is_paint_mode.get(), "Échap arrete d'abord le pinceau");

    rig.press("Ctrl+S");
    assert_eq!(grid.dirty_count.get(), 0, "{}", grid.status.get());
    assert_eq!(rig.badge(), "");
}

/// Les gestes de la souris, que la vue traduit en commandes : clic, Maj+clic, pinceau glisse.
#[test]
fn grid_cells_respond_to_the_mouse_and_the_paint_brush() {
    let rig = Rig::open(ProgrammingTab::Grid);
    let grid = &rig.grid.grid;
    grid.select_only(&grid.cell(2, 10));
    assert_eq!(grid.selected_count.get(), 1);
    assert!(grid.cell(2, 10).is_selected.get());
    grid.select_range(&grid.cell(4, 12), false);
    assert_eq!(grid.selected_count.get(), 9, "le rectangle depuis l'ancre (3 jours × 3 heures)");

    run_with(&grid.pick_brush_command, find(&grid.clock_legend, |item| item.code() == "NUIT"));
    run(&grid.toggle_paint_mode_command);
    for hour in [15, 16] {
        run_with(&grid.paint_command, grid.cell(6, hour));
        assert_eq!(grid.cell(6, hour).clock_code.get(), "NUIT");
    }
    run(&grid.revert_command);
    assert_eq!(grid.dirty_count.get(), 0);
}

#[test]
fn grid_exception_is_added_and_removed_after_confirmation() {
    let rig = Rig::open(ProgrammingTab::Grid);
    let (page, grid) = (&rig.grid, &rig.grid.grid);
    let before = grid.exceptions.len();
    let day = rig.post.now().date() + chrono::Days::new(5);
    grid.new_exception_date.set(DayValue(day));
    let eight = page.hour_choices.iter().find(|choice| choice.hour == Some(8)).unwrap();
    page.set_exception_hour(Some(eight.clone()));
    grid.new_exception_note.set("Direct");
    rig.run(&grid.add_exception_command);
    assert_eq!(grid.exceptions.len(), before + 1);
    let row = find(&grid.exceptions, |row| row.note() == "Direct");
    assert_eq!(row.hour_text, "08:00");
    rig.ask(&grid.remove_exception_command, row);
    rig.answer(true);
    assert_eq!(grid.exceptions.len(), before);
}

#[test]
fn clocks_tab_loads_once_and_the_grid_opens_a_clock_in_it() {
    let rig = Rig::open(ProgrammingTab::Log);
    let (grid, clocks) = (&rig.grid.grid, &rig.clocks);
    assert!(!clocks.loaded.get());
    rig.show(ProgrammingTab::Clocks);
    assert!(clocks.loaded.get());
    let count = clocks.clocks.len();
    assert!(count > 2);

    rig.show(ProgrammingTab::Grid);
    grid.selected_clock.set(Some(find(&grid.clocks, |clock| clock.code() == "MATIN")));
    run(&grid.edit_selected_clock_command);
    rig.rest();
    assert_eq!(rig.prog.selected_tab.get(), ProgrammingTab::Clocks);
    assert_eq!((clocks.code.get().as_str(), clocks.clocks.len()), ("MATIN", count));
    run(&clocks.go_to_grid_command);
    assert_eq!(rig.prog.selected_tab.get(), ProgrammingTab::Grid);

    // Un enregistrement d'horloge rafraichit la grille.
    clocks.name.set("Matinale bis");
    rig.run(&clocks.save_command);
    wait_until("la grille relue", || {
        grid.clocks.with(|items| items.iter().any(|clock| clock.name() == "Matinale bis"))
    });
}

/// L'horloge d'une case s'ouvre meme si l'onglet HORLOGES n'a jamais servi.
#[test]
fn the_grid_opens_a_clock_in_a_tab_never_shown() {
    let rig = Rig::open(ProgrammingTab::Grid);
    let grid = &rig.grid.grid;
    grid.selected_clock.set(Some(find(&grid.clocks, |clock| clock.code() == "NUIT")));
    run(&grid.edit_selected_clock_command);
    wait_until("l'horloge", || rig.clocks.code.get() == "NUIT");
    rig.rest();
    assert_eq!(
        rig.clocks.code.get(),
        "NUIT",
        "la premiere ouverture de l'onglet ne la remplace pas"
    );
}

#[test]
fn closing_asks_only_when_something_is_unsaved() {
    let rig = Rig::open(ProgrammingTab::Grid);
    let (grid, campaign) = (&rig.grid.grid, &rig.campaigns.campaign);
    assert!(!rig.prog.has_unsaved_changes() && !rig.post.shell.needs_close_confirmation());
    assert_eq!(rig.close_window(false), (true, None));

    let own = grid.cell(1, 8).clock_id.get();
    grid.selected_clock.set(Some(find(&grid.clocks, |clock| clock.id() != own)));
    run_with(&grid.paint_command, grid.cell(1, 8));
    assert!(rig.prog.has_unsaved_changes());
    let (closed, asked) = rig.close_window(false);
    assert!(!closed);
    assert_eq!(asked.unwrap().question, "Quitter sans enregistrer la programmation ?");
    assert!(rig.close_window(true).0);
    run(&grid.revert_command);
    assert!(!rig.prog.has_unsaved_changes());

    // Une campagne en cours de saisie compte aussi.
    rig.show(ProgrammingTab::Campaigns);
    campaign.name.set("Soldes");
    assert!(campaign.is_dirty.get());
    let (closed, asked) = rig.close_window(false);
    assert!(!closed);
    assert_eq!(
        asked.unwrap().detail,
        "Non enregistré : la campagne « Soldes ». Ces modifications seront perdues."
    );
}

/// Une liste d'ecran ajoutee ailleurs : la grille affichee la relit, ses modifications restent.
#[test]
fn a_change_elsewhere_reloads_a_clean_tab_and_only_flags_a_modified_one() {
    let rig = Rig::open(ProgrammingTab::Grid);
    let grid = &rig.grid.grid;
    let night = rig.stored_clock(3);
    let rename = |name: &str| {
        rig.save_clock(radio_contracts::ClockDto {
            name: name.to_owned(),
            ..night.clone()
        });
        rig.post.session.sync.notify([sync_domains::CLOCKS]);
        rig.rest();
        grid.clocks.with(|clocks| clocks.iter().any(|clock| clock.name() == name))
    };
    assert!(rename("Nuit (ailleurs)"));
    run_with(&grid.select_only_command, grid.cell(1, 12));
    let other = grid.cell(1, 12).sequence_id.get();
    grid.set_selected_sequence(Some(find(&grid.sequences, |s| s.id.is_some() && s.id != other)));
    run(&grid.assign_sequence_command);
    assert_eq!(grid.dirty_count.get(), 1);
    assert!(!rename("Nuit (encore)"), "une grille modifiee n'est pas relue");
    assert_eq!(grid.dirty_count.get(), 1);
    run(&grid.revert_command);
    wait_until("la relecture differee", || {
        grid.clocks
            .with(|clocks| clocks.iter().any(|clock| clock.name() == "Nuit (encore)"))
    });
}
