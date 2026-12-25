//! Supprimer une sequence (contrat 1.28) : grise avec les raisons, confirmation, refus, silence du serveur, relectures croisees.

use radio_client_core::Error;
use radio_client_presentation::{
    abstractions::start,
    view_models::sequence_editor_view_model::{
        DELETE_NEW_HINT, DELETE_NONE_HINT, DELETE_NOT_TOLD_HINT, edited_gone_text, unsaved_clock_cites, unsaved_grid_cites,
    },
};
use radio_contracts::{MusicTemplateDto, sequence_deletion};
use radio_ui::value::Value;

use crate::{
    harness::{settle, wait, wait_until},
    sequence_editor::Bench,
    support::{ProgrammingStore, State, can, run, seen, template_slot},
};

const HELD: &str = "La séquence NUIT est affectée à 3 case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord.";
const DELETED: &str = "Séquence NUIT supprimée · les heures déjà générées ne changent pas";

fn plain(id: i32, code: &str) -> MusicTemplateDto {
    MusicTemplateDto {
        id,
        station_id: 1,
        code: code.to_owned(),
        name: format!("Séquence {code}"),
        slots: vec![template_slot(id * 10, 0, "GOLD", 2, 1)],
        delete_blockers: Some(Vec::new()),
        ..MusicTemplateDto::default()
    }
}

/// AUBE, MIDI, NUIT, SOIR, que rien n'utilise ; `select` affichee.
fn open(select: &str) -> Bench {
    let store = ProgrammingStore::new();
    {
        let mut state = store.state();
        state.deletes_templates = true;
        state.templates = [(1, "AUBE"), (2, "MIDI"), (3, "NUIT"), (4, "SOIR")]
            .map(|(id, code)| plain(id, code))
            .to_vec();
    }
    let bench = Bench::with(store);
    bench.select(select);
    bench
}

fn hold_nuit(state: &mut State, id: i32) {
    let sequence = state.templates.iter_mut().find(|t| t.id == id).unwrap();
    sequence.delete_blockers = Some(vec![HELD.to_owned()]);
}

fn asked(bench: &Bench, title: &str) -> bool {
    bench.dialogs.asked.borrow().iter().any(|asked| asked == title)
}

#[test]
fn a_deleted_sequence_comes_back_as_the_server_returns_it_and_the_list_is_reread() {
    let bench = open("NUIT");
    let vm = &bench.vm;
    let (deleted, _guard) = seen(&vm.deleted);
    assert!(can(&vm.delete_command));
    assert!(vm.delete_hint().contains("plus rien ne s'en sert"));
    let reads = bench.store.called("templates");
    bench.dialogs.answer.set(false);
    run(&vm.delete_command);
    assert_eq!(bench.store.called("rmtemplate"), 0, "« Garder la séquence » : rien ne part");
    bench.dialogs.answer.set(true);
    run(&vm.delete_command);
    assert_eq!(bench.store.called("rmtemplate:3"), 1);
    assert_eq!(
        bench.store.called("templates"),
        reads + 1,
        "la liste est relue apres la suppression"
    );
    {
        let confirmations = bench.dialogs.confirmations.borrow();
        let question = confirmations.last().unwrap();
        assert_eq!(question.question, "Supprimer la séquence NUIT ?");
        assert_eq!(question.safe_choice, "Garder la séquence");
        assert!(question.detail.contains("« Séquence NUIT »") && question.detail.ends_with("C'est définitif."));
        assert!(!question.detail.contains("non enregistrées"));
    }
    assert_eq!(bench.codes(), ["AUBE", "MIDI", "SOIR"]);
    assert_eq!(bench.selected().as_deref(), Some("SOIR"), "la voisine prend sa place");
    assert_eq!(bench.status(), DELETED);
    assert!(!vm.has_error.get());
    assert_eq!(*deleted.borrow(), [3]);
}

