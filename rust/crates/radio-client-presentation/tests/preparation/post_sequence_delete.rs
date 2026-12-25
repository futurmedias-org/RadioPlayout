//! Suppression d'une sequence dans le poste : grisee avec la raison du serveur, confirmee, refusee entre-temps, et ce que la grille et les horloges de ce poste en font.

use std::rc::Rc;

use radio_client_core::log_store::LogStore as _;
use radio_client_presentation::{
    local_time::{machine_zone, zone_to_utc},
    programming::ProgrammingTab,
    services::ConfirmSeverity,
    view_models::{
        SequenceChoice, SequenceItem,
        sequence_editor_view_model::{DELETE_NEW_HINT, unsaved_clock_cites, unsaved_grid_cites},
    },
};
use radio_contracts::{
    ClockDto, ClockSlotDto, ClockSlotKind, GridAssignmentDto, GridExceptionDto, LogHourDto, MusicTemplateDto, grid_rotation,
    sequence_deletion,
};

use crate::{
    harness::{settle, wait, wait_until},
    rig::Rig,
    support::{can, clock_slot, date, find, run, seen, template_slot},
};

impl Rig {
    fn choose(&self, code: &str) {
        let wanted = find(&self.sequences.sequences, |sequence| sequence.code() == code);
        self.sequences.selected.set(Some(wanted));
        self.rest();
        assert_eq!(self.sequences.code.get(), code);
    }

    /// Une sequence neuve que rien n'utilise, creee par l'onglet lui-meme.
    fn create(&self, code: &str, name: &str) -> Rc<SequenceItem> {
        let sequences = &self.sequences;
        self.run(&sequences.new_command);
        sequences.code.set(code);
        sequences.name.set(name);
        let rows = sequences.category_panel.all_rows();
        let gold = rows.iter().find(|row| row.code() == "GOLD").unwrap();
        sequences
            .insert_category(&sequences.blocks.get(0).unwrap(), 0, gold.category())
            .unwrap();
        self.run(&sequences.save_command);
        let created = sequences.selected.get().unwrap();
        assert_eq!(created.code(), code);
        assert!(!sequences.is_dirty.get());
        created
    }

    fn codes(&self) -> Vec<String> {
        self.sequences
            .sequences
            .with(|items| items.iter().map(|item| item.code().to_owned()).collect())
    }

    fn selected_code(&self) -> String {
        self.sequences.selected.get().unwrap().code().to_owned()
    }

    fn deletes(&self) -> i32 {
        self.demo.calls().template_deletes
    }

    fn can_delete(&self) -> bool {
        can(&self.sequences.delete_command)
    }

    fn delete(&self) {
        self.ask(&self.sequences.delete_command, radio_ui::value::Value::Null);
        self.answer(true);
    }

    fn grid_offers(&self, code: &str) -> bool {
        self.grid.grid.sequences.with(|items| items.iter().any(|item| item.code == code))
    }

    /// Pose une sequence (ou aucune) sur la case du lundi a cette heure.
    fn assign(&self, hour: i32, code: Option<&str>) {
        let grid = &self.grid.grid;
        grid.select_only(&grid.cell(1, hour));
        let choice = code.map_or_else(SequenceChoice::none, |code| find(&grid.sequences, |item| item.code == code));
        grid.set_selected_sequence(Some(choice));
        run(&grid.assign_sequence_command);
    }

    fn set_grid(&self, cells: Vec<GridAssignmentDto>) {
        let demo = self.demo.clone();
        wait(async move { demo.set_grid(1, &cells).await }).unwrap();
    }

    fn cite_in_std(&self, code: &str) -> Rc<radio_client_presentation::view_models::ClockSlotViewModel> {
        self.open_clock(1);
        let slot = self.slot_of(ClockSlotKind::Template);
        slot.template.set(find(&self.clocks.choices.sequences, |item| item.code == code));
        assert!(self.clocks.is_dirty.get());
        slot
    }
}

