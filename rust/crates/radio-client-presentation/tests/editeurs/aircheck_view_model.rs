//! `AircheckViewModelTests.cs`.

use std::{
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use chrono::{NaiveDate, TimeDelta};
use radio_client_core::{Error, Progress, Result, aircheck_store::AircheckStore};
use radio_client_presentation::{
    abstractions::{FolderLauncher, flush_disk},
    services::{AircheckSettings, ConfirmSeverity, ManualUiClock, StubDialogService},
    view_models::{AircheckBitrateChoice, AircheckDownloadState, AircheckHourViewModel, AircheckOptions, AircheckViewModel},
};
use radio_contracts::{AircheckDayDto, AircheckHourDto, AircheckSettingsDto, DateTime, DateTimeKind, aircheck_conventions as conventions};
use tokio::sync::oneshot;

use crate::{
    harness::{RecordingFolders, Scratch, seconds, settle, wait, wait_until},
    support::{can, finish, run, run_with},
};

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 9, 24).unwrap()
}

fn days_ago(days: i64) -> NaiveDate {
    today() - TimeDelta::days(days)
}

fn now_utc() -> DateTime {
    DateTime::utc(2026, 9, 24, 12, 0, 0)
}

struct PendingDownload {
    date: NaiveDate,
    hour: i32,
    target: PathBuf,
    progress: Option<Progress<f64>>,
    end: Option<oneshot::Sender<Result<()>>>,
}

#[derive(Default)]
struct Served {
    days: Vec<AircheckDayDto>,
    settings: AircheckSettingsDto,
    downloads: Vec<PendingDownload>,
    saved: Vec<(i32, Option<i32>)>,
    list_calls: usize,
    list_error: Option<fn() -> Error>,
    save_error: Option<&'static str>,
}

/// Magasin pilote par le test.
struct FakeStore(Mutex<Served>);

impl FakeStore {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Served {
            settings: AircheckSettingsDto {
                retention_days: 30,
                root_directory: "/var/lib/radio-server/logger/RADIO1".to_owned(),
                used_bytes: 3_000_000_000,
                free_bytes: 400 << 30,
                files_kept: 100,
                ..AircheckSettingsDto::default()
            },
            ..Served::default()
        })))
    }

    fn seeded() -> Arc<Self> {
        let store = Self::new();
        store.with(|served| {
            served
                .days
                .push(day(days_ago(1), (0..24).map(|h| hour(days_ago(1), h, 28_800_000)).collect()));
            let hours = vec![
                hour(today(), 7, 400_000),
                hour(today(), 8, 28_800_000),
                hour(today(), 9, 2_000_000),
                recording(hour(today(), 10, 12_400_000)),
            ];
            served.days.push(day(today(), hours));
            let hours = vec![hour(days_ago(3), 5, 28_800_000), hour(days_ago(3), 6, 28_800_000)];
            served.days.push(day(days_ago(3), hours));
        });
        store
    }

    fn with<T>(&self, change: impl FnOnce(&mut Served) -> T) -> T {
        change(&mut self.0.lock().unwrap())
    }

    fn list_calls(&self) -> usize {
        self.with(|served| served.list_calls)
    }

    fn started(&self) -> usize {
        self.with(|served| served.downloads.len())
    }

    fn end(&self, index: usize, outcome: Result<()>) {
        let end = self.with(|served| served.downloads[index].end.take()).unwrap();
        let _ = end.send(outcome);
    }
}

#[async_trait]
impl AircheckStore for FakeStore {
    async fn list(&self, from: NaiveDate, to: NaiveDate) -> Result<Vec<AircheckDayDto>> {
        self.with(|served| {
            served.list_calls += 1;
            if let Some(error) = served.list_error {
                return Err(error());
            }
            let days = served.days.iter().filter(|day| (from..=to).contains(&day.local_date));
            Ok(days.cloned().collect())
        })
    }

    async fn download(&self, date: NaiveDate, hour: i32, target: &Path, progress: Option<&Progress<f64>>) -> Result<()> {
        let (end, ended) = oneshot::channel();
        self.with(|served| {
            served.downloads.push(PendingDownload {
                date,
                hour,
                target: target.to_owned(),
                progress: progress.cloned(),
                end: Some(end),
            });
        });
        ended.await.unwrap()
    }

    async fn settings(&self) -> Result<AircheckSettingsDto> {
        Ok(self.with(|served| served.settings.clone()))
    }

    async fn save_settings(&self, retention_days: i32, bitrate_kbps: Option<i32>) -> Result<AircheckSettingsDto> {
        self.with(|served| {
            if let Some(error) = served.save_error {
                return Err(Error::InvalidOperation(error.to_owned()));
            }
            served.saved.push((retention_days, bitrate_kbps));
            served.settings.retention_days = retention_days;
            served.settings.bitrate_kbps = bitrate_kbps.unwrap_or(served.settings.bitrate_kbps);
            Ok(served.settings.clone())
        })
    }
}

