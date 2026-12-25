//! Mise a jour du poste (ADR-0037) sur un mecanisme bouchonne : verification au lancement, telechargement avec progression, redemarrage propose seulement sur
//! l'ecran de connexion, attente de la sortie quand une antenne est ouverte ou apres « Plus tard », hors installateur et flux en panne silencieux.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use radio_client_core::Progress;
use radio_client_presentation::{
    services::{
        AppUpdateService, UpdateAction, UpdateCandidate, UpdateChannel, UpdateSituation, UpdateStage,
        update_policy::{CHECK_INTERVAL, decide, is_check_due, status_line},
    },
    view_models::{ConnectOptions, ConnectViewModel},
};
use radio_contracts::DateTime;
use radio_ui::{model::Command, value::Value};
use tokio::sync::Notify;

use super::harness::{Scratch, wait, wait_until};

const FEED: &str = "http://serveur:8080/updates/";

pub struct FakeChannel {
    pub installed: bool,
    pub next: Mutex<Option<UpdateCandidate>>,
    pub check_error: Mutex<Option<String>>,
    pub feeds: Mutex<Vec<String>>,
    pub downloads: Mutex<u32>,
    pub applied: Mutex<Vec<(String, bool)>>,
    /// Retient le telechargement a 43 % jusqu'au signal.
    pub hold: Option<Arc<Notify>>,
}

impl FakeChannel {
    pub fn offering(next: Option<UpdateCandidate>) -> Self {
        Self {
            installed: true,
            next: Mutex::new(next),
            check_error: Mutex::default(),
            feeds: Mutex::default(),
            downloads: Mutex::default(),
            applied: Mutex::default(),
            hold: None,
        }
    }

    fn feeds(&self) -> Vec<String> {
        self.feeds.lock().unwrap().clone()
    }

    fn applied(&self) -> Vec<(String, bool)> {
        self.applied.lock().unwrap().clone()
    }

    fn downloads(&self) -> u32 {
        *self.downloads.lock().unwrap()
    }
}

#[async_trait]
impl UpdateChannel for FakeChannel {
    fn is_installed(&self) -> bool {
        self.installed
    }

    fn current_version(&self) -> String {
        "0.2.0".to_owned()
    }

    async fn check(&self, feed_url: &str) -> Result<Option<UpdateCandidate>, String> {
        self.feeds.lock().unwrap().push(feed_url.to_owned());
        match self.check_error.lock().unwrap().clone() {
            Some(error) => Err(error),
            None => Ok(self.next.lock().unwrap().clone()),
        }
    }

    async fn download(&self, _candidate: &UpdateCandidate, progress: Progress<i32>) -> Result<(), String> {
        *self.downloads.lock().unwrap() += 1;
        progress(43);
        if let Some(hold) = &self.hold {
            hold.notified().await;
        }
        progress(100);
        Ok(())
    }

    fn apply_after_exit(&self, candidate: &UpdateCandidate, restart: bool) -> Result<(), String> {
        self.applied.lock().unwrap().push((candidate.version.clone(), restart));
        Ok(())
    }
}

pub fn candidate(version: &str) -> UpdateCandidate {
    UpdateCandidate {
        version: version.to_owned(),
        release_notes: Some(format!("# Version {version}\n- Decks refaits\n- Voice tracking guide")),
        token: None,
    }
}

struct Bench {
    service: Rc<AppUpdateService>,
    channel: Arc<FakeChannel>,
    log: Rc<RefCell<Vec<String>>>,
    exits: Rc<Cell<u32>>,
}

fn create(channel: FakeChannel, feed: Option<&'static str>) -> Bench {
    let channel = Arc::new(channel);
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let lines = log.clone();
    let service = AppUpdateService::with_clock(
        channel.clone(),
        Rc::new(move || feed.map(str::to_owned)),
        Some(Rc::new(move |line: &str| lines.borrow_mut().push(line.to_owned()))),
        Rc::new(|| DateTime::utc(2026, 9, 24, 12, 5, 0)),
        None,
    );
    let exits: Rc<Cell<u32>> = Rc::default();
    let asked = exits.clone();
    service.exit_requested.subscribe(move |()| asked.set(asked.get() + 1)).forever();
    Bench {
        service,
        channel,
        log,
        exits,
    }
}

