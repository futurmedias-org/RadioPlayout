//! Ecran Voice track dans le poste, avec la prise simulee : `EditorTests.cs` (voix), `VoiceTrackTabTests.cs` (prises), `ProgrammingTests.cs` (voix libres) et
//! `VoiceTrackMacTests.cs` (gestes).

use std::{rc::Rc, time::Duration};

use chrono::{NaiveDate, NaiveDateTime};
use radio_automation::voice_tracking::VoiceTrackState;
use radio_client_presentation::{
    editors::VoiceTrackScreenViewModel,
    local_time::{machine_zone, zone_to_utc},
    programming::{ProgrammingOptions, ProgrammingScreenViewModel, ProgrammingTab, VoiceTrackItemRow, VoiceTrackRow},
    shortcuts::{ShortcutPlatform, shortcut_catalog},
    view_models::{
        ItemStatus, ItemType, LogEntryViewModel, PlaylistItemViewModel, VoiceOverViewModel, VoiceTrackViewModel,
        voice_track_view_model::VoiceTrackStepKind,
    },
};
use radio_ui::{instruments::VoiceTrackHandle, model::Command, value::Value};

use crate::{
    harness::{DemoPost, PostOptions, seconds, settle, wait, wait_until},
    support::{can, closing_is_refused, press, screens},
};

type Voice = Rc<VoiceTrackItemRow>;

/// Mercredi 18 novembre 2026, 14:20 au poste.
fn opening() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 11, 18).unwrap().and_hms_opt(14, 20, 0).unwrap()
}

struct Rig {
    post: DemoPost,
    prog: Rc<ProgrammingScreenViewModel>,
    voice: Rc<VoiceTrackScreenViewModel>,
}

impl Rig {
    fn new() -> Self {
        let screens = screens().with("programmation", |site| {
            let options = ProgrammingOptions {
                utc_now: Rc::new(|| zone_to_utc(opening(), machine_zone())),
                ..ProgrammingOptions::default()
            };
            ProgrammingScreenViewModel::with(site, options)
        });
        let post = DemoPost::open(PostOptions {
            now: Some(opening()),
            screens,
            ..PostOptions::default()
        });
        Self {
            prog: post.shell.screen("programmation").unwrap(),
            voice: post.shell.screen("voicetrack").unwrap(),
            post,
        }
    }

    /// Une ligne de l'antenne, choisie.
    fn first_queued(&self) -> Rc<PlaylistItemViewModel> {
        let main = self.post.main();
        let is_long = |line: &Rc<PlaylistItemViewModel>| line.status.get() == ItemStatus::Queued && line.duration > seconds(60);
        let line = main.playlist.to_vec().into_iter().find(is_long).unwrap();
        main.selected_item.set(Some(line.clone()));
        line
    }