fn hour(day: NaiveDate, hour: i32, size: i64) -> AircheckHourDto {
    AircheckHourDto {
        hour,
        size_bytes: size,
        started_utc: Some(DateTime::new(day.and_hms_opt(hour as u32, 0, 0).unwrap(), DateTimeKind::Utc)),
        is_complete: size >= 1024 * 1024,
        is_recording: false,
        file_name: conventions::file_name("RADIO1", day, hour, conventions::DEFAULT_EXTENSION),
    }
}

fn recording(hour: AircheckHourDto) -> AircheckHourDto {
    AircheckHourDto {
        is_recording: true,
        is_complete: false,
        ..hour
    }
}

fn day(local_date: NaiveDate, hours: Vec<AircheckHourDto>) -> AircheckDayDto {
    AircheckDayDto { local_date, hours }
}

struct Bench {
    vm: Rc<AircheckViewModel>,
    store: Arc<FakeStore>,
    dialogs: Rc<StubDialogService>,
    clock: Rc<ManualUiClock>,
    folders: Rc<RecordingFolders>,
    scratch: Scratch,
}

impl Bench {
    fn new() -> Self {
        Self::with(true, FakeStore::seeded(), Scratch::new())
    }

    fn with(can_edit: bool, store: Arc<FakeStore>, scratch: Scratch) -> Self {
        let (dialogs, folders, clock) = (
            Rc::<StubDialogService>::default(),
            Rc::<RecordingFolders>::default(),
            ManualUiClock::new(),
        );
        let options = AircheckOptions {
            store: store.clone(),
            dialogs: dialogs.clone(),
            station_code: "RADIO1".to_owned(),
            can_edit_retention: can_edit,
            preferences: scratch.dir().join("airchecks.json"),
            folders: Some(folders.clone() as Rc<dyn FolderLauncher>),
            utc_now: Rc::new(now_utc),
        };
        Self {
            vm: AircheckViewModel::new(options, &*clock),
            store,
            dialogs,
            clock,
            folders,
            scratch,
        }
    }

    fn loaded() -> Self {
        let bench = Self::new();
        bench.load();
        bench
    }

    fn load(&self) {
        let vm = self.vm.clone();
        wait(async move { vm.load().await });
    }

    fn refresh(&self) {
        let vm = self.vm.clone();
        wait(async move { vm.refresh().await });
    }

    fn path(&self, name: &str) -> String {
        self.scratch.dir().join(name).to_string_lossy().into_owned()
    }

    fn hour(&self, hour: usize) -> Rc<AircheckHourViewModel> {
        self.vm.hours().unwrap()[hour].clone()
    }

    fn choose(&self, kbps: i32) {
        let choice: Rc<AircheckBitrateChoice> = self.vm.bitrate_choices().into_iter().find(|c| c.kbps == kbps).unwrap();
        self.vm.selected_bitrate.set(choice);
    }

    fn close(&self) -> bool {
        let vm = self.vm.clone();
        wait(async move { vm.confirm_close().await })
    }

    fn states(&self) -> Vec<AircheckDownloadState> {
        self.vm.downloads.to_vec().iter().map(|item| item.state.get()).collect()
    }
}

// ---- journees et heures

