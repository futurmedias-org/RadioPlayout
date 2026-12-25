//! Voix preparees a l'avance : onglet VOICE TRACK, suite, lignes du LOG, menus « Voice track… ».

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use chrono::{NaiveDate, TimeDelta};
use radio_client_core::{ApiError, Error, Result, log_store::LogStore};
use radio_client_presentation::{
    abstractions::Answer,
    programming::{
        VoiceRecordingTarget, VoiceSlotRecording, VoiceTrackChain, VoiceTrackItemRow, VoiceTrackPageOptions, VoiceTrackPageViewModel,
        VoiceTrackRow,
    },
    services::{
        ConfirmSeverity, StubDialogService, answered,
        demo_log_store::{DemoLogOptions, DemoLogStore},
        wording,
    },
    view_models::{
        LogEditorViewModel, LogEntryViewModel, LogVoicePlacement, LogVoiceTrackOpener, LogVoiceTrackRequest, VoiceTrackReply, time_text,
    },
};
use radio_contracts::{
    DateTime, GenerationReportDto, ItemKind, LogEntryDto, LogHourDto, TimeZone, VoiceSlotFillRequest, VoiceTrackScheduleDayDto,
    VoiceTrackScheduleDto, VoiceTrackScheduleItemDto, VoiceTrackScheduleKind, VoiceTrackScheduleState, voice_slot_rules,
};

use super::{
    harness::wait,
    support::{at_time, can, can_with, done, entry, find, run, run_with},
};

fn tomorrow() -> NaiveDate {
    DateTime::utc_now().date() + TimeDelta::days(1)
}

fn demo() -> Arc<DemoLogStore> {
    Arc::new(DemoLogStore::with_options(
        7,
        DemoLogOptions {
            time_zone: TimeZone::UTC,
            ..DemoLogOptions::default()
        },
    ))
}

fn page(store: Arc<dyn LogStore>, can_record: bool) -> Rc<VoiceTrackPageViewModel> {
    VoiceTrackPageViewModel::new(VoiceTrackPageOptions {
        store,
        dialogs: Rc::new(StubDialogService::default()),
        station_id: 1,
        can_record,
        zone: TimeZone::UTC,
        utc_now: Rc::new(DateTime::utc_now),
        clock: None,
        audition: None,
        listen_volume: None,
        resolve_voice_file: None,
        open_in_log: None,
    })
}

type Asked = Rc<RefCell<Option<VoiceSlotRecording>>>;

/// Un enregistreur qui note ce qu'on lui demande.
fn with_recorder(page: &VoiceTrackPageViewModel) -> Asked {
    let asked = Asked::default();
    let seen = asked.clone();
    page.set_recorder(Some(Rc::new(move |recording| {
        seen.replace(Some(recording));
        answered(true)
    })));
    asked
}

fn items(page: &VoiceTrackPageViewModel) -> Vec<Rc<VoiceTrackItemRow>> {
    page.rows.to_vec().iter().filter_map(|row| row.as_item().cloned()).collect()
}

/// Le reste du magasin n'est pas lu par l'onglet.
#[derive(Default)]
struct ScheduleStore(Mutex<Option<std::result::Result<i32, u16>>>);