    fn shown(&self) -> &'static str {
        self.post.shell.current_screen().unwrap().base().key
    }

    #[track_caller]
    fn wait_shown(&self, key: &str) {
        wait_until("l'ecran", || self.shown() == key);
        self.post.tick(1);
    }

    /// L'ecran Voice track, une fois la prise ouverte.
    #[track_caller]
    fn wait_voice(&self) {
        wait_until("la prise", || {
            self.shown() == "voicetrack" && self.voice.has_content() && !self.voice.is_opening.get()
        });
        self.post.tick(1);
    }

    fn track(&self) -> Rc<VoiceTrackViewModel> {
        self.voice.track.get().expect("aucune prise entre deux elements")
    }

    fn over(&self) -> Rc<VoiceOverViewModel> {
        self.voice.over.get().expect("aucune voix posee")
    }

    #[track_caller]
    fn key(&self, gesture: &str) {
        assert!(press(&self.post, gesture), "{gesture} n'a rien fait");
    }

    #[track_caller]
    fn run(&self, command: &Command) {
        assert!(command.execute(&Value::Null), "action grisee");
        wait_until("la fin de l'action", || !command.is_running());
    }

    /// Un peu de voix : la prise simulee suit l'heure de la machine.
    fn talk(&self) {
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(30));
            self.post.tick(2);
        }
    }

    #[track_caller]
    fn becomes(&self, state: VoiceTrackState) {
        let track = self.track();
        wait_until("l'etat de la prise", || track.state.get() == state);
    }

    /// Micro tout de suite, quelques instants, F12, puis Ctrl+S.
    #[track_caller]
    fn take_and_commit(&self) {
        self.key("M");
        self.becomes(VoiceTrackState::Recording);
        self.talk();
        self.key("F12");
        self.becomes(VoiceTrackState::Done);
        self.key("Ctrl+S");
    }

    // ---- Programmation

    /// Onglet VOICE TRACK, sur demain.
    fn tomorrow(&self) {
        self.post.shell.navigate("programmation");
        self.show(ProgrammingTab::VoiceTracks);
        let page = &self.prog.voice_page;
        wait_until("les voix d'aujourd'hui", || !page.is_busy.get());
        self.run(&page.go_tomorrow_command);
        self.rest();
    }

    fn show(&self, tab: ProgrammingTab) {
        self.prog.selected_tab.set(tab);
        self.rest();
    }

    fn rest(&self) {
        for _ in 0..2 {
            self.post.tick(2);
            settle();
            wait_until("la fin d'une lecture", || {
                !self.prog.log.is_busy.get() && !self.prog.voice_page.is_busy.get()
            });
        }
        self.post.tick(1);
    }

    fn voice_of(&self, slot: i64) -> Voice {
        let rows = self.prog.voice_page.rows.to_vec();
        let mut voices = rows.iter().filter_map(|row| row.as_item().cloned());
        voices.find(|voice| voice.id() == slot).unwrap()
    }

    fn entries(&self) -> Vec<Rc<LogEntryViewModel>> {
        self.prog.log.entries.to_vec()
    }

    fn select(&self, line: &Rc<LogEntryViewModel>) {
        self.prog.log.selected_entry.set(Some(line.clone()));
    }

    /// Demain 10:00, une heure planifiee.
    fn planned_hour(&self) {
        self.post.shell.navigate("programmation");
        self.show(ProgrammingTab::Log);
        let at = opening().date().succ_opt().unwrap().and_hms_opt(10, 0, 0).unwrap();
        let log = self.prog.log.clone();
        wait(async move { log.go_to_entry(zone_to_utc(at, machine_zone()), -1).await });
        self.rest();
    }

    fn has_toast(&self, message: &str) -> bool {
        self.post.toasts.items().to_vec().iter().any(|toast| toast.message == message)
    }
}

// ---- depuis l'antenne

#[test]
fn voice_track_between_follows_space_through_the_steps_and_commits_into_the_playlist() {
    let rig = Rig::new();
    let main = rig.post.main();
    let line = rig.first_queued();
    rig.key("Ctrl+T");
    rig.wait_voice();
    let vt = rig.track();
    assert_eq!(vt.previous_title(), line.title);
    assert!(rig.voice.is_simulated.get(), "sans micro, la prise est simulee et l'ecran le dit");
    assert_eq!(vt.current_step(), Some(VoiceTrackStepKind::Start));
    assert_eq!(rig.voice.screen().return_text(), "Retour à Antenne");

    rig.key("Space");
    rig.becomes(VoiceTrackState::Previewing);
    rig.post.tick(10);
    rig.key("Space");
    rig.becomes(VoiceTrackState::Recording);
    rig.post.tick(1);
    assert_eq!(rig.voice.screen().base.badge.get(), "REC");
    rig.talk();
    assert!(vt.timeline.voice_columns.get() > 0, "la voix se dessine");
    rig.key("Space");
    rig.becomes(VoiceTrackState::RecordingWithNext);
    rig.talk();
    rig.key("F12");
    rig.becomes(VoiceTrackState::Done);
    assert!(vt.plan().is_some());
    rig.post.shell.navigate("antenne");
    assert_eq!(closing_is_refused(&rig.post), "Abandonner la prise sans la valider ?");
    assert_eq!(rig.shown(), "voicetrack");
    rig.post.tick(1);
    assert_eq!(rig.voice.screen().base.badge.get(), "●");

    rig.key("D2");
    assert_eq!(vt.calage_handle(), VoiceTrackHandle::Next);
    rig.key("D1");
    assert_eq!(vt.calage_handle(), VoiceTrackHandle::Voice);
    let before = main.playlist.len();
    let place = main.playlist.to_vec().iter().position(|item| item.id == line.id).unwrap();
    rig.key("Ctrl+S");
    rig.wait_shown("antenne");
    assert_eq!(main.playlist.len(), before + 1, "la voix est dans la playlist");
    assert_eq!(main.playlist.get(place + 1).unwrap().type_, ItemType::Voicetrack);
    assert!(rig.voice.is_empty());
    assert_eq!(rig.voice.screen().base.badge.get(), "");
}

