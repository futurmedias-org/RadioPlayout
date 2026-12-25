//! Dialogue « Régénérer… » : periode, apercu, bouton nomme par son effet, rapport.

use std::{cell::Cell, rc::Rc, sync::Arc};

use chrono::NaiveDate;
use radio_client_presentation::view_models::{DayValue, GenerateViewModel, LogListItem};
use radio_contracts::{ConflictSeverity, GenerationReportDto, LogHourDto, ScheduleConflictKind, TimeZone, schedule_conflict_text};

use super::support::{FakeLogStore, at, at_time, can, conflict, day, find, hour, plus_hours, run};

/// Aucune heure ecrite ; la liste principale et un ecran.
fn empty() -> FakeLogStore {
    let store = FakeLogStore::default();
    store.add_screen_list();
    store
}

fn september(day: u32) -> DayValue {
    DayValue(NaiveDate::from_ymd_opt(2026, 9, day).unwrap())
}

fn build(store: FakeLogStore, list_id: i32) -> (Rc<GenerateViewModel>, Arc<FakeLogStore>) {
    let store = Arc::new(store);
    let lists = store
        .lists
        .lock()
        .unwrap()
        .iter()
        .cloned()
        .map(|list| Rc::new(LogListItem(list)))
        .collect();
    let now = Rc::new(|| at_time(10, 30));
    let vm = GenerateViewModel::new(store.clone(), 1, TimeZone::UTC, lists, list_id, september(21).0, now);
    (vm, store)
}

fn actions(vm: &GenerateViewModel) -> Vec<&'static str> {
    vm.preview.to_vec().iter().map(|row| row.action.name()).collect()
}

fn groups(vm: &GenerateViewModel) -> Vec<String> {
    vm.preview_groups.to_vec().iter().map(|group| group.title.clone()).collect()
}

#[test]
fn period_text_and_ranges_follow_the_dates_and_hour_window() {
    let (vm, _) = build(empty(), 0);
    let text = vm.period_text();
    assert!(
        text.contains("lundi 21 septembre 2026") && text.contains("toute la journée") && text.contains("1 jour, 24 heures"),
        "{text}"
    );
    assert_eq!(vm.ranges(), [(day(), plus_hours(day(), 24))]);
    vm.to_date.set(september(23));
    vm.hour_from.set(6);
    vm.hour_to.set(9);
    let text = vm.period_text();
    assert!(text.contains("de 06:00 à 10:00") && text.contains("3 jours, 12 heures"), "{text}");
    assert_eq!(vm.hour_choices.len(), 24);
    assert_eq!(vm.hour_choices[6].label, "06:00");
    let ranges = vm.ranges();
    assert_eq!(ranges.len(), 3);
    assert_eq!(ranges[1], (plus_hours(day(), 30), plus_hours(day(), 34)));
    vm.hour_to.set(3);
    assert_eq!(vm.hour_from.get(), 3, "la borne basse suit quand la haute passe dessous");
    vm.from_date.set(september(26));
    assert_eq!(vm.to_date.get(), september(26));
}

#[test]
fn preview_classifies_hours_and_options_reclassify_without_a_new_call() {
    let store = empty();
    store.put(LogHourDto {
        is_manually_edited: true,
        ..hour(at_time(1, 0), 0, Vec::new())
    });
    store.put(hour(at_time(2, 0), 1, Vec::new()));
    store.put(hour(at_time(3, 0), 0, Vec::new()));
    let (vm, store) = build(store, 0);

    assert!(!can(&vm.run_command), "pas d'apercu");
    assert!(!vm.overwrite.get(), "« Écraser les heures planifiées » est decoche par defaut");
    assert_eq!(vm.run_text(), "Générer");
    run(&vm.preview_command);
    assert!(vm.has_preview.get());
    assert_eq!(vm.preview.len(), 24);
    let row = |index| at(&vm.preview, index);
    assert_eq!(row(0).hour_text, "00:00", "une periode d'un jour : l'heure seule");
    assert_eq!(
        actions(&vm)[..4],
        ["à générer", "conservée", "déjà dans la playlist", "conservée"],
        "jamais « VERROUILLÉE » en rouge : un etat normal"
    );
    assert!(row(23).has_no_clock);
    assert_eq!(row(23).clock_name, "Aucune horloge dans la grille");
    assert_eq!(
        vm.summary.get(),
        "24 heures : 21 à générer, 0 à régénérer, 2 conservées, 1 déjà dans la playlist · 1 sans horloge dans la grille · liste principale : les écrans sont générés d'abord, leur place est réservée"
    );
    assert_eq!(vm.run_text(), "Générer 21 heures");
    assert_eq!(
        groups(&vm),
        ["21 heures à générer", "2 heures conservées", "1 heure déjà dans la playlist"]
    );
    let expanded: Vec<_> = vm.preview_groups.to_vec().iter().map(|g| g.is_expanded.get()).collect();
    assert_eq!(
        expanded,
        [true, false, false],
        "ce qui sera ecrit d'abord, deplie ; le reste replie"
    );
    assert!(at(&vm.preview_groups, 2).detail.contains("intouchables"));

    vm.overwrite.set(true);
    assert_eq!(actions(&vm)[1], "conservée", "« Garder les heures modifiées à la main » actif");
    assert_eq!(actions(&vm)[3], "à régénérer");
    assert_eq!(vm.run_text(), "Générer 21 heures, en régénérer 1");
    vm.keep_manual.set(false);
    assert_eq!(actions(&vm)[1], "à régénérer");
    assert_eq!(
        groups(&vm),
        ["21 heures à générer", "2 heures à régénérer", "1 heure déjà dans la playlist"]
    );
    assert_eq!(store.calls_of("preview").len(), 1, "reclassement local");

    vm.hour_to.set(5);
    assert!(!vm.has_preview.get(), "la periode a change : l'apercu est perime");
    assert!(vm.preview_groups.is_empty());
    assert_eq!(vm.run_text(), "Générer");
}