fn cell(list: i32, day: i32, hour: i32, rotation: &str, clock_id: i32, sequence: Option<i32>) -> GridAssignmentDto {
    GridAssignmentDto {
        day_of_week: day,
        hour,
        clock_id,
        rotation: rotation.to_owned(),
        log_list_id: list,
        music_template_id: sequence,
    }
}

#[test]
fn delete_is_greyed_with_the_server_reason_while_the_sequence_is_used() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    rig.choose("JOURNEE");
    let server = rig.stored_sequence("JOURNEE").delete_blockers.unwrap();
    assert_eq!(server.len(), 1);
    assert!(server[0].starts_with("La séquence JOURNEE est affectée à "), "{}", server[0]);
    assert!(server[0].ends_with(" case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord."));
    assert_eq!(sequences.delete_blockers().as_ref(), Some(&server));
    assert!(!rig.can_delete(), "elle sert dans la grille");
    assert_eq!(
        (sequences.delete_reason(), sequences.delete_hint()),
        (server[0].clone(), server[0].clone())
    );
    assert_eq!(sequences.delete_reason_line(), format!("Ne peut pas être supprimée. {}", server[0]));

    // Une horloge et une exception de date s'ajoutent : trois raisons, dans l'ordre du serveur.
    let id = sequences.selected.get().unwrap().id();
    let mut night = rig.stored_clock(3);
    night.slots.push(ClockSlotDto {
        music_template_id: Some(id),
        ..clock_slot(0, 9, ClockSlotKind::Template, "Bloc")
    });
    rig.save_clock(night);
    let demo = rig.demo.clone();
    wait(async move {
        let exception = GridExceptionDto {
            date: date(2099, 7, 14),
            clock_id: 3,
            note: Some("Fête".to_owned()),
            music_template_id: Some(id),
            ..GridExceptionDto::default()
        };
        demo.add_exception(1, &exception).await
    })
    .unwrap();
    let editor = sequences.clone();
    wait(async move { editor.refresh_usage().await });
    let reasons = sequences.delete_blockers().unwrap();
    assert_eq!(reasons.len(), 3);
    assert_eq!(
        reasons[0],
        "La séquence JOURNEE sert dans les horloges NUIT : changez ces créneaux d'abord."
    );
    assert_eq!(
        reasons[2],
        "La séquence JOURNEE sert dans 1 exception(s) de date : supprimez-les ou changez-les d'abord."
    );
    assert_eq!(sequences.delete_hint().lines().collect::<Vec<_>>(), reasons);
    assert!(!rig.can_delete());
    assert_eq!(rig.deletes(), 0);
}