#[test]
fn voice_over_renders_with_the_duck_settings_and_imports_need_a_wav() {
    let rig = Rig::new();
    let host = rig.first_queued();
    rig.run(&rig.post.main().open_voice_over_command);
    rig.wait_voice();
    let vo = rig.over();
    assert_eq!(vo.host_title.get(), host.title);

    // Le selecteur du poste, et un fichier qui n'est pas un WAV.
    let not_a_wav = rig.post.data_dir.join("voix.txt");
    std::fs::write(&not_a_wav, "du texte").unwrap();
    rig.post.files.files.replace(Some(vec![not_a_wav]));
    rig.key("Ctrl+I");
    wait_until("le refus", || vo.has_error.get());
    assert_eq!(vo.status.get(), "Fichier illisible : « voix.txt » n'est pas un WAV lisible.");

    rig.key("M");
    wait_until("la prise", || vo.is_recording());
    rig.talk();
    rig.key("F12");
    wait_until("la fin de la prise", || vo.is_done());
    vo.duck_db.set(-18.0);
    let offset_ms = vo.offset_ms.get();
    rig.key("Shift+Right");
    assert_eq!(vo.offset_ms.get(), offset_ms + 1000, "Maj+→ cale la voix d'une seconde");

    rig.key("Escape");
    assert_eq!(rig.post.answer(true), "Abandonner la voix sans la poser ?");
    rig.wait_shown("antenne");
    assert!(host.overlay.get().is_none() && rig.voice.is_empty());
}

#[test]
fn a_voice_over_is_placed_then_edited_then_removed_from_its_line() {
    let rig = Rig::new();
    let host = rig.first_queued();
    let over = rig.post.main().open_voice_over_command.clone();
    rig.run(&over);
    rig.wait_voice();
    rig.key("M");
    let vo = rig.over();
    wait_until("la prise", || vo.is_recording());
    rig.talk();
    rig.key("F12");
    wait_until("la fin de la prise", || vo.is_done());
    vo.duck_db.set(-20.0);
    rig.key("Ctrl+S");
    rig.wait_shown("antenne");
    let placed = host.overlay.get().expect("la voix est posee");
    assert_eq!(placed.duck_db, -20.0);
    assert!(placed.media_item_id.is_some(), "deposee au serveur");

    rig.post.main().selected_item.set(Some(host.clone()));
    rig.run(&over);
    rig.wait_voice();
    let vo = rig.over();
    assert!(vo.is_editing.get() && vo.can_remove());
    assert_eq!((vo.offset_ms.get(), vo.duck_db.get()), (placed.offset_ms, -20.0));
    assert!(!rig.post.shell.needs_close_confirmation(), "ouverte sans y toucher");
    vo.duck_db.set(-12.0);
    assert_eq!(closing_is_refused(&rig.post), "Fermer sans enregistrer les réglages de la voix ?");
    vo.duck_db.set(-20.0);
    assert!(!rig.post.shell.needs_close_confirmation(), "remise comme elle etait");
    assert!(vo.remove_voice_command.execute(&Value::Null));
    rig.post.answer(true);
    rig.wait_shown("antenne");
    assert!(host.overlay.get().is_none());
}

