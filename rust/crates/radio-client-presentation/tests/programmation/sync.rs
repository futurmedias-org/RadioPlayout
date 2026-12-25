//! Ce qui change ailleurs (port de SyncReloadTests, cote ecran) : relecture silencieuse, onglet cache relu a son ouverture, bandeau d'un onglet modifie.

use std::rc::Rc;

use radio_client_core::log_store::LogStore as _;
use radio_client_presentation::programming::ProgrammingTab;
use radio_contracts::sync_domains as domains;

use super::{
    fake_page::FakePages,
    rig::Rig,
    support::{done, ids},
};
use crate::harness::wait_until;

/// Un onglet modifie n'est jamais relu : le bandeau le dit, et l'onglet se relit des qu'il redevient propre.
#[test]
fn a_modified_clock_shows_the_banner_instead_of_reloading_then_reloads_once_reverted() {
    let pages = FakePages::new();
    let rig = Rig::with_pages(&pages);
    let (prog, clocks) = (&rig.prog, &pages.clocks);
    rig.show(ProgrammingTab::Clocks);
    clocks.change("l'horloge « MATIN »");
    rig.changed_elsewhere(&[domains::CLOCKS]);
    assert!(prog.has_external_change());
    assert_eq!(prog.external_change_text(), "Modifié ailleurs (administration ou autre poste)");
    assert_eq!(clocks.reload_count(), 0, "rien n'est ecrase");

    // Le bandeau ne concerne que l'onglet modifie.
    rig.show(ProgrammingTab::Rules);
    assert!(!prog.has_external_change());
    rig.show(ProgrammingTab::Clocks);
    assert!(prog.has_external_change());
    assert_eq!(clocks.reload_count(), 0);

    // Modifications abandonnees : l'onglet se relit tout de suite.
    clocks.save();
    rig.rest();
    assert!(!prog.has_external_change());
    assert_eq!(clocks.reloads.borrow().as_slice(), [[domains::CLOCKS]]);

    // Redevenu propre en etant cache : relu a son ouverture.
    rig.pass(60);
    clocks.change("l'horloge « MATIN »");
    rig.changed_elsewhere(&[domains::CLOCKS]);
    assert!(prog.has_external_change());
    rig.show(ProgrammingTab::Rules);
    clocks.save();
    rig.rest();
    assert_eq!(clocks.reload_count(), 1);
    rig.show(ProgrammingTab::Clocks);
    assert_eq!(clocks.reload_count(), 2);
    assert!(!prog.has_external_change());
}

#[test]
fn an_untouched_tab_reloads_silently_keeping_its_selection_and_a_hidden_tab_waits_for_its_opening() {
    let pages = FakePages::new();
    let rig = Rig::with_pages(&pages);
    let (prog, clocks) = (&rig.prog, &pages.clocks);
    rig.changed_elsewhere(&[domains::CLOCKS]);
    rig.show(ProgrammingTab::Clocks);
    assert_eq!(clocks.reload_count(), 0, "un onglet jamais ouvert se lit en s'ouvrant");

    rig.changed_elsewhere(&[domains::CLOCKS]);
    assert!(!prog.has_external_change());
    assert_eq!(clocks.reload_count(), 1);
    // Une donnee d'un autre onglet ne le concerne pas ; ses listes de choix, si.
    rig.changed_elsewhere(&[domains::RULES]);
    assert_eq!(clocks.reload_count(), 1);
    rig.changed_elsewhere(&[domains::CATEGORIES]);
    assert_eq!(clocks.reload_count(), 2);

    // Onglet, puis ecran caches : relus a leur ouverture, une fois pour tout ce qui a change.
    rig.show(ProgrammingTab::Log);
    rig.changed_elsewhere(&[domains::CLOCKS]);
    rig.changed_elsewhere(&[domains::SEQUENCES]);
    assert_eq!(clocks.reload_count(), 2);
    rig.show(ProgrammingTab::Clocks);
    assert_eq!(clocks.reload_count(), 3);
    assert_eq!(clocks.reloads.borrow()[2], [domains::CLOCKS, domains::SEQUENCES]);
    rig.post.shell.navigate("antenne");
    rig.changed_elsewhere(&[domains::CLOCKS]);
    assert_eq!(clocks.reload_count(), 3);
    rig.post.shell.navigate("programmation");
    rig.rest();
    assert_eq!(clocks.reload_count(), 4);
}

