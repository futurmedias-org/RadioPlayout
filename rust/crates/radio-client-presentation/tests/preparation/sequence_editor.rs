//! Onglet SÉQUENCES : liste, blocs, ajout d'une categorie, glisser-deposer, enregistrement, qui s'en sert.

use std::{rc::Rc, sync::Arc};

use radio_client_core::Error;
use radio_client_presentation::{
    services::StubDialogService,
    view_models::{
        CategoryTreeRow, SequenceBlockViewModel, SequenceEditorViewModel, SequenceSlotViewModel, sequence_editor_view_model::blocks_text,
    },
};

use crate::{
    harness::wait,
    support::{ProgrammingStore, can, dialogs, find, key, run, run_with, seen},
};

type Block = Rc<SequenceBlockViewModel>;
type Slot = Rc<SequenceSlotViewModel>;

pub struct Bench {
    pub vm: Rc<SequenceEditorViewModel>,
    pub store: Arc<ProgrammingStore>,
    pub dialogs: Rc<StubDialogService>,
}

impl Bench {
    pub fn with(store: Arc<ProgrammingStore>) -> Self {
        let dialogs = dialogs();
        let vm = SequenceEditorViewModel::new(store.clone(), dialogs.clone(), 1);
        let bench = Self { vm, store, dialogs };
        bench.load();
        bench
    }

    pub fn new() -> Self {
        Self::with(ProgrammingStore::new())
    }

    pub fn load(&self) {
        let vm = self.vm.clone();
        wait(async move { vm.load().await });
    }

    pub fn codes(&self) -> Vec<String> {
        self.vm
            .sequences
            .with(|items| items.iter().map(|item| item.code().to_owned()).collect())
    }

    pub fn select(&self, code: &str) {
        self.vm.selected.set(Some(find(&self.vm.sequences, |item| item.code() == code)));
    }

    pub fn selected(&self) -> Option<String> {
        self.vm.selected.get().map(|item| item.code().to_owned())
    }

    pub fn status(&self) -> String {
        self.vm.status.get()
    }

    fn block(&self, index: usize) -> Block {
        self.vm.blocks.get(index).unwrap()
    }

    /// Categorie du volet, dossiers et natures compris.
    fn row(&self, code: &str) -> Rc<CategoryTreeRow> {
        let rows = self.vm.category_panel.all_rows();
        rows.into_iter().find(|row| row.code() == code).unwrap()
    }

    fn add(&self, block: &Block, code: &str) {
        self.vm
            .insert_category(block, block.slots.len(), self.row(code).category())
            .unwrap();
    }

    fn saves(&self) -> usize {
        self.store.called("savetemplate")
    }
}

fn slot(block: &Block, index: usize) -> Slot {
    block.slots.get(index).unwrap()
}

#[test]
fn load_lists_sequences_sorted_music_categories_first_and_shows_the_first_sequence_by_blocks() {
    let bench = Bench::new();
    let vm = &bench.vm;
    assert!(vm.loaded.get());
    assert_eq!(bench.codes(), ["JOURNEE", "NUIT"]);
    assert_eq!(bench.status(), "2 séquences · 4 catégories");
    assert_eq!(bench.selected().as_deref(), Some("JOURNEE"));
    assert_eq!(vm.title(), "Séquence JOURNEE");
    let titles: Vec<_> = vm.blocks.to_vec().iter().map(|block| block.title()).collect();
    assert_eq!(titles, ["Bloc 1", "Bloc 2"]);
    let first = bench.block(0);
    assert_eq!(first.summary(), "HIT › GOLD");
    assert_eq!(slot(&first, 0).name, "Hits");
    assert_eq!(slot(&first, 0).color(), Some("#E8A33D"));
    assert_eq!(bench.block(1).summary(), "GOLD");
    assert_eq!(vm.slot_count(), 3);
    assert!(!vm.is_dirty.get(), "afficher une sequence ne la modifie pas");
    assert!(!can(&vm.save_command));
}