#[test]
fn the_last_sequence_of_the_list_hands_over_to_the_one_before_and_an_empty_list_opens_a_new_sequence() {
    let bench = open("SOIR");
    let vm = &bench.vm;
    run(&vm.delete_command);
    assert_eq!(
        bench.selected().as_deref(),
        Some("NUIT"),
        "la derniere laisse la place a celle d'avant"
    );
    for _ in 0..3 {
        run(&vm.delete_command);
    }
    assert!(vm.sequences.is_empty());
    assert!(vm.is_new.get());
    assert_eq!(bench.selected(), None);
    assert!(!can(&vm.delete_command));
    assert_eq!(bench.status(), "Séquence AUBE supprimée · les heures déjà générées ne changent pas");
}

#[test]
fn a_sequence_never_saved_has_nothing_to_delete_and_a_modified_one_is_deleted_with_its_changes_like_a_clock() {
    let bench = open("NUIT");
    let vm = &bench.vm;
    run(&vm.new_command);
    vm.code.set("BROUILLON");
    assert!(!can(&vm.delete_command));
    assert_eq!(vm.delete_hint(), DELETE_NEW_HINT);
    assert!(!vm.has_delete_reason(), "rien ne la retient : elle n'existe pas encore");
    run(&vm.revert_command);

    bench.select("NUIT");
    vm.name.set("Nuit retouchée");
    assert!(can(&vm.delete_command), "comme une horloge modifiee");
    run(&vm.delete_command);
    let detail = bench.dialogs.confirmations.borrow().last().unwrap().detail.clone();
    assert!(detail.contains("Ses modifications non enregistrées sont perdues avec elle."));
    assert!(!vm.is_dirty.get());
    assert_eq!(bench.selected().as_deref(), Some("SOIR"));
}

#[test]
fn a_409_is_written_with_the_server_detail_and_never_called_a_refusal_by_the_post() {
    let bench = open("NUIT");
    let vm = &bench.vm;
    {
        let mut state = bench.store.state();
        state.on_delete = Some(hold_nuit);
        state.delete_answer = Some(Error::InvalidOperation(HELD.to_owned()));
    }
    vm.name.set("Nuit retouchée");
    run(&vm.delete_command);
    assert_eq!(bench.status(), format!("Séquence NUIT non supprimée : {HELD}"));
    assert!(vm.has_error.get());
    assert!(asked(&bench, "Séquence NUIT non supprimée"));
    assert_eq!(bench.selected().as_deref(), Some("NUIT"));
    assert_eq!(vm.name.get(), "Nuit retouchée", "un refus n'efface pas les modifications");
    assert!(!can(&vm.delete_command), "la liste relue grise le geste");
    assert_eq!(vm.delete_reason(), HELD);
    assert_eq!(vm.delete_reason_line(), format!("Ne peut pas être supprimée. {HELD}"));
    assert!(vm.usage_text.get().starts_with("Pas dans la grille de la liste principale"));
}

#[test]
fn a_sequence_already_deleted_elsewhere_leaves_the_list_without_an_error() {
    let bench = open("NUIT");
    bench.store.state().delete_answer = Some(Error::InvalidArgument("séquence inconnue".to_owned()));
    run(&bench.vm.delete_command);
    assert_eq!(bench.codes(), ["AUBE", "MIDI", "SOIR"]);
    assert_eq!(bench.status(), "Séquence NUIT : déjà supprimée par ailleurs, la liste est relue");
    assert!(!bench.vm.has_error.get());
}

