//! L'ecran Programmation sur la demonstration : LOG, onglets, touches, dialogue Générer, garde des modifications.

use std::rc::Rc;

use radio_client_presentation::{
    programming::{LogHourRow, LogPageViewModel, LogRow, ProgrammingTab},
    shell::Screen as _,
    shortcuts::{ShortcutScope, shortcut_catalog},
    view_models::PlayoutMode,
};
use radio_contracts::{ItemKind, UserRole, perm, permission_catalog as rights_catalog};
use radio_ui::{model::ToValue, value::Value};

use super::{
    fake_page::FakePages,
    rig::{Rig, RigOptions, only, opening, this_hour},
    support::{at, plus_hours, run_with},
};
use crate::harness::{settle, wait_until};

fn hour_rows(page: &LogPageViewModel) -> Vec<Rc<LogHourRow>> {
    page.rows.to_vec().iter().filter_map(|row| row.as_hour().cloned()).collect()
}

// ---- LOG

#[test]
fn log_opens_on_the_current_hour_with_states_written_on_the_rail() {
    let rig = Rig::new();
    let log = &rig.log;
    assert_eq!(rig.screen_key(), "programmation");
    assert_eq!(log.hours.len(), 24);
    let hour = rig.hour();
    assert!(hour.is_current.get());
    assert_eq!(hour.hour_start_utc, this_hour());
    assert_eq!(
        hour.state_label(),
        "PLANIFIÉE",
        "l'heure en cours de la demonstration est modifiable"
    );
    let hours = log.hours.to_vec();
    let past = hours.iter().filter(|h| h.hour_start_utc < hour.hour_start_utc);
    let states: Vec<_> = past.filter(|h| h.is_generated()).map(|h| h.state_label()).collect();
    assert_eq!(states, vec!["CHARGÉE"; 14], "une heure passee est chargee");
    assert_eq!(hour_rows(&rig.prog.log_page).len(), 24, "chaque heure a son en-tete, repliable");
    assert_eq!(rig.line_rows().len(), hour.count.get(), "seule l'heure choisie est depliee");
    assert!(!rig.screen_rows().is_empty(), "les ecrans pub integres ont leur en-tete de groupe");
    let audit = rig.prog.log_page.hour_audit_text();
    assert!(audit.starts_with("générée le"), "{audit}");
    assert!(!log.conflicts.is_empty());
    assert_eq!(rig.prog.base().badge.get(), "", "rien n'est en cours de modification");
    assert_eq!(log.date.get(), opening().date());
}

#[test]
fn hour_blocks_fold_and_lines_select_across_hours() {
    let rig = Rig::new();
    let (log, page) = (&rig.log, &rig.prog.log_page);
    let current = rig.hour();
    let lines = rig.line_rows().len();
    let previous = rig.hour_at(plus_hours(current.hour_start_utc, -1));
    let row_of = |hour| hour_rows(page).into_iter().find(|row| Rc::ptr_eq(&row.hour, hour)).unwrap();
    run_with(&page.toggle_hour_command, row_of(&previous));
    assert!(Rc::ptr_eq(&rig.hour(), &previous), "deplier un bloc en fait l'heure choisie");
    assert_eq!(rig.line_rows().len(), lines + previous.count.get());

    // Une ligne d'une autre heure : son heure devient l'heure choisie.
    let of_current = |row: &Rc<_>| {
        let row: &radio_client_presentation::programming::LogLineRow = row;
        row.entry.dto.kind == ItemKind::Music && Rc::ptr_eq(&row.entry.hour().unwrap(), &current)
    };
    let row = rig.line_rows().into_iter().find(of_current).unwrap();
    page.selected_row.set(Some(LogRow::Line(row.clone())));
    settle();
    assert!(Rc::ptr_eq(&rig.selected(), &row.entry));
    assert!(Rc::ptr_eq(&rig.hour(), &current));
    assert!(row.is_selected.get());

    // Entrée sur un en-tete : le bloc se plie.
    page.selected_row.set(Some(LogRow::Hour(row_of(&previous))));
    assert!(rig.press("Enter"));
    assert!(!previous.is_expanded.get());
    assert!(!log.is_busy.get());
}

