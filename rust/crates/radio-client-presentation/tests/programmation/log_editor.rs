//! L'editeur de log : journee, gestes sur les lignes, generation, conflits, textes.

use std::rc::Rc;

use radio_client_presentation::{
    programming::ProgrammingTab,
    services::{ConfirmSeverity, wording},
    view_models::{ConflictHelpRowViewModel, LogConflictViewModel, LogEditorViewModel, LogHourViewModel},
};
use radio_contracts::{ConflictSeverity, LogHourDto, ScheduleConflictDto, ScheduleConflictKind, TimeZone, schedule_conflict_text};

use super::support::{Desk, FakeLogStore, at, at_time, can, conflict, day, done, find, hour, ids, run, run_with};

#[test]
fn load_builds_the_24_hours_of_the_day_and_selects_the_current_hour() {
    let desk = Desk::new();
    let vm = &desk.vm;
    let hours = vm.hours.to_vec();
    assert_eq!(hours.len(), 24);
    assert_eq!(hours.iter().filter(|h| h.is_generated()).count(), 2);
    assert_eq!(hours[10].state_label(), "PLANIFIÉE");
    assert_eq!(hours[11].state_label(), "CHARGÉE");
    assert_eq!(hours[12].state_label(), "NON GÉNÉRÉE");
    assert!(hours[10].has_errors());
    assert_eq!(hours[10].conflict_text(), "1 à corriger · 1 à vérifier");
    assert_eq!(hours[11].conflict_text(), "", "rien n'est ecrit quand l'heure est propre");
    assert_eq!(hours[10].delta_text(), "−46:32");
    assert!(Rc::ptr_eq(&vm.selected_hour.get().unwrap(), &hours[10]), "l'heure courante");
    let entries = vm.entries.to_vec();
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0].timing_label(), "H");
    assert_eq!(entries[0].type_label(), "JIN");
    assert!(entries[2].is_relaxed);
    assert_eq!(vm.conflicts.len(), 2);
    assert!(at(&vm.conflicts, 0).row.is_error(), "les erreurs d'abord");
    assert_eq!(vm.day_summary.get(), "2/24 heures · 6 éléments · 1 à corriger · 1 à vérifier");
    assert_eq!(vm.date_text(), "lundi 21 septembre 2026");
    assert_eq!(desk.store.calls_of("get:"), ["get:09-21 00-09-22 00"]);
}

#[test]
fn day_and_current_hour_follow_the_station_time_zone() {
    // 10:30 UTC = 12:30 a Paris : la journee commence a 22:00 UTC la veille, l'heure courante est la 13e case.
    let desk = Desk::closed(FakeLogStore::day(), "Europe/Paris".parse().unwrap());
    let vm = desk.vm.clone();
    done!(vm.load(None));
    let hours = vm.hours.to_vec();
    assert_eq!(hours.len(), 24);
    assert_eq!(hours[0].hour_start_utc, day().add_ms(-7_200_000));
    assert_eq!(hours[0].label, "00:00");
    let selected = vm.selected_hour.get().unwrap();
    assert_eq!(selected.label, "12:00");
    assert_eq!(selected.hour_start_utc, at_time(10, 0));
    assert_eq!(vm.entries.len(), 4, "l'heure 10:00 UTC du bouchon");
    assert_eq!(desk.entry(0).time_text, "12:00:00");
    assert_eq!(desk.store.calls_of("get:"), ["get:09-20 22-09-21 22"]);
}

#[test]
fn replace_calls_the_store_and_keeps_the_position_selected() {
    let desk = Desk::new();
    desk.select(2);
    assert!(run(&desk.vm.replace_selected_command));
    assert_eq!(desk.store.calls_of("replace"), ["replace:3"]);
    assert_eq!(desk.entry(2).artist(), "Nouveau");
    assert!(Rc::ptr_eq(&desk.selected(), &desk.entry(2)));
    assert!(desk.status().contains("Nouveau — Titre 3"), "{}", desk.status());
    assert!(!desk.vm.has_error.get());
}

#[test]
fn remove_asks_for_confirmation_and_does_nothing_when_refused() {
    let desk = Desk::new();
    desk.select(1);
    desk.dialogs.answer.set(false);
    run(&desk.vm.remove_selected_command);
    assert!(desk.store.calls_of("remove").is_empty());
    assert_eq!(desk.vm.entries.len(), 4);

    desk.dialogs.answer.set(true);
    run(&desk.vm.remove_selected_command);
    assert_eq!(desk.store.calls_of("remove"), ["remove:2"]);
    assert_eq!(desk.vm.entries.len(), 3);
    assert_eq!(desk.selected().position(), 1, "la ligne suivante prend la selection");
    assert_eq!(desk.hour(10).count.get(), 3);
}

