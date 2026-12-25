//! Onglet HORLOGES : liste, edition en ligne des creneaux, clavier, compteur de temps, recherche d'element fixe, enregistrement, creation, duplication,
//! suppression.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use radio_client_core::Error;
use radio_client_presentation::{
    services::{ConfirmRequest, StubDialogService, wording},
    view_models::{
        ClockEditorViewModel, ClockSlotViewModel, air_length,
        clock_planner::{HOUR_MS, SegmentType, info},
    },
};
use radio_contracts::{
    CategoryDto, ClockSlotBranchDto, ClockSlotDto, ClockSlotKind, CuePointsDto, ItemKind, MediaItemDto, clock_conditions,
};

use crate::{
    harness::{settle, wait, wait_until},
    support::{ClockMediaStore, MINUTE, ProgrammingStore, can, cat, clock, clock_slot, dialogs, find, item, run, run_with, seen},
};

type Slot = Rc<ClockSlotViewModel>;

struct Bench {
    vm: Rc<ClockEditorViewModel>,
    store: Arc<ProgrammingStore>,
    media: Arc<ClockMediaStore>,
    dialogs: Rc<StubDialogService>,
}

impl Bench {
    fn with(store: Arc<ProgrammingStore>, has_media: bool) -> Self {
        let (media, dialogs) = (ClockMediaStore::new(), dialogs());
        let library = has_media.then(|| media.clone() as _);
        let vm = ClockEditorViewModel::with_search_delay(store.clone(), dialogs.clone(), 1, library, Duration::ZERO);
        load(&vm);
        Self { vm, store, media, dialogs }
    }

    fn new() -> Self {
        Self::with(ProgrammingStore::new(), true)
    }

    /// STD affichee, ses durees reelles connues.
    fn std() -> Self {
        let bench = Self::new();
        bench.show_std();
        bench
    }

    fn show_std(&self) {
        self.vm.select_clock(1);
        wait_until("les durees de la mediatheque", || slot(&self.vm, 2).planned_text() == "≈ 3:10");
    }

    fn add(&self, kind: ClockSlotKind) -> Slot {
        run_with(&self.vm.add_slot_command, Some(Rc::new(info(kind))));
        self.vm.selected_slot().unwrap()
    }
}

fn load(vm: &Rc<ClockEditorViewModel>) {
    let vm = vm.clone();
    wait(async move { vm.load().await });
}

fn slot(vm: &ClockEditorViewModel, index: usize) -> Slot {
    vm.slots.get(index).unwrap()
}

fn slots<T>(vm: &ClockEditorViewModel, read: impl Fn(&Slot) -> T) -> Vec<T> {
    vm.slots.with(|slots| slots.iter().map(read).collect())
}

fn codes(vm: &ClockEditorViewModel) -> Vec<String> {
    vm.clocks.with(|clocks| clocks.iter().map(|row| row.code().to_owned()).collect())
}

fn selected_code(vm: &ClockEditorViewModel) -> Option<String> {
    vm.selected.get().map(|row| row.code().to_owned())
}

fn category(vm: &ClockEditorViewModel, code: &str) -> CategoryDto {
    vm.choices
        .categories
        .with(|all| all.iter().find(|c| c.code == code).cloned())
        .unwrap()
}

fn has(text: &Observed, parts: &[&str]) -> bool {
    parts.iter().all(|part| text.0.contains(part))
}

/// Texte d'etat, montre par un test qui echoue.
#[derive(Debug)]
struct Observed(String);

fn status(vm: &ClockEditorViewModel) -> Observed {
    Observed(vm.status.get())
}