#[test]
fn an_unused_sequence_is_deleted_after_a_confirmation_and_the_neighbour_is_shown() {
    let rig = Rig::open(ProgrammingTab::Grid);
    rig.show(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    let midi = rig.create("MIDI", "Midi");
    assert_eq!(rig.codes(), ["JOURNEE", "MIDI", "NUIT", "WEEKEND"]);
    wait_until("la grille la propose dès l'enregistrement", || rig.grid_offers("MIDI"));
    let hours = || -> Vec<LogHourDto> {
        let (demo, from) = (rig.demo.clone(), zone_to_utc(rig.post.now().date().into(), machine_zone()));
        wait(async move { demo.get_hours(1, from, from.add_ms(24 * 3_600_000)).await }).unwrap()
    };
    let before = hours();

    assert_eq!(midi.delete_blockers.as_deref(), Some(&[][..]));
    assert!(rig.can_delete() && !sequences.has_delete_reason());
    let hint = sequences.delete_hint();
    assert!(
        hint.contains("plus rien ne s'en sert") && hint.contains("Les heures déjà générées ne changent pas"),
        "{hint}"
    );

    let asked = rig.ask(&sequences.delete_command, radio_ui::value::Value::Null);
    assert_eq!(asked.question, "Supprimer la séquence MIDI ?");
    assert_eq!(
        (asked.verb.as_str(), asked.safe_choice.as_str()),
        ("Supprimer la séquence", "Garder la séquence")
    );
    assert!(asked.severity == ConfirmSeverity::Destructive);
    for part in ["« Midi »", "Les heures déjà générées ne changent pas", "définitif"] {
        assert!(asked.detail.contains(part), "{}", asked.detail);
    }
    assert!(!asked.detail.contains("non enregistrées"));
    rig.answer(false);
    assert_eq!((rig.deletes(), rig.selected_code().as_str()), (0, "MIDI"));

    let (deleted, _on_deleted) = seen(&sequences.deleted);
    rig.delete();
    assert_eq!(rig.deletes(), 1);
    assert_eq!(rig.codes(), ["JOURNEE", "NUIT", "WEEKEND"]);
    assert_eq!((rig.selected_code().as_str(), sequences.code.get().as_str()), ("NUIT", "NUIT"));
    assert!(!sequences.is_new.get() && !sequences.is_dirty.get() && !sequences.has_error.get());
    assert_eq!(
        sequences.status.get(),
        "Séquence MIDI supprimée · les heures déjà générées ne changent pas"
    );
    assert_eq!(*deleted.borrow(), [midi.id()]);
    wait_until("la grille ne la propose plus", || !rig.grid_offers("MIDI"));
    assert_eq!(rig.prog.unsaved_text(), "");
    assert!(!rig.has_question());
    assert_eq!(hours(), before, "les heures deja generees sont les memes");
}

#[test]
fn the_last_sequence_of_the_list_hands_over_to_the_one_before() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    rig.create("ZEN", "Zen");
    assert_eq!(rig.codes().last().unwrap(), "ZEN");
    rig.delete();
    assert_eq!(rig.selected_code(), "WEEKEND");
}

#[test]
fn a_sequence_never_saved_has_nothing_to_delete_and_a_modified_one_is_deleted_with_its_changes_like_a_clock() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    rig.run(&sequences.new_command);
    sequences.code.set("BROUILLON");
    assert!(sequences.is_new.get() && !rig.can_delete() && !sequences.has_delete_reason());
    assert_eq!(sequences.delete_hint(), DELETE_NEW_HINT);
    rig.run(&sequences.revert_command);

    rig.create("MIDI", "Midi");
    sequences.name.set("Midi retouché");
    assert!(sequences.is_dirty.get() && rig.can_delete());
    let asked = rig.ask(&sequences.delete_command, radio_ui::value::Value::Null);
    assert!(
        asked.detail.contains("Ses modifications non enregistrées sont perdues avec elle."),
        "{}",
        asked.detail
    );
    rig.answer(true);
    assert_eq!(rig.deletes(), 1);
    assert_eq!((rig.selected_code().as_str(), sequences.is_dirty.get()), ("NUIT", false));
    assert_eq!(rig.prog.unsaved_text(), "");
}

#[test]
fn a_refusal_arriving_after_the_list_was_read_is_written_as_the_server_says_it_and_greys_the_button() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    let midi = rig.create("MIDI", "Midi");
    assert!(rig.can_delete());
    sequences.name.set("Midi retouché");
    // Entre la lecture et le geste, un autre poste l'a posee sur une case de la grille.
    let demo = rig.demo.clone();
    let cells = wait(async move { demo.get_grid(1, 0).await }).unwrap();
    let of_monday = |cell: &&GridAssignmentDto| cell.day_of_week == 1 && cell.hour == 12 && cell.rotation == grid_rotation::DEFAULT;
    let noon = cells.iter().find(of_monday).unwrap();
    rig.set_grid(vec![GridAssignmentDto {
        music_template_id: Some(midi.id()),
        ..noon.clone()
    }]);
    let reason = "La séquence MIDI est affectée à 1 case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord.";

    rig.ask(&sequences.delete_command, radio_ui::value::Value::Null);
    rig.post.answer(true);
    let info = rig.question();
    assert_eq!(
        (info.question.as_str(), info.detail.as_str()),
        ("Séquence MIDI non supprimée", reason)
    );
    rig.answer(true);
    assert_eq!(rig.deletes(), 1);
    assert_eq!(sequences.status.get(), format!("Séquence MIDI non supprimée : {reason}"));
    assert!(sequences.has_error.get() && sequences.is_dirty.get());
    assert_eq!(
        (rig.selected_code().as_str(), sequences.name.get().as_str()),
        ("MIDI", "Midi retouché")
    );
    assert!(!rig.can_delete());
    assert_eq!(sequences.delete_reason(), reason);
}

