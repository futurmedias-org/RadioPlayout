//! Créneau « Condition » dans l'onglet HORLOGES du poste : lecture, apercu, cas, saisie en cours, fermeture.

use std::rc::Rc;

use radio_client_presentation::{
    programming::ProgrammingTab,
    view_models::{BranchDay, ClockBranchViewModel, ClockEditorViewModel, ClockSlotViewModel, clock_planner},
};
use radio_contracts::{ClockDto, ClockSlotBranchDto, ClockSlotKind, clock_conditions, sync_domains};

use crate::{
    harness::wait_until,
    rig::{Rig, from_field},
    support::{MINUTE, find, run_with},
};

type Case = Rc<ClockBranchViewModel>;

fn each<T>(slot: &ClockSlotViewModel, read: impl Fn(&Case) -> T) -> Vec<T> {
    slot.branches.to_vec().iter().map(read).collect()
}

fn case(slot: &ClockSlotViewModel, index: usize) -> Case {
    slot.branches.get(index).unwrap()
}

/// Coche ces jours seulement (0 : dimanche).
fn days(case: &Case, wanted: &[i32]) {
    let set = |day: &Rc<BranchDay>| day.is_checked.set(wanted.contains(&day.day));
    for day in &case.days {
        set(day);
    }
}

fn add_condition(clocks: &ClockEditorViewModel) {
    let kind = find(&clocks.choices.kinds, |info| info.kind == ClockSlotKind::Condition);
    run_with(&clocks.add_slot_command, kind);
}

fn stored_first_case(rig: &Rig) -> ClockSlotBranchDto {
    let mut slots = rig.stored_clock(4).slots.into_iter();
    let condition = slots.find(|slot| slot.kind == ClockSlotKind::Condition);
    condition.unwrap().branches.unwrap().swap_remove(0)
}

const REFUSED: &str = "« 25:00 » n'est pas une heure de 00:00 à 23:59 : le début reste 07:00.";

#[test]
fn the_demo_weekend_clock_reads_its_condition_in_the_list_and_the_panel() {
    let rig = Rig::weekend();
    let slot = rig.condition();
    assert_eq!(slot.headline(), "Habillage selon l'heure");
    assert_eq!(
        slot.source_text(),
        "sam, dim 07:00–12:00 : Radio Démo — Le son de votre été · dim 20:00–02:00 : un titre de JINGLE · sinon : rien"
    );
    assert_eq!(
        slot.judged_text(),
        "jugé à +00:00",
        "juste après le jingle du top, enchaîné : jugé au top"
    );
    assert_eq!(slot.kind_short(), "Condition");
    assert_eq!(
        each(&slot, |case| case.reach_text()),
        [
            "s'applique à 10 heures sur 168",
            "s'applique à 6 heures sur 168",
            "le reste : 152 heures sur 168"
        ]
    );
    assert!(case(&slot, 1).crosses_midnight());
    assert!(slot.shows_branches() && rig.clocks.has_condition.get());
    assert!(!rig.clocks.is_dirty.get(), "lire une condition ne modifie pas l'horloge");
}

#[test]
fn the_preview_day_and_hour_choose_the_case_the_wheel_counts() {
    let rig = Rig::weekend();
    let clocks = &rig.clocks;
    let slot = rig.condition();
    let previewed = || each(&slot, |case| case.is_previewed.get());
    clocks.preview(6, 8);
    assert_eq!(previewed(), [true, false, false]);
    assert_eq!(
        clocks.preview_text.get(),
        "Créneau 2 · cas 1 (sam, dim 07:00–12:00 : Radio Démo — Le son de votre été) · jugé à +00:00"
    );
    assert_eq!(slot.planned_ms.get(), 5_500, "le temps d'antenne du sweeper du premier cas");
    let shown = clocks.segments().into_iter().find(|segment| segment.slot_index == 1).unwrap();
    assert_eq!(shown.kind, ClockSlotKind::Item, "le cadran montre ce que l'heure jouerait");

    clocks.preview(1, 1);
    assert_eq!(
        previewed(),
        [false, true, false],
        "lundi 01:00 : la plage du dimanche soir continue"
    );
    assert!(slot.planned_ms.get() > 0);

    clocks.preview(1, 8);
    assert_eq!(previewed(), [false, false, true]);
    assert_eq!(clocks.preview_text.get(), "Créneau 2 · sinon : rien · jugé à +00:00");
    assert_eq!(slot.planned_ms.get(), 0);
    clocks.set_preview_day(None);
    clocks.set_preview_hour(None);
    assert_eq!((clocks.preview_day().day, clocks.preview_hour().hour), (1, 8));
    assert!(!clocks.is_dirty.get(), "l'aperçu ne modifie pas l'horloge");
}

