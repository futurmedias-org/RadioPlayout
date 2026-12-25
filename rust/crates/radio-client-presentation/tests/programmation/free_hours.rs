//! Heure libre, et retrait d'un ecran d'une heure.

use std::sync::Arc;

use radio_client_core::log_store::LogStore as _;
use radio_client_presentation::{services::demo_log_store::DemoLogStore, view_models::time_text};
use radio_contracts::{ConflictSeverity, DateTime, ScheduleConflictKind, free_hour_rules};
use radio_ui::model::ToValue as _;

use super::{
    rig::{Rig, generate_screens, planned_hour, this_hour},
    support::{can, can_with, done, find, plus_hours},
};

/// L'heure choisie, avec `extra` titres de plus a la fin.
fn longer(demo: &Arc<DemoLogStore>, hour: DateTime, extra: i64) {
    done!(demo.get_hours(1, hour, plus_hours(hour, 2))).unwrap();
    for id in 0..extra {
        done!(demo.insert_entry(1, hour, 999, 3 + id)).unwrap();
    }
}

fn clock(at: DateTime) -> String {
    at.in_zone(radio_client_presentation::local_time::machine_zone())
        .naive()
        .format("%H:%M:%S")
        .to_string()
}

#[test]
fn marking_an_hour_free_asks_first_then_the_hour_says_so_and_the_banner_says_where_the_next_hour_resumes() {
    let hour = planned_hour();
    let rig = Rig::at(hour, |demo| longer(demo, hour, 3));
    let log = &rig.log;
    assert!(log.show_free_hour_gestures());
    assert!(can(&log.toggle_free_hour_command), "heure planifiee, a venir");
    assert_eq!(log.free_hour_label(), "Heure libre");
    assert!(!log.has_free_hour_banner());
    assert!(rig.hour().is_long(), "une heure ordinaire qui deborde est signalee");

    let ask = rig.ask(&log.toggle_free_hour_command);
    assert_eq!(ask.question, format!("Passer l'heure {} en heure libre ?", rig.hour().label));
    for wanted in [
        "passera en entier, même au-delà de 60:00",
        "ce qu'elle prévoyait avant, top compris, ne passera pas",
        "le serveur recale l'heure suivante en AUTO seulement",
    ] {
        assert!(ask.detail.contains(wanted), "{wanted}\n{}", ask.detail);
    }
    assert_eq!(ask.verb, "Passer en heure libre");
    assert_eq!(ask.safe_choice, "Garder l'heure ordinaire");
    assert_eq!(rig.demo.calls().free_hours, 0, "rien avant la confirmation");
    rig.answer(true);

    assert_eq!(rig.demo.calls().free_hours, 1);
    let free = rig.hour();
    assert_eq!(free.hour_start_utc, hour);
    assert!(free.is_free.get());
    assert!(
        free.summary_text().starts_with("PLANIFIÉE · HEURE LIBRE · "),
        "{}",
        free.summary_text()
    );
    assert!(!free.is_long(), "le debordement d'une heure libre n'est pas un defaut");
    let timings: Vec<_> = free.lines().iter().map(|line| line.dto.timing).collect();
    assert_eq!(timings[0], 1, "elle part a son top");
    assert!(
        timings[1..].iter().all(|timing| *timing == 0),
        "ses heures fixes internes sont retirees"
    );
    assert_eq!(log.free_hour_label(), "Rendre ordinaire");
    assert!(rig.status().contains("heure libre"));
    let overrun = find(&log.conflicts, |conflict| {
        conflict.row.dto.kind == ScheduleConflictKind::HourOverrun
    });
    assert_eq!(overrun.row.dto.severity, ConflictSeverity::Info);
    assert!(overrun.row.message().starts_with("Heure libre : elle dure "));

    // Le bandeau : la duree, la reprise a la fin sur la ligne prevue a cet instant, et ce qui ne passera pas.
    let planned_ms = i64::from(free.dto().unwrap().planned_ms);
    let end = hour.add_ms(planned_ms);
    let demo = rig.demo.clone();
    let next = done!(demo.get_hours(1, plus_hours(hour, 1), plus_hours(hour, 2)))
        .unwrap()
        .remove(0);
    let starts = |index: usize| {
        let line = &next.entries[index];
        let after = next.entries.get(index + 1).map(|after| after.scheduled_at_utc);
        after.unwrap_or_else(|| line.scheduled_at_utc.add_ms(line.air_length_ms.into()))
    };
    let expired = (0..next.entries.len()).take_while(|index| starts(*index) <= end).count();
    assert!(expired > 0, "le top de l'heure suivante est prevu avant la reprise");
    let resume = next.entries[expired..].iter().find(|line| !line.is_empty_voice_slot()).unwrap();
    let banner = log.free_hour_banner();
    let name = |line: &radio_contracts::LogEntryDto| time_text::item_label(&line.artist, &line.title);
    let (next_label, length) = (&clock(plus_hours(hour, 1))[..2], free_hour_rules::length(end - hour));
    assert!(
        banner.starts_with(&format!("Heure libre : elle dure {length} et passera en entier. ")),
        "{banner}"
    );
    let lines = if expired == 1 {
        "1 ligne de".to_owned()
    } else {
        format!("{expired} lignes de")
    };
    for wanted in [
        format!(
            "L'heure de {next_label} h reprendra à {} sur « {} »",
            clock(end.add_ms(500)),
            name(resume)
        ),
        lines,
        format!("« {} »", name(&next.entries[0])),
    ] {
        assert!(banner.contains(&wanted), "{wanted}\n{banner}");
    }

    // Rendre ordinaire : sans confirmation, rien n'est perdu.
    rig.run(&log.toggle_free_hour_command);
    assert!(!rig.has_question());
    assert_eq!(rig.demo.calls().free_hours, 2);
    assert!(!rig.hour().is_free.get());
    assert!(!log.has_free_hour_banner());
    assert!(
        rig.hour().lines()[1..].iter().all(|line| line.dto.timing == 0),
        "les heures fixes retirees ne reviennent pas"
    );
}