#[test]
fn load_builds_days_newest_first_with_24_cells_flags_status_and_retention_line() {
    let bench = Bench::loaded();
    let vm = &bench.vm;
    let days = vm.days.to_vec();

    assert_eq!(vm.error_text.get(), "");
    assert!(!vm.is_empty.get());
    assert_eq!(days.iter().map(|d| d.date).collect::<Vec<_>>(), [today(), days_ago(1), days_ago(3)]);
    assert_eq!(vm.selected_day.get().unwrap().date, today());
    assert_eq!(vm.selected_day_title(), "Jeudi 24 septembre 2026");
    let hours = vm.hours().unwrap();
    assert_eq!(hours.len(), 24);
    assert_eq!(days[0].label, "jeu. 24/09/2026");
    assert_eq!(days[0].count_text.get(), "aujourd'hui · 4 heures · 41,6 Mo");
    assert!(days[1].count_text.get().starts_with("hier · 24 heures · "));
    assert_eq!(days[2].count_text.get(), "2 heures · 54,9 Mo");

    assert!(hours[6].is_missing() && !hours[6].can_download());
    assert_eq!((hours[6].size_text().as_str(), hours[6].state_text()), ("—", "absente"));
    assert!(hours[7].is_incomplete() && hours[7].can_download());
    assert_eq!(hours[7].state_text(), "INCOMPLÈTE");
    assert!(hours[7].hint().contains("incomplète"));
    assert_eq!((hours[8].size_text().as_str(), hours[8].state_text()), ("27,5 Mo", ""));
    assert_eq!(
        (hours[8].file_name().as_str(), &*hours[8].label),
        ("RADIO1_2026-09-24_08h.mp3", "08h")
    );
    assert!(hours[10].is_recording.get() && !hours[10].can_download());
    assert_eq!(hours[10].state_text(), "EN COURS");
    assert!(hours[10].hint().contains("prochaine heure ronde"));
    assert!(hours[10].automation_name().contains("en cours"));
    // Regle T10 : les heures futures sont « à venir », jamais « absente ».
    for hour in &hours[11..] {
        assert!(hour.is_upcoming.get() && !hour.is_missing() && !hour.can_download());
        assert_eq!((hour.state_text(), hour.size_text().as_str()), ("à venir", ""));
    }
    assert!(hours[11].hint().contains("à venir : pas encore enregistrée"));
    assert!(hours[11].automation_name().ends_with("à venir"));
    let is_absent = |hour: &Rc<AircheckHourViewModel>| !hour.is_upcoming.get() && hour.is_missing() && hour.state_text() == "absente";
    assert!(hours[..7].iter().all(is_absent));
    assert_eq!(days[0].summary.get(), "4 heures enregistrées · 41,6 Mo · 7 absentes · 13 à venir");
    assert!(days[1].hours.to_vec().iter().all(|h| !h.is_upcoming.get()));

    assert!(vm.is_recording.get());
    assert_eq!(vm.status_text.get(), "EN COURS : 24/09 10h, 11,8 Mo");
    assert!(days[0].has_recording.get() && !days[1].has_recording.get());
    assert_eq!(vm.retention_line(), "Rétention : 30 jours · 128 kb/s · 100 fichiers · 2,8 Go");
    assert_eq!(
        vm.usage_line(),
        "100 fichiers · 2,8 Go utilisés · 400,0 Go libres · /var/lib/radio-server/logger/RADIO1"
    );
    assert_eq!(vm.retention_input.get(), "30");
}

/// Passage a l'heure d'hiver : le second 02h a sa case des que le serveur l'annonce, sans perdre les coches.
#[test]
fn the_repeated_hour_of_autumn_gets_its_own_cell() {
    let date = NaiveDate::from_ymd_opt(2026, 9, 24).unwrap(); // le poste ne calcule rien : le serveur fait foi
    let store = FakeStore::new();
    store.with(|served| {
        served
            .days
            .push(day(date, vec![hour(date, 1, 28_800_000), hour(date, 2, 28_800_000)]))
    });
    let bench = Bench::with(true, store.clone(), Scratch::new());
    bench.load();
    assert_eq!(bench.vm.hours().unwrap().len(), 24);
    bench.hour(2).is_selected.set(true);

    let repeated = AircheckHourDto {
        hour: conventions::REPEATED_HOUR,
        file_name: conventions::repeated_file_name("RADIO1", date, 2, conventions::DEFAULT_EXTENSION),
        ..recording(hour(date, 2, 12_400_000))
    };
    store.with(|served| served.days[0].hours.push(repeated.clone()));
    bench.refresh();
    bench.refresh();
    let hours = bench.vm.hours().unwrap();
    let labels: Vec<_> = hours[1..5].iter().map(|h| h.label.as_str()).collect();
    assert_eq!((hours.len(), &labels[..]), (25, &["01h", "02h", "02h bis", "03h"][..]));
    assert_eq!(bench.vm.status_text.get(), "EN COURS : 24/09 02h bis, 11,8 Mo");
    assert!(hours[4].is_upcoming.get() && hours[2].is_selected.get());
    assert!(hours[3].hint().starts_with("Pige du 24/09/2026 de 02h à 03h (heure répétée"));

    store.with(|served| {
        served.days[0].hours[2] = AircheckHourDto {
            is_recording: false,
            is_complete: true,
            ..repeated
        }
    });
    bench.refresh();
    bench.hour(3).is_selected.set(true);
    assert_eq!(bench.vm.selected_count.get(), 2);
    assert_eq!(bench.hour(3).file_name(), "RADIO1_2026-09-24_02h-bis.mp3");
}

#[test]
fn stopped_logger_empty_server_and_unreachable_server_are_written_not_thrown() {
    let store = FakeStore::new();
    store.with(|served| served.days.push(day(days_ago(1), vec![hour(days_ago(1), 3, 28_800_000)])));
    let bench = Bench::with(true, store.clone(), Scratch::new());
    let vm = &bench.vm;
    bench.load();
    assert!(!vm.is_recording.get());
    assert_eq!(vm.status_text.get(), "ARRÊTÉ");

    store.with(|served| served.days.clear());
    bench.refresh();
    assert!(vm.days.is_empty() && vm.is_empty.get());
    assert!(vm.selected_day.get().is_none() && vm.hours().is_none());
    assert_eq!(vm.selected_day_title(), "Aucune journée");
    assert!(!can(&vm.download_day_command));

    store.with(|served| served.list_error = Some(|| Error::Http("connexion refusée".to_owned())));
    bench.refresh();
    assert_eq!(vm.error_text.get(), "Piges indisponibles : connexion refusée");
    assert!(vm.is_unreachable.get());
    store.with(|served| served.list_error = None);
    bench.refresh();
    assert_eq!(vm.error_text.get(), "");
}