#[test]
fn a_condition_is_added_from_the_menu_and_its_cases_are_edited_and_ordered() {
    let rig = Rig::weekend();
    let clocks = &rig.clocks;
    clocks.set_selected_slot(clocks.slots.get(0));
    let last = clocks.choices.kinds.to_vec().pop().unwrap();
    assert_eq!(
        (last.kind, last.label, last.is_available()),
        (ClockSlotKind::Condition, "Condition", true)
    );
    add_condition(clocks);
    let slot = clocks.selected_slot().unwrap();
    assert_eq!((slot.kind.get(), clocks.selected_slot_index()), (ClockSlotKind::Condition, 1));
    assert_eq!(
        clocks.status.get(),
        "Créneau « Condition » ajouté en position 2 : pour chaque cas, les jours, la plage horaire et le contenu"
    );
    assert_eq!(
        each(&slot, |case| case.description()),
        ["lun–ven 06:00–10:00 : élément à choisir", "sinon : rien"]
    );
    assert!(clocks.is_dirty.get());

    let first = case(&slot, 0);
    let names: Vec<_> = first.days.iter().map(|day| day.short()).collect();
    assert_eq!(names, ["lun", "mar", "mer", "jeu", "ven", "sam", "dim"]);
    days(&first, &[2, 3, 4, 5, 6]);
    assert_eq!(first.days_mask.get(), 0b111_1100, "mardi à samedi");
    first.set_from_text("06h30".to_owned());
    first.set_to_text("0915".to_owned());
    assert_eq!((first.from_minute.get(), first.to_minute.get()), (6 * 60 + 30, 9 * 60 + 15));
    first.set_is_pick(true);
    let jingles = clocks
        .choices
        .categories
        .with(|all| all.iter().find(|c| c.code == "JINGLE").cloned());
    first.category.set(jingles);
    assert_eq!(first.description(), "mar–sam 06:30–09:15 : un titre de JINGLE");
    assert_eq!(slot.source_text(), "mar–sam 06:30–09:15 : un titre de JINGLE · sinon : rien");

    // Un cas ajoute avant « Sinon », monte, descend ; « Sinon » reste le dernier.
    assert!(slot.add_branch_command.execute(&radio_ui::value::Value::Null));
    let second = case(&slot, 1);
    second.set_is_all_day(true);
    days(&second, &[0, 6]);
    assert_eq!(each(&slot, |case| case.title()), ["Cas 1", "Cas 2", "Sinon"]);
    run_with(&slot.move_branch_up_command, second.clone());
    assert!(case(&slot, 0) == second);
    let moves = |case: &Case| (case.can_move_up.get(), case.can_move_down.get());
    assert_eq!((moves(&second), moves(&first)), ((false, true), (true, false)));
    run_with(&slot.move_branch_down_command, first.clone());
    assert!(case(&slot, 2).is_otherwise(), "« Sinon » ne se déplace jamais");
    run_with(&slot.duplicate_branch_command, first);
    assert_eq!(slot.branches.len(), 4);
    run_with(&slot.remove_branch_command, case(&slot, 2));
    run_with(&slot.remove_branch_command, case(&slot, 2));
    assert_eq!(slot.branches.len(), 3, "« Sinon » ne se retire pas");
    assert_eq!(
        slot.source_text(),
        "sam, dim toute la journée : rien · mar–sam 06:30–09:15 : un titre de JINGLE · sinon : rien"
    );
    // Le premier qui correspond gagne : le cas 2 ne garde que mar–ven.
    assert_eq!(each(&slot, |case| case.hits.get()), [48, 12, 108]);

    rig.run(&clocks.save_command);
    assert!(!clocks.has_error.get() && !clocks.is_dirty.get(), "{}", clocks.status.get());
    assert_eq!(
        each(&rig.slot(1), |case| case.description()),
        [
            "sam, dim toute la journée : rien",
            "mar–sam 06:30–09:15 : un titre de JINGLE",
            "sinon : rien"
        ]
    );
}