#[test]
fn keeping_the_ordinary_hour_changes_nothing_and_a_short_free_hour_says_the_next_one_leaves_on_time() {
    let hour = planned_hour();
    let rig = Rig::at(hour, |_| ());
    let log = &rig.log;
    rig.run_and_answer(&log.toggle_free_hour_command, false);
    assert_eq!(rig.demo.calls().free_hours, 0);
    assert!(!rig.hour().is_free.get());

    let demo = rig.demo.clone();
    done!(demo.set_hour_free(1, hour, true)).unwrap();
    rig.go(hour);
    let banner = log.free_hour_banner();
    assert!(banner.starts_with("Heure libre : elle dure "), "{banner}");
    if rig.hour().dto().unwrap().planned_ms <= 3_600_000 {
        let next = &clock(plus_hours(hour, 1))[..2];
        assert!(banner.ends_with(&format!("L'heure de {next} h partira à son heure.")), "{banner}");
    }
}

#[test]
fn removing_a_screen_from_the_hour_asks_with_its_name_and_lines_then_the_hour_no_longer_has_it() {
    let rig = Rig::at(planned_hour(), |_| ());
    let log = &rig.log;
    let first = rig.first_screen().first.clone();
    let (list, name) = (first.dto.screen_list_id, first.screen_name().unwrap().to_owned());
    let lines = rig.hour().lines();
    let spots: Vec<_> = lines.iter().filter(|line| line.dto.screen_list_id == list).collect();
    let command = &log.remove_screen_from_hour_command;
    assert!(can_with(command, first.clone()));
    // La ligne d'un ecran dit ce que font Suppr et Ctrl+↑ / ↓ ici.
    rig.select(&first);
    let hint = log.selected_screen_hint();
    assert!(
        hint.contains("Suppr la retire de l'écran pour cette heure") && hint.contains("déplace l'écran entier"),
        "{hint}"
    );

    command.execute(&first.to_value());
    let ask = rig.question();
    let label = rig.hour().label.clone();
    assert_eq!(ask.question, format!("Retirer l'écran « {name} » de l'heure {label} ?"));
    let detail = &ask.detail;
    assert!(
        detail.starts_with(&format!("Ses {} lignes (« {} »", spots.len(), spots[0].label())),
        "{detail}"
    );
    assert!(
        detail.contains("son événement n'insérera rien") && detail.contains("les campagnes gardent leurs réservations"),
        "{detail}"
    );
    assert_eq!(ask.verb, "Retirer l'écran");
    assert_eq!(ask.safe_choice, "Garder l'écran");
    assert!(rig.post.dialogs.current.get().unwrap().is_destructive());
    rig.answer(true);

    assert_eq!(rig.demo.calls().free_hours, 1);
    assert!(rig.hour().lines().iter().all(|line| line.dto.screen_list_id != list));
    let hour = rig.hour();
    let is_still_shown = rig
        .screen_rows()
        .iter()
        .any(|row| row.first.dto.screen_list_id == list && row.first.hour().unwrap().hour_start_utc == hour.hour_start_utc);
    assert!(!is_still_shown);
    assert_eq!(rig.status(), format!("Écran « {name} » retiré de l'heure {label}"));
}

#[test]
fn a_server_older_than_1_29_hides_both_gestures_and_is_never_called() {
    let rig = Rig::at(planned_hour(), |demo| demo.configure(|options| options.free_hours = false));
    let log = &rig.log;
    assert!(!log.show_free_hour_gestures());
    assert!(!can(&log.toggle_free_hour_command));
    let first = rig.first_screen().first.clone();
    assert!(!can_with(&log.remove_screen_from_hour_command, first.clone()));
    rig.select(&first);
    let hint = log.selected_screen_hint();
    assert!(!hint.contains("Retirer l'écran"), "{hint}");
    assert_eq!(rig.demo.calls().free_hours, 0);
}