fn offered() -> Bench {
    create(FakeChannel::offering(Some(candidate("0.2.1"))), Some(FEED))
}

/// Une version deja telechargee, prete a s'installer.
pub fn ready_service() -> Rc<AppUpdateService> {
    let bench = offered();
    wait(bench.service.check_now(None));
    bench.service
}

fn run(command: &Command) {
    command.execute(&Value::Null);
}

fn applied(version: &str, restart: bool) -> Vec<(String, bool)> {
    vec![(version.to_owned(), restart)]
}

#[test]
fn startup_check_downloads_with_progress_and_offers_restart_on_the_connect_screen() {
    let hold = Arc::new(Notify::new());
    let mut channel = FakeChannel::offering(Some(candidate("0.2.1")));
    channel.hold = Some(hold.clone());
    let Bench { service, channel, log, .. } = create(channel, Some(FEED));

    let check = service.check_now(None);
    wait_until("la progression", || service.progress.get() == 43);
    hold.notify_one();
    wait(check);

    assert_eq!(channel.feeds(), [FEED]);
    assert_eq!(channel.downloads(), 1);
    assert_eq!(service.progress.get(), 100);
    assert_eq!(service.stage.get(), UpdateStage::Downloaded);
    assert!(service.is_visible());
    assert!(service.can_restart(), "aucune antenne ouverte, pas remise a plus tard");
    assert_eq!(service.decision(), UpdateAction::OfferRestart);
    assert_eq!(service.status_line(), "Mise à jour 0.2.0 → 0.2.1 téléchargée.");
    assert!(service.has_release_notes());
    assert_eq!(service.release_notes_preview().as_deref(), Some("Nouveautés : Version 0.2.1"));
    assert!(service.last_check.get().is_some());
    let settings = service.settings_line();
    // Heure du poste : celle des tests est en temps universel.
    assert!(settings.contains("Dernière vérification : 24/09 "), "{settings}");
    assert!(settings.contains("0.2.1 téléchargée"), "{settings}");
    assert!(log.borrow().iter().any(|line| line.contains("0.2.0 → 0.2.1")));
    assert!(
        channel.applied().is_empty(),
        "rien n'est applique tant que l'operateur n'a pas choisi ou que le poste ne sort pas"
    );
}

#[test]
fn antenna_open_defers_to_exit_and_never_offers_a_restart() {
    let Bench { service, channel, .. } = offered();
    service.set_antenna_open(true);

    wait(service.check_now(None));

    assert!(service.is_downloaded(), "le telechargement est silencieux pendant l'antenne");
    assert!(!service.can_restart());
    assert_eq!(service.decision(), UpdateAction::ApplyAtExit);
    assert!(service.status_line().contains("prochain lancement"));
    assert!(channel.applied().is_empty());

    service.on_exit();
    assert_eq!(channel.applied(), applied("0.2.1", false));
    service.on_exit();
    assert_eq!(channel.applied().len(), 1, "programmee une seule fois");
}

#[test]
fn postponed_update_is_kept_and_applied_at_exit_without_restart() {
    let Bench { service, channel, .. } = offered();
    wait(service.check_now(None));
    assert!(service.can_restart());

    run(&service.postpone_command);

    assert!(service.postponed.get());
    assert!(!service.can_restart());
    assert!(service.is_downloaded());
    assert!(service.status_line().contains("prochain lancement"));
    service.on_exit();
    assert_eq!(channel.applied(), applied("0.2.1", false));
}

#[test]
fn restart_now_schedules_the_update_with_a_restart_and_asks_the_application_to_exit() {
    let bench = offered();
    wait(bench.service.check_now(None));

    run(&bench.service.restart_now_command);

    assert_eq!(bench.exits.get(), 1);
    assert_eq!(bench.channel.applied(), applied("0.2.1", true));
    bench.service.on_exit();
    assert_eq!(bench.channel.applied().len(), 1, "pas de seconde programmation a la sortie");
}

