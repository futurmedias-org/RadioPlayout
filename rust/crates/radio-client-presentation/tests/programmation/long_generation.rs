//! Une generation longue vue du dialogue (port de LongGenerationTests). Les routes et les delais du serveur sont prouves dans `radio-client-core` : ici, le LOG rend
//! directement ce que ces routes rendent.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

use chrono::NaiveDate;
use radio_client_core::{
    ApiError, Error, Result,
    generation_tracking::{GenerationProgress, GenerationRunning, generation_outcome},
};
use radio_client_presentation::view_models::{DayValue, GenerateViewModel, LogListItem};
use radio_contracts::{
    ApiErrorDto, ConflictSeverity, DateTime, GenerationJobDto, GenerationJobState, GenerationListReportDto, GenerationReportDto,
    GenerationRequestDto, GenerationStep, LogListDto, ScheduleConflictDto, ScheduleConflictKind, TimeZone, tracked_generation,
};
use radio_ui::value::Value;

use super::{
    rig::Rig,
    support::{FakeLogStore, GenerationScript, can, plus_hours, run},
};
use crate::harness::{settle, wait_until};

const NIGHT: &str = "Une génération est déjà en cours pour cette station (génération automatique depuis 03:30:02 UTC) : réessayez quand elle sera terminée.";

/// Lundi 09/11 00:00 a Paris.
fn from() -> DateTime {
    DateTime::utc(2026, 11, 8, 23, 0, 0)
}

fn now() -> DateTime {
    plus_hours(from(), 12)
}

fn report(per_list: i32) -> GenerationReportDto {
    let list = |log_list_id, code: &str, name: &str, lines| GenerationListReportDto {
        log_list_id,
        code: code.to_owned(),
        name: name.to_owned(),
        hours_generated: per_list,
        entries: per_list * lines,
        ..GenerationListReportDto::default()
    };
    GenerationReportDto {
        station_id: 1,
        from_utc: from(),
        to_utc: plus_hours(from(), 24),
        hours_generated: per_list * 3,
        entries: per_list * 40,
        conflicts: vec![ScheduleConflictDto {
            kind: ScheduleConflictKind::EmptySource,
            severity: ConflictSeverity::Error,
            hour_start_utc: from(),
            position: Some(3),
            message: "Source vide".to_owned(),
            ..ScheduleConflictDto::default()
        }],
        elapsed_seconds: 4.2,
        lists: Some(vec![
            list(0, "MAIN", "Liste principale", 34),
            list(1, "PUB15", "Écran pub H15", 3),
            list(2, "PUB45", "Écran pub H45", 3),
        ]),
        ..GenerationReportDto::default()
    }
}

fn job(state: GenerationJobState, done: i32, by: &str, list: i32) -> GenerationJobDto {
    let is_running = state == GenerationJobState::Running;
    GenerationJobDto {
        id: "g1".to_owned(),
        station_id: 1,
        state,
        requested_by: by.to_owned(),
        requested_from: Some("10.0.0.5".to_owned()),
        started_utc: plus_hours(now(), -1),
        finished_utc: (!is_running).then(now),
        step: if state == GenerationJobState::Succeeded {
            GenerationStep::Done
        } else {
            GenerationStep::Generating
        },
        hours_total: 72,
        hours_done: done,
        list_name: Some(["Écran pub H15", "Écran pub H45", "Liste principale"][list as usize - 1].to_owned()),
        list_index: list,
        list_count: 3,
        hour_utc: Some(plus_hours(from(), i64::from(done % 24))),
        report: (state == GenerationJobState::Succeeded).then(|| report(24)),
        ..GenerationJobDto::default()
    }
}

fn running(done: i32, list: i32) -> GenerationJobDto {
    job(GenerationJobState::Running, done, "julie", list)
}

fn at_work(job: GenerationJobDto) -> GenerationProgress {
    GenerationProgress { job, reconnecting: false }
}

/// Un serveur 1.27, ou plus ancien quand `tracks` est faux.
fn script(
    tracks: bool,
    run: impl Fn(&GenerationRequestDto, &dyn Fn(GenerationProgress)) -> Result<GenerationReportDto> + Send + Sync + 'static,
) -> GenerationScript {
    GenerationScript {
        tracks,
        run: Some(Box::new(run)),
        ..GenerationScript::default()
    }
}