#[test]
fn writing_the_grid_on_this_post_updates_the_button_without_waiting_for_a_reload() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    rig.create("MIDI", "Midi");
    assert!(rig.can_delete());
    rig.show(ProgrammingTab::Grid);
    rig.assign(12, Some("MIDI"));
    rig.run(&rig.grid.grid.save_command);
    assert_eq!(rig.grid.grid.dirty_count.get(), 0);
    rig.show(ProgrammingTab::Sequences);
    let reason = "La séquence MIDI est affectée à 1 case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord.";
    wait_until("la raison", || sequences.delete_reason() == reason);
    assert_eq!(rig.selected_code(), "MIDI");
    assert!(!rig.can_delete());
    assert!(
        sequences.usage_text.get().contains("1 case de la grille"),
        "{}",
        sequences.usage_text.get()
    );

    rig.show(ProgrammingTab::Grid);
    rig.assign(12, None);
    rig.run(&rig.grid.grid.save_command);
    rig.show(ProgrammingTab::Sequences);
    wait_until("plus aucune case ne la cite", || rig.can_delete());
    assert!(!sequences.has_delete_reason());
}

#[test]
fn a_server_older_than_1_28_greys_the_button_says_it_is_too_old_and_is_never_asked() {
    let rig = Rig::with(ProgrammingTab::Sequences, |demo| {
        demo.configure(|options| options.deletes_sequences = false)
    });
    let sequences = &rig.sequences;
    let midi = rig.create("MIDI", "Midi");
    assert!(midi.delete_blockers.is_none() && sequences.delete_blockers().is_none());
    assert!(!rig.can_delete());
    assert_eq!(sequences.delete_reason(), sequence_deletion::TOO_OLD);
    assert_eq!(sequences.delete_hint(), sequence_deletion::TOO_OLD);
    assert!(can(&sequences.duplicate_command) && can(&sequences.new_command));
    run(&sequences.delete_command);
    assert_eq!(rig.deletes(), 0);
    let (demo, id) = (rig.demo.clone(), midi.id());
    let refused = wait(async move { demo.delete_template(1, id).await }).unwrap_err();
    assert_eq!(refused.to_string(), sequence_deletion::TOO_OLD);
    assert!(rig.templates().iter().any(|template| template.code == "MIDI"));
}