#[async_trait]
impl LogStore for ScheduleStore {
    async fn get_voice_track_schedule(&self, _station_id: i32, from: NaiveDate, days: i32) -> Result<VoiceTrackScheduleDto> {
        let generated_hours = match *self.0.lock().unwrap() {
            None => {
                return Err(Error::NotSupported(
                    "Ce serveur ne connaît pas la liste des voix (contrat 1.13 requis).".to_owned(),
                ));
            }
            Some(Err(status)) => return Err(Error::Api(Box::new(ApiError::new(status, None, "introuvable")))),
            Some(Ok(hours)) => hours,
        };
        let day = |d| VoiceTrackScheduleDayDto {
            date: from + TimeDelta::days(d),
            generated_hours,
            ..VoiceTrackScheduleDayDto::default()
        };
        Ok(VoiceTrackScheduleDto {
            station_id: 1,
            from,
            days: (0..i64::from(days)).map(day).collect(),
            ..VoiceTrackScheduleDto::default()
        })
    }
    async fn get_hours(&self, _: i32, _: DateTime, _: DateTime) -> Result<Vec<LogHourDto>> {
        Ok(Vec::new())
    }
    async fn replace_entry(&self, _: i32, _: i64) -> Result<LogHourDto> {
        unreachable!()
    }
    async fn remove_entry(&self, _: i32, _: i64) -> Result<LogHourDto> {
        unreachable!()
    }
    async fn move_entry(&self, _: i32, _: i64, _: i32) -> Result<LogHourDto> {
        unreachable!()
    }
    async fn generate(&self, _: i32, _: DateTime, _: DateTime, _: bool) -> Result<GenerationReportDto> {
        unreachable!()
    }
    async fn regenerate_hour(&self, _: i32, _: DateTime) -> Result<GenerationReportDto> {
        unreachable!()
    }
    async fn insert_entry(&self, _: i32, _: DateTime, _: i32, _: i64) -> Result<LogHourDto> {
        unreachable!()
    }
}

#[test]
fn the_tab_says_why_it_is_empty_or_unavailable() {
    let store = Arc::new(ScheduleStore::default());
    let page = page(store.clone(), true);
    let answer = |answer| {
        *store.0.lock().unwrap() = Some(answer);
        done!(page.load(None));
    };
    done!(page.load(None));
    assert!(page.show_error());
    assert!(page.error_text.get().contains("contrat 1.13"), "{}", page.error_text.get());

    answer(Err(404));
    assert!(page.error_text.get().contains("antérieur à 1.13"), "{}", page.error_text.get());

    answer(Ok(0));
    assert!(!page.show_error());
    assert!(page.show_empty());
    assert!(page.empty_message().contains("génération automatique"));
    assert_eq!(page.totals_text(), "0 à enregistrer · 0 enregistrées · 0:00 de voix");

    answer(Ok(24));
    assert!(page.empty_message().starts_with("Ajoutez un créneau Voice track"));
    assert!(!can(&page.record_next_command), "rien a enchainer");
}

#[test]
fn an_observer_reads_the_list_but_neither_records_nor_clears() {
    let store = demo();
    let host = page(store.clone(), true);
    with_recorder(&host);
    run(&host.go_tomorrow_command);
    assert!(can(&host.record_command));
    assert!(can(&host.record_next_command));
    assert!(!host.can_open_log(), "le LOG n'est pas montre a l'animateur");

    let observer = page(store, false);
    with_recorder(&observer);
    run(&observer.go_tomorrow_command);
    let voices = items(&observer);
    assert!(!voices.is_empty());
    assert!(!can(&observer.record_command));
    let recorded = voices.iter().find(|i| i.is_recorded() && i.is_slot()).unwrap();
    assert!(!can_with(&observer.clear_command, VoiceTrackRow::Item(recorded.clone())));
    assert_eq!(observer.action_hint(), observer.role_hint());
    assert!(observer.role_hint().contains("Enregistrer une voix"));
}

#[test]
fn recording_and_the_chain_go_through_the_recorder_with_the_chosen_voice_first() {
    let page = page(demo(), true);
    let asked = with_recorder(&page);
    run(&page.go_tomorrow_command);
    let third = items(&page).into_iter().filter(|i| i.is_to_record()).nth(2).unwrap();
    page.selected_row.set(Some(VoiceTrackRow::Item(third.clone())));
    run(&page.record_command);
    let VoiceRecordingTarget::One { item, .. } = asked.take().unwrap().target else {
        panic!("une seule voix etait demandee");
    };
    assert_eq!(item.log_entry_id, third.id());

    run(&page.record_next_command);
    let VoiceRecordingTarget::Chain(chain) = asked.take().unwrap().target else {
        panic!("une suite etait demandee");
    };
    assert_eq!(chain.count(), 20);
    let first = done!(chain.resolve_current()).unwrap().unwrap();
    assert_eq!(first.log_entry_id, third.id(), "la suite part de la voix choisie");
    assert_eq!(chain.position_text(), "1 / 20");
}