#[test]
fn run_button_names_its_effect_and_a_multi_day_preview_writes_the_day() {
    let store = empty();
    for h in 0..24 {
        store.put(hour(at_time(h, 0), i32::from(h < 11), Vec::new()));
    }
    let (vm, _) = build(store, 0);
    vm.overwrite.set(true);
    run(&vm.preview_command);
    assert_eq!(vm.run_text(), "Régénérer 13 heures");
    assert_eq!(groups(&vm), ["13 heures à régénérer", "11 heures déjà dans la playlist"]);
    vm.to_date.set(september(22));
    run(&vm.preview_command);
    assert_eq!(
        at(&vm.preview, 0).hour_text,
        "lun. 21/09 00:00",
        "plusieurs jours : le jour est ecrit"
    );
    vm.overwrite.set(false);
    assert_eq!(vm.run_text(), "Générer 24 heures", "le lendemain n'existe pas encore");
}

/// « Toutes les listes » en tete, choisi depuis la principale, envoye au serveur ; la principale seule reste possible.
#[test]
fn all_lists_is_offered_first_chosen_from_the_main_list_and_sent_as_such() {
    let (vm, store) = build(empty(), 0);
    assert_eq!(at(&vm.lists, 0).name(), "Toutes les listes (écrans puis principale)");
    assert!(vm.is_all_lists(), "depuis la liste principale, les ecrans sont generes avec elle");
    vm.overwrite.set(true);
    vm.seed_text.set("5");
    run(&vm.preview_command);
    run(&vm.run_command);
    assert_eq!(
        store.calls_of("generate"),
        ["generate:09-21 00-09-22 00:true:true:0:5:all"],
        "l'apercu est celui de la principale, la demande porte sur toutes les listes"
    );

    vm.selected_list
        .set(find(&vm.lists, |list| list.0.is_main() && list.name() == "Liste principale"));
    assert!(!vm.is_all_lists());
    run(&vm.preview_command);
    run(&vm.run_command);
    assert_eq!(
        store.calls_of("generate").last().unwrap(),
        "generate:09-21 00-09-22 00:true:true:0:5",
        "« Liste principale » : la principale seule"
    );
    let (from_screen, _) = build(empty(), 7);
    assert_eq!(from_screen.selected_list.get().0.code, "PUB15", "depuis un ecran, l'ecran seul");
}

#[test]
fn run_generates_each_range_with_the_options_and_reports_conflicts_by_hour() {
    let (vm, store) = build(empty(), 7);
    vm.to_date.set(september(22));
    vm.hour_from.set(4);
    vm.hour_to.set(6);
    vm.seed_text.set("42");
    vm.overwrite.set(true);
    vm.keep_manual.set(false);
    let completed = Rc::new(Cell::new(0));
    let count = completed.clone();
    vm.completed.on(&Rc::downgrade(&vm), move |_, ()| count.set(count.get() + 1));
    run(&vm.preview_command);
    run(&vm.run_command);
    assert_eq!(
        store.calls_of("generate"),
        [
            "generate:09-21 04-09-21 07:true:false:7:42",
            "generate:09-22 04-09-22 07:true:false:7:42"
        ]
    );
    assert_eq!(vm.report().unwrap().hours_generated, 6);
    let text = vm.report_text.get();
    assert!(text.starts_with("6 heures générées, 6 éléments · 2 problèmes à corriger"), "{text}");
    let conflicts = vm.conflicts.to_vec();
    assert_eq!(conflicts.len(), 2);
    assert!(conflicts.iter().all(|c| c.row.is_error() && c.hour_text.ends_with("04:00")));
    assert_eq!(vm.groups.len(), 1);
    let group = at(&vm.groups, 0);
    assert_eq!(group.header_text(), "Heure trop courte ×2");
    assert!(group.is_expanded.get(), "un groupe a corriger est deplie d'office");
    assert_eq!(group.scope_text, "lun. 21/09 04:00 · mar. 22/09 04:00");
    assert!(vm.has_error.get(), "des erreurs sont a lire");
    assert_eq!(completed.get(), 1);
    assert!(!vm.has_preview.get());
}