#[test]
fn keyboard_replaces_moves_and_removes_a_line_of_a_planned_hour() {
    let rig = Rig::new();
    let line = rig.music()[1].clone();
    rig.select(&line);
    let (position, count) = (line.position(), rig.log.entries.len());
    rig.press("R");
    let replaced = rig.selected();
    assert_eq!(replaced.position(), position, "un nouveau tirage, a la meme place");
    assert_ne!(replaced.id(), line.id());
    assert!(rig.status().starts_with("Remplacé par"), "{}", rig.status());

    rig.press("Ctrl+Down");
    assert_eq!(rig.selected().id(), replaced.id());
    assert_eq!(rig.selected().position(), position + 1, "descend d'un rang");

    rig.press("Delete");
    rig.answer(true);
    assert_eq!(rig.log.entries.len(), count - 1);
    let is_gone = |rows: Vec<i64>| !rows.contains(&replaced.id());
    assert!(is_gone(rig.log.entries.to_vec().iter().map(|e| e.id()).collect()));
    assert!(
        is_gone(rig.line_rows().iter().map(|r| r.entry.id()).collect()),
        "la liste du jour suit"
    );
}

#[test]
fn remove_asks_in_the_window_and_the_safe_choice_keeps_the_line() {
    let rig = Rig::new();
    let line = rig.music()[0].clone();
    rig.select(&line);
    rig.press("Delete");
    let ask = rig.question();
    assert!(
        ask.question.contains(line.title()) && ask.question.contains("Retirer"),
        "{}",
        ask.question
    );
    assert!(rig.post.dialogs.current.get().unwrap().is_destructive());
    rig.answer(false);
    assert!(rig.log.entries.to_vec().iter().any(|e| e.id() == line.id()));
}

#[test]
fn day_navigation_keys_follow_the_catalog() {
    let rig = Rig::new();
    let today = rig.log.date.get();
    rig.press("Alt+Right");
    assert_eq!(rig.log.date.get(), today.succ_opt().unwrap());
    rig.press("Alt+Right");
    rig.press("Alt+Right");
    assert!(rig.prog.log_page.is_day_empty(), "trois jours plus loin, rien n'est encore genere");
    rig.press("Alt+Home");
    assert_eq!(rig.log.date.get(), today);
    let hour = rig.hour().hour_start_utc;
    assert_eq!(hour, this_hour());
    rig.press("Alt+Up");
    assert_eq!(rig.hour().hour_start_utc, plus_hours(hour, -1));
}

#[test]
fn media_side_panel_inserts_the_chosen_item_after_the_selected_line() {
    let rig = Rig::new();
    let page = &rig.prog.log_page;
    let line = rig.music()[0].clone();
    rig.select(&line);
    rig.press("Ctrl+M");
    assert!(page.show_media_pane());
    let media = page.media.clone().unwrap();
    wait_until("la mediatheque", || !media.items.is_empty() && !media.is_busy.get());
    settle();
    assert_eq!(
        page.insert_target_text(),
        format!("Insérer dans : heure {} · après la ligne {}", rig.hour().label, line.position() + 1)
    );
    let item = media
        .items
        .to_vec()
        .into_iter()
        .find(|row| !row.is_missing() && row.kind() == ItemKind::Music)
        .unwrap();
    media.selected_item.set(Some(item.clone()));
    media.set_selected_rows(std::slice::from_ref(&item));
    settle();
    rig.run(&media.insert_next_command);
    let lines = rig.log.entries.to_vec();
    let inserted = lines.iter().find(|e| e.position() == line.position() + 1).unwrap();
    assert_eq!(inserted.title(), item.title(), "bien celui choisi dans le volet");
    let audit = rig.hour().audit_text.get();
    assert!(audit.starts_with("modifiée par"), "{audit}");
    rig.press("Ctrl+M");
    assert!(page.show_conflicts_pane());
}

#[test]
fn conflict_help_names_the_kind() {
    let rig = Rig::new();
    let page = &rig.prog.log_page;
    let host = rig.log.entries.to_vec().into_iter().find(|e| e.has_overlay()).unwrap();
    let text = host.overlay_short_text();
    assert!(text.starts_with("voix ") && text.contains(" à "), "{text}");
    let conflict = at(&rig.log.conflicts, 0);
    run_with(&page.open_conflict_help_command, conflict.clone());
    assert!(page.show_conflict_help.get());
    assert_eq!(page.focused_help.get().unwrap().label(), conflict.row.label);
    rig.press("Escape");
    assert!(!page.show_conflict_help.get());
    assert_eq!(rig.screen_key(), "programmation");
}

#[test]
fn export_and_import_an_hour_through_the_file_pickers() {
    let rig = Rig::new();
    let file = rig.post.data_dir.join("heure.m3u");
    rig.post.files.file_to_save.replace(Some(file.clone()));
    assert!(run_with(&rig.log.export_hour_command, "m3u"));
    wait_until("l'export", || file.is_file());
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.trim_start_matches('\u{feff}').starts_with("#EXTM3U"), "{text}");
    let name = rig.post.files.suggested_name.borrow().clone().unwrap();
    assert!(name.ends_with("h.m3u") && !name.contains(' '), "{name}");

    rig.post.files.files.replace(Some(vec![file]));
    rig.press("Ctrl+I");
    rig.answer(true);
    let wanted = format!("Heure {} importée", rig.hour().label);
    wait_until("l'import", || rig.status().starts_with(&wanted));
}