struct Dialog {
    vm: Rc<GenerateViewModel>,
    store: Arc<FakeLogStore>,
    completed: Rc<Cell<u32>>,
    /// Les textes d'avancement ecrits, et si la barre etait mesuree.
    progress: Rc<RefCell<Vec<(String, bool)>>>,
}

impl Dialog {
    /// Toutes les listes, comme le 09/11.
    fn open(script: GenerationScript) -> Self {
        let store = Arc::new(FakeLogStore {
            generation: Some(script),
            ..FakeLogStore::default()
        });
        let screen = |id, code: &str, name: &str| LogListDto {
            id,
            station_id: 1,
            code: code.to_owned(),
            name: name.to_owned(),
            ..LogListDto::default()
        };
        let lists = [
            LogListDto::main(1),
            screen(1, "PUB15", "Écran pub H15"),
            screen(2, "PUB45", "Écran pub H45"),
        ];
        let lists = lists.map(|list| Rc::new(LogListItem(list))).to_vec();
        let day = NaiveDate::from_ymd_opt(2026, 11, 9).unwrap();
        let paris = TimeZone::Europe__Paris;
        let vm = GenerateViewModel::new(store.clone(), 1, paris, lists, 0, day, Rc::new(now));
        vm.overwrite.set(true);
        let completed = Rc::new(Cell::new(0));
        let count = completed.clone();
        vm.completed.on(&Rc::downgrade(&vm), move |_, ()| count.set(count.get() + 1));
        let progress = Rc::new(RefCell::new(Vec::new()));
        let heard = progress.clone();
        vm.progress_text.changed(&Rc::downgrade(&vm), move |vm, text: &String| {
            if !text.is_empty() {
                heard.borrow_mut().push((text.clone(), !vm.is_progress_indeterminate()));
            }
        });
        run(&vm.preview_command);
        assert!(vm.has_preview.get() && vm.is_all_lists());
        Self {
            vm,
            store,
            completed,
            progress,
        }
    }

    fn status(&self) -> String {
        self.vm.status.get()
    }

    fn texts(&self) -> Vec<String> {
        self.progress.borrow().iter().map(|(text, _)| text.clone()).collect()
    }

    /// Lance, et attend la relecture qui suit.
    #[track_caller]
    fn run(&self) {
        assert!(run(&self.vm.run_command));
        settle();
    }
}

#[test]
fn a_generation_answered_after_the_ordinary_delay_is_never_reported_as_refused() {
    let dialog = Dialog::open(script(false, |_, _| Ok(report(24))));
    dialog.run();
    let vm = &dialog.vm;
    assert!(!dialog.status().contains("refusée"));
    assert!(vm.has_report());
    let text = vm.report_text.get();
    assert!(
        text.starts_with("72 heures générées (Liste principale 24 · Écran pub H15 24 · Écran pub H45 24)"),
        "{text}"
    );
    assert_eq!(
        vm.groups
            .to_vec()
            .iter()
            .filter(|group| group.severity == ConflictSeverity::Error)
            .count(),
        1
    );
}

#[test]
fn an_answer_that_never_comes_is_written_as_maybe_still_running_and_the_hours_are_read_again() {
    let unknown = || Error::GenerationOutcomeUnknown(tracked_generation::UNKNOWN.to_owned());
    let dialog = Dialog::open(script(false, move |_, _| Err(unknown())));
    let vm = &dialog.vm;
    let previews = dialog.store.calls_of("preview").len();
    dialog.run();
    assert_eq!(dialog.status(), tracked_generation::UNKNOWN);
    assert!(vm.is_uncertain.get() && !vm.has_error.get() && !vm.has_report());
    assert_eq!(dialog.completed.get(), 1, "l'editeur relit ses heures");
    wait_until("l'apercu relu", || vm.has_preview.get());
    assert!(dialog.store.calls_of("preview").len() > previews);
    assert_eq!(
        dialog.status(),
        tracked_generation::UNKNOWN,
        "la relecture ne remplace pas le message"
    );
    assert!(can(&vm.run_command), "relancer est possible");
}