/// Une prise a la fois : une nouvelle demande ramene sur celle qui attend.
#[test]
fn a_new_request_brings_back_the_take_in_progress() {
    let rig = Rig::new();
    rig.first_queued();
    rig.key("Ctrl+T");
    rig.wait_voice();
    rig.key("M");
    rig.becomes(VoiceTrackState::Recording);
    let track = rig.track();

    rig.post.shell.navigate("antenne");
    rig.first_queued();
    rig.key("Ctrl+T");
    rig.wait_shown("voicetrack");
    assert!(Rc::ptr_eq(&rig.track(), &track) && track.is_recording());
    assert!(rig.has_toast("Une prise est déjà en cours"));

    rig.key("Escape");
    assert_eq!(rig.post.answer(false), "Abandonner l'enregistrement en cours ?");
    assert!(track.is_recording(), "la prise continue");
    rig.key("Escape");
    rig.post.answer(true);
    rig.wait_shown("antenne");
}

/// F12 frappe avant que le micro ne soit ouvert arrete bien la prise ; les touches de l'antenne restent sans effet ici.
#[test]
fn keys_typed_in_a_burst_are_done_in_order() {
    let rig = Rig::new();
    let current = rig.post.main().current.get();
    rig.first_queued();
    rig.key("Ctrl+T");
    rig.wait_voice();
    for gesture in ["M", "F12", "Back", "M"] {
        rig.key(gesture);
    }
    rig.becomes(VoiceTrackState::Recording);
    assert_eq!(rig.track().status.get(), "");
    rig.key("Escape");
    rig.post.answer(true);
    rig.wait_shown("antenne");
    assert_eq!(rig.post.main().current.get(), current);
}

// ---- depuis la Programmation

#[test]
fn enter_records_the_chosen_voice_and_the_slot_is_filled_then_taken_again() {
    let rig = Rig::new();
    rig.tomorrow();
    let page = &rig.prog.voice_page;
    let first = page.selected_item().unwrap();
    rig.key("Return");
    rig.wait_voice();
    assert!(rig.voice.has_slot() && !rig.voice.has_chain());
    let slot = rig.voice.slot_text.get();
    assert!(
        slot.starts_with("Emplacement de ") && slot.contains("« VT après l'ouverture »") && slot.contains("0:20 prévues"),
        "{slot}"
    );
    let vt = rig.track();
    assert!(vt.has_previous() && vt.has_next(), "A et B viennent du contexte de la voix");
    assert_eq!(rig.voice.screen().return_text(), "Retour à Programmation");

    rig.take_and_commit();
    rig.wait_shown("programmation");
    rig.rest();
    let filled = rig.voice_of(first.id());
    assert!(
        filled.is_recorded() && filled.recorded_text.starts_with("par admin"),
        "{}",
        filled.recorded_text
    );
    assert!(page.status.get().starts_with("Voix enregistrée « VT après l'ouverture » à "));
    assert!(page.totals_text().starts_with("19 à enregistrer · 29 enregistrées"));
    assert!(!rig.voice.has_slot());

    // Reenregistrer : la meme voix.
    page.selected_row.set(Some(VoiceTrackRow::Item(filled)));
    rig.key("Return");
    rig.wait_voice();
    assert!(rig.voice.slot_text.get().starts_with("Reprise de l'emplacement de "));
    rig.take_and_commit();
    rig.wait_shown("programmation");
    rig.rest();
    assert!(page.status.get().starts_with("Voix réenregistrée"), "{}", page.status.get());
}

#[test]
fn the_log_records_a_slot_and_shows_the_hour_up_to_date() {
    let rig = Rig::new();
    rig.tomorrow();
    let slot = rig.prog.voice_page.selected_item().unwrap().id();
    let log = &rig.prog.log;
    let row = rig.voice_of(slot);
    assert!(
        rig.prog
            .voice_page
            .open_in_log_command
            .execute(&radio_ui::model::ToValue::to_value(&row))
    );
    wait_until("la ligne de la voix", || {
        log.selected_entry.get().is_some_and(|line| line.id() == slot)
    });
    rig.rest();
    rig.run(&log.record_slot_command);
    rig.wait_voice();
    rig.take_and_commit();
    rig.wait_shown("programmation");
    rig.rest();
    let filled = rig.entries().into_iter().find(|line| line.id() == slot).unwrap();
    assert!(filled.is_filled_voice_slot());
    assert!(log.selected_entry.get().is_some_and(|line| Rc::ptr_eq(&line, &filled)));
    assert!(log.status.get().starts_with("Voix enregistrée"));
}

