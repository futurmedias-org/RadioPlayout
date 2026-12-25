//! Un poste reste ouvert des semaines : ni les relectures, ni un creneau retire, ni une station fermee ne laissent rien.

use std::rc::{Rc, Weak};

use radio_client_presentation::programming::ProgrammingTab;
use radio_contracts::sync_domains;
use radio_ui::{model::Dispatcher, value::Value};

use crate::{
    harness::wait_until,
    rig::{Rig, from_field},
    support::run,
};

#[track_caller]
fn dead<T>(what: &str, object: &Weak<T>) {
    // Un appel en cours sur un autre fil finit d'abord.
    wait_until(what, || {
        Dispatcher::advance(std::time::Duration::from_secs(60));
        object.strong_count() == 0
    });
}

/// Se sert de chaque onglet, et laisse des modifications.
fn use_every_tab(rig: &Rig) {
    let (clocks, grid, sequences) = (&rig.clocks, &rig.grid.grid, &rig.sequences);
    rig.show(ProgrammingTab::Clocks);
    rig.open_clock(4);
    let condition = rig.condition();
    let case = condition.branches.get(0).unwrap();
    case.picker.open();
    case.category_picker().open();
    rig.type_and_stay(from_field(&case, "18:30"));
    rig.slot(0).item_picker.open();
    rig.slot(0).category_picker().open();
    run(&clocks.duplicate_slot_command);
    rig.show(ProgrammingTab::Grid);
    grid.open_context(&grid.cell(1, 8));
    run(&grid.clear_cells_command);
    run(&grid.add_exception_command);
    rig.show(ProgrammingTab::Sequences);
    let block = sequences.blocks.get(0).unwrap();
    sequences.set_current_slot(block.slots.get(0));
    sequences.open_add_at(&block, 0);
    rig.show(ProgrammingTab::Rules);
    rig.rules.artist_separation_min.set(5);
    rig.show(ProgrammingTab::Campaigns);
    rig.run(&rig.campaigns.campaign.report_command);
}

#[test]
fn closing_the_station_frees_every_page() {
    let rig = Rig::open(ProgrammingTab::Log);
    use_every_tab(&rig);
    let (slot, row) = (Rc::downgrade(&rig.slot(0)), Rc::downgrade(&rig.grid.grid.rows[0]));
    let block = Rc::downgrade(&rig.sequences.blocks.get(0).unwrap());
    let category = Rc::downgrade(&rig.rules.categories.get(0).unwrap());
    let campaign = Rc::downgrade(&rig.campaigns.campaign);
    let grid_editor = Rc::downgrade(&rig.grid.grid);
    let (prog, grid) = (Rc::downgrade(&rig.prog), Rc::downgrade(&rig.grid));
    let (clocks, sequences) = (Rc::downgrade(&rig.clocks), Rc::downgrade(&rig.sequences));
    let (rules, campaigns) = (Rc::downgrade(&rig.rules), Rc::downgrade(&rig.campaigns));
    rig.post.close();
    drop(rig);
    dead("l'ecran", &prog);
    dead("la page de la grille", &grid);
    dead("la grille", &grid_editor);
    dead("une rangee de la grille", &row);
    dead("les horloges", &clocks);
    dead("un creneau", &slot);
    dead("les sequences", &sequences);
    dead("un bloc", &block);
    dead("les regles", &rules);
    dead("une categorie", &category);
    dead("la page des campagnes", &campaigns);
    dead("les campagnes", &campaign);
}

#[test]
fn what_a_reload_or_a_gesture_replaces_is_freed() {
    let rig = Rig::weekend();
    let condition = rig.condition();
    let (slot, case) = (Rc::downgrade(&condition), Rc::downgrade(&condition.branches.get(0).unwrap()));
    drop(condition);
    let row = Rc::downgrade(&rig.clocks.clocks.get(0).unwrap());
    rig.show(ProgrammingTab::Sequences);
    let block = Rc::downgrade(&rig.sequences.blocks.get(0).unwrap());
    rig.show(ProgrammingTab::Grid);
    let legend = Rc::downgrade(&rig.grid.grid.clock_legend.get(0).unwrap());
    rig.show(ProgrammingTab::Campaigns);
    let item = Rc::downgrade(&rig.campaigns.items.get(0).unwrap());
    for tab in [
        ProgrammingTab::Clocks,
        ProgrammingTab::Sequences,
        ProgrammingTab::Grid,
        ProgrammingTab::Campaigns,
    ] {
        let sync = &rig.post.session.sync;
        sync.notify([
            sync_domains::CLOCKS,
            sync_domains::SEQUENCES,
            sync_domains::GRID,
            sync_domains::CAMPAIGNS,
        ]);
        rig.show(tab);
    }
    dead("un creneau relu", &slot);
    dead("un cas relu", &case);
    dead("une horloge relue", &row);
    dead("un bloc relu", &block);
    dead("une legende relue", &legend);
    dead("une campagne relue", &item);

    rig.show(ProgrammingTab::Clocks);
    rig.open_clock(4);
    let removed = Rc::downgrade(&rig.condition());
    assert!(rig.clocks.remove_slot_command.execute(&Value::Null));
    dead("un creneau retire", &removed);
}