/// La demonstration applique la regle du serveur, avec ses phrases : chaque usage est nomme, dans son ordre, et le refus est la premiere raison.
#[test]
fn the_demo_store_applies_the_server_rule_with_the_server_sentences() {
    let rig = Rig::open(ProgrammingTab::Log);
    let demo = rig.demo.clone();
    let template = MusicTemplateDto {
        station_id: 1,
        code: "libre".to_owned(),
        name: "Libre".to_owned(),
        slots: vec![template_slot(0, 0, "", 4, 1)],
        ..MusicTemplateDto::default()
    };
    let free = wait(async move { demo.save_template(&template).await }).unwrap();
    assert_eq!((free.code.as_str(), free.delete_blockers.as_deref()), ("LIBRE", Some(&[][..])));
    let edit = |id: i32, change: &dyn Fn(&mut ClockDto)| {
        let mut clock = rig.stored_clock(id);
        change(&mut clock);
        rig.save_clock(clock);
    };
    for id in [4, 2] {
        edit(id, &|clock| {
            clock.slots.push(ClockSlotDto {
                music_template_id: Some(free.id),
                ..clock_slot(0, 99, ClockSlotKind::Template, "Bloc")
            });
        });
    }
    rig.set_grid(vec![
        cell(0, 2, 3, grid_rotation::DEFAULT, 3, Some(free.id)),
        cell(0, 2, 3, "w1of2", 3, Some(free.id)),
        cell(1, 1, 7, grid_rotation::DEFAULT, 5, Some(free.id)),
    ]);
    let (demo, id) = (rig.demo.clone(), free.id);
    let exception = wait(async move {
        let past = GridExceptionDto {
            date: date(2020, 1, 1),
            clock_id: 3,
            note: Some("Passée".to_owned()),
            music_template_id: Some(id),
            ..GridExceptionDto::default()
        };
        demo.add_exception(1, &past).await
    })
    .unwrap();
    let expected = sequence_deletion::blockers("LIBRE", &["MATIN", "WEEKEND"], 3, 1);
    assert_eq!(expected.len(), 3);
    assert_eq!(rig.stored_sequence("LIBRE").delete_blockers, Some(expected.clone()));

    let delete = || {
        let demo = rig.demo.clone();
        wait(async move { demo.delete_template(1, id).await })
    };
    let refused = || delete().unwrap_err().to_string();
    assert_eq!(refused(), expected[0]);
    for clock in [2, 4] {
        edit(clock, &|clock| clock.slots.retain(|slot| slot.music_template_id != Some(id)));
    }
    assert_eq!(refused(), expected[1]);
    rig.set_grid(vec![
        cell(0, 2, 3, grid_rotation::DEFAULT, 3, None),
        cell(0, 2, 3, "w1of2", 0, None),
        cell(1, 1, 7, grid_rotation::DEFAULT, 5, None),
    ]);
    assert_eq!(refused(), expected[2]);
    let (demo, exception) = (rig.demo.clone(), exception.id);
    wait(async move { demo.remove_exception(1, exception).await }).unwrap();
    assert_eq!(rig.stored_sequence("LIBRE").delete_blockers.as_deref(), Some(&[][..]));
    assert_eq!(delete().unwrap().code, "LIBRE");
    assert!(rig.templates().iter().all(|template| template.id != id));
    assert!(delete().is_err());
    assert_eq!(rig.deletes(), 5);
}

// ---- ce que ce poste n'a pas encore enregistre

#[test]
fn an_unsaved_clock_citing_the_sequence_greys_delete_with_its_reason_until_it_is_saved_or_abandoned() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let sequences = &rig.sequences;
    rig.create("MIDI", "Midi");
    assert!(rig.can_delete());
    rig.show(ProgrammingTab::Clocks);
    rig.cite_in_std("MIDI");
    rig.show(ProgrammingTab::Sequences);
    let reason = unsaved_clock_cites(Some("STD"));
    assert_eq!(
        reason,
        "L'horloge STD, non enregistrée, la cite : enregistrez-la ou annulez ses modifications d'abord (onglet HORLOGES)."
    );
    assert_eq!(rig.selected_code(), "MIDI");
    assert!(!rig.can_delete(), "le serveur ne le sait pas encore, ce poste si");
    assert_eq!(sequences.delete_blockers(), Some(vec![reason.clone()]));
    assert_eq!(sequences.delete_reason(), reason);
    assert!(!sequences.is_unused.get());
    assert!(
        sequences.usage_text.get().contains("modification en cours"),
        "{}",
        sequences.usage_text.get()
    );
    run(&sequences.delete_command);
    assert_eq!(rig.deletes(), 0);

    rig.show(ProgrammingTab::Clocks);
    rig.run(&rig.clocks.revert_command);
    assert!(!rig.clocks.is_dirty.get());
    rig.show(ProgrammingTab::Sequences);
    assert!(rig.can_delete() && !sequences.has_delete_reason());
}