// ---- Générer

#[test]
fn generate_dialog_previews_runs_with_progress_and_reports() {
    let rig = Rig::new();
    rig.press("Ctrl+Shift+G");
    assert!(rig.prog.is_generate_open());
    let dialog = rig.prog.generate.get().unwrap();
    wait_until("l'apercu", || dialog.has_preview.get());
    run_with(&dialog.set_horizon_command, 3);
    assert_eq!(dialog.day_count(), 3);
    rig.press("F5");
    wait_until("l'apercu", || dialog.has_preview.get());
    let text = dialog.run_text();
    assert!(text.starts_with("Générer") && text.contains("heures"), "{text}");
    dialog.overwrite.set(true);
    assert!(dialog.keep_manual.get(), "les heures modifiees a la main sont gardees par defaut");
    settle();
    wait_until("l'apercu", || dialog.has_preview.get() && !dialog.is_busy.get());
    assert!(!rig.type_key("Alt+D2", false), "les touches des onglets restent au dialogue");
    rig.press("Ctrl+Enter");
    wait_until("le rapport", || dialog.has_report());
    assert!(!dialog.is_running.get());
    assert_eq!(dialog.progress_done.get(), dialog.progress_total.get());
    let report = dialog.report_text.get();
    assert!(report.contains("heures générées"), "{report}");
    rig.press("Escape");
    assert!(!rig.prog.is_generate_open());
}

#[test]
fn without_the_right_to_generate_the_dialog_does_not_open_and_says_why() {
    let options = RigOptions {
        access: Some(only(&[perm::ANTENNE_VOIR, perm::PROGRAMMATION_VOIR, perm::PROGRAMMATION_LOG])),
        ..RigOptions::default()
    };
    let rig = Rig::with(options, |_| ());
    rig.press("Ctrl+Shift+G");
    assert!(!rig.prog.is_generate_open());
    let told = rig.question();
    assert_eq!(told.question, "Génération indisponible");
    let right = rights_catalog::label_of(perm::PROGRAMMATION_GENERER);
    assert_eq!(told.detail, format!("Votre compte n'a pas le droit « {right} » sur cette station."));
}

// ---- onglets, touches, garde

#[test]
fn tabs_follow_alt_digits_and_ctrl_page_and_f1_shows_the_keys_of_the_tab() {
    let rig = Rig::new();
    let prog = &rig.prog;
    let selected = || prog.selected_tab.get();
    rig.press("Alt+D3");
    assert_eq!(selected(), ProgrammingTab::Clocks);
    let labels: Vec<_> = prog.tabs.iter().filter(|tab| tab.is_selected()).map(|tab| tab.label).collect();
    assert_eq!(labels, ["HORLOGES"]);
    rig.press("Ctrl+PageDown");
    assert_eq!(selected(), ProgrammingTab::Sequences);
    rig.press("Ctrl+PageUp");
    rig.press("Ctrl+PageUp");
    assert_eq!(selected(), ProgrammingTab::Grid);
    rig.press("F1");
    assert!(prog.show_keys.get());
    let has = |scope, gesture| prog.keys().iter().any(|key| key.scope == scope && key.gesture == gesture);
    assert!(has(ShortcutScope::Grid, "Ctrl+B"));
    assert!(has(ShortcutScope::Programming, "Alt+D1"));
    rig.press("Escape");
    assert!(!prog.show_keys.get());
    assert!(shortcut_catalog::contradictions().is_empty(), "une touche, un sens");

    // Les touches d'antenne ne partent pas d'ici : Espace ne lance rien.
    let main = rig.post.main();
    main.set_mode_command.execute(&PlayoutMode::Assist.to_value());
    rig.show(ProgrammingTab::Log);
    let current = main.current.get().map(|line| line.id);
    assert!(rig.press("Space"));
    assert_eq!(main.current.get().map(|line| line.id), current);
    // Ctrl+L depuis l'antenne revient sur l'ecran, onglet garde.
    rig.show(ProgrammingTab::Grid);
    rig.post.shell.navigate("antenne");
    rig.press("Ctrl+L");
    assert_eq!(rig.screen_key(), "programmation");
    assert_eq!(selected(), ProgrammingTab::Grid);
}

