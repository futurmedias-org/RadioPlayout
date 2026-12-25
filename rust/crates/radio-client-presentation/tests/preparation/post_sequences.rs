//! Onglet SÉQUENCES du poste : touches, arbre des categories, fenetre d'ajout, enregistrement.

use std::rc::Rc;

use radio_client_presentation::{
    programming::ProgrammingTab,
    view_models::{CategoryTreePickerViewModel, CategoryTreeRow, SequenceBlockViewModel, SequenceSlotViewModel},
};

use crate::{
    rig::Rig,
    support::{run, run_with},
};

type Block = Rc<SequenceBlockViewModel>;

fn names(picker: &CategoryTreePickerViewModel) -> Vec<String> {
    picker.rows.with(|rows| rows.iter().map(|row| row.name()).collect())
}

fn row(picker: &CategoryTreePickerViewModel, name: &str) -> Rc<CategoryTreeRow> {
    picker.all_rows().into_iter().find(|row| row.name() == name).unwrap()
}

fn labels(block: &Block) -> Vec<String> {
    block.slots.with(|slots| slots.iter().map(|slot| slot.label.clone()).collect())
}

fn last(block: &Block) -> Rc<SequenceSlotViewModel> {
    block.slots.to_vec().pop().unwrap()
}

impl Rig {
    fn block(&self, index: usize) -> Block {
        self.sequences.blocks.get(index).unwrap()
    }
}

#[test]
fn sequence_categories_are_added_reordered_and_saved() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    let code = sequences.code.get();
    assert!(!code.is_empty());
    let block = rig.block(0);
    let count = block.slots.len();
    let gold = row(&sequences.category_panel, "Gold");
    let added = sequences.insert_category(&block, count, gold.category()).unwrap();
    sequences.set_current_slot(Some(added.clone()));
    rig.press("Ctrl+Up");
    assert_eq!(labels(&block)[count - 1], "GOLD", "Ctrl+↑ monte la categorie dans son bloc");
    assert!(rig.is_unsaved(ProgrammingTab::Sequences));
    assert_eq!(rig.prog.unsaved_text(), format!("Non enregistré : la séquence {code}"));
    rig.press("Ctrl+S");
    assert!(!sequences.is_dirty.get());
    let status = sequences.status.get();
    assert!(status.starts_with(&format!("Séquence {code} enregistrée")), "{status}");
}

#[test]
fn the_panel_ranks_categories_by_parent_shows_music_first_and_the_other_kinds_on_demand() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let tree = &rig.sequences.category_panel;
    assert_eq!(
        names(tree),
        [
            "Décennies",
            "Genres",
            "Gold",
            "Hits",
            "Nouveautés",
            "Récurrents",
            "Super hits",
            "_Corbeille"
        ]
    );
    assert!(tree.rows.to_vec().iter().all(|row| row.level() == 0 && row.is_music()));
    let genres = row(tree, "Genres");
    assert!(genres.is_expandable.get());
    assert_eq!(tree.summary.get(), "15 catégories de musique · 5 autres avec « Toutes »");
    run_with(&tree.toggle_expand_command, genres.clone());
    assert!(genres.is_expanded.get());
    run_with(&tree.toggle_expand_command, row(tree, "Électro"));
    let levels: Vec<_> = tree.rows.to_vec().iter().map(|row| (row.name(), row.level())).collect();
    let wanted = [
        ("Genres", 0),
        ("Électro", 1),
        ("Club", 2),
        ("Deep house", 2),
        ("Pop française", 1),
        ("Gold", 0),
    ];
    let mut found = levels.iter().filter(|(name, _)| wanted.iter().any(|(known, _)| known == name));
    assert!(
        wanted
            .iter()
            .all(|(name, level)| found.next() == Some(&((*name).to_owned(), *level))),
        "{levels:?}"
    );

    tree.set_is_all(true);
    assert!(tree.show_all.get());
    for (name, label) in [("Pubs", "PUB"), ("Bruitages", "JIN"), ("Gold", "MUS")] {
        assert!(names(tree).iter().any(|shown| shown == name));
        assert_eq!(row(tree, name).type_label(), label);
    }
    tree.set_is_music_only(true);
    assert!(tree.rows.to_vec().iter().all(|row| row.is_music()), "retour à la musique seule");
}