#[test]
fn a_conflict_is_a_true_refusal() {
    let busy = || GenerationRunning {
        message: NIGHT.to_owned(),
        running: None,
    };
    for tracks in [false, true] {
        let dialog = Dialog::open(script(tracks, move |_, _| Err(Error::GenerationInProgress(Box::new(busy())))));
        dialog.run();
        assert_eq!(dialog.status(), format!("Génération refusée : {NIGHT}"));
        assert!(dialog.vm.has_error.get() && !dialog.vm.is_uncertain.get());
        assert_eq!(dialog.completed.get(), 0);
    }
    let refused = |_: &GenerationRequestDto, _: &dyn Fn(GenerationProgress)| {
        let error = ApiErrorDto {
            error: "droit manquant".to_owned(),
            ..ApiErrorDto::default()
        };
        Err(Error::from(ApiError::new(403, Some(error), "")))
    };
    let dialog = Dialog::open(script(false, refused));
    dialog.run();
    assert_eq!(dialog.status(), "Génération refusée : droit manquant");
}

#[test]
fn with_a_1_27_server_the_post_follows_the_generation_hour_by_hour_up_to_the_real_report() {
    let dialog = Dialog::open(script(true, |request, tell| {
        assert_eq!(request.all_lists, Some(true));
        for (done, list) in [(0, 1), (12, 1), (36, 2), (60, 3)] {
            tell(at_work(running(done, list)));
        }
        Ok(report(24))
    }));
    let vm = &dialog.vm;
    let fractions = Rc::new(RefCell::new(Vec::new()));
    let seen = fractions.clone();
    vm.job_fraction.changed(&Rc::downgrade(vm), move |vm, _| {
        if vm.is_running.get() {
            seen.borrow_mut().push(vm.progress_fraction());
        }
    });
    dialog.run();

    assert!(
        dialog.progress.borrow().iter().all(|(_, is_measured)| *is_measured),
        "la barre est mesuree"
    );
    let texts = dialog.texts();
    for expected in [
        "Écran pub H15 (1/3) : 12 heures sur 72 · lun. 09/11 12:00",
        "Liste principale (3/3) : 60 heures sur 72 · lun. 09/11 12:00",
    ] {
        assert!(texts.iter().any(|text| text == expected), "{texts:?}");
    }
    let fractions = fractions.borrow();
    assert!(
        fractions.is_sorted() && fractions.iter().any(|f| *f > 0.8 && *f < 1.0),
        "{fractions:?}"
    );
    assert!(dialog.status().starts_with("72 heures générées"));
    let text = vm.report_text.get();
    assert!(
        text.starts_with("72 heures générées (Liste principale 24 · Écran pub H15 24 · Écran pub H45 24)"),
        "{text}"
    );
    assert!(vm.has_report() && !vm.is_running.get() && !vm.is_busy.get());
    assert_eq!(dialog.completed.get(), 1, "l'editeur relit les heures");
}

#[test]
fn a_network_loss_while_following_reconnects_without_stopping_anything_and_a_vanished_generation_is_never_refused() {
    let dialog = Dialog::open(script(true, |_, tell| {
        tell(GenerationProgress {
            job: running(30, 3),
            reconnecting: true,
        });
        Ok(report(24))
    }));
    dialog.run();
    assert!(dialog.texts().iter().any(|text| text.starts_with(tracked_generation::RECONNECTING)));
    assert!(dialog.vm.has_report());

    // Serveur redemarre entre-temps, ou droit de suivre retire : le poste ne sait pas.
    let forbidden = generation_outcome::follow_refused("code requis : redonnez le code à 6 chiffres de votre appli");
    for message in [tracked_generation::LOST.to_owned(), forbidden] {
        let said = message.clone();
        let lost = Dialog::open(script(true, move |_, _| Err(Error::GenerationOutcomeUnknown(said.clone()))));
        lost.run();
        assert_eq!(lost.status(), message);
        assert!(!message.contains("refusée"));
        assert!(lost.vm.is_uncertain.get() && !lost.vm.has_error.get());
    }
}