#[test]
fn refresh_merges_in_place_keeps_selection_and_selected_day_and_drops_vanished_days() {
    let bench = Bench::loaded();
    let (vm, store) = (&bench.vm, &bench.store);
    let yesterday = vm.days.get(1).unwrap();
    vm.selected_day.set(yesterday.clone());
    yesterday.hours.get(5).unwrap().is_selected.set(true);
    vm.days.get(0).unwrap().hours.get(8).unwrap().is_selected.set(true);
    assert_eq!(vm.selected_count.get(), 2);

    // L'heure ronde passe : 10h se termine, 11h commence ; la journee d'il y a trois jours est purgee.
    store.with(|served| {
        served.days.retain(|d| d.local_date == days_ago(1));
        let sizes = [(7, 400_000), (8, 28_800_000), (9, 28_800_000), (10, 28_700_000)];
        let mut hours: Vec<_> = sizes.map(|(h, size)| hour(today(), h, size)).into();
        hours.push(recording(hour(today(), 11, 900_000)));
        served.days.push(day(today(), hours));
    });
    bench.refresh();

    let days = vm.days.to_vec();
    assert_eq!(days.iter().map(|d| d.date).collect::<Vec<_>>(), [today(), days_ago(1)]);
    assert!(Rc::ptr_eq(&vm.selected_day.get().unwrap(), &yesterday));
    assert!(yesterday.hours.get(5).unwrap().is_selected.get() && days[0].hours.get(8).unwrap().is_selected.get());
    assert!(!days[0].hours.get(10).unwrap().is_recording.get() && days[0].hours.get(10).unwrap().can_download());
    assert!(days[0].hours.get(11).unwrap().is_recording.get());
    assert_eq!(vm.status_text.get(), "EN COURS : 24/09 11h, 879 Ko");
    assert_eq!(vm.selected_count.get(), 2);

    // Une heure cochee qui disparait sort de la selection.
    store.with(|served| served.days.retain(|d| d.local_date == today()));
    bench.refresh();
    assert_eq!(vm.selected_count.get(), 1);
    assert_eq!(vm.selected_day.get().unwrap().date, today());
}

#[test]
fn periodic_refresh_every_60_seconds_and_on_activation_with_a_throttle() {
    let bench = Bench::loaded();
    let (vm, store) = (&bench.vm, &bench.store);
    assert_eq!(store.list_calls(), 1);
    bench.clock.advance(seconds(30));
    settle();
    assert_eq!(store.list_calls(), 1);
    bench.clock.advance(seconds(30));
    wait_until("une relecture", || store.list_calls() == 2 && !vm.is_loading.get());
    bench.clock.advance(seconds(59));
    settle();
    assert_eq!(store.list_calls(), 2);

    vm.on_activated();
    settle();
    assert_eq!(store.list_calls(), 2, "la derniere lecture date de moins de 5 s");
    vm.dispose();
    bench.clock.advance(seconds(120));
    settle();
    assert_eq!(store.list_calls(), 2, "plus d'abonnement a l'horloge apres la fermeture");
}

// ---- selection

#[test]
fn selection_counts_only_downloadable_hours_across_days_and_labels_the_button() {
    let bench = Bench::loaded();
    let vm = &bench.vm;
    assert_eq!(vm.selected_count.get(), 0);
    assert_eq!(vm.download_label(), "Télécharger");
    assert!(!can(&vm.download_selected_command) && !can(&vm.clear_selection_command) && can(&vm.select_all_command));

    run(&vm.select_all_command);
    assert_eq!(vm.selected_count.get(), 3);
    assert!(!bench.hour(10).is_selected.get());
    assert_eq!(vm.download_label(), "Télécharger (3)");
    assert!(vm.selection_text().starts_with("3 heures cochées · "));
    assert!(can(&vm.download_selected_command));

    vm.selected_day.set(vm.days.get(1));
    bench.hour(0).is_selected.set(true);
    assert_eq!(vm.selected_count.get(), 4);
    let selected: Vec<_> = vm.selected_hours().iter().map(|h| (h.day().unwrap().date, h.hour)).collect();
    assert_eq!(selected, [(days_ago(1), 0), (today(), 7), (today(), 8), (today(), 9)]);

    run(&vm.clear_selection_command);
    assert_eq!(vm.selected_count.get(), 0);
    assert!(vm.days.to_vec().iter().flat_map(|d| d.hours.to_vec()).all(|h| !h.is_selected.get()));
}