#[test]
fn move_up_and_down_respect_bounds_and_follow_the_entry() {
    let desk = Desk::new();
    let vm = &desk.vm;
    desk.select(0);
    assert!(!can(&vm.move_up_command));
    assert!(can(&vm.move_down_command));
    desk.select(3);
    assert!(!can(&vm.move_down_command));
    run(&vm.move_up_command);
    assert_eq!(desk.store.calls_of("move"), ["move:4:2"]);
    assert_eq!((desk.selected().id(), desk.selected().position()), (4, 2));
    assert_eq!(desk.entry(3).id(), 3);
}

#[test]
fn loaded_hour_is_read_only_here() {
    let desk = Desk::new();
    let vm = &desk.vm;
    desk.select_hour(11);
    assert_eq!(vm.entries.len(), 2);
    assert!(vm.selected_entry.get().is_some());
    assert!(!can(&vm.replace_selected_command));
    assert!(!can(&vm.remove_selected_command));
    assert!(!can(&vm.move_down_command));
    // Heure chargee pas encore finie (contrat 1.26) : les lignes restent en lecture seule, le geste de l'heure regenere sa suite.
    assert!(can(&vm.regenerate_hour_command));
    assert_eq!(vm.regenerate_hour_label(), "Régénérer la suite");
    desk.select_hour(12);
    assert!(vm.entries.is_empty());
    assert!(!can(&vm.regenerate_hour_command), "rien a regenerer : heure non generee");
}

#[test]
fn generate_day_confirms_overwrite_only_when_planned_hours_exist_and_reports() {
    let desk = Desk::new();
    let vm = &desk.vm;
    desk.dialogs.answer.set(false);
    run(&vm.generate_day_command);
    assert_eq!(
        desk.dialogs.asked.borrow().len(),
        1,
        "une heure planifiee existe : confirmation demandee"
    );
    assert!(desk.store.calls_of("generate").is_empty());

    desk.dialogs.answer.set(true);
    run(&vm.generate_day_command);
    assert_eq!(
        desk.store.calls_of("generate").last().unwrap(),
        "generate:09-21 00-09-22 00:true:false:0::all"
    );
    assert_eq!(vm.hours.to_vec().iter().filter(|h| h.is_generated()).count(), 24);
    assert!(desk.hour(11).is_loaded(), "l'heure chargee n'est pas touchee");
    assert!(desk.status().starts_with("23 heures générées"), "{}", desk.status());

    // Lendemain : aucune heure planifiee, pas de confirmation.
    run(&vm.next_day_command);
    assert_eq!(vm.date_text(), "mardi 22 septembre 2026");
    let asked = desk.dialogs.asked.borrow().len();
    run(&vm.generate_day_command);
    assert_eq!(desk.dialogs.asked.borrow().len(), asked);
    assert_eq!(
        desk.store.calls_of("generate").last().unwrap(),
        "generate:09-22 00-09-23 00:false:false:0::all"
    );
}

#[test]
fn regenerate_hour_confirms_and_reloads_that_hour() {
    let desk = Desk::new();
    assert!(run(&desk.vm.regenerate_hour_command));
    assert_eq!(desk.dialogs.asked.borrow().len(), 1);
    assert_eq!(desk.store.calls_of("regen"), ["regen:10"]);
    assert_eq!(desk.vm.selected_hour.get().unwrap().label, "10:00");
    assert_eq!(desk.vm.entries.len(), 1);
    assert_eq!(desk.entry(0).artist(), "Regen");
}

#[test]
fn store_failure_is_shown_never_thrown() {
    let store = FakeLogStore::day();
    *store.fail.lock().unwrap() = Some("serveur injoignable".to_owned());
    let desk = Desk::of(store);
    assert!(desk.vm.has_error.get());
    assert!(desk.status().contains("serveur injoignable"));
    assert!(desk.vm.hours.is_empty());
}

#[test]
fn selecting_a_conflict_selects_its_line() {
    let desk = Desk::new();
    let warning = find(&desk.vm.conflicts, |c| c.row.is_warning());
    desk.vm.selected_conflict.set(Some(warning));
    assert_eq!(desk.selected().position(), 2);
}

