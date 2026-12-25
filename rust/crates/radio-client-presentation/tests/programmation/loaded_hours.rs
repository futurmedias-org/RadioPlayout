//! Heure deja chargee : regenerer sa suite, modifier son LOG, la recharger.

use std::sync::Arc;

use radio_client_presentation::{services::demo_log_store::DemoLogStore, view_models::LogEntryViewModel};
use radio_contracts::{ItemKind, loaded_hour_reload, perm, permission_catalog::label_of};

use super::{
    rig::{Rig, RigOptions, only, opening, this_hour, utc},
    support::{can, plus_hours},
};

/// L'heure suivante, chargee dans la playlist de demonstration.
fn open(setup: impl FnOnce(&Arc<DemoLogStore>)) -> Rig {
    open_as(None, setup)
}

fn open_as(rights: Option<&[&str]>, setup: impl FnOnce(&Arc<DemoLogStore>)) -> Rig {
    let hour = plus_hours(this_hour(), 1);
    let options = RigOptions {
        access: rights.map(only),
        ..RigOptions::default()
    };
    let rig = Rig::with(options, |demo| {
        setup(demo);
        demo.mark_loaded(hour);
    });
    rig.go(hour);
    assert!(rig.hour().is_loaded());
    rig
}

fn ids(rig: &Rig) -> Vec<i64> {
    super::support::ids(&rig.log.entries)
}

// ---- « Régénérer la suite »

#[test]
fn on_a_loaded_hour_the_button_regenerates_the_rest_after_a_red_confirmation_and_the_hour_is_read_again() {
    let rig = open(|_| ());
    let log = &rig.log;
    assert!(can(&log.regenerate_hour_command), "chargee, pas finie, avec le droit de generer");
    assert_eq!(log.regenerate_hour_label(), "Régénérer la suite");
    assert!(log.selected_hour_hint().contains("« Régénérer la suite »"));
    let (hour, before) = (rig.hour().hour_start_utc, ids(&rig));

    let ask = rig.ask(&log.regenerate_hour_command);
    assert!(ask.question.starts_with("Régénérer la suite de l'heure "), "{}", ask.question);
    assert!(ask.detail.starts_with("À partir de"), "{}", ask.detail);
    assert!(ask.detail.contains("Les heures suivantes ne bougent pas"), "{}", ask.detail);
    assert_eq!(ask.verb, "Régénérer la suite");
    assert_eq!(ask.safe_choice, "Garder la playlist");
    assert!(rig.post.dialogs.current.get().unwrap().is_destructive());
    assert_eq!(rig.demo.calls().loaded_regenerations, 1, "l'apercu seulement");
    rig.answer(true);

    let calls = rig.demo.calls();
    assert_eq!(calls.loaded_regenerations, 2);
    let token = calls.last_preview_token.unwrap();
    assert!(token.starts_with("demo-"), "la confirmation renvoie le jeton de l'apercu : {token}");
    assert!(!rig.has_question());
    let status = rig.status();
    assert!(status.starts_with("Suite de l'heure ") && status.contains("régénérée"), "{status}");
    assert_eq!(rig.hour().hour_start_utc, hour, "l'heure reste choisie, relue");
    assert!(rig.hour().audit_text.get().contains("modifiée par"));
    assert_ne!(ids(&rig), before, "les titres a venir sont tires a nouveau");
    assert!(log.entries.to_vec().iter().any(|entry| entry.note() == "régénéré"));
}

#[test]
fn keeping_the_playlist_changes_nothing() {
    let rig = open(|_| ());
    let before = ids(&rig);
    rig.run_and_answer(&rig.log.regenerate_hour_command, false);
    assert_eq!(rig.demo.calls().loaded_regenerations, 1);
    assert_eq!(ids(&rig), before);
}

#[test]
fn a_server_older_than_1_26_greys_the_button_and_says_why() {
    let rig = open(|demo| demo.configure(|options| options.regenerates_loaded = false));
    let log = &rig.log;
    assert!(!can(&log.regenerate_hour_command));
    assert_eq!(log.regenerate_hour_label(), "Régénérer la suite");
    assert_eq!(
        log.regenerate_hour_hint(),
        "Ce serveur est trop ancien pour régénérer une heure chargée (contrat 1.26 requis) : mettez-le à jour."
    );
    assert_eq!(rig.demo.calls().loaded_regenerations, 0);
}

#[test]
fn without_the_right_to_generate_the_button_is_greyed_with_the_reason() {
    let rights = [perm::ANTENNE_VOIR, perm::PROGRAMMATION_VOIR, perm::PROGRAMMATION_LOG];
    let rig = open_as(Some(&rights), |_| ());
    let log = &rig.log;
    assert!(!log.can_generate.get());
    assert!(!can(&log.regenerate_hour_command));
    assert_eq!(
        log.regenerate_hour_hint(),
        format!(
            "Votre compte n'a pas le droit « {} » sur cette station.",
            label_of(perm::PROGRAMMATION_GENERER)
        )
    );
}