#[test]
fn the_add_window_searches_unfolds_the_folders_with_a_result_and_enter_takes_it() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    let (block, picker) = (rig.block(0), &sequences.add_picker);
    let count = block.slots.len();
    run_with(&sequences.open_add_command, block.clone());
    assert!(picker.is_open.get());
    assert_eq!(sequences.add_title(), "Ajouter une catégorie au bloc 1");
    assert_eq!(sequences.add_where_text(), format!("En fin de bloc, en {}e position.", count + 1));
    assert_eq!(picker.rows.len(), 8, "les dossiers de musique, repliés");

    picker.search.set("club");
    assert_eq!(names(picker), ["Genres", "Électro", "Club"]);
    let rows = picker.rows.to_vec();
    assert!(
        rows.iter().all(|row| row.is_dimmed.get() == (row.name() != "Club")),
        "les parents situent le résultat"
    );
    assert_eq!(picker.selected.get().unwrap().name(), "Club");
    assert_eq!(picker.summary.get(), "1 catégorie trouvée");
    let (added, _on_added) = crate::support::seen(&sequences.slot_added);
    run(&picker.accept_active_command);
    assert!(!picker.is_open.get());
    assert_eq!((block.slots.len(), last(&block).label.as_str()), (count + 1, "CLUB"));
    assert_eq!(*added.borrow(), [last(&block)], "la vue y pose le clavier");
    assert_eq!(sequences.status.get(), format!("CLUB ajouté au bloc 1, en {}e position", count + 1));
    assert!(sequences.is_dirty.get());
}

#[test]
fn down_then_enter_takes_the_active_result_and_the_music_filter_points_to_all() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    let block = sequences.blocks.to_vec().pop().unwrap();
    let picker = &sequences.add_picker;
    run_with(&sequences.open_add_command, block.clone());
    picker.search.set("annees");
    assert_eq!(names(picker), ["Décennies", "Années 80", "Années 90", "Années 2000"]);
    assert_eq!(picker.selected.get().unwrap().name(), "Années 80");
    picker.move_selection(1);
    run(&picker.accept_active_command);
    assert_eq!(last(&block).label, "ANNEES90");

    // Une recherche hors musique : le selecteur dit ou regarder.
    run_with(&sequences.open_add_command, block.clone());
    picker.search.set("impact");
    assert!(picker.has_no_match.get() && picker.others_have_matches.get());
    assert_eq!(
        picker.no_match_text.get(),
        "Rien en musique pour « impact » : 1 catégorie dans les autres natures (« Toutes »)."
    );
    picker.set_is_all(true);
    assert_eq!(names(picker), ["Bruitages", "Impacts"]);
    assert_eq!(picker.selected.get().unwrap().name(), "Impacts");
    run(&picker.accept_active_command);
    assert_eq!(last(&block).label, "IMPACTS");

    let count = block.slots.len();
    run_with(&sequences.open_add_command, block.clone());
    picker.search.set("gold");
    run(&picker.clear_search_command);
    assert!(picker.search.get().is_empty() && picker.is_open.get());
    run(&sequences.close_add_command);
    assert!(!picker.is_open.get());
    assert_eq!(block.slots.len(), count);
}

#[test]
fn a_double_click_in_the_tree_takes_the_category_and_arrows_fold_and_unfold() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    let (block, picker) = (rig.block(0), &sequences.add_picker);
    sequences.open_add_at(&block, 0);
    assert_eq!(sequences.add_where_text(), "En tête du bloc.");
    let active = || picker.selected.get().unwrap();
    picker.selected.set(Some(row(picker, "Décennies")));
    assert!(picker.right() && active().is_expanded.get());
    assert!(picker.right());
    assert_eq!(active().name(), "Années 80");
    assert!(picker.left());
    assert_eq!(active().name(), "Décennies");
    assert!(picker.left() && !active().is_expanded.get());
    assert!(!names(picker).contains(&"Années 80".to_owned()));
    run_with(&picker.pick_command, row(picker, "Gold"));
    assert!(!picker.is_open.get());
    assert_eq!(labels(&block)[0], "GOLD", "en tête du bloc, comme annoncé");
}

/// Ce que fait la vue quand une categorie est lachee : au trait, en fin de bloc, sur « Ajouter un bloc ».
#[test]
fn a_category_dragged_from_the_panel_lands_in_the_block_at_the_line() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    let of = |name| row(&sequences.category_panel, name).category().clone();
    let block = rig.block(0);
    let mut expected = labels(&block);
    expected.insert(1, "GOLD".to_owned());
    sequences.insert_category(&block, 1, &of("Gold"));
    assert_eq!(labels(&block), expected);
    assert!(sequences.is_dirty.get());
    assert_eq!(sequences.status.get(), "GOLD ajouté au bloc 1, en 2e position");
    let second = rig.block(1);
    sequences.insert_category(&second, second.slots.len(), &of("Nouveautés"));
    assert_eq!(last(&second).label, "NEW");
    let blocks = sequences.blocks.len();
    sequences.add_block_with(&of("Récurrents"));
    assert_eq!(sequences.blocks.len(), blocks + 1);
    assert_eq!(labels(&rig.block(blocks)), ["RECURRENT"]);
}