/// Un rapport de 150 lignes se lit en groupes : ce qui est a corriger deplie et en tete, les longs groupes a verifier replies.
#[test]
fn report_groups_conflicts_by_label_errors_first_and_folds_long_groups() {
    use ConflictSeverity::{Error, Info, Warning};
    use ScheduleConflictKind::{HourLocked, MarkerGap, RuleRelaxed};
    let (vm, _) = build(empty(), 0);
    let mut list: Vec<_> = (0..14)
        .map(|i| conflict(RuleRelaxed, Warning, at_time(i % 5, 0), Some(i as i32), &format!("Titre {i}")))
        .collect();
    list.push(conflict(MarkerGap, Error, at_time(21, 0), Some(12), "Rien n'est prévu"));
    list.push(conflict(HourLocked, Warning, at_time(3, 0), None, "déjà chargée"));
    list.push(conflict(RuleRelaxed, Info, at_time(2, 0), Some(4), "même album"));
    list.push(conflict(RuleRelaxed, Error, at_time(1, 0), Some(9), "Aucun titre"));

    vm.show_conflicts(&list);
    let conflicts = vm.conflicts.to_vec();
    assert_eq!(conflicts.len(), 18);
    assert!(conflicts[..2].iter().all(|c| c.row.is_error()), "a corriger d'abord");
    let groups = vm.groups.to_vec();
    let headers: Vec<_> = groups.iter().map(|g| g.header_text()).collect();
    assert_eq!(
        headers,
        [
            "Règles ignorées ×1",
            "Trou avant un repère ×1",
            "Rotation assouplie ×14",
            "Heure déjà à l'antenne ×1",
            "Écart accepté ×1"
        ]
    );
    let expanded = || -> Vec<bool> { groups.iter().map(|g| g.is_expanded.get()).collect() };
    assert_eq!(expanded(), [true, true, false, true, true]);
    let relaxed = &groups[2];
    assert_eq!(relaxed.severity_label, "À VÉRIFIER");
    assert_eq!(relaxed.scope_text, "5 heures");
    assert!(relaxed.explanation.contains("séparation"));
    assert!(
        relaxed
            .rows
            .iter()
            .all(|r| r.row.label == "Rotation assouplie" && r.row.advice.contains("RÈGLES"))
    );
    assert_eq!(groups[1].scope_text, "lun. 21/09 21:00");

    assert_eq!(vm.toggle_all_text.get(), "Tout déplier");
    run(&vm.toggle_all_command);
    assert_eq!(expanded(), [true; 5]);
    assert_eq!(vm.toggle_all_text.get(), "Tout replier");
    run(&vm.toggle_all_command);
    assert_eq!(expanded(), [false; 5]);
}

#[test]
fn describe_summarises_a_report_in_operator_words() {
    let conflicts: Vec<_> = (0..7)
        .map(|i| {
            if i < 2 {
                conflict(ScheduleConflictKind::NoClock, ConflictSeverity::Error, at_time(i, 0), None, "x")
            } else {
                conflict(
                    ScheduleConflictKind::RuleRelaxed,
                    ConflictSeverity::Warning,
                    at_time(i, 0),
                    None,
                    "y",
                )
            }
        })
        .collect();
    let report = |hours_generated, hours_skipped, entries, conflicts: &[_], elapsed_seconds| {
        schedule_conflict_text::describe(&GenerationReportDto {
            hours_generated,
            hours_skipped,
            entries,
            conflicts: conflicts.to_vec(),
            elapsed_seconds,
            ..GenerationReportDto::default()
        })
    };
    assert_eq!(
        report(24, 0, 933, &conflicts, 1.23),
        "24 heures générées, 933 éléments · 2 problèmes à corriger · 5 points à vérifier · 1,2 s"
    );
    assert_eq!(report(1, 0, 14, &[], 0.2), "1 heure générée, 14 éléments · rien à corriger · 0,2 s");
    assert_eq!(
        report(2, 1, 30, &conflicts[..1], 0.5),
        "2 heures générées, 30 éléments · 1 problème à corriger · 1 heure ignorée · 0,5 s"
    );
}