/// Une liste de choix changee ailleurs n'est pas un conflit, et l'echo de son propre enregistrement non plus.
#[test]
fn the_banner_ignores_the_choice_lists_and_the_echo_of_ones_own_save() {
    let pages = FakePages::new();
    let rig = Rig::with_pages(&pages);
    let (prog, clocks) = (&rig.prog, &pages.clocks);
    rig.show(ProgrammingTab::Clocks);
    clocks.change("l'horloge « MATIN »");
    rig.changed_elsewhere(&[domains::CATEGORIES]);
    assert!(!prog.has_external_change());
    assert_eq!(clocks.reload_count(), 0);

    // Enregistree ici, puis de nouveau modifiee avant que le serveur ne l'annonce.
    clocks.save();
    rig.rest();
    clocks.change("l'horloge « MATIN »");
    rig.pass(2);
    rig.changed_elsewhere(&[domains::CLOCKS]);
    assert!(!prog.has_external_change());
    rig.pass(2);
    rig.changed_elsewhere(&[domains::CLOCKS]);
    assert!(prog.has_external_change(), "trois secondes plus tard, c'est un autre poste");
}

#[test]
fn reloading_from_the_banner_asks_before_losing_the_edits() {
    let pages = FakePages::new();
    let rig = Rig::with_pages(&pages);
    let (prog, clocks) = (&rig.prog, &pages.clocks);
    rig.show(ProgrammingTab::Clocks);
    clocks.change("l'horloge « MATIN »");
    rig.changed_elsewhere(&[domains::CLOCKS]);

    let ask = rig.ask(&prog.reload_external_command);
    assert_eq!(ask.question, "Recharger l'onglet HORLOGES ?");
    assert_eq!(
        ask.detail,
        "Non enregistré : l'horloge « MATIN ». La version du serveur, modifiée ailleurs, remplacera ces modifications."
    );
    assert_eq!((ask.verb.as_str(), ask.safe_choice.as_str()), ("Recharger", "Continuer l'édition"));
    rig.answer(false);
    assert!(prog.has_external_change() && clocks.reload_count() == 0 && clocks.discards.get() == 0);

    rig.run_and_answer(&prog.reload_external_command, true);
    assert_eq!((clocks.discards.get(), clocks.reload_count()), (1, 1));
    assert!(!prog.has_external_change());
}

/// Le LOG et le volet Médiathèque : relus affiches, a leur ouverture sinon, sans perdre ce qui est choisi.
#[test]
fn the_log_and_its_media_pane_read_again_what_changed_elsewhere() {
    let rig = Rig::new();
    let log = &rig.log;
    let line = rig.music()[1].clone();
    rig.select(&line);
    let (hour, count) = (rig.hour(), rig.log.entries.len());
    let remove = |id: i64| {
        let demo = rig.demo.clone();
        done!(demo.remove_entry(1, id)).unwrap();
    };
    remove(rig.music()[2].id());
    assert_eq!(rig.log.entries.len(), count);
    rig.changed_elsewhere(&[domains::LOG]);
    assert_eq!(rig.log.entries.len(), count - 1);
    assert_eq!(rig.selected().id(), line.id(), "la ligne choisie est gardee");
    assert_eq!(rig.hour().hour_start_utc, hour.hour_start_utc);

    rig.show(ProgrammingTab::VoiceTracks);
    remove(rig.music()[3].id());
    rig.changed_elsewhere(&[domains::LOG]);
    assert_eq!(rig.log.entries.len(), count - 1, "l'onglet cache attend son ouverture");
    rig.show(ProgrammingTab::Log);
    assert_eq!(rig.log.entries.len(), count - 2);
    assert!(!ids(&log.entries).is_empty());

    // Le volet ferme ne lit rien ; rouvert, il se relit en gardant ses lignes inchangees.
    assert!(rig.press("Ctrl+M"));
    let media = rig.prog.log_page.media.clone().unwrap();
    wait_until("la mediatheque du volet", || media.items.len() > 2);
    rig.rest();
    let first = media.items.get(0).unwrap();
    media.selected_item.set(Some(first.clone()));
    rig.changed_elsewhere(&[domains::MEDIA]);
    assert!(Rc::ptr_eq(&media.items.get(0).unwrap(), &first));
    assert!(media.selected_item.get().is_some_and(|row| Rc::ptr_eq(&row, &first)));
}