#[test]
fn ctrl_enter_chains_the_voices_with_a_position_skip_and_stop() {
    let rig = Rig::new();
    rig.tomorrow();
    rig.key("Ctrl+Return");
    rig.wait_voice();
    let screen = &rig.voice;
    let badge = || screen.screen().base.badge.get();
    assert!(screen.has_chain());
    assert_eq!(screen.chain_text(), "Suite : 1 / 20 · 20 voix restantes");
    assert_eq!(badge(), "20", "le rail ecrit le compte restant");

    let first = rig.track();
    rig.take_and_commit();
    let is_next =
        |last: &Rc<VoiceTrackViewModel>| screen.track.get().is_some_and(|track| !Rc::ptr_eq(&track, last)) && !screen.is_opening.get();
    wait_until("la voix suivante", || is_next(&first));
    rig.post.tick(1);
    assert_eq!(
        rig.shown(),
        "voicetrack",
        "apres la validation, la voix suivante s'ouvre directement"
    );
    assert_eq!(screen.chain_text(), "Suite : 2 / 20 · 19 voix restantes");
    assert_eq!(badge(), "19");
    assert!(rig.track().is_idle(), "la voix suivante attend sa prise");

    let second = rig.track();
    rig.run(&screen.skip_in_chain_command);
    wait_until("la voix suivante", || is_next(&second));
    assert!(screen.chain_text().starts_with("Suite : 3 / 20"), "{}", screen.chain_text());

    rig.run(&screen.stop_chain_command);
    rig.wait_shown("programmation");
    assert!(!screen.has_chain() && !screen.has_slot());
    const SUMMARY: &str = "Suite arrêtée : 1 voix enregistrée, 1 passée.";
    assert!(rig.has_toast(SUMMARY));
    rig.rest();
    assert!(rig.prog.voice_page.totals_text().starts_with("19 à enregistrer · 29 enregistrées"));
    assert_eq!(rig.prog.voice_page.status.get(), SUMMARY);
}

/// La suite ne perd pas une prise sans question : la refuser garde la prise et la suite.
#[test]
fn skipping_with_a_take_asks_first() {
    let rig = Rig::new();
    rig.tomorrow();
    rig.key("Ctrl+Return");
    rig.wait_voice();
    rig.key("M");
    rig.becomes(VoiceTrackState::Recording);
    let track = rig.track();
    assert!(rig.voice.skip_in_chain_command.execute(&Value::Null));
    rig.post.answer(false);
    wait_until("la fin de l'action", || !rig.voice.skip_in_chain_command.is_running());
    assert!(track.is_recording());
    assert_eq!(rig.voice.chain_text(), "Suite : 1 / 20 · 20 voix restantes");

    // Un abandon simple arrete la suite.
    rig.key("Escape");
    rig.post.answer(true);
    rig.wait_shown("programmation");
    assert!(!rig.voice.has_chain());
    assert!(rig.has_toast("Suite arrêtée : 0 voix enregistrées."));
}