#[test]
fn without_the_right_to_load_hours_the_rest_is_greyed_with_the_missing_right() {
    let rights = [
        perm::ANTENNE_VOIR,
        perm::PROGRAMMATION_VOIR,
        perm::PROGRAMMATION_LOG,
        perm::PROGRAMMATION_GENERER,
    ];
    let rig = open_as(Some(&rights), |_| ());
    let log = &rig.log;
    assert!(log.can_generate.get() && !log.can_load_hours.get());
    assert!(!can(&log.regenerate_hour_command), "la suite entre dans la playlist d'antenne");
    assert_eq!(
        log.regenerate_hour_hint(),
        format!(
            "Votre compte n'a pas le droit « {} » sur cette station : la suite régénérée entre dans la playlist d'antenne.",
            label_of(perm::ANTENNE_HEURES)
        )
    );
    assert_eq!(rig.demo.calls().loaded_regenerations, 0);
}

// ---- modifier le LOG d'une heure chargee, la recharger

#[test]
fn on_a_1_35_server_the_log_of_a_loaded_hour_is_editable_and_reload_confirms_then_clears_the_chip() {
    let rig = open(|_| ());
    let log = &rig.log;
    assert!(rig.hour().is_log_editable());
    let hint = log.selected_hour_hint();
    assert!(
        hint.contains("son LOG se modifie ici") && hint.contains("« Recharger l'heure »"),
        "{hint}"
    );
    assert!(!rig.hour().is_log_changed.get());
    assert!(!log.show_reload_hour(), "rien n'a change depuis le chargement");

    let last = log.entries.to_vec().into_iter().rfind(|entry| !entry.is_in_screen()).unwrap();
    rig.select(&last);
    rig.run_and_answer(&log.remove_selected_command, true);
    assert!(rig.hour().is_log_changed.get(), "{}", rig.status());
    let hint = log.selected_hour_hint();
    assert!(hint.starts_with("Heure chargée, LOG modifié"), "{hint}");
    assert!(log.show_reload_hour());
    assert!(!can(&log.regenerate_hour_command), "elle ecraserait les retouches du LOG");
    let why = log.regenerate_hour_hint();
    assert!(
        why.starts_with("Le LOG de cette heure a été modifié depuis son chargement"),
        "{why}"
    );

    let ask = rig.ask(&log.reload_hour_command);
    assert!(ask.question.starts_with("Recharger l'heure "));
    assert_eq!(ask.verb, loaded_hour_reload::LABEL);
    assert_eq!(ask.safe_choice, "Garder la playlist");
    assert!(!rig.post.dialogs.current.get().unwrap().is_destructive(), "aucun spot ne sort");
    assert_eq!(rig.demo.calls().reloads, 1, "l'apercu seulement");
    rig.answer(true);
    let calls = rig.demo.calls();
    assert_eq!(calls.reloads, 2);
    assert!(calls.last_reload_token.unwrap().starts_with("demo-reload-"));
    assert!(rig.status().contains("rechargée"), "{}", rig.status());
    assert!(!rig.hour().is_log_changed.get(), "la playlist suit le LOG");
    assert!(!log.show_reload_hour());
}

#[test]
fn facing_an_older_server_a_loaded_hour_stays_read_only_without_chip_or_reload() {
    let rig = open(|demo| demo.configure(|options| options.edits_loaded = false));
    let log = &rig.log;
    assert!(!rig.hour().is_log_editable());
    assert!(!log.selected_hour_hint().contains("son LOG se modifie ici"));
    let last = log.entries.to_vec().into_iter().rfind(|entry| !entry.is_in_screen()).unwrap();
    rig.select(&last);
    assert!(!can(&log.remove_selected_command), "lecture seule, comme avant");
    assert!(!log.show_reload_hour());
    assert_eq!(rig.demo.calls().reloads, 0);
}

#[test]
fn on_a_1_35_server_titles_from_the_library_enter_the_log_of_a_loaded_hour() {
    let rig = open(|_| ());
    assert_eq!(rig.log.media_insert_refusal(Some(&rig.hour())), None);
    assert!(rig.log.hour_insert_target().can_insert());
}

#[test]
fn on_a_loaded_hour_only_what_the_log_knows_for_sure_is_greyed_the_server_judges_the_rest() {
    let hour = this_hour();
    let rig = Rig::at(hour, |demo| demo.mark_loaded(hour));
    let log = &rig.log;
    assert!(rig.hour().is_log_editable());
    // La ligne prevue maintenant d'apres le LOG : l'antenne peut etre en retard ou en avance, le serveur juge.
    let entries = log.entries.to_vec();
    let has_voice = |entry: &LogEntryViewModel| entry.dto.kind == ItemKind::Voicetrack || entry.dto.overlay.is_some();
    let now = utc(opening());
    let planned_now = entries
        .iter()
        .rfind(|entry| !entry.is_in_screen() && !has_voice(entry) && entry.dto.scheduled_at_utc <= now);
    rig.select(planned_now.unwrap());
    assert_eq!(log.selected_entry_block(), "");
    assert!(can(&log.remove_selected_command));

    // Une voix ne se modifie plus dans le LOG d'une heure chargee ; la raison est ecrite.
    if let Some(voice) = entries.iter().find(|entry| has_voice(entry)) {
        rig.select(voice);
        assert!(log.selected_entry_block().contains("voix"));
        assert!(!can(&log.remove_selected_command));
        assert!(!log.can_drag_entry(Some(voice)));
    }
}