#[test]
fn a_second_generation_is_refused_by_the_server_and_the_post_follows_the_one_running_instead() {
    let of_mael = |state, done| job(state, done, "mael", 3);
    let busy = GenerationRunning {
        message: "Une génération est déjà en cours pour cette station : lancée par mael (10.0.0.5) à 12:28:03.".to_owned(),
        running: Some(of_mael(GenerationJobState::Running, 30)),
    };
    let mut script = script(true, move |_, _| Err(Error::GenerationInProgress(Box::new(busy.clone()))));
    script.follow = Some(Box::new(move |tell| {
        tell(at_work(of_mael(GenerationJobState::Running, 50)));
        Ok(of_mael(GenerationJobState::Succeeded, 72))
    }));
    let dialog = Dialog::open(script);
    let vm = &dialog.vm;
    dialog.run();
    assert_eq!(dialog.store.calls_of("run").len(), 1, "rien n'est relance");
    let title = "Génération lancée par mael (10.0.0.5) ";
    let texts = dialog.texts();
    assert!(
        texts
            .iter()
            .any(|text| text.starts_with(title) && text.contains("50 heures sur 72")),
        "{texts:?}"
    );
    assert!(!vm.has_report(), "ce n'est pas la generation demandee ici");
    let status = dialog.status();
    assert!(
        status.starts_with("Votre génération n'a pas été lancée (une autre était en cours) : relancez-la si besoin."),
        "{status}"
    );
    assert!(
        status.contains(title) && status.contains("terminée : 72 heures générées"),
        "{status}"
    );
    assert!(!vm.has_error.get());
    wait_until("l'apercu recalcule", || vm.has_preview.get());
    assert!(can(&vm.run_command));
}

#[test]
fn an_hour_window_over_several_days_is_one_generation_on_a_1_27_server() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    let dialog = Dialog::open(script(true, move |request, _| {
        seen.lock().unwrap().push(request.clone());
        Ok(report(12))
    }));
    let vm = &dialog.vm;
    vm.to_date.set(DayValue(vm.from_date.get().0 + chrono::Days::new(2)));
    vm.hour_from.set(6);
    vm.hour_to.set(9);
    run(&vm.preview_command);
    dialog.run();
    let asked = asked.lock().unwrap();
    let [request] = asked.as_slice() else { panic!("{asked:?}") };
    assert_eq!((request.hour_from, request.hour_to), (Some(6), Some(9)));
    assert_eq!((request.from_utc, request.to_utc), (from(), plus_hours(from(), 72)));
    assert!(vm.has_report());
}

#[test]
fn on_a_1_26_server_closing_the_dialog_during_a_day_by_day_generation_launches_no_further_day_and_says_so() {
    let (open, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let dialog = Dialog::open(script(false, move |_, _| {
        let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(30));
        Ok(report(4))
    }));
    let vm = &dialog.vm;
    vm.to_date.set(DayValue(vm.from_date.get().0 + chrono::Days::new(2)));
    vm.hour_from.set(6);
    vm.hour_to.set(9);
    run(&vm.preview_command);
    assert!(vm.run_command.execute(&Value::Null));
    wait_until("le premier jour", || dialog.store.calls_of("run").len() == 1);
    assert_eq!(
        vm.detach(),
        "Génération : jour 1 sur 3 en cours sur le serveur (il va au bout) ; les jours suivants ne seront pas lancés, la fenêtre est fermée. Rouvrez « Régénérer… » pour les relancer."
    );
    open.send(()).unwrap();
    wait_until("la fin du jour", || !vm.is_busy.get());
    assert_eq!(dialog.store.calls_of("run").len(), 1, "aucun jour de plus");
    let text = vm.report_text.get();
    let expected =
        "Génération arrêtée après le jour 1 sur 3 (fenêtre fermée ; les jours suivants n'ont pas été lancés) : 12 heures générées";
    assert!(text.starts_with(expected), "{text}");
}

#[test]
fn a_period_over_62_days_is_not_offered() {
    let dialog = Dialog::open(script(true, |_, _| Ok(report(24))));
    let vm = &dialog.vm;
    let day = |count| DayValue(vm.from_date.get().0 + chrono::Days::new(count));
    vm.to_date.set(day(70));
    assert!(!can(&vm.preview_command) && !can(&vm.run_command));
    assert_eq!(vm.preview_state_text(), tracked_generation::TOO_LONG);
    vm.to_date.set(day(61));
    assert!(can(&vm.preview_command));
}