#[test]
fn closing_with_unsaved_programming_asks_and_names_what_would_be_lost() {
    let pages = FakePages::new();
    let rig = Rig::with_pages(&pages);
    let prog = &rig.prog;
    pages.rules.change("les règles");
    pages.grid.change("la grille (3 cases)");
    rig.rest();
    assert_eq!(prog.base().badge.get(), "●", "le rail signale les modifications non enregistrees");
    assert_eq!(
        prog.unsaved_text(),
        "Non enregistré : la grille (3 cases), les règles",
        "dans l'ordre des onglets"
    );
    let marked: Vec<_> = prog.tabs.iter().filter(|tab| tab.has_unsaved()).map(|tab| tab.tab).collect();
    assert_eq!(marked, [ProgrammingTab::Grid, ProgrammingTab::Rules]);
    pages.grid.save();
    rig.rest();

    rig.post.shell.navigate("antenne");
    assert!(prog.needs_close_confirmation());
    let closing = prog.confirm_close();
    let answer = Rc::new(std::cell::Cell::new(None));
    let store = answer.clone();
    radio_client_presentation::abstractions::start(async move { store.set(Some(closing.await)) });
    let ask = rig.question();
    assert_eq!(ask.question, "Quitter sans enregistrer la programmation ?");
    assert_eq!(ask.detail, "Non enregistré : les règles. Ces modifications seront perdues.");
    assert_eq!(ask.safe_choice, "Continuer l'édition");
    rig.answer(false);
    assert_eq!(answer.get(), Some(false));
    assert_eq!(prog.selected_tab.get(), ProgrammingTab::Rules, "l'onglet de la modification");

    pages.rules.save();
    rig.rest();
    assert_eq!(prog.base().badge.get(), "");
    assert!(!prog.needs_close_confirmation());
}

#[test]
fn a_page_receives_its_openings_its_keys_and_its_pending_input() {
    let pages = FakePages::new();
    let rig = Rig::with_pages(&pages);
    let prog = &rig.prog;
    assert_eq!(pages.grid.shown.get(), 0, "un onglet se lit a sa premiere ouverture");
    rig.show(ProgrammingTab::Grid);
    assert_eq!((pages.grid.shown.get(), pages.clocks.shown.get()), (1, 0));
    assert!(rig.press("Ctrl+S"));
    assert_eq!(*pages.grid.keys.borrow(), ["S"]);
    assert!(prog.grid_page().is_some() && prog.sequences().is_none());
    pages.clocks.pending.replace(Some("Heure illisible".to_owned()));
    assert_eq!(prog.apply_pending_input().as_deref(), Some("Heure illisible"));
}

#[test]
fn palette_offers_each_programming_tab() {
    let rig = Rig::new();
    let commands = rig.prog.palette();
    let titles: Vec<_> = commands.iter().map(|command| command.title.as_str()).collect();
    for wanted in [
        "Programmation : LOG",
        "Programmation : CAMPAGNES",
        "Programmation : régénérer… (aperçu avant d'écrire)",
    ] {
        assert!(titles.contains(&wanted), "{wanted} : {titles:?}");
    }
    rig.post.shell.navigate("antenne");
    let clocks = commands.iter().find(|command| command.title == "Programmation : HORLOGES").unwrap();
    clocks.command.execute(&Value::Null);
    rig.rest();
    assert_eq!(rig.screen_key(), "programmation");
    assert_eq!(rig.prog.selected_tab.get(), ProgrammingTab::Clocks);
}

/// Un compte qui ne programme pas : ses voix, rien d'autre.
#[test]
fn a_host_sees_only_the_voices() {
    let options = RigOptions {
        role: Some(UserRole::Host),
        ..RigOptions::default()
    };
    let rig = Rig::with(options, |_| ());
    let tabs: Vec<_> = rig.prog.tabs.iter().map(|tab| tab.label).collect();
    assert_eq!(tabs, ["VOICE TRACK"]);
    assert_eq!(rig.prog.selected_tab.get(), ProgrammingTab::VoiceTracks);
    assert!(rig.log.hours.is_empty(), "le LOG ne se lit pas");
    rig.show(ProgrammingTab::Log);
    assert_eq!(rig.prog.selected_tab.get(), ProgrammingTab::VoiceTracks);
    rig.press("Alt+D2");
    assert_eq!(rig.prog.selected_tab.get(), ProgrammingTab::VoiceTracks);
    assert_eq!(rig.prog.read_only_hint(), "");
}

#[test]
fn a_tab_that_cannot_be_edited_says_so() {
    let options = RigOptions {
        access: Some(only(&[perm::ANTENNE_VOIR, perm::PROGRAMMATION_VOIR, perm::PROGRAMMATION_LOG])),
        ..RigOptions::default()
    };
    let rig = Rig::with(options, |_| ());
    assert_eq!(rig.prog.read_only_hint(), "");
    rig.show(ProgrammingTab::Grid);
    let right = rights_catalog::label_of(perm::PROGRAMMATION_GRILLE);
    assert!(rig.prog.read_only_hint().contains(&format!("« {right} »")));
    assert!(rig.prog.show_read_only_hint());
}