#[test]
fn load_lists_clocks_by_code_with_summaries_and_shows_slots_with_real_durations_from_the_media_library() {
    let bench = Bench::new();
    let vm = &bench.vm;
    assert_eq!(codes(vm), ["MATIN", "STD"]);
    let row = vm.clocks.get(1).unwrap();
    assert_eq!(row.summary, "6 créneaux · à l'heure");
    assert!(row.tooltip().contains("1:00:00 planifié"), "{}", row.tooltip());
    assert!(!row.has_list());
    assert_eq!(vm.choices.categories.with(Vec::len), 4);
    let labels: Vec<_> = vm.sequences().iter().map(|s| s.label()).collect();
    assert_eq!(labels, ["Aucune séquence", "JOURNEE · Journée", "NUIT · Nuit"]);
    let lists: Vec<_> = vm.lists.to_vec().iter().map(|l| l.0.code.clone()).collect();
    assert_eq!(lists, ["MAIN", "PUB15"]);
    assert_eq!(selected_code(vm).as_deref(), Some("MATIN"));
    assert!(vm.slots.is_empty());
    assert_eq!(vm.slot_count_text.get(), "aucun créneau");
    assert!(vm.is_under(), "une horloge vide manque 60:00");

    bench.show_std();
    assert_eq!(vm.title(), "Horloge STD · Standard");
    assert_eq!(slots(vm, |s| s.number()), [1, 2, 3, 4, 5, 6]);
    assert_eq!(vm.slot_count_text.get(), "6 créneaux dont 2 repères");
    let jingle = slot(vm, 1);
    assert_eq!(jingle.media_title.get(), "Jingle top horaire");
    assert_eq!(jingle.media_duration_ms.get(), Some(8_000));
    assert_eq!(jingle.planned_text(), "0:08", "duree reelle, pas estimee");
    assert_eq!(bench.media.called("detail:900"), 1);
    let hit = slot(vm, 2);
    assert_eq!(hit.category.get().unwrap().code, "HIT");
    assert_eq!(hit.planned_text(), "≈ 3:10", "moyenne d'antenne de HIT (180 s et 200 s)");
    assert_eq!(hit.range_text(), "0:08 → 3:18");
    assert_eq!((hit.start_text().as_str(), hit.end_text().as_str()), ("0:08", "3:18"));
    assert_eq!(hit.color_hex().as_deref(), Some("#E8A33D"));
    assert!(hit.summary().contains("Titre tiré") && hit.summary().contains("HIT"));
    assert_eq!(slot(vm, 3).range_text(), "3:18 → 30:00");
    let marker = slot(vm, 4);
    assert!(marker.is_marker());
    assert_eq!((marker.range_text().as_str(), marker.gap_text().as_str()), ("30:00", ""));
    assert_eq!(vm.planned_text(), "1:00:00");
    assert!(vm.is_on_time());
    assert_eq!(vm.balance_state(), "À L'HEURE");
    assert_eq!(vm.balance_badge(), "À L'HEURE");
    assert_eq!(vm.target_text(), "cible 1:00:00");
    assert_eq!(
        vm.subtitle(),
        "Liste principale · 6 créneaux dont 2 repères · 1:00:00 planifié (écart +0:00) · cible 1:00:00"
    );
    assert_eq!(vm.segments().len(), 6);
    assert!(!vm.is_dirty.get(), "charger ne modifie rien");
    assert_eq!(vm.selected_slot_header(), "Créneau 1 sur 6");
}

#[test]
fn a_slot_reads_as_one_line_headline_source_written_timing_and_gap() {
    let bench = Bench::std();
    let vm = &bench.vm;
    let marker = slot(vm, 0);
    assert_eq!(
        (marker.kind_short(), marker.timing_text().as_str(), marker.source_text().as_str()),
        ("Repère", "fixe 0:00", "coupe ce qui précède")
    );
    assert_eq!(marker.planned_text(), "", "un repere n'a pas de duree");
    assert!(marker.is_marker() && marker.is_hard() && !marker.shows_chained());
    let jingle = slot(vm, 1);
    assert!(!jingle.headline().trim().is_empty());
    assert_eq!(jingle.timing_text(), "", "un créneau enchaîné n'a pas d'heure dite");
    let hit = slot(vm, 2);
    assert_eq!((hit.kind_short(), hit.source_text().as_str()), ("Titre", "HIT · Hits"));
    hit.label.set("");
    assert_eq!(hit.headline(), "Hits", "sans libellé, la catégorie tirée");
    hit.label.set("Hit d'ouverture");
    assert_eq!(hit.headline(), "Hit d'ouverture");

    // Remplissage sans libelle : « Remplissage jusqu'à … » ; plafond ecrit dans la precision.
    let fill = slot(vm, 3);
    fill.label.set("");
    fill.set_fill_until_text("15".to_owned());
    assert_eq!(fill.headline(), "Remplissage jusqu'à 15:00");
    fill.set_max_items_text("3".to_owned());
    assert!(fill.source_text().ends_with("3 titres au plus"), "{}", fill.source_text());

    // Heure dite et ecart : trou, debordement (coupe), retard (heure souple : attend).
    hit.set_is_hard(true);
    hit.set_offset_text("20".to_owned());
    assert_eq!(hit.timing_text(), "fixe 20:00");
    assert!(hit.has_gap() && !hit.is_overrun());
    assert!(hit.gap_text().starts_with("trou "), "{}", hit.gap_text());
    hit.set_offset_text("0:05".to_owned());
    assert!(hit.gap_text().starts_with("déborde "), "{}", hit.gap_text());
    assert!(hit.is_overrun(), "une heure fixe en retard coupe ce qui précède");
    hit.set_is_soft(true);
    assert_eq!(hit.timing_text(), "souple 0:05");
    assert!(hit.gap_text().starts_with("retard "), "{}", hit.gap_text());
    assert!(!hit.is_overrun(), "une heure souple attend : rien n'est coupé");
    hit.set_is_chained(true);
    assert_eq!((hit.timing.get(), hit.timing_text().as_str()), (0, ""));

    let spots = bench.add(ClockSlotKind::AdBreak);
    assert_eq!(
        (spots.headline().as_str(), spots.source_text().as_str(), spots.max_items_unit()),
        ("Spots des campagnes", "sans plafond", "spots")
    );
    let hooks = bench.add(ClockSlotKind::AutoHook);
    assert_eq!(
        (hooks.headline().as_str(), hooks.source_text().as_str()),
        ("Extraits à venir", "3 prochains titres")
    );
    let screen = bench.add(ClockSlotKind::ListInsert);
    assert_eq!(screen.headline(), "Écran pub H15");
    assert!(screen.source_text().starts_with("PUB15"));
    for text in slots(vm, |s| {
        format!(
            "{} {} {} {} {}",
            s.headline(),
            s.source_text(),
            s.timing_text(),
            s.gap_text(),
            s.kind_short()
        )
    }) {
        assert!(wording::find_banned(&text).is_empty(), "{text}");
    }
}