// ---- telechargements

#[test]
fn single_hour_asks_for_a_file_with_the_conventional_name_downloads_with_progress_and_remembers_the_folder() {
    let bench = Bench::loaded();
    let (vm, store) = (&bench.vm, &bench.store);
    let (folder, target) = (bench.path("sorties"), bench.path("sorties/RADIO1_2026-09-24_08h.mp3"));
    bench.dialogs.file_to_save.replace(Some(target.clone()));
    bench.hour(8).is_selected.set(true);

    finish(&vm.download_selected_command);
    assert_eq!(*bench.dialogs.asked.borrow(), ["save:RADIO1_2026-09-24_08h.mp3"]);
    assert_eq!(vm.last_folder.get().as_ref(), Some(&folder));
    flush_disk();
    let saved = wait(AircheckSettings::load(bench.scratch.dir().join("airchecks.json")));
    assert_eq!(saved.last_folder.as_ref(), Some(&folder));
    assert!(can(&vm.open_folder_command) && vm.has_downloads());
    let items = vm.downloads.to_vec();
    let [item] = &items[..] else { panic!("{items:?}") };
    assert_eq!(item.state.get(), AircheckDownloadState::Downloading);
    assert_eq!(item.state_text(), "0 %");
    assert_eq!(
        (&*item.file_name, &*item.label, &*item.size_text),
        ("RADIO1_2026-09-24_08h.mp3", "24/09 08h", "27,5 Mo")
    );
    assert!(item.can_cancel());
    assert_eq!(vm.downloads_summary(), "1 en cours");
    assert!(vm.has_active_downloads());

    wait_until("le transfert", || store.started() == 1);
    store.with(|served| {
        let pending = &served.downloads[0];
        assert_eq!((pending.date, pending.hour, &*pending.target), (today(), 8, Path::new(&target)));
        pending.progress.as_ref().unwrap()(0.43);
    });
    wait_until("la progression", || item.progress.get() == 0.43);
    assert_eq!(item.state_text(), "43 %");
    store.end(0, Ok(()));
    wait_until("la fin du telechargement", || item.is_finished());
    assert_eq!(item.state.get(), AircheckDownloadState::Done);
    assert_eq!((item.state_text().as_str(), item.progress.get()), ("TERMINÉ", 1.0));
    assert!(!bench.hour(8).is_selected.get());
    assert_eq!(vm.last_info.get(), format!("RADIO1_2026-09-24_08h.mp3 enregistré dans {folder}"));
    assert_eq!(vm.downloads_summary(), "1 terminé");
    assert!(!vm.has_active_downloads());
    assert!(bench.close(), "rien en cours : pas de question");
    assert_eq!(bench.dialogs.asked.borrow().len(), 1);
}

#[test]
fn cancelled_file_dialog_does_nothing_and_says_so() {
    let bench = Bench::loaded();
    let vm = &bench.vm;
    bench.hour(8).is_selected.set(true);
    finish(&vm.download_selected_command);
    assert!(vm.downloads.is_empty());
    assert_eq!(bench.store.started(), 0);
    assert_eq!(vm.last_info.get(), "Téléchargement annulé");
    assert!(bench.hour(8).is_selected.get());
}

