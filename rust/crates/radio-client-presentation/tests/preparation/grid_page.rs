//! Verification de la grille : heures sans horloge, horloges qui debordent, sequences manquantes, et choix de l'heure d'une exception.

use std::{rc::Rc, sync::Arc};

use radio_client_presentation::{
    programming::{GridIssue, GridPageViewModel},
    view_models::GridEditorViewModel,
};
use radio_contracts::{ClockSlotDto, ClockSlotKind};

use crate::{
    harness::wait,
    support::{MINUTE, ProgrammingStore, clock_slot, dialogs, key, run_with},
};

fn page(store: &Arc<ProgrammingStore>) -> Rc<GridPageViewModel> {
    let grid = GridEditorViewModel::new(store.clone(), dialogs(), 1);
    let page = GridPageViewModel::new(grid.clone());
    wait(async move { grid.load().await });
    page
}

fn texts(page: &GridPageViewModel) -> Vec<String> {
    page.issues.with(|issues| issues.iter().map(|issue| issue.text.clone()).collect())
}

#[test]
fn empty_hours_long_clocks_and_missing_sequences_are_listed_and_a_click_selects_their_cells() {
    let store = ProgrammingStore::new();
    {
        // Les remplissages de STD tirent dans la sequence de la case.
        let mut state = store.state();
        let keys: Vec<_> = state.grid.keys().cloned().collect();
        state.grid_sequences.extend(keys.into_iter().map(|key| (key, 11)));
    }
    let sure = page(&store);
    assert!(sure.is_valid.get(), "{:?}", texts(&sure));
    assert_eq!(
        sure.validation_text.get(),
        "Grille complète : chaque heure a une horloge à l'heure et sa séquence."
    );
    {
        let mut state = store.state();
        for hour in [0, 1, 2, 5] {
            state.grid.remove(&key(0, 1, hour, "default"));
        }
        state.grid.remove(&key(0, 0, 23, "default"));
        for hour in [8, 9] {
            state.grid.insert(key(0, 2, hour, "default"), 2);
            state.grid_sequences.remove(&key(0, 2, hour, "default"));
        }
        state.clocks[1].slots = vec![
            ClockSlotDto {
                duration_ms: Some(70 * MINUTE),
                ..clock_slot(20, 0, ClockSlotKind::VoiceTrack, "Pause")
            },
            ClockSlotDto {
                block: 1,
                ..clock_slot(21, 1, ClockSlotKind::Template, "Musique")
            },
        ];
    }
    let page = page(&store);
    assert!(!page.is_valid.get());
    let texts = texts(&page);
    assert_eq!(texts[0], "5 heures sans horloge : lundi 00:00–02:00, 05:00 · dimanche 23:00");
    assert!(texts[1].starts_with("Horloge MATIN : "), "{texts:?}");
    assert_eq!(texts[2], "Horloge MATIN : 2 cases sans séquence musicale");
    assert_eq!(page.validation_text.get(), "1 à corriger · 2 à vérifier");
    let first: Rc<GridIssue> = page.issues.get(0).unwrap();
    assert_eq!(first.severity_label(), "À CORRIGER");
    assert!(first.is_error() && first.has_advice());
    run_with(&page.select_issue_command, Some(first));
    assert_eq!(page.grid.selected_count.get(), 5);
    assert!(page.grid.cell(0, 23).is_selected.get());
}

#[test]
fn the_hour_of_an_exception_is_chosen_in_words() {
    let page = page(&ProgrammingStore::new());
    assert_eq!(page.hour_choices.len(), 25);
    assert_eq!(page.exception_hour().label, "Toute la journée");
    page.set_exception_hour(Some(page.hour_choices[10].clone()));
    assert_eq!(page.exception_hour().label, "09:00");
    assert_eq!(page.grid.new_exception_hour.get(), Some(9));
    page.set_exception_hour(None);
    assert_eq!(page.grid.new_exception_hour.get(), Some(9), "un null de la liste est ignore");
    let header = &page.day_buttons[0];
    assert_eq!((header.day_of_week, header.label.as_str()), (1, "LUN"));
    assert_eq!(header.tooltip(), "Lundi : choisir (ou laisser) les 24 heures");
}