#[test]
fn insert_duplicate_remove_and_move_slots_renumber_recount_and_mark_dirty() {
    let bench = Bench::std();
    let vm = &bench.vm;
    vm.set_selected_slot(vm.slots.get(2));
    let fill_before = slot(vm, 3).planned_ms.get();

    run(&vm.insert_slot_command); // Ins : titre tire apres la selection, meme categorie
    assert_eq!(vm.slots.len(), 7);
    let added = vm.selected_slot().unwrap();
    assert!(Rc::ptr_eq(&added, &slot(vm, 3)));
    assert_eq!(added.kind.get(), ClockSlotKind::Pick);
    assert_eq!(added.category.get().unwrap().code, "HIT");
    assert!(vm.is_dirty.get());
    assert_eq!(
        slot(vm, 4).planned_ms.get(),
        fill_before - added.planned_ms.get(),
        "le remplissage absorbe le titre ajoute"
    );
    assert_eq!(vm.planned_ms(), HOUR_MS, "les remplissages tiennent l'heure");

    run(&vm.duplicate_slot_command); // Ctrl+D
    assert_eq!(vm.slots.len(), 8);
    assert_eq!((slot(vm, 4).kind.get(), slot(vm, 4).id()), (ClockSlotKind::Pick, 0));
    assert_eq!(vm.selected_slot_index(), 4);

    run(&vm.remove_slot_command); // Suppr : la selection passe au suivant
    assert_eq!((vm.slots.len(), vm.selected_slot_index()), (7, 4));
    assert_eq!(slot(vm, 4).kind.get(), ClockSlotKind::Fill);

    run(&vm.move_slot_up_command); // Ctrl+↑
    assert_eq!(slot(vm, 3).kind.get(), ClockSlotKind::Fill);
    assert_eq!(slots(vm, |s| s.number()), [1, 2, 3, 4, 5, 6, 7]);
    run(&vm.move_slot_down_command);
    assert_eq!(slot(vm, 4).kind.get(), ClockSlotKind::Fill);

    vm.move_slot(6, 0); // glisser-deposer : le dernier remplissage en tete
    let first = slot(vm, 0);
    assert_eq!((first.kind.get(), first.label.get().as_str()), (ClockSlotKind::Fill, "Bloc 2"));
    assert_eq!(vm.selected_slot_index(), 0);
    assert_eq!(first.planned_ms.get(), 0, "devant le repere 00:00, pas de place");
    assert!(!can(&vm.move_slot_up_command));

    vm.set_selected_slot(None);
    assert!(!can(&vm.remove_slot_command));
    let last = bench.add(ClockSlotKind::AutoHook);
    assert!(Rc::ptr_eq(&last, &slot(vm, 7)));
    assert_eq!(last.max_items.get(), Some(3));
    assert_eq!(vm.status.get(), "Extraits à venir ajouté en position 8");
}

