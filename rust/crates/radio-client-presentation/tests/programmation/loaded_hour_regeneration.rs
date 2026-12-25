//! « Régénérer la suite » d'une heure chargee (contrat 1.26) : 10:00 planifiee, 11:00 chargee, il est 10:30.

use std::rc::Rc;

use radio_client_presentation::services::ConfirmSeverity;
use radio_ui::model::watch;

use super::{
    harness::settle,
    support::{Desk, FakeLogStore, at_time, can, entry, find, hour, run},
};

#[test]
fn on_a_loaded_hour_the_gesture_becomes_regenerate_the_rest_and_is_active_with_the_right() {
    let desk = Desk::new();
    let vm = &desk.vm;
    assert_eq!(
        vm.regenerate_hour_label(),
        "Régénérer l'heure",
        "heure planifiée : elle se tire en entier"
    );
    assert!(!vm.is_loaded_hour_selected());

    desk.select_hour(11);
    assert!(vm.is_loaded_hour_selected());
    assert_eq!(vm.regenerate_hour_label(), "Régénérer la suite");
    assert!(can(&vm.regenerate_hour_command));
    let hint = vm.regenerate_hour_hint();
    assert!(
        hint.contains("ce qui reste à venir") && hint.contains("aperçu puis confirmation"),
        "{hint}"
    );
    let hint = vm.selected_hour_hint();
    assert!(hint.contains("« Régénérer la suite »") && !hint.contains("lecture seule"), "{hint}");

    let shown = Rc::new(std::cell::RefCell::new(String::new()));
    let (read, write) = (vm.clone(), shown.clone());
    let _watch = watch(
        move || read.regenerate_hour_hint(),
        move |hint: &String| {
            write.replace(hint.clone());
        },
    );
    vm.can_generate.set(false);
    settle();
    assert_eq!(*shown.borrow(), vm.regenerate_hour_hint(), "l'infobulle suit le droit");
    assert!(!can(&vm.regenerate_hour_command), "sans le droit « Générer »");
    let hint = vm.regenerate_hour_hint();
    assert!(hint.contains("n'a pas le droit") && hint.contains("Générer"), "{hint}");
    desk.select_hour(10);
    assert!(
        !can(&vm.regenerate_hour_command),
        "le même droit que la génération, pour l'heure planifiée aussi"
    );
}

#[test]
fn without_the_right_to_load_hours_the_rest_is_greyed_and_names_the_missing_right_but_a_planned_hour_still_regenerates() {
    let desk = Desk::new();
    let vm = &desk.vm;
    desk.select_hour(11);
    vm.can_load_hours.set(false);
    assert!(
        !can(&vm.regenerate_hour_command),
        "la suite entre dans la playlist d'antenne : il faut aussi charger les heures"
    );
    assert_eq!(
        vm.regenerate_hour_hint(),
        "Votre compte n'a pas le droit « Charger ou retirer une heure » sur cette station : la suite régénérée entre dans la playlist d'antenne."
    );
    run(&vm.regenerate_hour_command);
    assert!(desk.store.calls_of("regen-loaded").is_empty());

    desk.select_hour(10);
    assert!(
        can(&vm.regenerate_hour_command),
        "une heure planifiée ne touche pas la playlist : « Générer » suffit"
    );
}

#[test]
fn a_server_older_than_1_26_greys_the_gesture_and_says_why_and_is_never_called() {
    let desk = Desk::of(FakeLogStore {
        regenerates_loaded: false,
        ..FakeLogStore::day()
    });
    let vm = &desk.vm;
    desk.select_hour(11);
    assert_eq!(vm.regenerate_hour_label(), "Régénérer la suite");
    assert!(!can(&vm.regenerate_hour_command));
    assert_eq!(
        vm.regenerate_hour_hint(),
        "Ce serveur est trop ancien pour régénérer une heure chargée (contrat 1.26 requis) : mettez-le à jour."
    );
    assert!(vm.selected_hour_hint().contains("lecture seule"));
    run(&vm.regenerate_hour_command);
    assert!(desk.store.calls_of("regen-loaded").is_empty());
}