#[test]
fn editing_blocks_marks_dirty_and_save_renumbers_positions_block_by_block() {
    let bench = Bench::new();
    let vm = &bench.vm;
    let (saved, _guard) = seen(&vm.saved);
    let first = bench.block(0);
    bench.add(&first, "JINGLE");
    assert_eq!(first.summary(), "HIT › GOLD › JINGLE");
    run_with(&vm.move_slot_up_command, first.slots.get(2));
    assert_eq!(first.summary(), "HIT › JINGLE › GOLD");
    run_with(&vm.move_slot_up_command, first.slots.get(0));
    assert_eq!(first.summary(), "HIT › JINGLE › GOLD", "deja en tete : rien ne bouge");
    run_with(&vm.remove_slot_command, first.slots.get(2));
    assert_eq!(first.summary(), "HIT › JINGLE");
    run(&vm.add_block_command);
    assert_eq!(bench.block(2).number, 3);
    bench.add(&bench.block(2), "ALBUM");
    assert!(vm.is_dirty.get());
    assert_eq!(vm.dirty_text(), "NON ENREGISTRÉE");
    vm.name.set("Journée semaine");

    run(&vm.save_command);
    assert!(!vm.has_error.get(), "{}", bench.status());
    assert_eq!(saved.borrow().len(), 1);
    let templates = bench.store.state().templates.clone();
    let dto = templates.iter().find(|dto| dto.code == "JOURNEE").unwrap();
    assert_eq!(dto.id, 11, "meme sequence, pas une nouvelle");
    assert_eq!(dto.name, "Journée semaine");
    let slots: Vec<_> = dto
        .slots
        .iter()
        .map(|s| (s.block, s.position, s.label.as_deref().unwrap(), s.source.category_id.unwrap()))
        .collect();
    assert_eq!(
        slots,
        [(1, 0, "HIT", 1), (1, 1, "JINGLE", 3), (2, 2, "GOLD", 2), (3, 3, "ALBUM", 4)]
    );
    assert!(!vm.is_dirty.get());
    assert_eq!(vm.selected.get().unwrap().name(), "Journée semaine");
    assert!(bench.status().contains("3 blocs, 4 catégories"));
}

#[test]
fn new_and_duplicate_create_sequences_and_validation_blocks_empty_or_unnamed_ones() {
    let bench = Bench::new();
    let vm = &bench.vm;
    run(&vm.new_command);
    assert!(vm.is_new.get());
    assert_eq!(vm.title(), "Nouvelle séquence");
    assert_eq!(vm.blocks.len(), 1);
    assert!(bench.block(0).number == 1 && bench.block(0).is_empty());
    assert!(!can(&vm.duplicate_command), "rien a dupliquer");
    vm.code.set("matin");
    vm.name.set("Matinale");
    run(&vm.save_command);
    assert!(vm.has_error.get());
    assert!(bench.status().contains("au moins une catégorie"));
    assert_eq!(bench.saves(), 0);

    bench.add(&bench.block(0), "HIT");
    run(&vm.add_block_command);
    bench.dialogs.answer.set(false);
    run(&vm.save_command);
    assert_eq!(bench.dialogs.asked.borrow().last().unwrap(), "Enregistrer sans le bloc 2 ?");
    assert_eq!(bench.saves(), 0);
    bench.dialogs.answer.set(true);
    run(&vm.save_command);
    assert!(!vm.has_error.get(), "{}", bench.status());
    let matin = |code: &str| {
        let templates = &bench.store.state().templates;
        templates.iter().find(|dto| dto.code == code).cloned().unwrap()
    };
    let first = matin("MATIN");
    assert_eq!(first.slots.iter().map(|slot| slot.block).collect::<Vec<_>>(), [1]);
    assert_eq!(bench.codes(), ["JOURNEE", "MATIN", "NUIT"], "inseree dans l'ordre des codes");
    assert!(!vm.is_new.get());
    assert_eq!(bench.selected().as_deref(), Some("MATIN"));

    // Dupliquer : copie sans identifiants, code a saisir, nom suffixe.
    run(&vm.duplicate_command);
    assert!(vm.is_new.get());
    assert_eq!(vm.code.get(), "");
    assert_eq!(vm.name.get(), "Matinale (copie)");
    assert_eq!(slot(&bench.block(0), 0).id, 0);
    vm.notes.set("à nommer");
    run(&vm.save_command);
    assert!(bench.status().contains("code"));
    assert!(vm.has_error.get());
    vm.code.set("MATIN2");
    run(&vm.save_command);
    assert_ne!(matin("MATIN2").id, first.id);

    // Changer de sequence avec des modifications en cours demande confirmation ; Annuler restaure.
    vm.name.set("changé");
    bench.dialogs.answer.set(false);
    bench.select("NUIT");
    assert_eq!(vm.code.get(), "MATIN2", "changement refuse");
    run(&vm.duplicate_command);
    assert!(
        !vm.is_new.get() && vm.name.get() == "changé",
        "dupliquer demande aussi, et ne perd rien"
    );
    assert_eq!(bench.selected().as_deref(), Some("MATIN2"));
    run(&vm.revert_command);
    assert_eq!(vm.name.get(), "Matinale (copie)");
    assert!(!vm.is_dirty.get());
    bench.dialogs.answer.set(true);
    bench.select("NUIT");
    assert_eq!(vm.code.get(), "NUIT");
    assert_eq!(vm.notes.get(), "gold");
}