#[test]
fn never_reached_cases_and_a_start_that_would_change_the_case_are_said() {
    let rig = Rig::weekend();
    let slot = rig.condition();
    assert!(slot.add_branch_command.execute(&radio_ui::value::Value::Null));
    let hidden = case(&slot, 2);
    days(&hidden, &[6]);
    hidden.set_from_text("08:00".to_owned());
    hidden.set_to_text("09:00".to_owned());
    assert!(hidden.is_never_reached());
    assert_eq!(
        (hidden.never_text().as_str(), slot.condition_tone()),
        ("jamais atteint à +00:00", "warning")
    );

    // Le jingle du top devient un titre tire : le creneau part vers 3:30, juge au top. Une plage qui commence a 07:02 change de cas.
    case(&slot, 0).set_from_text("07:02".to_owned());
    rig.slot(0).kind.set(ClockSlotKind::Pick);
    assert!(slot.has_drift.get());
    let start = clock_planner::time(slot.start_ms.get());
    assert_eq!(
        slot.drift_text(),
        format!("prévu vers {start}, jugé à 0:00 : donnez-lui une heure souple")
    );
    slot.set_is_soft(true);
    slot.set_offset_text("3:30".to_owned());
    assert_eq!((slot.has_drift.get(), slot.judged_text().as_str()), (false, "jugé à +03:30"));
}

#[test]
fn facing_an_older_server_the_entry_is_greyed_with_its_reason() {
    let rig = Rig::with(ProgrammingTab::Clocks, |demo| {
        demo.configure(|options| options.condition_slots = false)
    });
    let clocks = &rig.clocks;
    rig.open_clock(4);
    let entry = find(&clocks.choices.kinds, |info| info.kind == ClockSlotKind::Condition);
    assert!(!entry.is_available());
    assert_eq!(entry.tip(), clock_conditions::TOO_OLD_SERVER);
    let count = clocks.slots.len();
    run_with(&clocks.add_slot_command, entry);
    assert_eq!(clocks.slots.len(), count);
}

#[test]
fn a_start_is_kept_exactly_or_refused_with_its_reason() {
    let evening = 18 * 60 + 30;
    for (typed, expected, problem) in [
        ("18:30", evening, ""),
        ("1830", evening, ""),
        ("18h30", evening, ""),
        ("18 h 30", evening, ""),
        ("6:30", 6 * 60 + 30, ""),
        ("25:00", 7 * 60, REFUSED),
        (
            "7:3",
            7 * 60,
            "« 7:3 » n'est pas une heure de 00:00 à 23:59 : le début reste 07:00.",
        ),
        ("", 7 * 60, "Heure vide : le début reste 07:00."),
    ] {
        let rig = Rig::weekend();
        let slot = rig.condition();
        let first = case(&slot, 0);
        assert_eq!(first.from_text(), "07:00");
        rig.type_and_stay(from_field(&first, typed));
        rig.leave_field();
        assert_eq!(first.from_minute.get(), expected, "« {typed} »");
        assert_eq!(first.from_text(), clock_conditions::time(expected));
        assert_eq!(first.input_problem.get(), problem);
        assert_eq!(
            rig.clocks.is_dirty.get(),
            expected != 7 * 60,
            "une saisie refusée ne modifie pas l'horloge"
        );
        assert_eq!(slot.to_dto(1).branches.unwrap()[0].from_minute, expected);
    }
}