#[test]
fn unsaved_grid_cells_citing_the_sequence_grey_delete_until_they_are_saved_or_abandoned() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    rig.create("MIDI", "Midi");
    rig.show(ProgrammingTab::Grid);
    rig.assign(12, Some("MIDI"));
    rig.assign(13, Some("MIDI"));
    assert_eq!(rig.grid.grid.dirty_count.get(), 2);
    rig.show(ProgrammingTab::Sequences);
    assert!(!rig.can_delete());
    assert_eq!(rig.sequences.delete_reason(), unsaved_grid_cites(2));
    // Abandonnees dans la grille : le bouton se relit tout seul, sans changer d'onglet.
    run(&rig.grid.grid.revert_command);
    assert!(rig.can_delete());
}

#[test]
fn after_a_deletion_the_clock_and_grid_choices_are_reread_and_a_modified_clock_keeps_its_changes() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let clocks = &rig.clocks;
    rig.create("MIDI", "Midi");
    rig.create("ZEN", "Zen");
    // HORLOGES et GRILLE ouverts apres la creation : leurs listes proposent les deux.
    rig.show(ProgrammingTab::Clocks);
    rig.show(ProgrammingTab::Grid);
    let clocks_offer = |code: &str| clocks.sequences().iter().any(|sequence| sequence.code == code);
    for code in ["MIDI", "ZEN"] {
        assert!(clocks_offer(code) && rig.grid_offers(code));
    }
    rig.show(ProgrammingTab::Sequences);
    rig.choose("MIDI");
    rig.delete();
    wait_until("les choix relus", || !clocks_offer("MIDI") && !rig.grid_offers("MIDI"));
    rig.rest();

    // Horloge modifiee, sans rapport avec ZEN : ses listes de choix sont relues, ses modifications restent.
    clocks.name.set("Standard retouché");
    rig.choose("ZEN");
    rig.delete();
    wait_until("les choix relus", || !clocks_offer("ZEN"));
    settle();
    assert!(clocks.is_dirty.get());
    assert_eq!(clocks.name.get(), "Standard retouché");
}

/// Supprimee par un autre poste pendant que celui-ci la cite : elle se dit supprimee, jamais par son numero.
#[test]
fn a_sequence_deleted_elsewhere_is_named_deleted_in_the_clock_and_the_grid_never_by_its_number() {
    let rig = Rig::open(ProgrammingTab::Sequences);
    let midi = rig.create("MIDI", "Midi");
    let (clocks, grid) = (rig.clocks.clone(), rig.grid.grid.clone());
    rig.show(ProgrammingTab::Clocks);
    let slot = rig.cite_in_std("MIDI");
    rig.show(ProgrammingTab::Grid);
    rig.assign(12, Some("MIDI"));
    let (demo, id) = (rig.demo.clone(), midi.id());
    wait(async move { demo.delete_template(1, id).await }).unwrap();
    let editor = clocks.clone();
    wait(async move { editor.refresh_sequences().await });
    let editor = grid.clone();
    wait(async move { editor.refresh_sequences().await });
    let cited = slot.template.get();
    assert_eq!((cited.is_deleted, cited.id), (true, Some(id)), "l'horloge garde ce qu'elle citait");
    assert!(slot.source_text().contains(SequenceChoice::DELETED_CODE), "{}", slot.source_text());
    assert!(clocks.is_dirty.get());
    assert!(clocks.sequences().iter().all(|sequence| sequence.id != Some(id)));
    let cell = grid.cell(1, 12);
    assert_eq!(cell.sequence_code.get(), "supprimée");
    let tooltip = cell.tooltip();
    assert!(
        tooltip.contains("séquence supprimée") && !tooltip.contains(&format!("#{id}")),
        "{tooltip}"
    );
    run(&grid.revert_command);
}