#[test]
fn usage_names_the_clocks_and_blocks_that_play_the_sequence_and_the_grid_cells() {
    let store = ProgrammingStore::new();
    for hour in [10, 11, 12] {
        store.state().grid_sequences.insert(key(0, 1, hour, "default"), 11);
    }
    let bench = Bench::with(store.clone());
    let vm = &bench.vm;
    assert_eq!(bench.selected().as_deref(), Some("JOURNEE"));
    assert_eq!(vm.usage_text.get(), "Utilisée par STD (blocs 1 et 2) · 3 cases de la grille");
    assert!(!vm.is_unused.get());
    assert!(vm.blocks.to_vec().iter().all(|block| block.usage_text.get() == "joué par STD"));
    run(&vm.add_block_command);
    let third = bench.block(2);
    assert_eq!(third.usage_text.get(), "aucune horloge ne joue ce bloc");
    assert!(third.is_unused.get());
    assert_eq!(third.count_text(), "aucune catégorie");

    let bench = Bench::with(store);
    bench.select("NUIT");
    assert!(bench.vm.usage_text.get().starts_with("Utilisée par aucune case de la grille"));
    assert!(bench.vm.is_unused.get());
    assert!(
        bench.vm.blocks.to_vec().iter().all(|block| block.usage_text.get().is_empty()),
        "rien a dire par bloc quand la sequence n'est nulle part"
    );
    assert_eq!(blocks_text(&[1, 2, 3]), "blocs 1, 2 et 3");
    assert_eq!(blocks_text(&[2]), "bloc 2");
}

#[test]
fn drag_and_drop_moves_a_category_within_its_block_or_to_another_block() {
    let bench = Bench::new();
    let vm = &bench.vm;
    let (first, second) = (bench.block(0), bench.block(1));
    let hit = slot(&first, 0);
    assert_eq!(
        vm.move_slot_to(&hit, &first, 2),
        Some(hit),
        "sous la derniere ligne du meme bloc : en fin de bloc"
    );
    assert_eq!(first.summary(), "GOLD › HIT");
    assert_eq!(
        vm.move_slot_to(&slot(&first, 0), &first, 0),
        None,
        "deja a cette place : rien ne bouge"
    );
    let moved = vm.move_slot_to(&slot(&first, 1), &second, 0).unwrap();
    assert_eq!(moved.block(), Some(second.clone()));
    assert_eq!(moved.label, "HIT");
    assert_eq!(first.summary(), "GOLD");
    assert_eq!(second.summary(), "HIT › GOLD");
    assert!(vm.is_dirty.get());
    assert_eq!(vm.slot_count(), 3);

    bench.dialogs.answer.set(false);
    run_with(&vm.remove_block_command, Some(second.clone()));
    assert_eq!(vm.blocks.len(), 2);
    {
        let asked = bench.dialogs.confirmations.borrow();
        assert_eq!(asked.last().unwrap().question, "Supprimer le bloc 2 et ses 2 catégories ?");
        assert_eq!(asked.last().unwrap().verb, "Supprimer le bloc");
    }
    bench.dialogs.answer.set(true);
    run_with(&vm.remove_block_command, Some(second));
    assert_eq!(vm.blocks.len(), 1);
    run_with(&vm.remove_block_command, Some(first));
    assert_eq!(bench.status(), "Une séquence garde au moins un bloc");
}