#[test]
fn editing_fields_recounts_the_hour_and_writes_gaps_and_overruns() {
    let bench = Bench::new();
    let vm = &bench.vm;
    run(&vm.new_command);
    assert!(vm.is_new.get());
    assert_eq!(vm.title(), "Nouvelle horloge");
    bench.add(ClockSlotKind::Item);
    let pick = bench.add(ClockSlotKind::Pick);
    let marker = bench.add(ClockSlotKind::Marker);
    assert_eq!(marker.timing.get(), 1, "un repere est fixe par defaut");
    assert_eq!(marker.offset_ms.get(), pick.end_ms.get(), "propose a la fin du precedent");
    let has_segment = |kind| vm.segments().iter().any(|s| s.type_ == kind);
    marker.set_offset_text("10".to_owned());
    assert_eq!(marker.offset_ms.get(), 10 * MINUTE);
    assert!(marker.gap_text().starts_with("trou "));
    assert!(has_segment(SegmentType::Gap));
    marker.set_offset_text("2:00".to_owned());
    assert!(marker.gap_text().starts_with("déborde "));
    assert!(has_segment(SegmentType::Overrun));
    marker.timing.set(2);
    assert!(marker.gap_text().starts_with("retard "));
    marker.set_offset_text("n'importe quoi".to_owned());
    assert_eq!(marker.offset_ms.get(), 2 * MINUTE, "une saisie invalide est ignoree");

    let fill = bench.add(ClockSlotKind::Fill);
    fill.set_fill_until_text("15".to_owned());
    assert_eq!(fill.fill_until_ms.get(), Some(15 * MINUTE));
    assert!(fill.shows_block());
    fill.set_block_text("2".to_owned());
    assert_eq!(fill.block.get(), 2);
    fill.set_max_items_text("3".to_owned());
    assert_eq!(fill.max_items.get(), Some(3));
    fill.set_max_items_text(String::new());
    assert_eq!(fill.max_items.get(), None);
    assert_eq!(vm.balance_state(), "MANQUE");
    assert_eq!(vm.balance_text(), "15:00 · écart −45:00");
    assert_eq!(vm.balance_badge(), "MANQUE 45:00");
    fill.set_fill_until_text(String::new());
    assert_eq!(fill.fill_until_ms.get(), None);
    assert_eq!(
        vm.balance_state(),
        "À L'HEURE",
        "sans borne le remplissage va jusqu'a la fin de l'heure"
    );

    pick.kind.set(ClockSlotKind::AutoHook);
    assert_eq!(pick.max_items.get(), Some(3));
    assert!(!pick.shows_source() && pick.shows_max_items());

    vm.selected_list.set(vm.lists.get(1));
    assert!(!vm.has_target());
    assert_eq!(vm.target_text(), "écran sans durée cible");
    assert_eq!(vm.balance_state(), "SANS CIBLE");
    run_with(&vm.pick_color_command, "#e74c3c".to_owned());
    assert_eq!(vm.color.get(), "#E74C3C");
    assert!(vm.is_dirty.get());
}

#[test]
fn fixed_item_is_chosen_by_an_inline_search_and_its_real_duration_counts() {
    let bench = Bench::new();
    let vm = &bench.vm;
    run(&vm.new_command);
    let slot = bench.add(ClockSlotKind::Item);
    assert_eq!(slot.item_text(), "Choisir un élément…");
    assert_eq!(slot.planned_text(), "≈ 0:30", "duree par defaut, marquee estimee");
    let found = || slot.item_picker.results.with(|r| r.iter().map(|i| i.id()).collect::<Vec<_>>());

    run(&slot.open_item_picker_command);
    assert!(slot.is_picking_item());
    wait_until("la recherche", || found().len() == 5);
    assert!(slot.item_search_status().contains("5 éléments"));
    slot.set_item_search("gold".to_owned());
    wait_until("la recherche", || found() == [3]);
    run_with(&slot.pick_item_command, slot.item_picker.results.get(0));
    assert!(!slot.is_picking_item());
    assert_eq!(slot.media_item_id.get(), Some(3));
    assert_eq!(slot.item_text(), "Gold — Gold A");
    assert_eq!(slot.planned_text(), "4:00");
    assert!(vm.is_dirty.get());
    assert_eq!(vm.planned_ms(), 240_000);

    // Le temps d'antenne vient des reperes (cue-out moins cue-in) quand ils existent.
    run(&slot.open_item_picker_command);
    slot.set_item_search("Hit A".to_owned());
    wait_until("la recherche", || found() == [1]);
    run_with(&slot.pick_item_command, slot.item_picker.results.get(0));
    assert_eq!(slot.planned_text(), "3:00");
    assert!(bench.media.called("page:gold:") >= 1);

    // Sans mediatheque : l'edition reste possible.
    let alone = Bench::with(ProgrammingStore::new(), false);
    alone.vm.select_clock(1);
    settle();
    let jingle = self::slot(&alone.vm, 1);
    assert_eq!(jingle.media_title.get(), "");
    assert_eq!(jingle.item_text(), "élément #900");
    assert_eq!(jingle.planned_text(), "≈ 0:30");
    assert_eq!(self::slot(&alone.vm, 2).planned_text(), "≈ 3:30", "sans moyenne, 3:30 par defaut");
    run(&jingle.open_item_picker_command);
    assert!(jingle.item_search_status().contains("Médiathèque indisponible"));
}