#[test]
fn restart_is_refused_while_an_antenna_is_open() {
    let bench = offered();
    wait(bench.service.check_now(None));
    bench.service.set_antenna_open(true);

    run(&bench.service.restart_now_command);

    assert_eq!(bench.exits.get(), 0);
    assert!(bench.channel.applied().is_empty());
}

#[test]
fn not_installed_never_checks_and_says_so_in_settings_only() {
    let mut channel = FakeChannel::offering(Some(candidate("0.2.1")));
    channel.installed = false;
    let Bench { service, channel, .. } = create(channel, Some(FEED));

    wait(service.check_now(None));

    assert!(channel.feeds().is_empty());
    assert_eq!(service.decision(), UpdateAction::ReportNotInstalled);
    assert!(service.settings_line().contains("hors installateur"));
    assert!(!service.can_check());
    assert!(!service.is_visible());
    service.on_exit();
    assert!(channel.applied().is_empty());
}

#[test]
fn no_feed_address_is_reported_in_settings_only() {
    let Bench { service, channel, .. } = create(FakeChannel::offering(Some(candidate("0.2.1"))), None);

    wait(service.check_now(None));

    assert!(channel.feeds().is_empty());
    assert_eq!(service.decision(), UpdateAction::ReportNoFeed);
    assert!(service.settings_line().contains("Aucune adresse"));
    assert!(!service.is_visible());
}

#[test]
fn feed_error_is_logged_and_shown_in_settings_but_never_on_the_connect_screen() {
    let Bench { service, channel, log, .. } = offered();
    *channel.check_error.lock().unwrap() = Some("connexion refusée".to_owned());

    wait(service.check_now(None));

    assert_eq!(service.stage.get(), UpdateStage::Failed);
    assert_eq!(service.decision(), UpdateAction::LogError);
    assert!(!service.is_visible(), "l'ecran de connexion ne montre jamais une panne du flux");
    assert!(!service.can_restart());
    let settings = service.settings_line();
    assert!(settings.contains("échec") && settings.contains("connexion refusée"), "{settings}");
    let failures = log
        .borrow()
        .iter()
        .filter(|line| line.contains("échec") && line.contains("connexion refusée"))
        .count();
    assert_eq!(failures, 1);
    assert!(service.can_check(), "on peut reessayer a la main");

    *channel.check_error.lock().unwrap() = None;
    *channel.next.lock().unwrap() = None;
    wait(service.check_now(None));
    assert_eq!(service.stage.get(), UpdateStage::UpToDate);
    assert_eq!(service.last_error.get(), None);
    assert!(service.settings_line().contains("poste à jour (0.2.0)"));
}

#[test]
fn manual_check_uses_the_address_typed_in_settings_and_a_recheck_does_not_download_twice() {
    const OTHER: &str = "http://autre-serveur/flux/";
    let Bench { service, channel, .. } = offered();

    wait(service.check_now(Some(OTHER)));
    assert_eq!(channel.feeds(), [OTHER]);
    assert_eq!(channel.downloads(), 1);

    wait(service.check_now(None));
    assert_eq!(channel.feeds(), [OTHER, FEED]);
    assert_eq!(channel.downloads(), 1, "meme version deja telechargee");
    assert_eq!(service.stage.get(), UpdateStage::Downloaded);

    *channel.next.lock().unwrap() = Some(candidate("0.2.2"));
    run(&service.postpone_command);
    wait(service.check_now(None));
    assert_eq!(channel.downloads(), 2, "une version plus recente est retelechargee");
    assert_eq!(service.available_version.get().as_deref(), Some("0.2.2"));
    assert!(!service.postponed.get(), "le report ne vaut que pour la version reportee");
    service.on_exit();
    assert_eq!(channel.applied(), applied("0.2.2", false));
}