/// Un conflit se lit en trois morceaux : gravite en mots, libelle du catalogue, phrase ; le conseil vient du serveur ou du catalogue ; le detail va dans l'infobulle.
#[test]
fn conflict_rows_show_label_sentence_advice_and_keep_the_detail_for_the_tooltip() {
    let desk = Desk::new();
    let error = at(&desk.vm.conflicts, 0);
    let error = &error.row;
    assert_eq!(error.severity_label, "À CORRIGER");
    assert_eq!(error.label, "Heure trop courte");
    assert_eq!(error.position_text, "#4");
    assert!(error.message().starts_with("Il manque 46:32"));
    assert_eq!(
        error.advice, "Ajoutez un titre, ou un remplissage automatique en fin d'horloge.",
        "sans conseil du serveur, celui du catalogue"
    );
    assert_eq!(error.tool_tip_text(), None, "sans detail du serveur, pas d'infobulle");

    let warning = at(&desk.vm.conflicts, 1);
    assert_eq!(warning.row.severity_label, "À VÉRIFIER");
    assert_eq!(warning.row.label, "Rotation assouplie");
    assert!(warning.row.is_warning());

    let served = LogConflictViewModel::new(ScheduleConflictDto {
        advice: Some("Ajoutez un titre avant le repère.".to_owned()),
        detail: Some("repère souple à +46:40 · trou 2:07 · tolérance 30 s".to_owned()),
        ..conflict(
            ScheduleConflictKind::MarkerGap,
            ConflictSeverity::Error,
            day(),
            Some(7),
            "Rien n'est prévu pendant 2:07 avant le repère souple de 23:46:40 : silence à l'antenne si le repère attend son heure.",
        )
    });
    assert_eq!(served.row.label, "Trou avant un repère");
    assert_eq!(
        served.row.advice, "Ajoutez un titre avant le repère.",
        "le conseil du serveur, plus precis, l'emporte"
    );
    assert_eq!(
        served.row.tool_tip_text(),
        Some("repère souple à +46:40 · trou 2:07 · tolérance 30 s")
    );
    assert_eq!(served.row.position_text, "#8");

    let edited = "Heure modifiée à la main le 23/09 à 12:00 par julie · v4";
    let info = LogConflictViewModel::new(conflict(
        ScheduleConflictKind::ManualEdit,
        ConflictSeverity::Info,
        day(),
        None,
        edited,
    ));
    assert_eq!(info.row.severity_label, "INFO");
    assert_eq!(info.row.label, "Modifiée à la main");
    assert!(info.row.is_info());
    assert_eq!(info.row.position_text, "");
    assert_eq!(info.row.advice, "Rien à faire.");
    let help = ConflictHelpRowViewModel::all();
    assert_eq!(help.len(), schedule_conflict_text::catalogue().len());
    assert!(
        help.iter()
            .any(|r| r.label() == "Rotation assouplie" && r.is_warning() && r.advice().contains("RÈGLES"))
    );
    assert_eq!(
        LogEditorViewModel::day_summary_text(24, 24, 933, 0, 0),
        "24/24 heures · 933 éléments · rien à corriger"
    );
}