#[test]
fn save_validates_then_persists_and_keeps_the_clock_selected() {
    let bench = Bench::new();
    let (vm, store) = (&bench.vm, &bench.store);
    let (saved, _on_saved) = seen(&vm.saved);
    let refused = |parts: &[&str]| {
        run(&vm.save_command);
        assert!(vm.has_error.get());
        assert!(has(&status(vm), parts), "{:?}", status(vm));
    };
    run(&vm.new_command);
    vm.name.set("x");
    assert!(can(&vm.save_command));
    refused(&["code"]);
    vm.code.set("std");
    refused(&["déjà pris", "Standard"]);
    vm.code.set("test");
    vm.name.set("");
    refused(&["nom"]);
    vm.name.set("Test");
    vm.color.set("rouge");
    refused(&["#RRGGBB"]);
    vm.color.set("#112233");
    let pick = bench.add(ClockSlotKind::Pick);
    bench.add(ClockSlotKind::Item);
    vm.set_selected_slot(None);
    refused(&["Créneau 1", "catégorie"]);
    assert!(
        vm.selected_slot().is_some_and(|s| Rc::ptr_eq(&s, &pick)),
        "le creneau fautif est choisi"
    );
    pick.category.set(Some(category(vm, "GOLD")));
    refused(&["Créneau 2", "élément"]);
    run(&vm.remove_slot_command);
    let marker = bench.add(ClockSlotKind::Marker);
    marker.set_offset_text("61:00".to_owned());
    refused(&["dépasse la cible"]);
    marker.set_offset_text("30:00".to_owned());
    assert_eq!(store.called("saveclock"), 0, "rien n'est parti tant que la validation echoue");

    run(&vm.save_command);
    assert!(!vm.has_error.get(), "{:?}", status(vm));
    assert_eq!(store.called("saveclock:0:TEST:2"), 1);
    {
        let saved = saved.borrow();
        assert_eq!(saved.len(), 1);
        let saved = &saved[0];
        assert_eq!((saved.code.as_str(), saved.color.as_deref()), ("TEST", Some("#112233")));
        assert_eq!(saved.slots[0].source.category_id, Some(2));
        assert_eq!(
            (saved.slots[1].kind, saved.slots[1].offset_ms),
            (ClockSlotKind::Marker, 30 * MINUTE)
        );
    }
    assert!(!vm.is_new.get() && !vm.is_dirty.get());
    assert_eq!(selected_code(vm).as_deref(), Some("TEST"));
    assert_eq!(codes(vm), ["MATIN", "STD", "TEST"]);
    assert_eq!(vm.title(), "Horloge TEST · Test");
    assert!(slots(vm, |s| s.id()).iter().all(|id| *id > 0), "les numeros du serveur sont repris");
    assert!(has(&status(vm), &["enregistrée"]));
    assert!(bench.dialogs.asked.borrow().is_empty(), "aucune question pour une horloge valable");

    // Modification puis erreur du serveur : rien n'est perdu.
    vm.name.set("Test 2");
    store.state().fail_on_save = Some(Error::InvalidOperation("base injoignable".to_owned()));
    refused(&["Enregistrement refusé : ", "injoignable"]);
    assert!(vm.is_dirty.get());
    assert_eq!(vm.name.get(), "Test 2");
    store.state().fail_on_save = None;
    run(&vm.save_command);
    assert_eq!(store.clock_of("TEST").name, "Test 2");
    assert_eq!(find(&vm.clocks, |row| row.code() == "TEST").name(), "Test 2");
}

