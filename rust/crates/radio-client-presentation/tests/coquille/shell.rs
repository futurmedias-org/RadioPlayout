//! La coquille demarre en demonstration sur l'antenne, la navigation change d'ecran, l'administration suit le role et la liaison.

use std::{cell::Cell, rc::Rc};

use radio_client_presentation::{
    abstractions::start,
    antenne::AntenneScreenViewModel,
    services::{ConfirmRequest, DialogService},
    shell::Severity,
};

use crate::{
    harness::DemoPost,
    support::{run, says},
};

#[test]
fn shell_boots_in_demo_on_the_antenna_screen() {
    let post = DemoPost::new();
    let shell = &post.shell;
    assert!(shell.current_screen().unwrap().downcast::<AntenneScreenViewModel>().is_some());
    assert!(shell.is_demo());
    assert_eq!(shell.demo_label(), "MODE DÉMONSTRATION");
    assert_eq!(
        post.main().station_name.get(),
        "Radio Démo",
        "produit generique : station de demonstration neutre"
    );
    let navigation = shell.navigation.to_vec();
    assert_eq!(
        navigation.iter().map(|n| n.label).collect::<Vec<_>>(),
        [
            "Antenne",
            "Cartoucheur",
            "Programmation",
            "Médiathèque",
            "Piges",
            "Cue",
            "Mix",
            "Voice track",
            "Administration"
        ]
    );
    assert!(navigation[0].is_selected.get());
    let chips: Vec<_> = shell.status.chips().iter().map(|c| c.label.clone()).collect();
    for label in ["SERVEUR : AUCUN", "BASE OK", "CONTRIBUTION BLOQUÉ", "STEREO TOOL TRAITÉ"] {
        assert!(chips.iter().any(|chip| chip == label), "{label} : {chips:?}");
    }
}

#[test]
fn navigation_switches_screens_and_keeps_the_antenna_running() {
    let post = DemoPost::new();
    let shell = &post.shell;
    let remaining = post.main().remaining.get();
    shell.navigate("mediatheque");
    post.tick(5);
    assert_eq!(shell.current_screen().unwrap().base().title, "Médiathèque");
    let selected: Vec<_> = shell.items().iter().filter(|n| n.is_selected.get()).map(|n| n.key).collect();
    assert_eq!(selected, ["mediatheque"]);
    assert!(
        post.main().remaining.get() < remaining,
        "l'antenne continue quand on change d'ecran"
    );

    run(&post.main().open_airchecks_command);
    assert_eq!(
        shell.current_screen().unwrap().base().key,
        "piges",
        "Ctrl+G de l'antenne devient une navigation"
    );

    shell.navigate("antenne");
    assert!(shell.current_screen().unwrap().downcast::<AntenneScreenViewModel>().is_some());
}

#[test]
fn administration_needs_a_server_and_the_admin_role() {
    let post = DemoPost::new();
    let admin = post.shell.item("administration").unwrap();
    assert!(admin.is_external());
    assert!(!admin.is_enabled.get(), "en demonstration il n'y a pas d'API a ouvrir");
    assert!(admin.tool_tip.get().contains("relié à un serveur"));
    post.shell.open_admin();
    says(&post, &["indisponible en démonstration"]);
    assert!(post.browser.0.borrow().is_empty());
}

#[test]
fn last_info_becomes_a_toast_and_confirmations_open_in_the_window() {
    let post = DemoPost::new();
    let main = post.main();
    main.last_info.set("Pré-écoute impossible : fichier introuvable");
    let warnings = post.toasts.items.to_vec().into_iter().filter(|t| t.severity == Severity::Warning);
    assert_eq!(warnings.count(), 1);

    let before = main.playlist.len();
    let answer = Rc::new(Cell::new(None));
    let question = post.dialogs.confirm(ConfirmRequest::destructive(
        "Vider la playlist ?",
        "Tout part.",
        "Vider la playlist",
    ));
    let store = answer.clone();
    start(async move { store.set(Some(question.await)) });
    post.tick(1);
    assert!(post.dialogs.is_open());
    assert_eq!(post.answer(false), "Vider la playlist ?");
    post.tick(1);
    assert_eq!(answer.get(), Some(false));
    assert!(!post.dialogs.is_open());
    assert_eq!(main.playlist.len(), before);
}