#[test]
fn without_an_answer_the_list_is_reread_before_anything_is_concluded() {
    for is_deleted in [true, false] {
        let bench = open("NUIT");
        let vm = &bench.vm;
        {
            let mut state = bench.store.state();
            state.delete_answer = Some(Error::SequenceDeleteUnknown);
            if !is_deleted {
                state.on_delete = Some(|_, _| {});
            }
        }
        let (deleted, _guard) = seen(&vm.deleted);
        run(&vm.delete_command);
        assert_eq!(bench.store.called("rmtemplate"), 1, "le poste ne redemande pas de lui-meme");
        if is_deleted {
            assert_eq!(
                bench.status(),
                "Séquence NUIT supprimée (la réponse du serveur s'était perdue, la liste relue le confirme)"
            );
            assert_eq!(bench.selected().as_deref(), Some("SOIR"));
            assert_eq!(*deleted.borrow(), [3]);
        } else {
            assert_eq!(
                bench.status(),
                "Le serveur n'a pas répondu à temps. La séquence NUIT est toujours dans la liste relue : recommencez si elle doit partir."
            );
            assert!(vm.has_error.get());
            assert!(asked(&bench, "Séquence NUIT : pas de réponse du serveur"));
            assert_eq!(bench.selected().as_deref(), Some("NUIT"));
            assert!(can(&vm.delete_command), "elle peut toujours partir");
            assert!(deleted.borrow().is_empty());
        }
    }
}

#[test]
fn when_the_server_stops_answering_altogether_the_post_says_it_does_not_know() {
    let bench = open("NUIT");
    {
        let mut state = bench.store.state();
        state.delete_answer = Some(Error::SequenceDeleteUnknown);
        state.fail_on_read.insert("templates");
    }
    run(&bench.vm.delete_command);
    assert_eq!(
        bench.status(),
        "Le serveur ne répond pas : la séquence NUIT est peut-être supprimée. La liste n'a pas pu être relue ; vérifiez-la avant de recommencer."
    );
    assert!(asked(&bench, "Séquence NUIT : pas de réponse du serveur"));
    assert_eq!(bench.codes().len(), 4, "sans relecture, la liste reste telle quelle");
    assert_eq!(bench.selected().as_deref(), Some("NUIT"));
    assert!(!bench.vm.is_busy.get());
}

#[test]
fn a_server_older_than_1_28_is_never_asked_to_delete_and_the_post_says_why() {
    let bench = open("NUIT");
    let vm = &bench.vm;
    {
        let mut state = bench.store.state();
        state.deletes_templates = false;
        for sequence in &mut state.templates {
            sequence.delete_blockers = None;
        }
    }
    bench.load();
    assert!(!can(&vm.delete_command));
    assert_eq!(vm.delete_reason(), sequence_deletion::TOO_OLD);
    assert_eq!(vm.delete_hint(), sequence_deletion::TOO_OLD);
    run(&vm.delete_command);
    assert_eq!(bench.store.called("rmtemplate"), 0);
    assert!(
        can(&vm.duplicate_command) && can(&vm.new_command),
        "seul ce geste demande le contrat 1.28"
    );

    // Contrat 1.28 annonce, sans les raisons.
    bench.store.state().deletes_templates = true;
    vm.refresh_delete_state();
    assert_eq!(vm.delete_blockers(), None);
    assert_eq!(vm.delete_reason(), DELETE_NOT_TOLD_HINT);
    assert!(!can(&vm.delete_command));
}

#[test]
fn what_this_post_has_not_saved_greys_delete_with_its_reason() {
    let bench = open("NUIT");
    let vm = &bench.vm;
    let reason = unsaved_clock_cites(Some("std"));
    assert_eq!(
        reason,
        "L'horloge STD, non enregistrée, la cite : enregistrez-la ou annulez ses modifications d'abord (onglet HORLOGES)."
    );
    assert!(unsaved_clock_cites(None).starts_with("La nouvelle horloge"));
    assert!(unsaved_grid_cites(2).contains("sur 2 case(s)"));
    let cited = std::rc::Rc::new(std::cell::Cell::new(false));
    let is_cited = cited.clone();
    vm.set_unsaved_uses(move |id| {
        let reasons = [unsaved_clock_cites(Some("STD"))];
        reasons.into_iter().filter(|_| is_cited.get() && id == 3).collect()
    });
    assert!(can(&vm.delete_command) && vm.is_unused.get());
    cited.set(true);
    vm.refresh_delete_state();
    assert!(!can(&vm.delete_command), "le serveur ne le sait pas encore, ce poste si");
    assert_eq!(vm.delete_blockers(), Some(vec![reason]));
    assert!(!vm.is_unused.get());
    assert!(vm.usage_text.get().contains("modification en cours"));
    cited.set(false);
    vm.refresh_delete_state();
    assert!(can(&vm.delete_command));
}