#[test]
fn on_a_loaded_hour_a_server_older_than_1_33_greys_the_gesture_with_the_reason() {
    let hour = planned_hour();
    let rig = Rig::at(hour, |demo| {
        demo.configure(|options| options.loaded_free_hours = false);
        demo.mark_loaded(hour);
    });
    let log = &rig.log;
    assert!(rig.hour().is_loaded());
    assert!(log.show_free_hour_gestures());
    assert!(!can(&log.toggle_free_hour_command));
    assert_eq!(
        log.free_hour_hint(),
        "Heure déjà chargée dans la playlist d'antenne : ce serveur ne la marque plus (contrat 1.31 requis pour marquer une heure chargée). Mettez le serveur à jour."
    );
    let first = rig.first_screen().first.clone();
    assert!(
        !can_with(&log.remove_screen_from_hour_command, first),
        "l'heure se modifie dans la playlist d'antenne"
    );
    assert_eq!(rig.demo.calls().free_hours, 0);
}

#[test]
fn on_a_loaded_hour_not_started_a_1_33_server_marks_it_after_a_confirmation_that_says_the_air_playlist_follows() {
    let hour = planned_hour();
    let rig = Rig::at(hour, |demo| {
        longer(demo, hour, 3);
        demo.mark_loaded(hour);
    });
    let log = &rig.log;
    assert!(rig.hour().is_loaded());
    assert!(log.free_hour_hint().starts_with("Déjà chargée : elle passera en entier"));

    let detail = rig.ask(&log.toggle_free_hour_command).detail;
    assert!(
        detail.contains("Elle est déjà dans la playlist d'antenne : la règle s'applique tout de suite à ses lignes à venir."),
        "{detail}"
    );
    assert!(detail.contains("Un événement à heure fixe ne la coupe pas non plus"), "{detail}");
    assert!(!detail.contains("coupe encore"), "{detail}");
    rig.answer(true);

    assert_eq!(rig.demo.calls().free_hours, 1);
    let free = rig.hour();
    assert!(free.is_free.get() && free.is_loaded(), "toujours chargee");
    assert!(free.summary_text().contains("HEURE LIBRE"));
    assert!(
        rig.status()
            .ends_with("passée en heure libre : elle passera en entier (la playlist d'antenne suit)"),
        "{}",
        rig.status()
    );
    assert!(log.has_free_hour_banner());
}

#[test]
fn a_loaded_hour_that_has_started_cannot_be_marked_and_says_why() {
    let hour = this_hour();
    let rig = Rig::at(hour, |demo| demo.mark_loaded(hour));
    assert!(!can(&rig.log.toggle_free_hour_command));
    assert_eq!(
        rig.log.free_hour_hint(),
        "L'heure a commencé à l'antenne (ou part dans moins de 20 secondes) : elle ne peut plus être marquée ni rendue ordinaire."
    );
    let demo = rig.demo.clone();
    let refused = done!(demo.set_hour_free(1, hour, true)).unwrap_err().to_string();
    assert!(refused.contains("a déjà commencé à l'antenne"), "{refused}");
}

#[test]
fn regenerating_a_free_hour_says_the_mark_disappears() {
    let hour = planned_hour();
    let rig = Rig::at(hour, |demo| {
        longer(demo, hour, 0);
        done!(demo.set_hour_free(1, hour, true)).unwrap();
    });
    assert!(rig.hour().is_free.get());
    let detail = rig.ask(&rig.log.regenerate_hour_command).detail;
    assert!(
        detail.ends_with("Elle redevient une heure ordinaire : la marque « Heure libre » disparaît."),
        "{detail}"
    );
    rig.answer(false);
    assert!(rig.hour().is_free.get(), "gardee");
}

#[test]
fn in_a_screen_list_the_screen_cannot_be_removed_from_an_hour_whose_main_hour_is_loaded() {
    let mut hours = Vec::new();
    let rig = Rig::with(Default::default(), |demo| {
        hours = generate_screens(demo);
        demo.mark_loaded(hours[0]);
    });
    assert!(hours.len() >= 2);
    let log = &rig.log;
    log.selected_list.set(Some(find(&log.lists, |list| list.0.id == 1)));
    rig.rest();
    rig.go(hours[0]);
    assert!(log.show_remove_this_screen());
    assert!(!can(&log.remove_this_screen_command), "l'heure principale est chargee");
    rig.go(hours[1]);
    assert!(rig.hour().is_generated() && !rig.hour().is_loaded());
    assert!(can(&log.remove_this_screen_command), "l'heure suivante est seulement planifiee");
}