#[test]
fn new_duplicate_rename_delete_revert_and_the_unsaved_guard() {
    let bench = Bench::std();
    let (vm, store, dialogs) = (&bench.vm, &bench.store, &bench.dialogs);
    let ((deleted, _on_deleted), (renamed, _on_renamed)) = (seen(&vm.deleted), seen(&vm.rename_requested));

    run(&vm.duplicate_command);
    assert!(vm.is_new.get());
    assert_eq!((vm.code.get().as_str(), vm.name.get().as_str()), ("", "Standard (copie)"));
    assert_eq!(slots(vm, |s| s.id()), [0; 6]);
    assert_eq!(
        slot(vm, 1).media_title.get(),
        "Jingle top horaire",
        "les infos deja connues sont reprises"
    );
    assert!(!can(&vm.duplicate_command), "pas de copie de copie non enregistree");
    vm.code.set("STD2");
    assert!(vm.is_dirty.get());

    dialogs.answer.set(false);
    vm.selected.set(vm.clocks.get(0));
    wait_until("la reponse", || vm.selected.with(Option::is_none));
    assert_eq!(vm.code.get(), "STD2", "refus : on reste sur la nouvelle horloge");
    assert_eq!(
        dialogs.confirmations.borrow().last(),
        Some(
            &ConfirmRequest::destructive(
                "Abandonner la nouvelle horloge ?",
                "Les changements faits depuis le dernier enregistrement seront perdus.",
                "Abandonner les modifications"
            )
            .or_else("Continuer l'édition")
        )
    );
    run(&vm.new_command);
    assert_eq!(vm.code.get(), "STD2", "Nouvelle demande aussi confirmation");
    dialogs.answer.set(true);
    vm.selected.set(vm.clocks.get(0));
    wait_until("la reponse", || vm.code.get() == "MATIN");
    assert!(!vm.is_dirty.get());

    run(&vm.rename_command);
    assert_eq!(renamed.borrow().len(), 1);
    vm.name.set("Matinale week-end");
    run(&vm.revert_command);
    assert_eq!(vm.name.get(), "Matinale");
    assert!(!vm.is_dirty.get());

    bench.show_std();
    dialogs.answer.set(false);
    run(&vm.delete_command);
    assert_eq!(store.state().clocks.len(), 2);
    dialogs.answer.set(true);
    run(&vm.delete_command);
    assert_eq!(
        dialogs.confirmations.borrow().last(),
        Some(&ConfirmRequest::destructive(
            "Supprimer l'horloge STD ?",
            "« Standard » disparaît de la station ; les cases de la grille qui l'utilisent devront être réaffectées.",
            "Supprimer l'horloge"
        ))
    );
    assert_eq!(store.called("rmclock:1"), 1);
    assert_eq!(*deleted.borrow(), [1]);
    assert_eq!(codes(vm), ["MATIN"]);
    assert_eq!(selected_code(vm).as_deref(), Some("MATIN"));
    assert!(has(&status(vm), &["supprimée"]));

    // Ouverture depuis la grille sur un editeur pas encore charge.
    let fresh = ClockEditorViewModel::new(store.clone(), dialogs.clone(), 1, None);
    let editor = fresh.clone();
    wait(async move { editor.open(2).await });
    assert!(fresh.loaded.get());
    assert_eq!(selected_code(&fresh).as_deref(), Some("MATIN"));
    let (asked, _on_asked) = seen(&fresh.grid_requested);
    run(&fresh.go_to_grid_command);
    assert_eq!(asked.borrow().len(), 1);
}

/// Une heure tapee mais pas encore appliquee : elle s'applique avant d'enregistrer ou de changer de creneau, et un refus arrete l'enregistrement.
#[test]
fn a_typed_time_is_applied_before_saving_and_before_leaving_its_slot() {
    let bench = Bench::std();
    let vm = &bench.vm;
    let marker = slot(vm, 4);
    vm.set_selected_slot(Some(marker.clone()));
    let typed: Rc<RefCell<String>> = Rc::default();
    let applied = Rc::new(Cell::new(0));
    let (source, text, count) = (Rc::downgrade(vm), typed.clone(), applied.clone());
    vm.set_pending_input_committer(Some(Rc::new(move || {
        let slot = source.upgrade()?.selected_slot()?;
        slot.set_offset_text(text.borrow().clone());
        count.set(count.get() + 1);
        Some(slot.input_problem.get()).filter(|problem| !problem.is_empty())
    })));

    typed.replace("25".to_owned());
    vm.has_pending_input.set(true);
    assert!(can(&vm.save_command) && !vm.is_dirty.get(), "une saisie en cours s'enregistre");
    vm.set_selected_slot(vm.slots.get(0));
    assert_eq!(
        (marker.offset_ms.get(), applied.get()),
        (25 * MINUTE, 1),
        "elle va au creneau qu'elle visait"
    );
    assert!(vm.is_dirty.get() && !vm.has_pending_input.get());

    vm.set_selected_slot(Some(marker.clone()));
    typed.replace("midi".to_owned());
    vm.has_pending_input.set(true);
    run(&vm.save_command);
    assert_eq!(bench.store.called("saveclock"), 0);
    assert_eq!(
        vm.status.get(),
        "Rien n'a été enregistré : « midi » n'est pas une heure depuis le top (m:ss, de 0:00 à 24:00:00) : l'heure reste 25:00."
    );
    assert!(marker.has_input_problem());
    vm.set_selected_slot(vm.slots.get(0));
    assert!(!marker.has_input_problem(), "le message ne reste pas sur un creneau quitte");
    run(&vm.save_command);
    assert_eq!(bench.store.clock_of("STD").slots[4].offset_ms, 25 * MINUTE);
}

