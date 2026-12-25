//! Porte de `AirSafetyAndHealthTests.cs` : escalade de la securite d'antenne (horloge passee a la main), agregation de sante, notifications systemd.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use radio_audio::TimeSpan;
use radio_automation::{DateTimeSpans, ManualClock, PlayoutMode};
use radio_contracts::{DateTime, HealthReportDto, HealthStatus};
use radio_server_core::health::{AirSafetyActions, AirSafetyMonitor, AirSafetyOptions, HealthMonitor, SystemdNotifier, describe_level};

use crate::common::playout::wait_until;

fn t0() -> DateTime {
    DateTime::utc(2026, 9, 21, 12, 0, 0)
}

fn in_seconds(seconds: i64) -> DateTime {
    DateTime::utc_now().plus(TimeSpan::from_secs(seconds))
}

struct FakeActions {
    calls: Mutex<Vec<String>>,
    holds_air: bool,
    mode: PlayoutMode,
    pending: AtomicBool,
    playing: AtomicBool,
    fill_result: AtomicUsize,
    /// Le son revient pendant le tirage de secours.
    sound_back: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Default for FakeActions {
    fn default() -> Self {
        FakeActions {
            calls: Mutex::default(),
            holds_air: true,
            mode: PlayoutMode::Auto,
            pending: AtomicBool::new(true),
            playing: AtomicBool::new(true),
            fill_result: AtomicUsize::new(3),
            sound_back: Mutex::default(),
        }
    }
}

impl FakeActions {
    /// Playlist vide ; `fill_result` titres au tirage de secours.
    fn empty(fill_result: usize) -> Arc<Self> {
        Arc::new(FakeActions {
            pending: AtomicBool::new(false),
            playing: AtomicBool::new(false),
            fill_result: AtomicUsize::new(fill_result),
            ..Default::default()
        })
    }

    fn call(&self, what: impl Into<String>) {
        self.calls.lock().unwrap().push(what.into());
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn count(&self, prefix: &str) -> usize {
        self.calls().iter().filter(|c| c.starts_with(prefix)).count()
    }

    fn has(&self, call: &str) -> bool {
        self.calls().iter().any(|c| c == call)
    }
}

#[async_trait]
impl AirSafetyActions for FakeActions {
    fn holds_air(&self) -> bool {
        self.holds_air
    }

    fn mode(&self) -> PlayoutMode {
        self.mode
    }

    fn has_pending_entries(&self) -> bool {
        self.pending.load(Ordering::SeqCst)
    }

    fn is_playing(&self) -> bool {
        self.playing.load(Ordering::SeqCst)
    }

    fn play_next(&self) {
        self.call("playnext");
    }

    fn resume(&self) {
        self.call("resume");
    }

    async fn emergency_fill(&self, count: usize) -> radio_server_core::Result<usize> {
        self.call(format!("fill:{count}"));
        if let Some(back) = self.sound_back.lock().unwrap().take() {
            back();
        }
        let filled = self.fill_result.load(Ordering::SeqCst);
        self.pending.store(filled > 0, Ordering::SeqCst);
        Ok(filled)
    }

    fn incident(&self, kind: &str, _message: String) {
        self.call(format!("incident:{kind}"));
    }

