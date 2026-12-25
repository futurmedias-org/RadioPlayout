//! Onglet VOICE TRACK dans le poste (port de VoiceTrackTabTests). L'enregistreur est joue par le test ; la prise elle-meme et l'ecran Voice track ont leurs propres
//! tests.
//!
//! Demain porte 24 emplacements (de 7 h a 18 h, deux par heure), dont 4 deja enregistres (9 h, 12 h, 15 h, 18 h).

use std::{cell::RefCell, rc::Rc};

use radio_client_core::log_store::LogStore as _;
use radio_client_presentation::{
    abstractions::{Answer, background},
    programming::{
        LogVoiceRecorder, ProgrammingTab, VoiceRecordingTarget, VoiceSlotRecording, VoiceTrackItemRow, VoiceTrackPageViewModel,
        VoiceTrackRow,
    },
    services::answered,
    shortcuts::shortcut_catalog,
    view_models::{LogVoiceTrackRequest, VoiceTrackReply},
};
use radio_contracts::{LogHourDto, UserRole, VoiceSlotFillRequest, VoiceTrackScheduleItemDto};
use radio_ui::model::ToValue as _;

use super::{
    rig::{Rig, RigOptions},
    support::{can, done},
};
use crate::harness::{wait, wait_until};

/// Un ecran Voice track reduit a ce que la Programmation lui demande.
#[derive(Default)]
struct Recorder {
    slot: RefCell<Option<VoiceSlotRecording>>,
    free: RefCell<Option<LogVoiceTrackRequest>>,
}

impl LogVoiceRecorder for Recorder {
    fn open_free(&self, request: LogVoiceTrackRequest, _reply: VoiceTrackReply) {
        self.free.replace(Some(request));
    }

    fn open_slot(&self, recording: VoiceSlotRecording) -> Answer<bool> {
        self.slot.replace(Some(recording));
        answered(true)
    }
}

fn page_of(rig: &Rig) -> Rc<VoiceTrackPageViewModel> {
    rig.prog.voice_page.clone()
}

/// L'onglet, sur demain.
fn tomorrow(options: RigOptions) -> (Rig, Rc<Recorder>) {
    let rig = Rig::with(options, |_| ());
    let recorder = Rc::new(Recorder::default());
    rig.prog.set_voice_recorder(Some(recorder.clone()));
    rig.show(ProgrammingTab::VoiceTracks);
    let page = page_of(&rig);
    wait_until("les voix d'aujourd'hui", || !page.is_busy.get());
    rig.run(&page.go_tomorrow_command);
    wait_until("les voix de demain", || !page.is_busy.get());
    rig.rest();
    (rig, recorder)
}

fn items(rig: &Rig) -> Vec<Rc<VoiceTrackItemRow>> {
    page_of(rig).rows.to_vec().iter().filter_map(|row| row.as_item().cloned()).collect()
}

fn item(rig: &Rig, id: i64) -> Rc<VoiceTrackItemRow> {
    items(rig).into_iter().find(|item| item.id() == id).unwrap()
}

fn hours(rig: &Rig) -> usize {
    let rows = page_of(rig).rows.to_vec();
    rows.iter().filter(|row| matches!(row, VoiceTrackRow::Hour(_))).count()
}

/// Une voix entre dans cet emplacement.
fn fill(rig: &Rig, id: i64) -> LogHourDto {
    let demo = rig.demo.clone();
    let request = VoiceSlotFillRequest {
        media_item_id: 77,
        ..VoiceSlotFillRequest::default()
    };
    wait(background(async move { demo.fill_voice_slot(1, id, &request).await })).unwrap()
}

impl Recorder {
    fn asked(&self) -> VoiceSlotRecording {
        wait_until("l'enregistreur", || self.slot.borrow().is_some());
        self.slot.take().unwrap()
    }

    /// Une prise validee : la voix entre dans l'emplacement, et la Programmation est prevenue.
    fn take(&self, rig: &Rig, message: &str) -> VoiceTrackScheduleItemDto {
        let asked = self.asked();
        let VoiceRecordingTarget::One { item, .. } = asked.target else {
            panic!("une suite")
        };
        let hour = fill(rig, item.log_entry_id);
        (asked.reply.applied)(hour, message);
        rig.rest();
        *item
    }
}