/// Une heure tapee trop grande est refusee ; le C# en faisait une heure negative, enregistree.
#[test]
fn a_huge_typed_time_is_refused() {
    let bench = Bench::std();
    let marker = slot(&bench.vm, 4);
    for text in ["99999999", "9999999999999", "24:00:01"] {
        marker.set_offset_text(text.to_owned());
        assert_eq!(marker.offset_ms.get(), 30 * MINUTE, "{text}");
        assert!(marker.has_input_problem(), "{text}");
    }
}

fn condition(cases: Vec<ClockSlotBranchDto>) -> ClockSlotDto {
    ClockSlotDto {
        branches: Some(cases),
        ..clock_slot(0, 0, ClockSlotKind::Condition, "")
    }
}

fn jingles_by_hour() -> Vec<ClockSlotBranchDto> {
    let morning = ClockSlotBranchDto {
        days_mask: 0b11_1110,
        from_minute: 360,
        to_minute: 600,
        kind: Some(ClockSlotKind::Item),
        media_item_id: Some(900),
        ..ClockSlotBranchDto::default()
    };
    let otherwise = ClockSlotBranchDto {
        days_mask: clock_conditions::ALL_DAYS,
        from_minute: 0,
        to_minute: clock_conditions::DAY_MINUTES,
        media_item_id: Some(901),
        ..morning.clone()
    };
    vec![morning, otherwise]
}

/// La copie d'un creneau Condition garde les titres de ses cas ; en C#, elle les perdait (« élément #900 »).
#[test]
fn the_copy_of_a_condition_keeps_the_titles_of_its_cases() {
    let store = ProgrammingStore::new();
    store.state().knows_conditions = true;
    store
        .state()
        .clocks
        .push(clock(5, "COND", "Conditions", "#112233", vec![condition(jingles_by_hour())]));
    let bench = Bench::with(store, true);
    let vm = &bench.vm;
    vm.select_clock(5);
    let titles = |slot: &Slot| slot.branches.with(|b| b.iter().map(|b| b.item_text()).collect::<Vec<_>>());
    let expected = ["Jingle top horaire", "Jingle court"];
    wait_until("les titres", || titles(&slot(vm, 0)) == expected);
    run(&vm.duplicate_slot_command);
    assert_eq!(vm.slots.len(), 2);
    assert_eq!(titles(&slot(vm, 1)), expected);
}

/// La mediatheque ne repond pas, puis revient : les titres arrivent a la prochaine ouverture. En C#, plus jamais.
#[test]
fn a_library_that_comes_back_is_asked_again() {
    let bench = Bench::new();
    let vm = &bench.vm;
    bench.media.is_down.store(true, Ordering::SeqCst);
    vm.select_clock(1);
    wait_until("la demande refusee", || bench.media.called("detail:900") == 1);
    settle();
    assert_eq!(slot(vm, 1).item_text(), "élément #900");
    bench.media.is_down.store(false, Ordering::SeqCst);
    vm.select_clock(2);
    settle();
    bench.show_std();
    assert_eq!(slot(vm, 1).item_text(), "Jingle top horaire");
}