#[test]
fn server_that_refuses_the_poste_makes_the_update_mandatory_and_the_poste_restarts_by_itself() {
    let bench = offered();
    wait(bench.service.require_update(Some("https://serveur:8443/updates/")));

    assert_eq!(bench.channel.feeds(), ["https://serveur:8443/updates/"]);
    assert_eq!(bench.channel.applied(), applied("0.2.1", true));
    assert_eq!(
        bench.exits.get(),
        1,
        "le poste ne peut plus servir tel quel : pas de bouton a attendre"
    );
}

#[test]
fn mandatory_update_never_restarts_an_open_antenna_and_waits_for_the_exit() {
    let bench = offered();
    bench.service.set_antenna_open(true);

    wait(bench.service.require_update(Some("https://serveur:8443/updates/")));

    assert_eq!(bench.exits.get(), 0);
    assert!(bench.channel.applied().is_empty());
    assert_eq!(bench.service.decision(), UpdateAction::ApplyAtExit);
    bench.service.on_exit();
    assert_eq!(bench.channel.applied(), applied("0.2.1", false));
}

#[test]
fn mandatory_update_with_nothing_newer_on_the_server_does_not_restart() {
    let bench = create(FakeChannel::offering(None), Some(FEED));
    wait(bench.service.require_update(Some("https://serveur:8443/updates/")));

    assert_eq!(bench.exits.get(), 0);
    assert!(bench.channel.applied().is_empty());
    assert_eq!(bench.service.stage.get(), UpdateStage::UpToDate);
}

#[test]
fn mandatory_update_overrides_an_earlier_later() {
    let bench = offered();
    wait(bench.service.check_now(None));
    run(&bench.service.postpone_command);
    assert_eq!(bench.service.decision(), UpdateAction::ApplyAtExit);

    wait(bench.service.require_update(Some(FEED)));

    assert_eq!(bench.channel.downloads(), 1, "deja telechargee : rien a refaire");
    assert_eq!(bench.exits.get(), 1);
}

// ---- carte de l'ecran de connexion

#[test]
fn connect_screen_shows_the_download_then_offers_the_restart_and_can_be_put_off() {
    let scratch = Scratch::new();
    let hold = Arc::new(Notify::new());
    let mut channel = FakeChannel::offering(Some(candidate("0.2.1")));
    channel.hold = Some(hold.clone());
    let Bench { service, .. } = create(channel, Some(FEED));
    let connect = ConnectViewModel::new(&scratch.config(), ConnectOptions::default());
    connect.updates.set(Some(service.clone()));
    assert!(!service.is_visible(), "rien a dire tant qu'aucune version n'est proposee");

    let check = service.check_now(None);
    wait_until("le telechargement a 43 %", || service.progress.get() == 43);
    assert!(service.is_visible() && service.is_downloading());
    assert!(!service.can_restart(), "rien a appliquer pendant le telechargement");
    let line = service.status_line();
    assert!(line.contains("0.2.0 → 0.2.1") && line.contains("43 %"), "{line}");

    hold.notify_one();
    wait(check);
    assert!(!service.is_downloading() && service.can_restart());

    run(&service.postpone_command);
    assert!(!service.can_restart(), "« Plus tard » : elle attend la sortie du poste");
    assert!(service.status_line().contains("appliquée au prochain lancement"));
}

#[test]
fn connect_screen_stays_silent_when_up_to_date_or_outside_the_installer() {
    let up_to_date = create(FakeChannel::offering(None), Some(FEED));
    wait(up_to_date.service.check_now(None));
    assert!(!up_to_date.service.is_visible());
}

// ---- regles

fn situation(stage: UpdateStage) -> UpdateSituation {
    UpdateSituation {
        is_installed: true,
        has_feed: true,
        stage,
        antenna_open: false,
        postponed: false,
    }
}

const STAGES: [UpdateStage; 7] = [
    UpdateStage::Idle,
    UpdateStage::Checking,
    UpdateStage::UpToDate,
    UpdateStage::Available,
    UpdateStage::Downloading,
    UpdateStage::Downloaded,
    UpdateStage::Failed,
];