#[test]
fn while_the_deletion_waits_for_the_server_the_tab_stays_busy_and_a_sync_reload_waits_for_it() {
    for is_answer_lost in [false, true] {
        let bench = open("NUIT");
        let vm = &bench.vm;
        if is_answer_lost {
            bench.store.state().delete_answer = Some(Error::SequenceDeleteUnknown);
        }
        let gate = bench.store.hold("rmtemplate");
        vm.delete_command.execute(&Value::Null);
        settle();
        bench.load();
        assert!(vm.is_busy.get() && vm.is_deleting.get() && !vm.is_editable());
        assert_eq!(vm.code.get(), "NUIT");
        assert_eq!(bench.status(), "Suppression de la séquence NUIT…");
        for command in [&vm.save_command, &vm.new_command, &vm.duplicate_command, &vm.delete_command] {
            assert!(!can(command));
        }
        let reads = bench.store.called("templates");
        gate.notify_one();
        wait_until("la fin de la suppression", || !vm.delete_command.is_running());
        assert!(!vm.is_busy.get() && vm.is_editable());
        assert_eq!(bench.codes(), ["AUBE", "MIDI", "SOIR"]);
        assert_eq!(vm.code.get(), "SOIR");
        assert!(bench.status().starts_with("Séquence NUIT supprimée"));
        assert_eq!(
            bench.store.called("templates"),
            reads + 2,
            "la relecture de la suppression, puis celle demandee pendant qu'elle attendait"
        );
    }
}

#[test]
fn a_sequence_opened_and_edited_while_the_deletion_waits_stays_with_its_edits() {
    for is_answer_lost in [false, true] {
        let bench = open("NUIT");
        let vm = &bench.vm;
        if is_answer_lost {
            bench.store.state().delete_answer = Some(Error::SequenceDeleteUnknown);
        }
        let gate = bench.store.hold("rmtemplate");
        vm.delete_command.execute(&Value::Null);
        settle();
        bench.select("AUBE");
        vm.name.set("Aube retouchée");
        gate.notify_one();
        wait_until("la fin de la suppression", || !vm.delete_command.is_running());
        assert_eq!(
            bench.selected().as_deref(),
            Some("AUBE"),
            "la voisine ne remplace que la sequence supprimee"
        );
        assert_eq!(vm.name.get(), "Aube retouchée");
        assert!(vm.is_dirty.get());
        assert!(!bench.codes().contains(&"NUIT".to_owned()));
    }
}

#[test]
fn a_reload_that_finishes_after_the_operator_started_editing_keeps_the_edits() {
    let bench = open("SOIR");
    let vm = &bench.vm;
    let gate = bench.store.hold("templates");
    let slow = vm.clone();
    start(async move { slow.load().await });
    settle();
    vm.name.set("Soir retouché");
    gate.notify_one();
    wait_until("la relecture", || !vm.is_busy.get());
    assert_eq!((vm.code.get(), vm.name.get()), ("SOIR".to_owned(), "Soir retouché".to_owned()));
    assert!(vm.is_dirty.get());
    assert_eq!(bench.selected().as_deref(), Some("SOIR"));

    vm.discard_edits();
    bench.load();
    assert_eq!(vm.name.get(), "Séquence SOIR");
    assert!(!vm.is_dirty.get());
}

#[test]
fn two_reloads_at_once_never_double_the_list_and_the_latest_wins() {
    let bench = open("NUIT");
    let vm = &bench.vm;
    let gate = bench.store.hold("templates");
    let slow = vm.clone();
    start(async move { slow.load().await });
    settle();
    bench.store.state().templates.push(plain(5, "ZEN"));
    bench.load();
    gate.notify_one();
    wait_until("la relecture lente", || !vm.is_busy.get());
    assert_eq!(bench.codes(), ["AUBE", "MIDI", "NUIT", "SOIR", "ZEN"]);
    assert!(bench.status().starts_with("5 séquences"));
}