/// Toutes les lignes du jour, une heure = un bloc ; une ligne d'un autre bloc choisit son heure.
#[test]
fn day_lines_are_grouped_by_hour_and_choosing_a_line_of_another_hour_chooses_that_hour() {
    let desk = Desk::new();
    let vm = &desk.vm;
    let (ten, eleven) = (desk.hour(10), desk.hour(11));
    let expanded = || -> Vec<String> {
        let hours = vm.hours.to_vec().into_iter();
        hours.filter(|h| h.is_expanded.get()).map(|h| h.label.clone()).collect()
    };
    let hours: Vec<_> = vm.day_entries.to_vec().iter().map(|e| e.hour().unwrap().label.clone()).collect();
    assert_eq!(hours, ["10:00", "10:00", "10:00", "10:00", "11:00", "11:00"]);
    assert_eq!(
        expanded(),
        ["10:00"],
        "l'heure choisie est depliee, les autres blocs restent replies"
    );
    assert!(ten.is_current.get());
    assert!(ten.show_clock_name.get(), "premiere heure de l'horloge");
    assert!(!eleven.show_clock_name.get(), "meme horloge : le nom n'est pas repete");
    assert_eq!(ten.summary_text(), "PLANIFIÉE · 4 éléments · 13:20 · écart −46:32");
    assert_eq!(vm.hour_title(), "Heure 10:00 · Standard");

    vm.selected_entry.set(Some(find(&vm.day_entries, |e| e.id() == 12)));
    assert!(Rc::ptr_eq(&vm.selected_hour.get().unwrap(), &eleven));
    assert_eq!(desk.selected().id(), 12, "la ligne reste choisie");
    assert_eq!(vm.entries.len(), 2);
    assert!(!ten.is_current.get());
    assert!(eleven.is_expanded.get());
    assert!(vm.selected_hour_hint().contains("se modifient dans la playlist d'antenne"));

    vm.toggle_hour(&eleven);
    assert!(!eleven.is_expanded.get(), "un bloc deplie se replie");
    assert!(Rc::ptr_eq(&vm.selected_hour.get().unwrap(), &eleven), "l'heure reste choisie");
    vm.toggle_hour(&ten);
    assert!(!ten.is_expanded.get(), "le bloc de 10:00, reste deplie, se replie");
    vm.toggle_hour(&ten);
    assert!(
        Rc::ptr_eq(&vm.selected_hour.get().unwrap(), &ten),
        "un bloc replie se deplie et devient l'heure choisie"
    );
    vm.expand_all_hours();
    assert_eq!(expanded(), ["10:00", "11:00"]);
    vm.collapse_other_hours();
    assert_eq!(expanded(), ["10:00"]);
    desk.select_hour(12);
    let hint = vm.selected_hour_hint();
    assert!(hint.contains("non générée") && hint.contains("Régénérer…"), "{hint}");
}

#[test]
fn an_edit_replaces_the_lines_of_its_hour_in_place_in_the_day() {
    let desk = Desk::new();
    desk.select(2);
    run(&desk.vm.replace_selected_command);
    assert_eq!(
        ids(&desk.vm.day_entries),
        [1, 2, 903, 4, 11, 12],
        "la nouvelle ligne prend la place de l'ancienne, l'heure suivante ne bouge pas"
    );
    assert!(
        Rc::ptr_eq(&desk.selected(), &at(&desk.vm.day_entries, 2)),
        "meme instance dans la liste du jour et dans l'heure"
    );
}

/// Regle T7 : chaque confirmation pose la question et porte le verbe ; un element sans artiste s'ecrit par son titre seul.
#[test]
fn confirmations_name_the_action_and_the_item() {
    let desk = Desk::new();
    desk.dialogs.answer.set(false);
    desk.select(0);
    run(&desk.vm.remove_selected_command);
    let c = desk.confirmation();
    assert_eq!((&*c.question, &*c.verb), ("Retirer « Jingle » de l'heure 10:00 ?", "Retirer"));
    assert_eq!((c.severity, &*c.safe_choice), (ConfirmSeverity::Destructive, "Annuler"));
    run(&desk.vm.regenerate_hour_command);
    let c = desk.confirmation();
    assert_eq!((&*c.question, &*c.verb), ("Régénérer l'heure 10:00 ?", "Régénérer l'heure"));
    assert_eq!(c.severity, ConfirmSeverity::Destructive);
    run(&desk.vm.generate_day_command);
    let c = desk.confirmation();
    assert_eq!(c.question, "Régénérer les heures planifiées du lundi 21 septembre 2026 ?");
    assert_eq!(c.verb, "Régénérer 1 heure");
    assert!(c.detail.contains("modifications à la main sont perdues"), "{}", c.detail);
    assert!(!desk.dialogs.asked.borrow().iter().any(|asked| asked == "Programmation"));
}

#[test]
fn tabs_are_named_in_the_order_of_the_job_and_open_from_the_command_line() {
    let labels: Vec<_> = ProgrammingTab::ALL.iter().map(|tab| tab.label()).collect();
    assert_eq!(
        labels,
        ["LOG", "GRILLE", "HORLOGES", "SÉQUENCES", "RÈGLES", "CAMPAGNES", "VOICE TRACK"]
    );
    let opened = |arguments: &[&str]| ProgrammingTab::from_arguments(arguments.iter().copied());
    assert_eq!(opened(&["--demo", "--clocks"]), Some(ProgrammingTab::Clocks));
    assert_eq!(opened(&["--campaigns"]), Some(ProgrammingTab::Campaigns));
    assert_eq!(opened(&["--log-editor"]), Some(ProgrammingTab::Log));
    assert_eq!(opened(&["--demo"]), None);
}