#[test]
fn an_end_may_be_midnight() {
    let rig = Rig::weekend();
    let first = case(&rig.condition(), 0);
    let end = |text: &str| {
        first.set_to_text(text.to_owned());
        (first.to_minute.get(), first.to_text())
    };
    assert_eq!(end("9:45"), (9 * 60 + 45, "09:45".to_owned()));
    assert_eq!(
        end("24:00"),
        (clock_conditions::DAY_MINUTES, "00:00".to_owned()),
        "minuit en fin de journée"
    );
    assert_eq!(end("24:30"), (clock_conditions::DAY_MINUTES, "00:00".to_owned()));
    assert_eq!(
        first.input_problem.get(),
        "« 24:30 » n'est pas une heure de 00:00 à 24:00 : la fin reste 00:00."
    );
}

#[test]
fn fixed_times_and_fill_bounds_are_kept_exactly_or_refused() {
    let rig = Rig::weekend();
    let slot = rig.condition();
    slot.set_is_soft(true);
    let offset = |text: &str| {
        slot.set_offset_text(text.to_owned());
        (slot.offset_ms.get(), slot.offset_text())
    };
    let kept = (15 * MINUTE + 30_000, "15:30".to_owned());
    assert_eq!((offset("15:30"), slot.input_problem.get().as_str()), (kept.clone(), ""));
    assert_eq!(offset("15:3x"), kept);
    assert_eq!(
        slot.input_problem.get(),
        "« 15:3x » n'est pas une heure depuis le top (m:ss, de 0:00 à 24:00:00) : l'heure reste 15:30."
    );
    assert_eq!(offset("25:00:00"), kept);

    let fill = rig.slot_of(ClockSlotKind::Fill);
    let until = |text: &str| {
        fill.set_fill_until_text(text.to_owned());
        (fill.fill_until_ms.get(), fill.fill_until_text())
    };
    let kept = (Some(45 * MINUTE), "45:00".to_owned());
    assert_eq!((until("45:00"), until("45:0x")), (kept.clone(), kept));
    assert_eq!(
        fill.input_problem.get(),
        "« 45:0x » n'est pas une heure depuis le top (m:ss, vide = repère suivant) : la borne reste 45:00."
    );
    assert_eq!((until(""), fill.input_problem.get().as_str()), ((None, String::new()), ""));
}

#[test]
fn an_emptied_category_list_never_clears_the_category_of_a_case() {
    let rig = Rig::weekend();
    let clocks = &rig.clocks;
    let slot = rig.condition();
    let second = case(&slot, 1);
    let (category, shown) = (second.category.get(), second.category_button_text());
    let all = clocks.choices.categories.get();
    clocks.choices.categories.set(Vec::new());
    let picker = second.category_picker();
    picker.open();
    assert!(picker.rows.is_empty());
    assert!(!picker.accept(), "rien a prendre, rien d'efface");
    picker.close();
    clocks.choices.categories.set(all);
    assert_eq!((second.category.get(), second.category_button_text()), (category, shown));
    assert!(!clocks.is_dirty.get());
}

#[test]
fn case_buttons_and_fields_are_named_and_problems_show_while_editing() {
    let rig = Rig::weekend();
    let slot = rig.condition();
    let second = case(&slot, 1);
    let names = [
        second.move_up_name(),
        second.move_down_name(),
        second.duplicate_name(),
        second.remove_name(),
    ];
    assert_eq!(
        names,
        ["Monter le cas 2", "Descendre le cas 2", "Dupliquer le cas 2", "Retirer le cas 2"]
    );
    assert_eq!([second.from_name(), second.to_name()], ["Début du cas 2", "Fin du cas 2"]);
    let first = case(&slot, 0);
    run_with(&first.picker.open_command, radio_ui::value::Value::Null);
    run_with(&first.picker.close_command, radio_ui::value::Value::Null);
    assert!(!first.picker.is_open.get());
    days(&first, &[]);
    first.to_minute.set(first.from_minute.get());
    assert!(first.has_no_day() && first.has_empty_range());
}