#[test]
fn the_chain_passes_by_itself_the_voices_that_are_no_longer_to_record() {
    use VoiceTrackScheduleState::{Recorded, ToRecord};
    let item = |id, state, editable| {
        Some(VoiceTrackScheduleItemDto {
            log_entry_id: id,
            kind: VoiceTrackScheduleKind::Slot,
            state,
            editable,
            ..VoiceTrackScheduleItemDto::default()
        })
    };
    let answers: HashMap<i64, _> = [
        (1, item(1, Recorded, true)),
        (2, item(2, ToRecord, false)),
        (3, item(3, ToRecord, true)),
        (4, None),
        (5, item(5, ToRecord, true)),
    ]
    .into();
    let day = tomorrow();
    let resolve = move |id, _| -> Answer<_> { answered(Ok(answers[&id].clone())) };
    let chain = VoiceTrackChain::new((1..=5).map(|id| (id, day)).collect(), Rc::new(resolve));
    let next = || done!(chain.resolve_current()).unwrap().map(|item| item.log_entry_id);
    assert_eq!(next(), Some(3), "deja enregistree ou heure verrouillee : passee d'elle-meme");
    assert_eq!(chain.position_text(), "3 / 5");
    assert_eq!(chain.remaining(), 3);
    chain.mark_recorded();
    assert_eq!(next(), Some(5), "introuvable (heure regeneree) : passee");
    chain.skip();
    assert!(chain.is_finished());
    assert_eq!(next(), None);
    assert_eq!(chain.summary_text(), "1 voix enregistrée, 1 passée");
    assert_eq!(chain.remaining_text(), "suite terminée");
}

#[test]
fn log_lines_write_an_empty_slot_as_a_voice_to_record_and_a_filled_one_as_a_voice() {
    let empty = LogEntryDto {
        media_item_id: None,
        kind: ItemKind::Voicetrack,
        file_path: String::new(),
        duration_ms: 20_000,
        air_length_ms: 20_000,
        source_label: Some("VT après l'ouverture".to_owned()),
        note: Some(voice_slot_rules::PENDING_NOTE.to_owned()),
        voice_slot_ms: Some(20_000),
        ..entry(10, at_time(7, 0), 3, "Voice track", "VT après l'ouverture")
    };
    let line = |dto: LogEntryDto| LogEntryViewModel::new(dto, TimeZone::UTC, false, None, std::rc::Weak::new(), None);
    let e = line(empty.clone());
    assert!(e.is_empty_voice_slot());
    assert!(!e.shows_title());
    assert_eq!(e.slot_label(), "VT après l'ouverture");
    assert!(e.slot_detail().contains("0:20") && e.slot_detail().contains("retiré"));
    assert!(!e.can_host_voice());
    let filled = line(LogEntryDto {
        media_item_id: Some(5),
        title: "VT : après Titre".to_owned(),
        file_path: "/vt/5.wav".to_owned(),
        note: Some("voice track enregistré le 02/11 à 18:00".to_owned()),
        ..empty
    });
    assert!(filled.is_filled_voice_slot());
    assert!(filled.shows_title());
    assert_eq!(filled.type_label(), "VT");
    assert!(filled.slot_detail().contains("rempli") && filled.slot_detail().contains("Réenregistrer"));
    let texts = e.slot_detail() + &filled.slot_detail() + LogEntryViewModel::EMPTY_SLOT_CHIP;
    assert!(wording::find_banned(&texts).is_empty());
}