    async fn trigger_silence_actions(&self) {
        self.call("actions");
    }
}

fn monitor(actions: &Arc<FakeActions>, grace: i64, escalation: i64) -> AirSafetyMonitor {
    let options = AirSafetyOptions {
        grace_before_action: TimeSpan::from_secs(grace),
        escalation: TimeSpan::from_secs(escalation),
        ..Default::default()
    };
    AirSafetyMonitor::new(actions.clone(), options)
}

/// Le declencheur Silence part a cote, sans retenir le detecteur.
async fn silence(monitor: &AirSafetyMonitor, actions: &FakeActions) {
    let before = actions.count("actions");
    monitor.on_silence_started(t0());
    wait_until("declencheur Silence", 10.0, || actions.count("actions") > before).await;
}

#[tokio::test]
async fn silence_escalates_after_the_grace_then_every_step_and_stops_when_sound_returns() {
    let actions = Arc::new(FakeActions::default());
    let monitor = monitor(&actions, 60, 15);
    silence(&monitor, &actions).await;
    assert_eq!(actions.calls(), ["incident:silence", "actions"]);
    monitor.tick(in_seconds(2)).await;
    assert_eq!(actions.calls().len(), 2, "dans la grace : rien");
    let first = in_seconds(61);
    monitor.tick(first).await;
    assert_eq!(actions.calls()[2..], ["playnext", "incident:silence-action"]);
    monitor.tick(first.plus(TimeSpan::from_secs(14))).await;
    assert_eq!(actions.calls().len(), 4, "palier suivant a +15 s");
    actions.playing.store(false, Ordering::SeqCst);
    monitor.tick(first.plus(TimeSpan::from_secs(15))).await;
    assert!(actions.has("resume"));
    assert_eq!(monitor.interventions(), 2);
    monitor.on_silence_ended(TimeSpan::from_secs(40));
    assert_eq!(actions.calls().last().unwrap(), "incident:silence-fin");
    assert!(!monitor.is_escalating());
    monitor.tick(in_seconds(300)).await;
    assert_eq!(monitor.interventions(), 2, "plus d'escalade apres le retour du son");
}

#[tokio::test]
async fn empty_playlist_gets_an_emergency_fill_before_playing() {
    let actions = FakeActions::empty(3);
    let options = AirSafetyOptions {
        grace_before_action: TimeSpan::ZERO,
        emergency_items: 4,
        ..Default::default()
    };
    let monitor = AirSafetyMonitor::new(actions.clone(), options);
    silence(&monitor, &actions).await;
    monitor.tick(in_seconds(1)).await;
    let expected = ["fill:4", "incident:silence-secours", "resume", "incident:silence-action"];
    assert_eq!(actions.calls()[2..], expected);

    let nothing = FakeActions::empty(0);
    nothing.playing.store(true, Ordering::SeqCst);
    let monitor = self::monitor(&nothing, 0, 15);
    silence(&monitor, &nothing).await;
    monitor.tick(in_seconds(1)).await;
    assert!(nothing.has("fill:5"));
    assert!(
        !nothing.has("playnext") && !nothing.has("resume"),
        "rien a jouer : on ne fait pas semblant"
    );
}

#[tokio::test]
async fn station_with_nothing_to_draw_spaces_its_attempts_and_writes_one_incident_until_the_reminder() {
    let actions = FakeActions::empty(0);
    let monitor = monitor(&actions, 0, 15);
    silence(&monitor, &actions).await;
    let start = in_seconds(1);
    // (secondes, essais, incidents) : essais a +30 s, +60 s, puis au plafond de 2 min ; un seul incident, puis un rappel par heure.
    for (at, fills, incidents) in [
        (0, 1, 1),
        (29, 1, 1),
        (30, 2, 1),
        (89, 2, 1),
        (90, 3, 1),
        (210, 4, 1),
        (329, 4, 1),
        (330, 5, 1),
        (3700, 6, 2),
    ] {
        monitor.tick(start.plus(TimeSpan::from_secs(at))).await;
        assert_eq!(
            (actions.count("fill"), actions.count("incident:silence-secours")),
            (fills, incidents),
            "a +{at} s"
        );
    }
}

#[tokio::test]
async fn line_added_to_an_empty_station_is_served_without_waiting_for_the_next_attempt() {
    let actions = FakeActions::empty(0);
    let monitor = monitor(&actions, 0, 15);
    silence(&monitor, &actions).await;
    let start = in_seconds(1);
    monitor.tick(start).await;
    monitor.tick(start.plus(TimeSpan::from_secs(30))).await;
    assert!(!actions.has("resume"));

    actions.pending.store(true, Ordering::SeqCst);
    monitor.tick(start.plus(TimeSpan::from_secs(31))).await;
    assert!(actions.has("resume"), "une ligne de playlist n'attend pas le prochain essai");
}

#[tokio::test]
async fn music_that_appears_at_the_next_attempt_restarts_the_station_and_a_new_silence_reports_again() {
    let actions = FakeActions::empty(0);
    let monitor = monitor(&actions, 0, 15);
    silence(&monitor, &actions).await;
    let start = in_seconds(1);
    monitor.tick(start).await;

    actions.fill_result.store(3, Ordering::SeqCst);
    monitor.tick(start.plus(TimeSpan::from_secs(30))).await;
    assert!(actions.has("resume"));
    assert_eq!(actions.count("incident:silence-secours"), 2, "l'echec, puis le remplissage");

    monitor.on_silence_ended(TimeSpan::from_secs(40));
    actions.pending.store(false, Ordering::SeqCst);
    actions.fill_result.store(0, Ordering::SeqCst);
    silence(&monitor, &actions).await;
    monitor.tick(in_seconds(1)).await;
    assert_eq!(
        actions.count("incident:silence-secours"),
        3,
        "un nouveau silence se signale de nouveau"
    );
}

#[tokio::test]
async fn sound_that_comes_back_during_the_emergency_fill_is_not_skipped() {
    let actions = FakeActions::empty(3);
    let monitor = Arc::new(monitor(&actions, 0, 15));
    let back = Arc::clone(&monitor);
    *actions.sound_back.lock().unwrap() = Some(Box::new(move || back.on_silence_ended(TimeSpan::from_secs(12))));
    actions.playing.store(true, Ordering::SeqCst);
    silence(&monitor, &actions).await;
    monitor.tick(in_seconds(1)).await;
    assert!(actions.has("incident:silence-secours"));
    assert!(!actions.has("playnext") && !actions.has("resume"), "{:?}", actions.calls());
}

#[tokio::test]
async fn no_automatic_action_when_a_studio_holds_the_air_or_in_assist_or_live() {
    let studio = Arc::new(FakeActions {
        holds_air: false,
        ..Default::default()
    });
    let monitor = monitor(&studio, 0, 1);
    silence(&monitor, &studio).await;
    monitor.tick(in_seconds(1)).await;
    monitor.tick(in_seconds(3)).await;
    assert!(!studio.has("playnext") && !studio.has("resume") && studio.count("fill") == 0);
    assert_eq!(studio.count("incident:silence"), 2, "l'incident initial et un seul rappel");
    assert_eq!(monitor.interventions(), 0);

    let live = Arc::new(FakeActions {
        mode: PlayoutMode::Live,
        ..Default::default()
    });
    let monitor = self::monitor(&live, 0, 1);
    silence(&monitor, &live).await;
    monitor.tick(in_seconds(1)).await;
    assert!(!live.has("playnext"));
    assert!(live.has("actions"), "les actions configurees par l'exploitant tournent quand meme");
}

fn counter_check(
    counter: &Arc<AtomicI64>,
    clock: &Arc<ManualClock>,
) -> impl Fn() -> radio_contracts::HealthCheckDto + Send + Sync + 'static {
    let counter = Arc::clone(counter);
    HealthMonitor::progress(
        "audio",
        move || counter.load(Ordering::SeqCst),
        TimeSpan::from_secs(5),
        clock.clone(),
    )
}

#[test]
fn health_report_takes_the_worst_status_and_progress_checks_detect_a_stall() {
    let counter = Arc::new(AtomicI64::new(0));
    let clock = Arc::new(ManualClock::new(t0()));
    let monitor = HealthMonitor::new();
    let reports = Arc::<Mutex<Vec<HealthReportDto>>>::default();
    let seen = Arc::clone(&reports);
    monitor.status_changed().subscribe(move |r| seen.lock().unwrap().push(r.clone()));
    monitor.register_check("audio", counter_check(&counter, &clock));
    monitor.register("base", || (HealthStatus::Ok, "ok".into()));
    monitor.register_check("casse", || panic!("boum"));
    let report = monitor.evaluate();
    assert_eq!(report.status, HealthStatus::Failed, "un controle qui panique est une panne");
    assert_eq!(report.checks.len(), 3);
    let broken = report.checks.iter().find(|c| c.name == "casse").unwrap();
    assert!(broken.message.contains("boum"), "{}", broken.message);
    monitor.evaluate();
    assert_eq!(reports.lock().unwrap().len(), 1, "seul un changement d'etat est annonce");

    let monitor = HealthMonitor::new();
    monitor.register_check("audio", counter_check(&counter, &clock));
    let degraded = Arc::new(AtomicBool::new(false));
    let base = Arc::clone(&degraded);
    monitor.register("base", move || match base.load(Ordering::SeqCst) {
        true => (HealthStatus::Degraded, "x".into()),
        false => (HealthStatus::Ok, "x".into()),
    });
    assert_eq!(monitor.evaluate().status, HealthStatus::Ok);
    counter.store(10, Ordering::SeqCst);
    clock.advance(TimeSpan::from_secs(3));
    assert_eq!(monitor.evaluate().status, HealthStatus::Ok);
    clock.advance(TimeSpan::from_secs(6));
    assert_eq!(
        monitor.evaluate().status,
        HealthStatus::Failed,
        "le compteur audio n'a pas bouge depuis 6 s"
    );
    counter.store(11, Ordering::SeqCst);
    degraded.store(true, Ordering::SeqCst);
    let report = monitor.evaluate();
    assert_eq!(report.status, HealthStatus::Degraded);
    assert!(report.is_healthy(), "degrade : on nourrit encore le watchdog");
}

#[test]
fn systemd_notifier_is_a_no_op_without_socket_and_formats_messages() {
    let notifier = SystemdNotifier::new(None, Some("60000000"));
    assert!(!notifier.is_enabled());
    assert_eq!(notifier.watchdog_interval(), Some(Duration::from_secs(60)));
    assert_eq!(notifier.feed_interval(), Duration::from_secs(30));
    assert!(!notifier.ready(Some("a l'antenne")), "pas de socket : rien n'est envoye");
    assert!(!notifier.watchdog());
    assert_eq!(SystemdNotifier::format(&["READY=1", "STATUS=ok"]), "READY=1\nSTATUS=ok\n");
}

#[cfg(target_os = "linux")]
#[test]
fn systemd_notifications_reach_the_socket_and_a_dead_socket_does_no_harm() {
    let folder = crate::common::TempDir::new("systemd");
    let path = folder.join("notify");
    let socket = std::os::unix::net::UnixDatagram::bind(&path).unwrap();
    let notifier = SystemdNotifier::new(path.to_str(), None);
    assert!(notifier.is_enabled());
    assert_eq!(notifier.feed_interval(), Duration::from_secs(30));
    let mut buffer = [0; 200];
    let mut received = || {
        let read = socket.recv(&mut buffer).unwrap();
        String::from_utf8(buffer[..read].to_vec()).unwrap()
    };
    assert!(notifier.ready(Some("à l'antenne")));
    assert_eq!(received(), "READY=1\nSTATUS=à l'antenne\n");
    assert!(notifier.watchdog() && notifier.stopping());
    assert_eq!((received(), received()), ("WATCHDOG=1\n".into(), "STOPPING=1\n".into()));
    drop(socket);
    assert!(!notifier.watchdog());
}

/// Porte de `MutedStationTextTests.cs` : une station muette vaut moins l'infini, le controle Silence ne l'affiche jamais.
#[test]
fn a_level_is_written_for_a_human() {
    let written = [f64::NEG_INFINITY, f64::NAN, -130.0, -12.4, -0.2, 0.0].map(describe_level);
    let silent = "aucun son en ce moment";
    assert_eq!(written, [silent, silent, silent, "-12 dBFS", "0 dBFS", "0 dBFS"]);
}