#[test]
fn several_hours_go_to_a_folder_two_at_a_time_in_order_with_cancel_error_and_already_there() {
    use AircheckDownloadState::{AlreadyThere, Cancelled, Downloading, Pending};

    let scratch = Scratch::new();
    let old = scratch.dir().join("ancien").to_string_lossy().into_owned();
    AircheckSettings {
        last_folder: Some(old.clone()),
    }
    .save(&scratch.dir().join("airchecks.json"));
    flush_disk();
    let bench = Bench::with(true, FakeStore::seeded(), scratch);
    let (vm, store) = (&bench.vm, &bench.store);
    bench.load();
    let folder = bench.path("piges");
    std::fs::create_dir_all(&folder).unwrap();
    // 09h existe deja sur le poste avec la bonne taille.
    std::fs::write(bench.path("piges/RADIO1_2026-09-24_09h.mp3"), vec![0; 2_000_000]).unwrap();
    let nine = bench.hour(9);
    bench.dialogs.folder_to_pick.replace(Some(folder.clone()));
    run(&vm.select_all_command);
    vm.selected_day.set(vm.days.get(1));
    bench.hour(2).is_selected.set(true);

    finish(&vm.download_selected_command);
    assert_eq!(*bench.dialogs.asked.borrow(), [format!("folder:{old}")]);
    assert_eq!(vm.last_folder.get().as_ref(), Some(&folder));
    assert_eq!(vm.last_info.get(), format!("4 piges en file vers {folder}"));
    let items = vm.downloads.to_vec();
    let names: Vec<_> = items.iter().map(|item| &*item.file_name).collect();
    let expected = ["2026-09-23_02h", "2026-09-24_07h", "2026-09-24_08h", "2026-09-24_09h"].map(|name| format!("RADIO1_{name}.mp3"));
    assert_eq!(names, expected);
    assert!(items.iter().all(|item| item.target_path.starts_with(&folder)));
    wait_until("les deux premiers transferts", || store.started() == 2);
    assert_eq!(bench.states(), [Downloading, Downloading, Pending, Pending]);
    assert_eq!(items[2].state_text(), "EN ATTENTE");
    assert_eq!(vm.downloads_summary(), "2 en cours · 2 en attente");
    assert!(can(&vm.cancel_all_downloads_command) && !can(&vm.clear_finished_downloads_command));

    // Une ligne en attente sort de la course sans toucher au magasin.
    run_with(&vm.cancel_download_command, items[2].clone());
    assert_eq!(items[2].state.get(), Cancelled);
    assert_eq!(items[2].state_text(), "ANNULÉ");
    settle();
    assert_eq!(store.started(), 2);

    // Le premier echoue : la suivante part (09h : deja la, sans passer par le magasin).
    let first = store.with(|served| served.downloads.iter().position(|d| d.hour == 2)).unwrap();
    store.end(first, Err(Error::InvalidOperation("serveur injoignable".to_owned())));
    wait_until("l'erreur", || items[0].is_finished());
    assert_eq!(items[0].state.get(), AircheckDownloadState::Error);
    assert_eq!(
        (items[0].state_text().as_str(), items[0].message.get().as_str()),
        ("ERREUR", "serveur injoignable")
    );
    wait_until("09h", || items[3].is_finished());
    assert_eq!(items[3].state.get(), AlreadyThere);
    assert_eq!(items[3].state_text(), "DÉJÀ LÀ");
    assert!(items[3].message.get().contains("même taille"));
    assert_eq!(store.started(), 2);
    assert!(!nine.is_selected.get());

    // Un transfert en cours s'annule ; le fichier partiel reste pour une reprise.
    run_with(&vm.cancel_download_command, items[1].clone());
    wait_until("l'annulation", || items[1].is_finished());
    assert_eq!(items[1].state.get(), Cancelled);
    assert!(items[1].message.get().contains("reprend"));
    assert_eq!(vm.downloads_summary(), "1 déjà là · 1 erreur · 2 annulés");
    assert!(!vm.has_active_downloads());

    assert!(run(&vm.clear_finished_downloads_command));
    assert!(vm.downloads.is_empty() && !vm.has_downloads());
}

#[test]
fn download_day_takes_every_available_hour_of_the_shown_day_and_closing_asks_while_transfers_run() {
    let bench = Bench::loaded();
    let vm = &bench.vm;
    assert!(can(&vm.download_day_command));
    let folder = bench.path("journee");
    bench.dialogs.folder_to_pick.replace(Some(folder.clone()));
    finish(&vm.download_day_command);
    let items = vm.downloads.to_vec();
    assert_eq!(items.iter().map(|d| d.hour).collect::<Vec<_>>(), [7, 8, 9]);
    assert!(items.iter().all(|d| d.date == today()));
    assert_eq!(vm.last_info.get(), format!("3 piges en file vers {folder}"));

    // Relancer la journee ne double pas les lignes encore en course.
    finish(&vm.download_day_command);
    assert_eq!(vm.downloads.len(), 3);
    wait_until("deux transferts", || bench.store.started() == 2);

    bench.dialogs.answer.set(false);
    assert!(!bench.close());
    {
        // La fenetre des piges n'existe plus : c'est le poste qui se ferme, avec sa question.
        let asked = bench.dialogs.confirmations.borrow();
        let [question] = &asked[..] else { panic!("{asked:?}") };
        assert_eq!(question.question, "Fermer le poste et annuler les téléchargements de piges ?");
        assert_eq!((&*question.verb, question.severity), ("Fermer et annuler", ConfirmSeverity::Normal));
        assert_eq!(question.safe_choice, "Continuer les téléchargements");
    }
    assert!(items.iter().all(|d| !d.is_finished()));
    bench.dialogs.answer.set(true);
    assert!(bench.close());
    wait_until("tout est annule", || items.iter().all(|d| d.is_finished()));
    assert_eq!(bench.states(), [AircheckDownloadState::Cancelled; 3]);
    assert_eq!(bench.store.started(), 2);

    run(&vm.open_folder_command);
    assert_eq!(*bench.folders.0.borrow(), [folder]);
}

// ---- retention