#[test]
fn a_generation_stopped_on_the_server_says_what_is_written() {
    let error = "génération interrompue par l'arrêt du serveur ; « Écran pub H15 », « Écran pub H45 » ont été écrites, « Liste principale » n'a pas été modifiée.";
    let dialog = Dialog::open(script(true, move |_, _| {
        let mut failed = job(GenerationJobState::Failed, 50, "julie", 3);
        failed.error = Some(error.to_owned());
        Err(Error::GenerationInterrupted(Box::new(failed)))
    }));
    dialog.run();
    assert_eq!(dialog.status(), format!("Génération interrompue sur le serveur : {error}"));
    assert!(dialog.vm.has_error.get());
    assert_eq!(dialog.completed.get(), 1, "une partie est ecrite : l'editeur relit ses heures");
}

#[test]
fn reopening_the_dialog_finds_the_generation_still_running_or_recalls_the_last_one() {
    let mut found = script(true, |_, _| panic!("rouvrir ne relance rien"));
    found.current = Some(running(20, 3));
    found.follow = Some(Box::new(|tell| {
        tell(at_work(running(40, 3)));
        Ok(job(GenerationJobState::Succeeded, 72, "julie", 3))
    }));
    let dialog = Dialog::open(found);
    let vm = dialog.vm.clone();
    crate::harness::wait(vm.clone().open());
    assert!(vm.has_report());
    let text = vm.report_text.get();
    assert!(text.starts_with("Génération lancée par julie (10.0.0.5) "), "{text}");

    let mut last = script(true, |_, _| panic!("rouvrir ne relance rien"));
    last.current = Some(job(GenerationJobState::Succeeded, 72, "julie", 3));
    let dialog = Dialog::open(last);
    let vm = dialog.vm.clone();
    crate::harness::wait(vm.clone().open());
    assert!(vm.has_last_run());
    let text = vm.last_run_text.get();
    assert!(text.starts_with("Dernière génération, lancée par julie (10.0.0.5) "), "{text}");
    assert!(text.contains("terminée à ") && text.contains("72 heures générées"), "{text}");
    assert!(vm.has_preview.get());
    assert_eq!(dialog.status(), "Aperçu calculé : rien n'est encore écrit");
}

#[test]
fn the_dialog_shows_a_measured_bar_can_be_closed_while_the_generation_goes_on_and_the_log_gets_the_report() {
    let rig = Rig::with(Default::default(), |demo| {
        demo.configure(|options| options.generation_hour_delay = Duration::from_millis(15));
    });
    assert!(rig.press("Ctrl+Shift+G"));
    let dialog = rig.prog.generate.get().unwrap();
    wait_until("l'apercu", || dialog.has_preview.get());
    dialog.overwrite.set(true);
    assert!(dialog.run_command.execute(&Value::Null));
    wait_until("l'avancement", || dialog.progress_text.with(|text| text.contains("heures sur")));
    assert!(dialog.is_running.get());
    assert!(dialog.progress_text.get().contains("heures sur 72"));
    assert!(!dialog.is_progress_indeterminate());
    wait_until("une barre entamee", || dialog.progress_fraction() > 0.0);
    assert!(dialog.progress_fraction() < 1.0);

    let shell = rig.post.shell.clone();
    let key = move |gesture: &str| {
        let chord = radio_client_presentation::shortcuts::shortcut_catalog::parse_keys(gesture).unwrap();
        assert!(shell.current_screen().unwrap().handle_key(&chord, false));
        settle();
    };
    key("Escape");
    assert!(!rig.prog.is_generate_open(), "fermer ne bloque pas");
    let status = rig.status();
    assert!(
        status.starts_with("Génération en cours sur le serveur : elle continue."),
        "{status}"
    );
    // Rouvert pendant qu'elle tourne : le meme dialogue.
    key("Ctrl+Shift+G");
    assert!(Rc::ptr_eq(&rig.prog.generate.get().unwrap(), &dialog));
    assert!(dialog.is_running.get());
    key("Escape");
    wait_until("la fin de la generation", || !dialog.is_busy.get());
    rig.rest();
    assert!(dialog.has_report());
    let status = rig.status();
    assert_eq!(status, dialog.report_text.get(), "le LOG est relu et dit le resultat");
    assert!(status.contains(" générées (Liste principale"), "{status}");

    // Rouvert : la derniere generation est rappelee.
    key("Ctrl+Shift+G");
    let dialog = rig.prog.generate.get().unwrap();
    wait_until("le rappel", || dialog.has_last_run());
    assert!(dialog.last_run_text.get().starts_with("Dernière génération, lancée par "));
}
