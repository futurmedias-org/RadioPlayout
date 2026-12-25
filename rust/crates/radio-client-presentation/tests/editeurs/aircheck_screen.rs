//! `AircheckScreenTests.cs`, sans la fenetre.

use std::{
    path::Path,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use chrono::NaiveDate;
use radio_client_core::{ApiError, Error, Progress, Result, aircheck_store::AircheckStore, demo_aircheck_store::DemoAircheckStore};
use radio_client_presentation::{
    airchecks::{AircheckListenSource, AircheckScreenOptions, AircheckScreenViewModel, DemoAircheckListenSource, aircheck_media},
    shell::ScreenModules,
    shortcuts::{ShortcutScope, shortcut_catalog},
    view_models::AircheckHourViewModel,
};
use radio_contracts::{AccountAccess, AircheckDayDto, AircheckSettingsDto, ApiErrorDto, DateTime, PermissionRuleDto, perm};
use tokio::sync::watch;

use crate::{
    harness::{DemoPost, PostOptions, wait, wait_until},
    support::{can, post, press, screens},
};

fn open(post: &DemoPost) -> Rc<AircheckScreenViewModel> {
    post.shell.navigate("piges");
    let piges: Rc<AircheckScreenViewModel> = post.shell.screen("piges").unwrap();
    wait_until("les piges", || {
        piges.airchecks.has_loaded.get() && !piges.airchecks.is_loading.get()
    });
    piges
}

/// Une heure complete d'hier.
fn yesterday(piges: &AircheckScreenViewModel, hour: usize) -> Rc<AircheckHourViewModel> {
    piges.airchecks.days.get(1).unwrap().hours.get(hour).unwrap()
}

fn listen(piges: &Rc<AircheckScreenViewModel>, hour: &Rc<AircheckHourViewModel>) {
    let (piges, hour) = (piges.clone(), hour.clone());
    wait(async move { piges.listen(&hour).await });
}

#[test]
fn days_and_hours_are_listed_with_their_states_written_at_both_sizes() {
    let post = post();
    let piges = open(&post);
    let airchecks = &piges.airchecks;
    assert!(piges.show_content() && !piges.show_empty() && !piges.show_offline());
    assert_eq!(airchecks.days.len(), 6);
    let hours = airchecks.hours().unwrap();
    assert_eq!(hours.len(), 24);
    assert!(hours.iter().any(|hour| hour.state_text() == "EN COURS"));
    assert!(
        airchecks
            .days
            .get(0)
            .unwrap()
            .hours
            .get(0)
            .unwrap()
            .file_name()
            .starts_with("DEMO_")
    );
    assert!(piges.station_line().starts_with("Radio Démo"));
    assert!(airchecks.retention_line().starts_with("Rétention : 30 jours"));
    assert!(!piges.can_open_server_admin());
    assert!(piges.server_admin_hint().contains("administration du serveur"));
}

#[test]
fn listening_moves_with_the_arrow_keys_and_an_excerpt_is_exported_through_the_system_picker() {
    let post = post();
    let piges = open(&post);
    let hour = yesterday(&piges, 10);
    piges.airchecks.selected_day.set(hour.day());
    listen(&piges, &hour);
    assert_eq!(piges.listen_hour.get().as_ref(), Some(&hour));
    assert!(hour.is_listening.get());
    let file = piges.listen_file.get().unwrap();
    assert!(file.is_simulated && file.path.starts_with(&post.data_dir));
    assert_eq!(piges.duration_ms(), 3_600_000);
    assert!(piges.is_playing.get());
    assert!(piges.listen_title().contains("10h → 11h"));

    // Espace : pause ; ← → 30 s, Maj ×10, Ctrl ÷10, Origine = debut de l'heure.
    press(&post, "Space");
    assert!(!piges.is_playing.get());
    piges.seek_to(10.0 * 60_000.0);
    let moved = |gesture: &str| {
        press(&post, gesture);
        piges.position_ms.get()
    };
    assert_eq!(moved("Right"), 10 * 60_000 + 30_000);
    assert_eq!(moved("Shift+Right"), 15 * 60_000 + 30_000);
    assert_eq!(moved("Ctrl+Left"), 15 * 60_000 + 27_000);
    assert_eq!(moved("Left"), 14 * 60_000 + 57_000);
    assert_eq!(piges.clock_text(), "10:14:57");
    assert_eq!(moved("Home"), 0);

    // Extrait : I et O a la position d'ecoute, puis export.
    piges.seek_to(12.0 * 60_000.0 + 30_000.0);
    press(&post, "I");
    piges.seek_to(15.0 * 60_000.0);
    press(&post, "O");
    assert_eq!(piges.excerpt_text(), "Extrait : 12:30 → 15:00 · 2:30 (10:12:30 → 10:15:00)");
    assert_eq!(piges.excerpt_end_value(), 15.0 * 60_000.0);
    let target = post.data_dir.join("exports").join("extrait-1280.wav");
    post.files.file_to_save.replace(Some(target.clone()));
    press(&post, "Ctrl+Shift+E");
    wait_until("l'extrait", || {
        piges.player_status.get().starts_with("Extrait enregistré : extrait-")
    });
    let name = format!("DEMO_{}_10h_12m30-15m00.wav", hour.date);
    assert_eq!(post.files.suggested_name.borrow().as_ref(), Some(&name));
    assert!((149_900..=150_100).contains(&aircheck_media::duration_ms(&target)));
    let folder = target.parent().unwrap().to_string_lossy().into_owned();
    assert_eq!(piges.airchecks.last_folder.get(), Some(folder));
    press(&post, "Space");
    assert!(piges.is_playing.get());

    // Quitter l'ecran arrete l'ecoute ; la position reste.
    post.shell.navigate("antenne");
    assert!(!piges.is_playing.get());
    assert!(piges.position_ms.get() >= 15 * 60_000);
}

#[test]
fn hour_and_day_keys_step_through_the_recordings() {
    let post = post();
    let piges = open(&post);
    let first = yesterday(&piges, 5);
    piges.airchecks.selected_day.set(first.day());
    listen(&piges, &first);
    press(&post, "Alt+Down");
    assert_eq!(piges.listen_hour.get(), Some(yesterday(&piges, 6)));
    assert!(!first.is_listening.get());
    let today = piges.airchecks.days.get(0).unwrap();
    press(&post, "Alt+Right");
    assert_eq!(piges.airchecks.selected_day.get().as_ref(), Some(&today));
    press(&post, "Alt+Left");
    assert_eq!(piges.airchecks.selected_day.get(), piges.airchecks.days.get(1));
    // L'heure en cours ne s'ecoute pas encore : la raison s'ecrit.
    let recording = today.hours.to_vec().into_iter().find(|hour| hour.is_recording.get()).unwrap();
    listen(&piges, &recording);
    assert!(piges.player_status.get().contains("encore à l'antenne"));
    // F1 : volet des touches, tire du catalogue.
    press(&post, "F1");
    assert!(piges.show_keys.get());
    assert_eq!(piges.keys.len(), shortcut_catalog::uses_in(ShortcutScope::AircheckScreen).len());
    press(&post, "Escape");
    assert!(!piges.show_keys.get());
    press(&post, "Escape");
    assert_eq!(post.shell.current_screen().unwrap().base().key, "antenne");
}

#[test]
fn checked_hours_download_through_the_folder_picker_and_the_folder_opens() {
    let post = post();
    let piges = open(&post);
    let airchecks = &piges.airchecks;
    let day = airchecks.days.get(1).unwrap();
    airchecks.selected_day.set(day.clone());
    day.hours.get(8).unwrap().is_selected.set(true);
    day.hours.get(9).unwrap().is_selected.set(true);
    assert!(airchecks.selection_text().starts_with("2 heures cochées"));
    let folder = post.data_dir.join("telechargements");
    std::fs::create_dir_all(&folder).unwrap();
    post.files.folder.replace(Some(folder.clone()));
    press(&post, "Ctrl+Shift+S");
    wait_until("les deux telechargements", || {
        airchecks.downloads.len() == 2 && !airchecks.has_active_downloads()
    });
    assert!(airchecks.downloads.to_vec().iter().all(|item| item.state_text() == "TERMINÉ"));
    assert!(folder.join(day.hours.get(8).unwrap().file_name()).is_file() && folder.join(day.hours.get(9).unwrap().file_name()).is_file());
    assert_eq!(airchecks.downloads_summary(), "2 terminés");
    press(&post, "Ctrl+O");
    assert_eq!(*post.folders.0.borrow(), [folder.to_string_lossy()]);
}

// ---- etats

type Listing = Box<dyn Fn() -> Result<Vec<AircheckDayDto>> + Send + Sync>;

struct StubStore {
    list: Listing,
    /// Vrai : la reponse peut venir.
    open: watch::Receiver<bool>,
}

impl StubStore {
    fn new(list: impl Fn() -> Result<Vec<AircheckDayDto>> + Send + Sync + 'static) -> Self {
        Self {
            list: Box::new(list),
            open: watch::channel(true).1,
        }
    }
}

#[async_trait]
impl AircheckStore for StubStore {
    async fn list(&self, _from: NaiveDate, _to: NaiveDate) -> Result<Vec<AircheckDayDto>> {
        let _ = self.open.clone().wait_for(|open| *open).await;
        (self.list)()
    }

    async fn download(&self, _date: NaiveDate, _hour: i32, _target: &Path, _progress: Option<&Progress<f64>>) -> Result<()> {
        Err(Error::InvalidOperation("non".to_owned()))
    }

    async fn settings(&self) -> Result<AircheckSettingsDto> {
        Ok(AircheckSettingsDto {
            retention_days: 30,
            free_bytes: 1 << 40,
            ..AircheckSettingsDto::default()
        })
    }

    async fn save_settings(&self, _retention_days: i32, _bitrate_kbps: Option<i32>) -> Result<AircheckSettingsDto> {
        self.settings().await
    }
}

/// L'ecran des piges sur ce magasin, sans sortie casque.
fn show(store: StubStore) -> (DemoPost, Rc<AircheckScreenViewModel>) {
    let store: Arc<dyn AircheckStore> = Arc::new(store);
    let screens = ScreenModules::default().with("piges", move |site| {
        let listen: Rc<dyn AircheckListenSource> = Rc::new(DemoAircheckListenSource::new(site.data_dir.join("demo-media")));
        let options = AircheckScreenOptions {
            store: store.clone(),
            listen,
            audition: None,
            utc_now: Rc::new(DateTime::utc_now),
        };
        AircheckScreenViewModel::with(site, options)
    });
    let post = DemoPost::open(PostOptions {
        screens,
        ..PostOptions::default()
    });
    post.shell.navigate("piges");
    let screen = post.shell.screen("piges").unwrap();
    (post, screen)
}

fn read(screen: &AircheckScreenViewModel) {
    wait_until("la reponse du magasin", || !screen.airchecks.is_loading.get());
}

#[test]
fn empty_error_offline_and_loading_states_are_written() {
    let (_post, empty) = show(StubStore::new(|| Ok(Vec::new())));
    read(&empty);
    assert!(empty.show_empty());

    let refusal = || {
        let error = ApiErrorDto {
            error: "piges indisponibles".to_owned(),
            detail: Some("aucun dossier de logger d'antenne n'est configuré sur ce serveur".to_owned()),
            ..ApiErrorDto::default()
        };
        Err(Error::Api(Box::new(ApiError::new(404, Some(error), ""))))
    };
    let (_post, error) = show(StubStore::new(refusal));
    read(&error);
    assert!(error.show_error() && !error.show_offline(), "le serveur a repondu : c'est un refus");
    assert!(error.error_text().contains("aucun dossier de logger"));

    let (_post, offline) = show(StubStore::new(|| {
        Err(Error::Http("Connexion refusée (192.0.2.10:8443)".to_owned()))
    }));
    read(&offline);
    assert!(offline.show_offline() && !offline.show_error());
    assert!(offline.offline_text().starts_with("Serveur injoignable"));

    let (answer, open) = watch::channel(false);
    let (_post, loading) = show(StubStore {
        open,
        ..StubStore::new(|| Ok(Vec::new()))
    });
    wait_until("la demande", || loading.airchecks.is_loading.get());
    assert!(loading.show_loading());
    answer.send(true).unwrap();
    read(&loading);
    assert!(!loading.show_loading() && loading.show_empty());
}

#[test]
fn offline_after_a_first_list_keeps_the_days_under_a_banner() {
    let mut demo = DemoAircheckStore::default();
    demo.step_delay = Duration::ZERO;
    let days = wait(async move {
        let far = |year| NaiveDate::from_ymd_opt(year, 1, 1).unwrap();
        demo.list(far(2000), far(2100)).await.unwrap()
    });
    let fails = Arc::new(Mutex::new(false));
    let failing = fails.clone();
    let (post, screen) = show(StubStore::new(move || {
        if *failing.lock().unwrap() {
            Err(Error::Http("Délai dépassé".to_owned()))
        } else {
            Ok(days.clone())
        }
    }));
    read(&screen);
    assert!(screen.show_content());
    *fails.lock().unwrap() = true;
    press(&post, "F5");
    wait_until("l'echec", || screen.airchecks.has_error());
    assert!(screen.show_offline_banner() && screen.show_content());
    assert!(screen.offline_text().starts_with("Serveur injoignable : liste lue à "));
}

// ---- decoupe des fichiers

#[test]
fn mp3_excerpt_copies_whole_frames_and_skips_the_id3_tag() {
    let scratch = crate::harness::Scratch::new();
    let (source, cut) = (scratch.dir().join("heure.mp3"), scratch.dir().join("extrait.mp3"));
    let frame = radio_client_core::demo_aircheck_store::silent_frame();
    let mut bytes = b"ID3\x04\0\0\0\0\0\x0A".to_vec();
    bytes.extend([0; 10]);
    // 2500 trames de 24 ms = 60 s.
    bytes.extend(frame.repeat(2500));
    std::fs::write(&source, bytes).unwrap();
    assert_eq!(aircheck_media::duration_ms(&source), 60_000);
    let written = aircheck_media::write_excerpt(&source, 12_000, 30_000, &cut).unwrap();
    assert!((17_950..=18_050).contains(&written), "{written}");
    assert_eq!(std::fs::metadata(&cut).unwrap().len(), 750 * frame.len() as u64);
    assert_eq!(aircheck_media::extension_of(&cut), ".mp3");
}

#[test]
fn listening_to_and_downloading_a_recording_are_two_rights() {
    let rule = |code: &str| PermissionRuleDto {
        pattern: code.to_owned(),
        ..PermissionRuleDto::default()
    };
    let rights = [perm::ANTENNE_VOIR, perm::PIGES_VOIR, perm::PIGES_ECOUTER].map(rule);
    let post = DemoPost::open(PostOptions {
        access: Some(AccountAccess::new(true, false, rights.into())),
        screens: screens(),
        ..PostOptions::default()
    });
    let piges = open(&post);
    assert!(piges.may_listen());
    assert!(!piges.airchecks.may_download.get());
    assert!(piges.airchecks.download_refusal().contains("Télécharger une pige"));
    let hour = yesterday(&piges, 10);
    assert!(hour.can_download());
    hour.is_selected.set(true);
    post.tick(1);
    assert_eq!(piges.airchecks.selected_count.get(), 1);
    assert!(!can(&piges.airchecks.download_selected_command));
}