#[test]
fn voice_track_before_a_planned_line_opens_the_voice_track_screen_and_lands_in_the_hour() {
    let rig = Rig::new();
    rig.planned_hour();
    let log = &rig.prog.log;
    let is_plain = |line: &&Rc<LogEntryViewModel>| line.type_ == ItemType::Music && !line.is_in_screen() && !line.has_overlay();
    let line = rig.entries().iter().filter(is_plain).nth(2).unwrap().clone();
    rig.select(&line);
    let count = rig.entries().len();
    assert!(can(&log.voice_track_before_command), "une heure planifiee accepte un voice track");
    rig.run(&log.voice_track_before_command);
    rig.wait_voice();
    let vt = rig.track();
    assert!(
        vt.has_next() && !vt.has_previous(),
        "avant la ligne : la voix part avant elle, sur elle seule"
    );
    assert_eq!(rig.voice.screen().return_text(), "Retour à Programmation");

    rig.take_and_commit();
    rig.wait_shown("programmation");
    rig.rest();
    let entries = rig.entries();
    assert_eq!(entries.len(), count + 1);
    let placed = log.selected_entry.get().unwrap();
    assert_eq!(placed.type_, ItemType::Voicetrack, "la ligne deposee est choisie");
    let at = |id: i64| entries.iter().position(|entry| entry.id() == id).unwrap();
    assert_eq!(at(line.id()), at(placed.id()) + 1, "la voix est juste avant la ligne");
    assert!(log.status.get().starts_with("Voice track posé avant"), "{}", log.status.get());
}

#[test]
fn voice_track_over_opens_the_voice_over_mode_on_the_host_line() {
    let rig = Rig::new();
    rig.planned_hour();
    let host = rig.entries().into_iter().find(|line| line.has_overlay()).unwrap();
    rig.select(&host);
    rig.run(&rig.prog.log.voice_track_over_command);
    rig.wait_voice();
    let vo = rig.over();
    assert_eq!(vo.host_title.get(), host.title());
    assert!(vo.can_remove(), "la voix deja posee peut etre retiree");

    // La retirer rend l'heure au LOG.
    assert!(vo.remove_voice_command.execute(&Value::Null));
    rig.post.answer(true);
    rig.wait_shown("programmation");
    rig.rest();
    assert!(rig.entries().iter().all(|line| line.id() != host.id() || !line.has_overlay()));
}

// ---- gestes et vie de l'ecran

/// Conventions d'Apple le temps d'un test (reglage propre au fil).
struct Mac;

impl Mac {
    fn new() -> Self {
        shortcut_catalog::set_platform(ShortcutPlatform::MacOS);
        Self
    }
}

impl Drop for Mac {
    fn drop(&mut self) {
        shortcut_catalog::set_platform(ShortcutPlatform::Windows);
    }
}

#[test]
fn the_voice_track_tab_and_the_chain_write_macos_gestures() {
    let _mac = Mac::new();
    let rig = Rig::new();
    rig.tomorrow();
    let tab = rig.prog.tabs.iter().find(|tab| tab.tab == ProgrammingTab::VoiceTracks).unwrap();
    assert_eq!(tab.gesture, "⌥7");
    rig.run(&rig.prog.voice_page.record_next_command);
    rig.wait_voice();
    assert!(rig.voice.has_chain());
    let track = rig.track();
    let written = || format!("{} {} {}", track.hint_text(), track.state_hint(), track.adjust_hint.get());
    let mut texts = vec![written()];
    rig.key("M");
    rig.becomes(VoiceTrackState::Recording);
    texts.push(written());
    rig.key("F12");
    rig.becomes(VoiceTrackState::Done);
    texts.push(written());
    let keys = rig.voice.keys_of_mode();
    texts.extend(keys.iter().map(|key| shortcut_catalog::display(key.gesture)));
    let bad: Vec<_> = texts
        .iter()
        .filter(|text| ["Ctrl", "Alt+", "Maj+"].iter().any(|part| text.contains(part)))
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
    assert!(texts[2].contains("⌘S"), "{}", texts[2]);
}

#[test]
fn closed_takes_go_away_with_their_view_models() {
    let rig = Rig::new();
    rig.first_queued();
    rig.key("Ctrl+T");
    rig.wait_voice();
    let track = Rc::downgrade(&rig.track());
    rig.key("Escape");
    rig.wait_shown("antenne");
    rig.first_queued();
    rig.run(&rig.post.main().open_voice_over_command);
    rig.wait_voice();
    let over = Rc::downgrade(&rig.over());
    rig.key("Escape");
    rig.wait_shown("antenne");
    settle();
    assert!(track.upgrade().is_none(), "la voix entre deux lignes reste");
    assert!(over.upgrade().is_none(), "la voix posee reste");
}