#[test]
fn hour_rail_writes_the_gap_against_the_tolerance_and_the_audit_without_a_version_number() {
    let desk = Desk::new();
    let rail = LogHourViewModel::new(day(), TimeZone::UTC);
    let apply = |change: fn(&mut LogHourDto)| {
        let mut dto = hour(day(), 0, Vec::new());
        change(&mut dto);
        rail.apply(Some(Rc::new(dto)), None, None);
    };
    apply(|dto| dto.delta_ms = -4_000);
    assert_eq!(
        (rail.is_short(), rail.is_long()),
        (false, false),
        "−0:04 reste dans la tolerance de −5 s"
    );
    assert_eq!(rail.delta_text(), "−0:04");
    apply(|dto| dto.delta_ms = -6_000);
    assert!(rail.is_short());
    apply(|dto| dto.delta_ms = 11_000);
    assert!(rail.is_long(), "au-dela de +10 s le dernier titre sera coupe");
    apply(|dto| {
        dto.version = 3;
        dto.edited_by = Some("julie".to_owned());
        dto.edited_from = Some("10.0.0.12".to_owned());
        dto.edited_at_utc = Some(at_time(14, 5));
    });
    assert_eq!(rail.audit_text.get(), "modifiée par julie (10.0.0.12) le lun. 21/09 à 14:05");
    assert!(wording::find_banned(&rail.audit_text.get()).is_empty(), "jamais « v3 » a l'ecran");
    assert_eq!(desk.vm.hour_insert_target().label(), "heure 10:00 · après la ligne 1");
}

#[test]
fn a_line_dropped_with_the_mouse_lands_in_its_own_planned_hour_and_nowhere_else() {
    let desk = Desk::new();
    let vm = desk.vm.clone();
    desk.select_hour(11);
    let loaded = desk.entry(0);
    assert!(!vm.can_drag_entry(Some(&loaded)), "heure deja chargee : lecture seule ici");
    desk.select_hour(10);
    let e = vm.entries.to_vec();
    assert_eq!(ids(&vm.entries), [1, 2, 3, 4]);
    assert!(vm.can_drag_entry(Some(&e[3])));

    let drop = |entry, target, after| vm.drop_position_for(Some(entry), false, Some(target), false, after);
    assert_eq!(
        drop(&e[3], &e[1], false),
        Some(1),
        "lachee sur le haut de la 2e ligne : elle prend sa place"
    );
    assert_eq!(drop(&e[0], &e[2], true), Some(2), "vers le bas, la ligne quitte d'abord sa place");
    assert_eq!(drop(&e[0], &e[3], true), Some(3), "sous la derniere ligne");
    assert_eq!(drop(&e[1], &e[2], false), None, "meme place");
    assert_eq!(drop(&e[1], &e[0], true), None, "meme place");
    assert_eq!(drop(&e[1], &loaded, false), None, "une ligne ne change pas d'heure");
    assert_eq!(drop(&loaded, &e[1], false), None);

    let moved = e[3].clone();
    done!(vm.move_entry_to(&moved, 1));
    assert_eq!(
        desk.store.calls_of("move"),
        ["move:4:1"],
        "meme appel au serveur que Monter / Descendre"
    );
    assert_eq!(desk.selected().id(), 4, "la ligne deplacee reste choisie");
    assert_eq!(ids(&vm.entries), [1, 4, 2, 3]);
    assert_eq!(desk.status(), "Déplacé en position 2");
}

/// Une reponse en retard ne remplace pas la journee choisie depuis (corrige : le C# affichait la derniere reponse arrivee).
#[test]
fn a_late_answer_never_replaces_the_day_chosen_since() {
    let desk = Desk::new();
    let vm = desk.vm.clone();
    let first = vm.clone();
    radio_client_presentation::abstractions::start(async move {
        first.load(None).await;
    });
    run(&vm.next_day_command);
    assert_eq!(vm.date_text(), "mardi 22 septembre 2026");
    assert!(vm.day_entries.is_empty());
    assert_eq!(at(&vm.hours, 0).hour_start_utc.naive().format("%d").to_string(), "22");
}

#[test]
fn the_selection_extends_with_the_keyboard_and_a_simple_choice_ends_it() {
    let desk = Desk::new();
    let vm = &desk.vm;
    desk.select(1);
    run_with(&vm.extend_selection_command, 1);
    assert!(vm.has_multi_selection());
    assert_eq!(vm.marked_entries().iter().map(|e| e.id()).collect::<Vec<_>>(), [2, 3]);
    desk.select(0);
    assert!(!vm.has_multi_selection());
}