#[test]
fn a_sequence_deleted_elsewhere_while_being_edited_is_never_recreated_silently() {
    for is_sync in [true, false] {
        let bench = open("NUIT");
        let vm = &bench.vm;
        vm.name.set("Nuit retouchée");
        bench.store.state().templates.retain(|t| t.code != "NUIT");
        if is_sync {
            bench.load();
        } else {
            let editor = vm.clone();
            wait(async move { editor.refresh_usage().await });
        }
        assert!(vm.edited_gone.get());
        assert_eq!(bench.selected(), None);
        assert_eq!(vm.name.get(), "Nuit retouchée", "le formulaire reste, modifications comprises");
        assert!(vm.is_dirty.get() && !vm.is_new.get());
        assert_eq!(bench.status(), edited_gone_text("NUIT"));
        assert_eq!(vm.usage_text.get(), edited_gone_text("NUIT"));
        assert!(vm.has_error.get() && !vm.is_unused.get());
        assert_eq!(vm.delete_hint(), DELETE_NONE_HINT);

        // « Enregistrer » envoie toujours son numero : le serveur dit pourquoi, rien n'est recree.
        run(&vm.save_command);
        assert_eq!(bench.store.called("savetemplate:3:"), 1);
        assert!(bench.status().contains("n'existe plus") && bench.status().contains("Dupliquer"));
        assert!(!bench.store.state().templates.iter().any(|t| t.code == "NUIT"));

        run(&vm.duplicate_command);
        assert!(vm.is_new.get() && !vm.edited_gone.get());
        assert_eq!(vm.name.get(), "Nuit retouchée");
        run(&vm.save_command);
        assert_eq!(bench.store.called("savetemplate:0:"), 1);
        assert_eq!(bench.selected().as_deref(), Some("NUIT"));
        assert_ne!(vm.selected.get().unwrap().id(), 3);
        assert!(bench.status().starts_with("Séquence NUIT enregistrée"));
    }
}

#[test]
fn abandoning_the_edits_of_a_sequence_deleted_elsewhere_opens_a_new_sequence() {
    let bench = open("NUIT");
    let vm = &bench.vm;
    vm.name.set("Nuit retouchée");
    bench.store.state().templates.retain(|t| t.code != "NUIT");
    bench.load();
    run(&vm.revert_command);
    assert!(vm.is_new.get() && !vm.is_dirty.get() && !vm.edited_gone.get());
    assert_eq!(bench.store.called("savetemplate"), 0);
}

#[test]
fn deleted_but_the_list_cannot_be_reread_it_leaves_the_list_and_the_neighbour_is_shown() {
    let bench = open("NUIT");
    bench.store.state().fail_on_read.insert("templates");
    run(&bench.vm.delete_command);
    assert_eq!(bench.codes(), ["AUBE", "MIDI", "SOIR"]);
    assert_eq!(bench.selected().as_deref(), Some("SOIR"));
    assert_eq!(bench.status(), DELETED);
    assert!(!bench.vm.has_error.get());
}

#[test]
fn a_reload_asked_during_a_save_waits_for_it() {
    let bench = open("NUIT");
    let vm = &bench.vm;
    vm.name.set("Nuit blanche");
    let gate = bench.store.hold("savetemplate");
    vm.save_command.execute(&Value::Null);
    settle();
    let reads = bench.store.called("templates");
    bench.load();
    assert_eq!(
        bench.store.called("templates"),
        reads,
        "la liste d'avant l'enregistrement ne revient pas apres lui"
    );
    gate.notify_one();
    wait_until("la fin de l'enregistrement", || !vm.save_command.is_running());
    assert_eq!(bench.store.called("templates"), reads + 1);
    assert_eq!(vm.name.get(), "Nuit blanche");
    assert!(bench.status().starts_with("Séquence NUIT enregistrée"));
}