/// Une horloge ouverte pendant la demande d'une autre recoit aussi la reponse. En C#, elle restait sans titre.
#[test]
fn a_clock_opened_during_the_lookup_gets_the_titles_too() {
    let store = ProgrammingStore::new();
    let jingle = ClockSlotDto {
        media_item_id: Some(900),
        ..clock_slot(0, 0, ClockSlotKind::Item, "")
    };
    let titles = ["AAA", "BBB"];
    store.state().clocks = titles
        .iter()
        .zip(1..)
        .map(|(code, id)| clock(id, code, code, "#112233", vec![jingle.clone()]))
        .collect();
    let bench = Bench::with(store, true);
    // La fiche demandee par AAA n'est pas encore revenue au fil de l'interface.
    bench.vm.select_clock(2);
    wait_until("le titre", || slot(&bench.vm, 0).item_text() == "Jingle top horaire");
    assert_eq!(selected_code(&bench.vm).as_deref(), Some("BBB"));
    assert_eq!(bench.media.called("detail:900"), 1);
}

/// Relire les sequences ne touche pas a l'horloge ; un creneau dont la sequence n'existe plus le dit, et une lecture refusee ne change rien.
#[test]
fn deleted_sequences_are_said_by_the_slots_that_cite_them() {
    let store = ProgrammingStore::new();
    store.state().clocks[1].slots = vec![ClockSlotDto {
        music_template_id: Some(12),
        source: cat(1),
        ..clock_slot(9, 0, ClockSlotKind::Template, "")
    }];
    let bench = Bench::with(store.clone(), false);
    let vm = &bench.vm;
    assert!(vm.cites_sequence(12) && !vm.cites_sequence(11));
    let refresh = || {
        let vm = vm.clone();
        wait(async move { vm.refresh_sequences().await });
    };
    store.state().fail_on_read.insert("templates");
    refresh();
    assert_eq!(slot(vm, 0).template.get().label(), "NUIT · Nuit");
    store.state().fail_on_read.clear();
    store.state().templates.retain(|t| t.id != 12);
    refresh();
    assert_eq!(slot(vm, 0).template.get().label(), "séquence supprimée : choisissez-en une autre");
    assert_eq!(vm.sequences().len(), 2);
    assert!(!vm.is_dirty.get());
}

/// Une horloge relue garde l'horloge et le creneau choisis ; quand la lecture echoue, l'horloge affichee reste avec ses choix.
#[test]
fn a_reload_keeps_the_clock_and_the_slot_and_a_failure_keeps_everything() {
    let bench = Bench::std();
    let vm = &bench.vm;
    vm.set_selected_slot(vm.slots.get(3));
    vm.report_input_refusal("heure refusée");
    let reload = || {
        let vm = vm.clone();
        wait(async move { vm.reload_from_server().await });
    };
    reload();
    assert_eq!((selected_code(vm).as_deref(), vm.selected_slot_index()), (Some("STD"), 3));
    assert_eq!((vm.status.get().as_str(), vm.has_error.get()), ("heure refusée", true));
    let kept = slot(vm, 3);
    bench.store.state().fail_on_read.insert("lists");
    reload();
    assert_eq!(vm.status.get(), "Horloges indisponibles : base injoignable");
    assert!(Rc::ptr_eq(&kept, &slot(vm, 3)));
    assert_eq!(vm.sequences().len(), 3);
    assert!(!vm.is_busy.get());
}

/// Fermer l'onglet libere l'horloge, ses creneaux et leurs recherches, meme pendant un appel.
#[test]
fn a_closed_editor_leaves_nothing_behind() {
    let bench = Bench::std();
    let hit = bench.add(ClockSlotKind::Item);
    run(&hit.open_item_picker_command);
    let choices = Rc::downgrade(&bench.vm.choices);
    let (editor, slot) = (Rc::downgrade(&bench.vm), Rc::downgrade(&hit));
    drop((hit, bench));
    wait_until("la liberation", || {
        editor.strong_count() == 0 && slot.strong_count() == 0 && choices.strong_count() == 0
    });
}

#[test]
fn item_duration_counted_by_the_clock_editor_is_the_air_time_of_the_generator() {
    // Jusqu'au segue (le suivant part la), pas jusqu'au cue-out.
    let mut song = MediaItemDto {
        cues: CuePointsDto {
            cue_in_ms: 500,
            cue_out_ms: Some(198_000),
            segue_ms: Some(190_000),
            ..CuePointsDto::default()
        },
        ..item(1, ItemKind::Music, 1, "Artiste", "Titre", 200)
    };
    assert_eq!(air_length(&song), 189_500);
    song.cues.segue_ms = None;
    assert_eq!(air_length(&song), 197_500, "sans segue, jusqu'au cue-out");
    song.kind = ItemKind::Command;
    song.file_path = "command:PlayNext".to_owned();
    assert_eq!(air_length(&song), 0, "une commande ne prend pas l'antenne");
}