#[test]
fn save_errors_keep_the_edits_and_are_shown() {
    let bench = Bench::new();
    bench.vm.name.set("X");
    bench.store.state().fail_on_save = Some(Error::InvalidOperation("base injoignable".to_owned()));
    run(&bench.vm.save_command);
    assert!(bench.vm.has_error.get());
    assert!(bench.status().contains("injoignable"));
    assert!(bench.vm.is_dirty.get());
    assert_eq!(bench.vm.name.get(), "X");
}

// ---------------------------------------------------------------------- ajout d'une categorie

#[test]
fn the_add_window_says_where_the_category_goes_and_puts_it_there() {
    let bench = Bench::new();
    let vm = &bench.vm;
    let (first, picker) = (bench.block(0), vm.add_picker.clone());
    let (added, _guard) = seen(&vm.slot_added);
    run_with(&vm.open_add_command, Some(first.clone()));
    assert!(picker.is_open.get());
    assert_eq!(vm.add_title(), "Ajouter une catégorie au bloc 1");
    assert_eq!(vm.add_where_text(), "En fin de bloc, en 3e position.");
    assert_eq!(vm.add_button_text(), "Ajouter au bloc 1");
    picker.search.set("titres d'album");
    run(&picker.accept_active_command);
    assert!(!picker.is_open.get());
    assert_eq!(first.summary(), "HIT › GOLD › ALBUM");
    assert_eq!(bench.status(), "ALBUM ajouté au bloc 1, en 3e position");
    assert_eq!(*added.borrow(), [slot(&first, 2)]);

    // Inser : apres la categorie choisie.
    run_with(&vm.open_add_after_command, first.slots.get(0));
    assert_eq!(vm.add_where_text(), "Après HIT, en 2e position.");
    run(&vm.close_add_command);
    assert_eq!(vm.add_title(), "Ajouter une catégorie");
    assert_eq!(vm.add_where_text(), "");
    vm.open_add_at(&first, 0);
    assert_eq!(vm.add_where_text(), "En tête du bloc.");

    // Une autre sequence s'affiche : la fenetre visait un bloc qui n'est plus la.
    run(&vm.revert_command);
    assert!(!picker.is_open.get());
    assert_eq!(vm.slot_count(), 3);
}

#[test]
fn the_panel_adds_after_the_current_category_or_at_the_end_and_can_start_a_block() {
    let bench = Bench::new();
    let vm = &bench.vm;
    let (first, second) = (bench.block(0), bench.block(1));
    let pick = |code: &str| run_with(&vm.category_panel.pick_command, Some(bench.row(code)));
    pick("ALBUM");
    assert_eq!(second.summary(), "GOLD › ALBUM", "sans categorie choisie : en fin du dernier bloc");
    vm.set_current_slot(first.slots.get(0));
    pick("ALBUM");
    assert_eq!(first.summary(), "HIT › ALBUM › GOLD");
    // Retiree, elle n'est plus la cible.
    run_with(&vm.remove_slot_command, first.slots.get(0));
    assert_eq!(vm.current_slot(), None);
    pick("HIT");
    assert_eq!(second.summary(), "GOLD › ALBUM › HIT");

    let slot = vm.add_block_with(bench.row("JINGLE").category()).unwrap();
    assert_eq!(slot.block_number, 3);
    assert_eq!(bench.block(2).summary(), "JINGLE");
    assert_eq!(bench.status(), "Bloc 3 ajouté avec JINGLE");
}

// ---------------------------------------------------------------------- relectures

#[test]
fn a_block_of_a_sequence_no_longer_shown_is_not_removed_after_the_question() {
    let bench = Bench::new();
    let old = bench.block(1);
    bench.vm.name.set("X");
    run(&bench.vm.revert_command);
    run_with(&bench.vm.remove_block_command, Some(old));
    assert_eq!(bench.vm.blocks.len(), 2);
    assert!(!bench.vm.is_dirty.get(), "une question tardive ne modifie pas la sequence affichee");
}

#[test]
fn a_closed_editor_is_freed() {
    let bench = Bench::new();
    run_with(&bench.vm.open_add_command, Some(bench.block(0)));
    let (vm, block) = (Rc::downgrade(&bench.vm), Rc::downgrade(&bench.block(0)));
    drop(bench);
    assert!(vm.upgrade().is_none());
    assert!(block.upgrade().is_none());
}