#[test]
fn retention_is_validated_saved_by_programmers_and_refusals_are_written_next_to_the_field() {
    let bench = Bench::loaded();
    let (vm, store) = (&bench.vm, &bench.store);
    let error = || vm.retention_error.get();
    assert!(vm.can_edit_retention() && vm.retention_hint().contains("De 1 à 365 jours"));
    assert!(!can(&vm.save_retention_command));

    vm.retention_input.set("0");
    assert_eq!(error(), "Entre 1 et 365 jours");
    assert!(!can(&vm.save_retention_command));
    vm.retention_input.set("366");
    assert!(!error().is_empty());
    vm.retention_input.set("abc");
    assert!(!error().is_empty());
    vm.retention_input.set("");
    assert_eq!(error(), "");
    assert!(!can(&vm.save_retention_command));

    vm.retention_input.set(" 45 ");
    assert_eq!((error().as_str(), vm.retention_value()), ("", Some(45)));
    finish(&vm.save_retention_command);
    assert_eq!(store.with(|served| served.saved.clone()), [(45, Some(128))]);
    assert_eq!(vm.settings.get().unwrap().retention_days, 45);
    assert_eq!(vm.retention_input.get(), "45");
    assert!(vm.retention_line().starts_with("Rétention : 45 jours"));
    assert_eq!(
        vm.last_info.get(),
        "Rétention enregistrée : 45 jours — appliquée sur le serveur à la prochaine heure ronde"
    );
    assert!(!can(&vm.save_retention_command));

    store.with(|served| served.save_error = Some("accès refusé : rôle Programmer requis"));
    vm.retention_input.set("60");
    finish(&vm.save_retention_command);
    assert_eq!(error(), "accès refusé : rôle Programmer requis");
    assert_eq!(vm.settings.get().unwrap().retention_days, 45);
    assert!(!vm.is_saving_retention.get());
}

#[test]
fn hosts_see_the_retention_and_the_quality_read_only_with_the_reason() {
    let bench = Bench::with(false, FakeStore::seeded(), Scratch::new());
    let vm = &bench.vm;
    bench.load();
    assert!(!vm.can_edit_retention());
    let reason = "Lecture seule : changer la rétention et la qualité demande le droit « Régler les piges ».";
    assert_eq!([vm.retention_hint(), vm.quality_hint(), vm.save_hint()], [reason; 3]);
    vm.retention_input.set("12");
    assert_eq!(vm.retention_error.get(), "");
    assert!(!can(&vm.save_retention_command));
    bench.choose(320);
    assert_eq!(vm.bitrate_estimate(), "320 kb/s ≈ 144 Mo par heure · 41 Go pour 12 jours");
    assert!(!run(&vm.save_retention_command));
    assert!(bench.store.with(|served| served.saved.is_empty()));
}

// ---- qualite

#[test]
fn quality_choices_carry_labels_and_the_estimate_follows_the_choice_and_the_retention() {
    let bench = Bench::new();
    let vm = &bench.vm;
    let choices = vm.bitrate_choices();
    assert_eq!(
        choices.iter().map(|c| c.kbps).collect::<Vec<_>>(),
        [64, 96, 128, 160, 192, 256, 320]
    );
    let labels = "64 kb/s (voix)|96 kb/s|128 kb/s (recommandé)|160 kb/s|192 kb/s (haute qualité)|256 kb/s|320 kb/s (maximum)";
    assert_eq!(choices.iter().map(|c| &*c.label).collect::<Vec<_>>().join("|"), labels);
    let sizes: Vec<_> = choices.iter().map(|c| &*c.hour_text).collect();
    assert_eq!(sizes, [29, 43, 58, 72, 86, 115, 144].map(|mb| format!("≈ {mb} Mo par heure")));
    assert!(vm.selected_bitrate.get().is_none());
    assert_eq!(vm.bitrate_estimate(), "");

    bench.load();
    assert_eq!(vm.bitrate_value(), Some(128));
    assert_eq!(vm.bitrate_estimate(), "128 kb/s ≈ 58 Mo par heure · 41 Go pour 30 jours");
    assert_eq!(
        vm.quality_hint(),
        "Qualité appliquée à partir de la prochaine heure ronde ; les piges déjà enregistrées gardent leur qualité."
    );

    bench.choose(192);
    assert_eq!(vm.bitrate_estimate(), "192 kb/s ≈ 86 Mo par heure · 62 Go pour 30 jours");
    vm.retention_input.set("45");
    assert_eq!(vm.bitrate_estimate(), "192 kb/s ≈ 86 Mo par heure · 93 Go pour 45 jours");
    vm.retention_input.set("abc");
    assert_eq!(vm.bitrate_estimate(), "192 kb/s ≈ 86 Mo par heure · 62 Go pour 30 jours");
    vm.retention_input.set("1");
    bench.choose(64);
    assert_eq!(vm.bitrate_estimate(), "64 kb/s ≈ 29 Mo par heure · 1 Go pour 1 jour");
    bench.choose(320);
    vm.retention_input.set("30");
    assert_eq!(vm.bitrate_estimate(), "320 kb/s ≈ 144 Mo par heure · 104 Go pour 30 jours");
    let estimate = AircheckViewModel::estimate_text;
    assert_eq!(estimate(96, 30), "96 kb/s ≈ 43 Mo par heure · 31 Go pour 30 jours");
    assert_eq!(estimate(256, 30), "256 kb/s ≈ 115 Mo par heure · 83 Go pour 30 jours");
    assert_eq!(estimate(160, 30), "160 kb/s ≈ 72 Mo par heure · 52 Go pour 30 jours");
}