#[test]
fn the_tab_lists_tomorrows_voices_by_hour_with_totals_states_and_context() {
    let (rig, _) = tomorrow(RigOptions::default());
    let page = page_of(&rig);
    let labels: Vec<_> = rig.prog.tabs.iter().map(|tab| tab.label).collect();
    assert_eq!(
        labels,
        ["LOG", "GRILLE", "HORLOGES", "SÉQUENCES", "RÈGLES", "CAMPAGNES", "VOICE TRACK"]
    );
    let tab = rig.prog.tabs.iter().find(|tab| tab.tab == ProgrammingTab::VoiceTracks).unwrap();
    assert_eq!(tab.gesture, shortcut_catalog::display("Alt+D7"));
    assert_eq!(tab.count_text(), "20", "les voix a enregistrer, sur l'onglet");
    assert!(page.is_tomorrow());
    assert_eq!(page.totals_text(), "20 à enregistrer · 28 enregistrées · 5:40 de voix");

    let rows = page.rows.to_vec();
    let hours: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            VoiceTrackRow::Hour(hour) => Some(hour.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(hours.len(), 24);
    assert_eq!(hours[0].count_text, "1 voix · tout est enregistré");
    let seven = hours.iter().find(|hour| hour.label == "07:00").unwrap();
    assert_eq!(seven.clock_name, "Standard musique + habillage");
    assert_eq!(seven.count_text, "3 voix · 2 à enregistrer");
    assert!(hours.iter().all(|hour| !hour.is_read_only), "demain se prepare");

    let all = items(&rig);
    assert_eq!(all.len(), 48);
    let first = page.selected_item().unwrap();
    assert_eq!((first.state_text, first.label.as_str()), ("À ENREGISTRER", "VT après l'ouverture"));
    assert_eq!(first.duration_text, "0:20 prévues");
    assert!(first.context_text.starts_with("fin de « ") && first.context_text.contains(" → début de « "));
    assert!(first.has_previous() && first.has_next());
    assert!(first.time_text.starts_with("07:"), "la premiere voix a faire est choisie");
    let overlays: Vec<_> = all.iter().filter(|item| item.is_overlay()).collect();
    assert_eq!(overlays.len(), 24);
    assert!(overlays[0].context_text.starts_with("pendant « "));
    let recorded = all.iter().find(|item| item.is_recorded() && item.is_slot()).unwrap();
    assert_eq!(recorded.state_text, "ENREGISTRÉE");
    assert!(recorded.recorded_text.starts_with("par julie · "), "{}", recorded.recorded_text);
    assert_eq!(recorded.duration_text, "0:18 sur 0:20");
    assert!(can(&page.record_command) && can(&page.record_next_command));

    page.only_to_record.set(true);
    rig.rest();
    let shown = items(&rig);
    assert!(shown.len() == 20 && shown.iter().all(|item| item.is_to_record()));
    assert_eq!(self::hours(&rig), 12);
    assert!(!page.show_all_done());
}

#[test]
fn the_day_bar_moves_the_period_and_empty_days_say_what_to_do() {
    let (rig, _) = tomorrow(RigOptions::default());
    let page = page_of(&rig);
    let read = || wait_until("les voix", || !page.is_busy.get());
    let tomorrow = page.date.get();
    assert!(rig.press("Alt+Right"));
    read();
    assert_eq!(page.date.get(), tomorrow.succ_opt().unwrap());
    assert!(page.show_empty(), "rien n'est genere au-dela de demain");
    assert!(page.empty_message().contains("génération automatique"));
    assert!(rig.press("Alt+Home"));
    read();
    assert!(page.is_today());
    page.period.set(page.periods[1].clone());
    rig.rest();
    read();
    assert_eq!(page.days(), 2);
    assert!(page.date_text().starts_with("du "));
    let days = page.rows.to_vec().iter().filter(|row| matches!(row, VoiceTrackRow::Day(_))).count();
    assert_eq!(days, 2, "une periode de plusieurs jours ecrit ses jours");
    assert_eq!(page.schedule().unwrap().days.len(), 2);
    assert!(rig.press("Space"), "Espace ne joue rien dans une liste");
    assert_eq!(rig.screen_key(), "programmation");
}

#[test]
fn enter_records_the_chosen_voice_and_the_slot_is_filled_then_cleared() {
    let (rig, recorder) = tomorrow(RigOptions::default());
    let page = page_of(&rig);
    let first = page.selected_item().unwrap();
    assert!(rig.press("Enter"));
    let asked = recorder.take(&rig, "Voix enregistrée « VT après l'ouverture » à 07:03 (heure 07:00).");
    assert_eq!(asked.log_entry_id, first.id());
    assert!(asked.previous.is_some() && asked.next.is_some(), "relu avec son contexte");
    wait_until("la voix enregistree", || item(&rig, first.id()).is_recorded());
    assert!(page.status.get().starts_with("Voix enregistrée « VT après l'ouverture » à "));
    assert!(page.totals_text().starts_with("19 à enregistrer · 29 enregistrées"));
    let tab = rig.prog.tabs.iter().find(|tab| tab.tab == ProgrammingTab::VoiceTracks).unwrap();
    assert_eq!(tab.count_text(), "19");

    page.selected_row.set(Some(VoiceTrackRow::Item(item(&rig, first.id()))));
    assert_eq!(page.record_label(), "Réenregistrer");
    assert!(can(&page.listen_command));

    // Vider : l'emplacement redevient a enregistrer.
    assert!(rig.press("Delete"));
    rig.question();
    rig.answer(true);
    wait_until("la voix videe", || item(&rig, first.id()).is_to_record());
    assert!(page.totals_text().starts_with("20 à enregistrer · 28 enregistrées"));
    let status = page.status.get();
    assert!(status.starts_with("Voix de ") && status.contains("vidée"), "{status}");
}

#[test]
fn open_in_log_selects_the_slot_line_and_the_log_shows_slots_with_their_actions() {
    let (rig, recorder) = tomorrow(RigOptions::default());
    let log = &rig.log;
    let empty = page_of(&rig).selected_item().unwrap();
    page_of(&rig).open_in_log_command.execute(&empty.to_value());
    rig.rest();
    wait_until("la ligne de la voix", || {
        log.selected_entry.get().is_some_and(|line| line.id() == empty.id())
    });
    rig.rest();
    assert_eq!(rig.prog.selected_tab.get(), ProgrammingTab::Log);
    let line = rig.selected();
    assert!(line.is_empty_voice_slot() && !line.shows_title());
    assert_eq!(line.slot_label(), "VT après l'ouverture");
    assert!(line.slot_detail().contains("à enregistrer"));
    assert!(log.is_slot_selected());
    assert_eq!(log.record_slot_label(), "Enregistrer la voix…");
    assert!(can(&log.record_slot_command));
    assert!(!can(&log.clear_slot_command), "rien a vider");
    assert!(
        !can(&log.voice_track_before_command),
        "un emplacement se remplit, il ne sert pas d'appui"
    );
    assert!(
        rig.hour().summary_text().ends_with("· 2 voix à enregistrer"),
        "{}",
        rig.hour().summary_text()
    );

    // « Enregistrer la voix » depuis le LOG : l'heure y revient a jour.
    rig.run(&log.record_slot_command);
    let asked = recorder.take(&rig, "Voix enregistrée « VT après l'ouverture » à 07:03 (heure 07:00).");
    assert!(asked.log_entry_id == empty.id() && asked.previous.is_some());
    let filled = rig.selected();
    assert!(filled.id() == empty.id() && filled.is_filled_voice_slot());
    assert_eq!(log.record_slot_label(), "Réenregistrer…");
    assert!(rig.status().starts_with("Voix enregistrée"));
    wait_until("la liste des voix", || item(&rig, empty.id()).is_recorded());

    rig.run_and_answer(&log.clear_slot_command, true);
    assert!(rig.selected().is_empty_voice_slot());
    assert!(rig.status().contains("vidé"), "{}", rig.status());

    // Une voix libre part au meme enregistreur.
    rig.select(&rig.music()[0]);
    rig.run(&log.voice_track_before_command);
    assert_eq!(recorder.free.take().unwrap().line.id, rig.music()[0].id());
}

#[test]
fn ctrl_enter_chains_the_voices_with_a_position_skip_and_stop() {
    let (rig, recorder) = tomorrow(RigOptions::default());
    let page = page_of(&rig);
    assert!(rig.press("Ctrl+Enter"));
    let asked = recorder.asked();
    let VoiceRecordingTarget::Chain(chain) = asked.target else {
        panic!("une seule voix")
    };
    assert_eq!(
        (chain.position_text(), chain.remaining_text()),
        ("1 / 20".to_owned(), "20 voix restantes".to_owned())
    );
    let shared = chain.clone();
    let first = done!(shared.resolve_current()).unwrap().unwrap();
    assert_eq!(first.log_entry_id, page.selected_item().unwrap().id());
    let hour = fill(&rig, first.log_entry_id);
    chain.mark_recorded();
    (asked.reply.applied)(hour, "Voix enregistrée.");
    let shared = chain.clone();
    done!(shared.resolve_current()).unwrap().unwrap();
    assert_eq!(
        (chain.position_text(), chain.remaining_text()),
        ("2 / 20".to_owned(), "19 voix restantes".to_owned())
    );
    chain.skip();
    assert_eq!(chain.position_text(), "3 / 20");
    let summary = format!("Suite arrêtée : {}.", chain.summary_text());
    assert_eq!(summary, "Suite arrêtée : 1 voix enregistrée, 1 passée.");
    (asked.finished.unwrap())(&summary);
    wait_until("la liste relue", || {
        page.totals_text().starts_with("19 à enregistrer · 29 enregistrées")
    });
    rig.rest();
    assert_eq!(page.status.get(), summary);
}

#[test]
fn a_host_has_only_the_voice_track_tab_and_an_observer_reads_it() {
    let as_role = |role| {
        tomorrow(RigOptions {
            role: Some(role),
            ..RigOptions::default()
        })
    };
    let (rig, _) = as_role(UserRole::Host);
    let prog = &rig.prog;
    assert!(!prog.can_program);
    assert_eq!(
        prog.tabs.iter().map(|tab| tab.tab).collect::<Vec<_>>(),
        [ProgrammingTab::VoiceTracks]
    );
    assert_eq!(
        prog.selected_tab.get(),
        ProgrammingTab::VoiceTracks,
        "l'animateur arrive sur ses voix"
    );
    rig.press("Alt+D1");
    assert_eq!(prog.selected_tab.get(), ProgrammingTab::VoiceTracks);
    prog.selected_tab.set(ProgrammingTab::Grid);
    assert_eq!(
        prog.selected_tab.get(),
        ProgrammingTab::VoiceTracks,
        "un onglet reserve ramene aux voix"
    );
    let page = page_of(&rig);
    assert!(!page.shows_role_hint() && !page.can_open_log());
    assert!(can(&page.record_command));
    let titles: Vec<_> = rig.post.shell.palette.all().iter().map(|command| command.title.clone()).collect();
    assert!(!titles.iter().any(|title| title.starts_with("Programmation : régénérer")));
    assert!(titles.iter().any(|title| title == "Programmation : enregistrer la suite des voix"));

    let (rig, _) = as_role(UserRole::Observer);
    assert_eq!(rig.prog.tabs.len(), 1);
    let page = page_of(&rig);
    assert!(!page.rows.is_empty(), "l'observateur lit les voix");
    assert!(page.shows_role_hint() && page.role_hint().contains("Enregistrer une voix"));
    assert!(!can(&page.record_command) && !can(&page.record_next_command));
    assert!(page.action_hint().contains("Enregistrer une voix"));
}