#[test]
fn nothing_to_do_when_up_to_date_idle_or_checking() {
    for stage in [
        UpdateStage::UpToDate,
        UpdateStage::Idle,
        UpdateStage::Checking,
        UpdateStage::Downloading,
    ] {
        assert_eq!(decide(&situation(stage)), UpdateAction::None);
    }
}

#[test]
fn update_found_is_downloaded_right_away_whether_or_not_an_antenna_is_open() {
    for antenna_open in [false, true] {
        let found = UpdateSituation {
            antenna_open,
            ..situation(UpdateStage::Available)
        };
        assert_eq!(decide(&found), UpdateAction::Download);
    }
}

#[test]
fn downloaded_on_the_connect_screen_offers_to_restart() {
    assert_eq!(decide(&situation(UpdateStage::Downloaded)), UpdateAction::OfferRestart);
}

#[test]
fn downloaded_while_an_antenna_is_open_waits_for_exit_and_never_restarts() {
    for postponed in [false, true] {
        let open = UpdateSituation {
            antenna_open: true,
            postponed,
            ..situation(UpdateStage::Downloaded)
        };
        assert_eq!(decide(&open), UpdateAction::ApplyAtExit);
    }
}

#[test]
fn postponed_update_waits_for_exit_even_on_the_connect_screen() {
    let postponed = UpdateSituation {
        postponed: true,
        ..situation(UpdateStage::Downloaded)
    };
    assert_eq!(decide(&postponed), UpdateAction::ApplyAtExit);
}

#[test]
fn not_installed_only_reports_whatever_the_stage() {
    for stage in STAGES {
        let portable = UpdateSituation {
            is_installed: false,
            ..situation(stage)
        };
        assert_eq!(decide(&portable), UpdateAction::ReportNotInstalled, "{stage:?}");
    }
}

#[test]
fn no_feed_only_reports() {
    for stage in [UpdateStage::Idle, UpdateStage::Downloaded] {
        let without = UpdateSituation {
            has_feed: false,
            ..situation(stage)
        };
        assert_eq!(decide(&without), UpdateAction::ReportNoFeed);
    }
}

#[test]
fn feed_error_is_only_logged() {
    for antenna_open in [false, true] {
        let failed = UpdateSituation {
            antenna_open,
            ..situation(UpdateStage::Failed)
        };
        assert_eq!(decide(&failed), UpdateAction::LogError);
    }
}

#[test]
fn periodic_check_is_due_when_never_checked_or_after_six_hours() {
    let now = DateTime::utc(2026, 9, 24, 12, 0, 0);
    let before = |minutes: i64| Some(now.add_ms(-minutes * 60_000));
    assert_eq!(CHECK_INTERVAL, chrono::TimeDelta::hours(6));
    assert!(is_check_due(None, now));
    assert!(!is_check_due(before(5 * 60 + 59), now));
    assert!(is_check_due(before(6 * 60), now));
}

#[test]
fn status_line_reads_like_the_specification() {
    let line = |stage, progress| status_line(stage, "0.2.1", Some("0.2.2"), progress, None);
    assert_eq!(
        line(UpdateStage::Downloading, 43),
        "Mise à jour 0.2.1 → 0.2.2 disponible : téléchargement… 43 %"
    );
    assert_eq!(
        line(UpdateStage::Available, 0),
        "Mise à jour 0.2.1 → 0.2.2 disponible : téléchargement…"
    );
    assert_eq!(line(UpdateStage::Downloaded, 100), "Mise à jour 0.2.1 → 0.2.2 téléchargée.");
    assert_eq!(status_line(UpdateStage::UpToDate, "0.2.1", None, 0, None), "Poste à jour (0.2.1).");
    let failed = status_line(UpdateStage::Failed, "0.2.1", None, 0, Some("flux introuvable"));
    assert!(failed.contains("impossible") && failed.contains("flux introuvable"), "{failed}");
    assert_eq!(status_line(UpdateStage::Idle, "0.2.1", None, 0, None), "");
}