// ---- saisie en cours : enregistrer, relire, changer de creneau, fermer

#[test]
fn ctrl_s_while_typing_saves_the_typed_time() {
    for already_modified in [true, false] {
        let rig = Rig::weekend();
        let clocks = &rig.clocks;
        let first = case(&rig.condition(), 0);
        if already_modified {
            first.days[0].is_checked.set(true);
        }
        assert_eq!(clocks.is_dirty.get(), already_modified);
        rig.type_and_stay(from_field(&first, "18:30"));
        rig.type_key("Ctrl+S", true);
        assert!(!clocks.has_error.get(), "{}", clocks.status.get());
        assert!(
            clocks.status.get().starts_with("Horloge WEEKEND enregistrée"),
            "{}",
            clocks.status.get()
        );
        assert_eq!(stored_first_case(&rig).from_minute, 18 * 60 + 30, "le serveur reçoit l'heure tapée");
        assert!(!clocks.is_dirty.get() && !clocks.has_pending_input.get());
        assert_eq!(case(&rig.condition(), 0).from_text(), "18:30");
    }
}

#[test]
fn ctrl_s_with_a_refused_time_saves_nothing_and_says_why() {
    let rig = Rig::weekend();
    let clocks = &rig.clocks;
    let first = case(&rig.condition(), 0);
    first.days[0].is_checked.set(true);
    rig.type_and_stay(from_field(&first, "25:00"));
    rig.type_key("Ctrl+S", true);
    assert!(clocks.has_error.get() && clocks.is_dirty.get());
    assert_eq!(clocks.status.get(), format!("Rien n'a été enregistré : {REFUSED}"));
    let stored = stored_first_case(&rig);
    assert_eq!((stored.from_minute, stored.days_mask), (7 * 60, 65), "rien n'est parti");
    assert_eq!(first.from_text(), "07:00");
}

fn rename_night_elsewhere(rig: &Rig) {
    rig.save_clock(ClockDto {
        name: "Nuit (modifiée ailleurs)".to_owned(),
        ..rig.stored_clock(3)
    });
    rig.post.session.sync.notify([sync_domains::CLOCKS]);
    rig.rest();
}

fn is_night_renamed(rig: &Rig) -> bool {
    find(&rig.clocks.clocks, |clock| clock.id() == 3).name() == "Nuit (modifiée ailleurs)"
}

#[test]
fn a_reload_from_elsewhere_waits_for_the_time_being_typed() {
    let rig = Rig::weekend();
    let slot = rig.condition();
    rig.type_and_stay(from_field(&case(&slot, 0), "18:30"));
    rename_night_elsewhere(&rig);
    assert!(
        rig.clocks.has_pending_input.get() && !is_night_renamed(&rig),
        "la saisie n'est pas effacée"
    );
    rig.leave_field();
    assert_eq!(case(&rig.condition(), 0).from_minute.get(), 18 * 60 + 30);
    assert!(rig.clocks.is_dirty.get(), "l'horloge modifiée n'est pas relue par-dessus");
    rig.run(&rig.clocks.save_command);
    wait_until("la relecture attendue", || is_night_renamed(&rig));
}

#[test]
fn a_refusal_stays_readable_after_the_deferred_reload() {
    let rig = Rig::weekend();
    let slot = rig.condition();
    rig.type_and_stay(from_field(&case(&slot, 0), "25:00"));
    rename_night_elsewhere(&rig);
    assert!(!is_night_renamed(&rig), "la relecture attend la saisie");
    rig.leave_field();
    wait_until("la relecture attendue", || is_night_renamed(&rig));
    rig.rest();
    assert_eq!((rig.clocks.status.get().as_str(), rig.clocks.has_error.get()), (REFUSED, true));
}