/// L'editeur de log sur la journee de demain de la demonstration.
fn editor(dialogs: Rc<StubDialogService>) -> Rc<LogEditorViewModel> {
    let vm = LogEditorViewModel::new(demo(), dialogs, 1, "DEMO", TimeZone::UTC, Rc::new(DateTime::utc_now));
    vm.date.set(tomorrow());
    done!(vm.load(None));
    vm
}

/// Un ouvreur de voix libres, sans les emplacements d'horloge.
#[derive(Default)]
struct FreeVoices {
    requests: RefCell<Vec<LogVoiceTrackRequest>>,
    reply: RefCell<Option<VoiceTrackReply>>,
}

impl LogVoiceTrackOpener for FreeVoices {
    fn open(&self, request: LogVoiceTrackRequest, reply: VoiceTrackReply) {
        self.requests.borrow_mut().push(request);
        self.reply.replace(Some(reply));
    }
}

#[test]
fn a_log_without_a_slot_opener_keeps_record_and_clear_greyed() {
    let vm = editor(Rc::default());
    let has_slot = |lines: &[Rc<LogEntryViewModel>]| lines.iter().any(|l| l.is_empty_voice_slot());
    vm.selected_hour.set(Some(find(&vm.hours, |h| has_slot(&h.lines()))));
    vm.selected_entry.set(Some(find(&vm.entries, |l| l.is_empty_voice_slot())));
    assert!(vm.is_slot_selected());
    assert!(!can(&vm.record_slot_command), "sans enregistreur : grise");
    vm.set_voice_tracks(Some(Rc::<FreeVoices>::default()));
    assert!(!can(&vm.record_slot_command), "cet ouvreur ne sait pas remplir un emplacement");
    let summary = vm.selected_hour.get().unwrap().summary_text();
    assert!(summary.ends_with("· 2 voix à enregistrer"), "{summary}");
}

/// Une heure de demain qui porte une voix posee pendant un titre ; la demonstration n'en pose que dans la journee courante.
fn with_overlay(dialogs: &Rc<StubDialogService>) -> (Rc<LogEditorViewModel>, i64) {
    let vm = editor(dialogs.clone());
    let hour = find(&vm.hours, |h| h.lines().iter().any(|l| l.has_overlay()));
    vm.selected_hour.set(Some(hour));
    let host = find(&vm.entries, |l| l.has_overlay()).id();
    (vm, host)
}

#[test]
fn a_placed_voice_shows_its_badge_and_detail_under_the_host_line() {
    let (vm, host) = with_overlay(&Rc::default());
    let host = find(&vm.entries, |e| e.id() == host);
    assert_eq!(host.overlay_text(), "🎙 voix 0:12 à 1:30 · −12 dB");
    let detail = host.overlay_detail();
    for part in [
        "de 1:30.0 à 1:42.0 dans l'élément",
        "élément baissé de −12 dB",
        "descente 0,4 s",
        "remontée 0,8 s",
        "gain de la voix 0 dB",
    ] {
        assert!(detail.contains(part), "{part} : {detail}");
    }
    assert!(wording::find_banned(&format!("{} {detail}", host.overlay_text())).is_empty());
    let others = vm.entries.to_vec().into_iter().filter(|e| !e.has_overlay());
    assert!(others.into_iter().all(|e| e.overlay_text().is_empty()));
}