#[test]
fn a_category_of_a_block_is_dragged_by_its_grip_to_another_block() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let (from, to) = (rig.block(0), rig.block(1));
    let moving = from.slots.get(0).unwrap();
    let (left, reached) = (from.slots.len(), to.slots.len());
    rig.sequences.move_slot_to(&moving, &to, 1).unwrap();
    assert_eq!((from.slots.len(), to.slots.len()), (left - 1, reached + 1));
    assert_eq!(labels(&to)[1], moving.label);
    assert!(rig.sequences.is_dirty.get());
}

#[test]
fn the_keyboard_adds_moves_and_removes_and_the_sequence_saves_the_same_way() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    let (code, block, picker) = (sequences.code.get(), rig.block(0), &sequences.add_picker);
    let first = block.slots.get(0).unwrap();
    let take = |search: &str| {
        picker.search.set(search);
        run(&picker.accept_active_command);
    };
    sequences.set_current_slot(Some(first.clone()));
    rig.press("Insert");
    assert!(picker.is_open.get(), "Inser ouvre la fenêtre d'ajout");
    assert_eq!(sequences.add_where_text(), format!("Après {}, en 2e position.", first.label));
    // Suppr dans la recherche ne retire rien du bloc derriere.
    let count = block.slots.len();
    rig.type_key("Delete", true);
    assert_eq!(block.slots.len(), count);
    take("pop fr");
    let added = block.slots.get(1).unwrap();
    assert_eq!(added.label, "POPFR");

    let place = || block.slots.index_of(&added);
    sequences.set_current_slot(Some(added.clone()));
    rig.press("Ctrl+Down");
    assert_eq!(place(), Some(2));
    rig.press("Ctrl+Up");
    rig.press("Ctrl+Up");
    assert_eq!(place(), Some(0));
    rig.press("Insert");
    take("deep");
    assert_eq!(labels(&block)[1], "DEEP");
    rig.press("Delete");
    assert_eq!(place(), None);
    assert!(sequences.current_slot().is_none());

    // Les touches de l'arbre du volet ne visent pas la case choisie.
    sequences.set_current_slot(block.slots.get(0));
    sequences.picker_has_focus.set(true);
    let count = block.slots.len();
    rig.press("Delete");
    assert_eq!(block.slots.len(), count);
    let panel = &sequences.category_panel;
    panel.selected.set(Some(row(panel, "Gold")));
    run(&panel.accept_active_command);
    assert_eq!(labels(&block)[..2], ["DEEP", "GOLD"], "après la categorie choisie d'un bloc");
    sequences.picker_has_focus.set(false);

    let blocks = sequences.blocks.to_vec();
    let expected: Vec<_> = blocks
        .iter()
        .flat_map(|block| {
            let slots = block.slots.to_vec().into_iter();
            slots.map(|slot| (block.number, slot.source.category_id)).collect::<Vec<_>>()
        })
        .collect();
    rig.press("Ctrl+S");
    assert!(
        !sequences.has_error.get() && !sequences.is_dirty.get(),
        "{}",
        sequences.status.get()
    );
    let mut stored = rig.stored_sequence(&code).slots;
    stored.sort_by_key(|slot| slot.position);
    let read: Vec<_> = stored.iter().map(|slot| (slot.block, slot.source.category_id)).collect();
    assert_eq!(read, expected);
    let positions: Vec<_> = stored.iter().map(|slot| slot.position).collect();
    assert_eq!(positions, (0..stored.len() as i32).collect::<Vec<_>>());
    assert_eq!(labels(&rig.block(0))[..2], ["DEEP", "GOLD"]);
}

#[test]
fn a_new_sequence_built_by_dragging_saves_its_blocks() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    rig.run(&sequences.new_command);
    sequences.code.set("TEST17");
    sequences.name.set("Par dossier");
    assert!(sequences.blocks.len() == 1 && rig.block(0).is_empty());
    let of = |name| row(&sequences.category_panel, name).category().clone();
    sequences.insert_category(&rig.block(0), 0, &of("Hits"));
    assert_eq!(labels(&rig.block(0)), ["HIT"]);
    sequences.add_block_with(&of("Gold"));
    rig.run(&sequences.save_command);
    assert!(!sequences.has_error.get(), "{}", sequences.status.get());
    let stored = rig.stored_sequence("TEST17").slots;
    let read: Vec<_> = stored.iter().map(|s| (s.block, s.position, s.source.category_id)).collect();
    assert_eq!(read, [(1, 0, Some(2)), (2, 1, Some(4))]);
}