#[test]
fn quality_alone_makes_the_settings_dirty_and_is_saved_with_the_retention_in_one_call() {
    let bench = Bench::loaded();
    let (vm, store) = (&bench.vm, &bench.store);
    let saved = || store.with(|served| served.saved.clone());
    assert!(!can(&vm.save_retention_command));

    bench.choose(192);
    assert!(can(&vm.save_retention_command));
    bench.choose(128);
    assert!(!can(&vm.save_retention_command));
    bench.choose(192);
    finish(&vm.save_retention_command);
    assert_eq!(saved(), [(30, Some(192))]);
    assert_eq!(vm.settings.get().unwrap().bitrate_kbps, 192);
    assert_eq!(vm.bitrate_value(), Some(192));
    assert_eq!(vm.retention_line(), "Rétention : 30 jours · 192 kb/s · 100 fichiers · 2,8 Go");
    assert_eq!(
        vm.last_info.get(),
        "Qualité enregistrée : 192 kb/s — appliquée sur le serveur à partir de la prochaine heure ronde ; les piges déjà enregistrées gardent leur qualité"
    );
    assert!(!can(&vm.save_retention_command));

    // Les deux a la fois.
    vm.retention_input.set("45");
    bench.choose(320);
    finish(&vm.save_retention_command);
    assert_eq!(saved(), [(30, Some(192)), (45, Some(320))]);
    assert_eq!(
        vm.last_info.get(),
        "Rétention 45 jours et qualité 320 kb/s enregistrées — appliquées sur le serveur à la prochaine heure ronde ; les piges déjà enregistrées gardent leur qualité"
    );
    assert_eq!(vm.bitrate_estimate(), "320 kb/s ≈ 144 Mo par heure · 156 Go pour 45 jours");

    // Retention invalide : la qualite ne part pas seule.
    vm.retention_input.set("0");
    bench.choose(64);
    assert!(!can(&vm.save_retention_command));
    vm.retention_input.set("45");
    assert!(can(&vm.save_retention_command));

    let refusal = "qualité invalide : 64, 96, 128, 160, 192, 256, 320 kb/s";
    store.with(|served| served.save_error = Some(refusal));
    finish(&vm.save_retention_command);
    assert_eq!(vm.retention_error.get(), refusal);
    assert_eq!(vm.settings.get().unwrap().bitrate_kbps, 320);
    assert_eq!(vm.bitrate_value(), Some(64));
    assert!(!vm.is_saving_retention.get());
    store.with(|served| served.save_error = None);
    // La relecture periodique ne touche pas au choix en cours tant que le serveur n'a pas change.
    bench.refresh();
    assert_eq!((vm.bitrate_value(), vm.retention_input.get().as_str()), (Some(64), "45"));
    // Un changement fait ailleurs remet la liste et le champ sur les valeurs du serveur.
    store.with(|served| (served.settings.retention_days, served.settings.bitrate_kbps) = (60, 96));
    bench.refresh();
    assert_eq!((vm.bitrate_value(), vm.retention_input.get().as_str()), (Some(96), "60"));
    assert_eq!(vm.retention_error.get(), "");
    assert_eq!(vm.retention_line(), "Rétention : 60 jours · 96 kb/s · 100 fichiers · 2,8 Go");
    assert!(!can(&vm.save_retention_command));
}

#[test]
fn settings_file_round_trips_the_last_folder_and_survives_corruption() {
    let scratch = Scratch::new();
    let path = scratch.dir().join("prefs.json");
    let read = |name: &str| wait(AircheckSettings::load(scratch.dir().join(name))).last_folder;
    AircheckSettings {
        last_folder: Some(r"D:\Piges".to_owned()),
    }
    .save(&path);
    flush_disk();
    assert_eq!(read("prefs.json").as_deref(), Some(r"D:\Piges"));
    std::fs::write(&path, "{ pas du json").unwrap();
    assert_eq!(read("prefs.json"), None);
    assert_eq!(read("absent.json"), None);
}
