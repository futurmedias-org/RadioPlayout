//! Un poste reste ouvert des semaines : ni une journee quittee, ni un dialogue ferme, ni une station fermee ne laissent rien.

use std::rc::{Rc, Weak};

use radio_client_presentation::programming::ProgrammingTab;
use radio_ui::{model::Dispatcher, value::Value};

use super::rig::Rig;
use crate::harness::wait_until;

#[track_caller]
fn dead<T>(what: &str, object: &Weak<T>) {
    // Un appel en cours sur un autre fil finit d'abord.
    wait_until(what, || {
        Dispatcher::advance(std::time::Duration::from_secs(60));
        object.strong_count() == 0
    });
}

/// Un tirage, son rapport, puis le dialogue ferme.
fn generate(rig: &Rig) -> Weak<radio_client_presentation::view_models::GenerateViewModel> {
    rig.prog.open_generate();
    let dialog = rig.prog.generate.get().unwrap();
    wait_until("l'apercu", || dialog.has_preview.get());
    dialog.overwrite.set(true);
    assert!(dialog.run_command.execute(&Value::Null));
    wait_until("le rapport", || !dialog.is_busy.get() && dialog.has_report());
    rig.rest();
    rig.prog.close_generate();
    Rc::downgrade(&dialog)
}

#[test]
fn a_day_left_behind_and_a_closed_dialog_are_freed() {
    let rig = Rig::new();
    let (log, page) = (&rig.log, &rig.prog.log_page);
    let dialog = generate(&rig);
    // Le LOG garde le dernier dialogue, pour retrouver une generation en cours.
    generate(&rig);
    page.open_add_picker();
    let picker = Rc::downgrade(&page.add_picker.get().unwrap());
    page.close_add_picker();
    let row = Rc::downgrade(&rig.line_rows()[0]);
    let (hour, line) = (Rc::downgrade(&rig.hour()), Rc::downgrade(&rig.music()[0]));
    for _ in 0..3 {
        rig.run(&log.next_day_command);
    }
    dead("le dialogue Générer", &dialog);
    dead("la fenetre d'ajout", &picker);
    dead("une heure", &hour);
    dead("une ligne", &line);
    dead("une rangee", &row);
}

#[test]
fn closing_the_station_frees_the_programming_screen() {
    let rig = Rig::new();
    let dialog = generate(&rig);
    rig.prog.open_generate();
    rig.prog.log_page.open_add_picker();
    assert!(rig.press("Escape"), "le dialogue se ferme");
    assert!(rig.press("Ctrl+M"));
    for tab in ProgrammingTab::ALL {
        rig.show(*tab);
    }
    let Rig { post, prog, log, demo, .. } = rig;
    drop(demo);
    let page = Rc::downgrade(&prog.log_page);
    let voices = Rc::downgrade(&prog.voice_page);
    let media = Rc::downgrade(prog.log_page.media.as_ref().unwrap());
    let hour = Rc::downgrade(&log.hours.get(0).unwrap());
    let (screen, editor) = (Rc::downgrade(&prog), Rc::downgrade(&log));
    post.close();
    drop((prog, log, post));
    dead("l'ecran", &screen);
    dead("le LOG", &editor);
    dead("la page du LOG", &page);
    dead("la page des voix", &voices);
    dead("le volet Médiathèque", &media);
    dead("une heure", &hour);
    dead("le dialogue Générer", &dialog);
}