#[test]
fn voice_track_menus_need_an_opener_a_planned_hour_and_a_line_that_can_carry_a_voice() {
    let (vm, _) = with_overlay(&Rc::default());
    let music = find(&vm.entries, |e| e.dto.kind == ItemKind::Music && !e.is_in_screen());
    vm.selected_entry.set(Some(music.clone()));
    assert!(!can(&vm.voice_track_before_command), "aucun ouvreur fourni");

    let opener = Rc::new(FreeVoices::default());
    vm.set_voice_tracks(Some(opener.clone()));
    assert!(can(&vm.voice_track_before_command));
    assert!(can(&vm.voice_track_after_command));
    assert!(can(&vm.voice_track_over_command));

    vm.selected_entry.set(Some(find(&vm.entries, |e| e.is_in_screen())));
    assert!(!can(&vm.voice_track_before_command), "une ligne d'ecran se modifie dans sa liste");
    assert!(!can(&vm.voice_track_over_command));

    vm.selected_entry.set(Some(music.clone()));
    run(&vm.voice_track_over_command);
    run_with(&vm.voice_track_after_command, music.clone());
    let placements: Vec<_> = opener.requests.borrow().iter().map(|r| r.placement).collect();
    assert_eq!(placements, [LogVoicePlacement::Over, LogVoicePlacement::After]);
    let first = &opener.requests.borrow()[0];
    assert_eq!(first.line.id, music.id());
    assert_eq!(first.hour_label, vm.selected_hour.get().unwrap().label);

    let reply = opener.reply.take().unwrap();
    (reply.failed)("micro absent");
    assert!(vm.has_error.get());
    assert_eq!(vm.status.get(), "Voice track impossible : micro absent");
}

#[test]
fn removing_a_voice_is_confirmed_by_naming_the_line_and_keeps_the_line() {
    let dialogs = Rc::new(StubDialogService::default());
    let (vm, id) = with_overlay(&dialogs);
    let host = find(&vm.entries, |e| e.id() == id);
    assert!(can_with(&vm.remove_overlay_command, host.clone()));

    dialogs.answer.set(false);
    run_with(&vm.remove_overlay_command, host.clone());
    assert!(find(&vm.entries, |e| e.id() == id).has_overlay());
    let c = dialogs.confirmations.borrow()[0].clone();
    assert_eq!(
        c.question,
        format!(
            "Retirer la voix posée pendant {} ?",
            time_text::item_quoted(host.artist(), host.title())
        )
    );
    assert_eq!((c.severity, &*c.verb), (ConfirmSeverity::Destructive, "Retirer la voix"));
    assert!(c.detail.contains("0:12 à 1:30") && c.detail.contains("reste dans la médiathèque"));

    dialogs.answer.set(true);
    run_with(&vm.remove_overlay_command, host);
    let after = find(&vm.entries, |e| e.id() == id);
    assert!(!after.has_overlay());
    assert!(Rc::ptr_eq(&vm.selected_entry.get().unwrap(), &after));
    assert!(vm.status.get().starts_with("Voix retirée de "));
    assert!(vm.selected_hour.get().unwrap().dto().unwrap().is_manually_edited);
    assert!(!can_with(&vm.remove_overlay_command, after));
}

/// La voix choisie le reste quand la liste se relit derriere un enregistrement.
#[test]
fn a_recorded_voice_updates_the_list_and_tells_the_log() {
    let store = demo();
    let page = page(store.clone(), true);
    let asked = with_recorder(&page);
    run(&page.go_tomorrow_command);
    let to_record = page.to_record();
    let changed = Rc::new(Cell::new(0));
    let count = changed.clone();
    page.hour_changed.on(&Rc::downgrade(&page), move |_, _| count.set(count.get() + 1));
    let slot = items(&page).into_iter().find(|i| i.is_to_record()).unwrap();
    page.selected_row.set(Some(VoiceTrackRow::Item(slot.clone())));
    run(&page.record_command);
    let recording = asked.take().unwrap();
    let request = VoiceSlotFillRequest {
        media_item_id: 77,
        ..VoiceSlotFillRequest::default()
    };
    let id = slot.id();
    let hour = wait(async move { store.fill_voice_slot(1, id, &request).await }).unwrap();
    (recording.reply.applied)(hour, "Voix enregistrée");
    super::harness::settle();
    assert_eq!(page.to_record(), to_record - 1);
    assert_eq!(changed.get(), 1);
    assert_eq!(page.selected_item().unwrap().id(), id);
    assert!(page.selected_item().unwrap().is_recorded());
}