#[test]
fn regenerating_the_rest_asks_the_server_preview_confirms_in_red_then_reloads_the_day() {
    let desk = Desk::new();
    let vm = &desk.vm;
    desk.select_hour(11);
    desk.store.clear_calls();
    run(&vm.regenerate_hour_command);

    assert_eq!(
        desk.store.calls(),
        [
            "regen-loaded:11:preview",
            "regen-loaded:11:confirm:jeton-11",
            "get:09-21 00-09-22 00"
        ],
        "la confirmation renvoie le jeton de l'aperçu"
    );
    assert_eq!(desk.dialogs.confirmations.borrow().len(), 1);
    let ask = desk.confirmation();
    assert_eq!(
        ask.question, "Régénérer la suite de l'heure 11:00 ?",
        "la question écrite par le serveur"
    );
    assert!(ask.detail.starts_with("À partir de 11:04:00") && ask.detail.contains("Les heures suivantes ne bougent pas"));
    assert_eq!(ask.verb, "Régénérer la suite");
    assert_eq!(ask.severity, ConfirmSeverity::Destructive, "le geste touche l'antenne");
    assert_eq!(ask.safe_choice, "Garder la playlist");
    assert_eq!(
        vm.selected_hour.get().unwrap().hour_start_utc,
        at_time(11, 0),
        "l'heure reste choisie"
    );
    find(&vm.entries, |e| e.title() == "Suite tirée");
    assert_eq!(
        desk.status(),
        "Suite de l'heure 11h régénérée à partir de 11:04:00 : 1 élément(s) tiré(s), 1 remplacé(s) · 1 à vérifier"
    );
    assert!(!vm.has_error.get());
}

#[test]
fn answering_keep_changes_nothing() {
    let desk = Desk::new();
    desk.select_hour(11);
    desk.dialogs.answer.set(false);
    run(&desk.vm.regenerate_hour_command);
    assert_eq!(desk.store.calls_of("regen-loaded"), ["regen-loaded:11:preview"]);
    assert!(desk.vm.entries.to_vec().iter().all(|e| e.title() != "Suite tirée"));
}

#[test]
fn a_server_refusal_is_written_as_is_without_asking() {
    const REFUSAL: &str = "l'antenne est tenue par le studio « Studio 1 » : sa playlist d'antenne est sur son poste, le serveur ne peut pas la régénérer. Rendez l'antenne au serveur, puis régénérez.";
    let desk = Desk::of(FakeLogStore {
        loaded_refusal: Some(REFUSAL.to_owned()),
        ..FakeLogStore::day()
    });
    desk.select_hour(11);
    run(&desk.vm.regenerate_hour_command);
    assert_eq!(
        desk.store.calls_of("regen-loaded").len(),
        1,
        "rien n'est confirmé quand le serveur refuse"
    );
    assert!(desk.dialogs.confirmations.borrow().is_empty());
    assert_eq!(*desk.dialogs.asked.borrow(), ["Régénérer la suite de l'heure 11:00"]);
    assert_eq!(desk.status(), format!("Suite de l'heure 11:00 non régénérée : {REFUSAL}"));
    assert!(desk.vm.has_error.get());
}

#[test]
fn a_loaded_hour_already_over_has_nothing_left_to_regenerate() {
    let store = FakeLogStore::day();
    let nine = at_time(9, 0);
    store.put(hour(nine, 1, vec![entry(91, nine, 0, "Zaz", "Je veux")]));
    let desk = Desk::of(store);
    let vm = &desk.vm;
    desk.select_hour(9);
    assert!(!vm.is_loaded_hour_selected());
    assert_eq!(vm.regenerate_hour_label(), "Régénérer l'heure");
    assert!(!can(&vm.regenerate_hour_command));
    assert_eq!(vm.regenerate_hour_hint(), "Heure passée : plus rien à régénérer.");
    assert!(vm.selected_hour_hint().contains("lecture seule"));
}