#[test]
fn input_messages_go_away_with_the_slot_or_the_cancel_and_an_hour_past_the_target_is_said_at_once() {
    let rig = Rig::weekend();
    let clocks = &rig.clocks;
    let slot = rig.condition();
    slot.set_is_soft(true);
    slot.set_offset_text("75:00".to_owned());
    assert_eq!(slot.offset_ms.get(), 75 * MINUTE);
    assert_eq!(
        slot.input_problem.get(),
        "L'heure 1:15:00 dépasse la cible de l'horloge (1:00:00) : l'enregistrement sera refusé."
    );
    case(&slot, 0).set_from_text("25:00".to_owned());
    assert!(case(&slot, 0).has_input_problem());
    clocks.set_selected_slot(clocks.slots.get(0));
    assert!(!slot.has_input_problem() && !case(&slot, 0).has_input_problem());
    clocks.set_selected_slot(Some(slot.clone()));
    slot.set_offset_text("1:2x".to_owned());
    assert!(slot.has_input_problem());
    rig.run(&clocks.revert_command);
    let slots = clocks.slots.to_vec();
    assert!(
        slots
            .iter()
            .all(|slot| !slot.has_input_problem() && each(slot, |case| !case.has_input_problem()).iter().all(|ok| *ok))
    );
    assert!(!clocks.has_pending_input.get());
}

#[test]
fn max_items_block_and_voice_duration_are_applied_on_leaving_the_field() {
    let rig = Rig::open(ProgrammingTab::Clocks);
    rig.open_clock(1);
    let fill = rig.slot_of(ClockSlotKind::Fill);
    let block = fill.block.get();
    fill.set_block_text("2x".to_owned());
    assert_eq!((fill.block.get(), fill.block_text()), (block, block.to_string()));
    assert_eq!(
        fill.input_problem.get(),
        format!("« 2x » n'est pas un numéro de bloc (1, 2…) : le bloc reste {block}.")
    );
    for text in ["12", "1a"] {
        fill.set_max_items_text(text.to_owned());
        assert_eq!((fill.max_items.get(), fill.max_items_text().as_str()), (Some(12), "12"));
    }
    let voice = rig.slot_of(ClockSlotKind::VoiceTrack);
    let last = |text: &str| {
        voice.set_duration_text(text.to_owned());
        (voice.duration_ms.get(), voice.duration_text())
    };
    assert_eq!(last("45").0, Some(45_000));
    let longest = (Some(10 * MINUTE), "10:00".to_owned());
    assert_eq!(last("25:00"), longest);
    assert_eq!(voice.input_problem.get(), "Durée ramenée à 10:00 (de 0:01 à 10:00).");
    assert_eq!(last("3x"), longest);
}

#[test]
fn closing_the_post_while_typing_a_time_asks_and_names_the_clock() {
    let rig = Rig::weekend();
    let first = case(&rig.condition(), 0);
    rig.type_and_stay(from_field(&first, "18:30"));
    assert!(!rig.clocks.is_dirty.get());
    assert!(rig.post.shell.needs_close_confirmation(), "une heure tapée serait perdue");
    assert!(rig.is_unsaved(ProgrammingTab::Clocks));
    assert_eq!(rig.prog.unsaved_text(), "Non enregistré : l'horloge WEEKEND");
    let (closed, asked) = rig.close_window(false);
    let asked = asked.unwrap();
    assert!(!closed);
    assert_eq!(asked.question, "Quitter sans enregistrer la programmation ?");
    assert!(asked.detail.starts_with("Non enregistré : l'horloge WEEKEND"), "{}", asked.detail);
    assert_eq!(first.from_minute.get(), 18 * 60 + 30, "la saisie est appliquée avant de demander");
    assert!(rig.clocks.is_dirty.get());
}

#[test]
fn closing_the_post_with_a_refused_time_keeps_it_open_and_says_why() {
    let rig = Rig::weekend();
    rig.type_and_stay(from_field(&case(&rig.condition(), 0), "25:00"));
    assert_eq!(
        rig.close_window(true),
        (false, None),
        "le poste ne se ferme pas en perdant la saisie"
    );
    assert_eq!((rig.clocks.status.get().as_str(), rig.clocks.has_error.get()), (REFUSED, true));
}
