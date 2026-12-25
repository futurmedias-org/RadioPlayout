//! Ce qui alimente les alertes (ADR-0053), avec de vraies stations : silence, sortie, station en erreur et reprise, station arretee, fichier illisible ; seuls les
//! changements d'etat font un signal. Puis la chaine entiere jusqu'au faux Discord. Portage de `Alerts/StationAlertWatcherTests.cs`.

mod common;
#[allow(dead_code)] // partage avec radio-server-core, qui s'en sert en entier
#[path = "../../radio-server-core/tests/common/http.rs"]
mod http;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::hosting::HostingBed;
use common::station::{copy, eventually, start_host};
use http::{HttpServer, Reply, Request, Response};
use radio_audio::testing::SyntheticDecoderFactory;
use radio_automation::Event;
use radio_contracts::{DateTime, EncoderState, HealthStatus, IncidentDto};
use radio_server_api::hosting::{
    RaiseAlert, SingleStationHosting, StationAlertWatcher, StationAlertWatcherOptions, StationHostOptions, StationHosting,
    StationHostingOptions,
};
use radio_server_core::airchecks::AircheckArchiveStatus;
use radio_server_core::alerts::{
    AlertEventDefinition, AlertHub, AlertHubOptions, AlertPhase, AlertSignal, DiscordWebhookClient, alert_events as events, alert_text,
};
use radio_server_core::grid_time::find_time_zone;
use radio_server_core::scheduling::auto_generation_service::{AutoGenerateSettings, AutoGenerationService, AutoGenerationSignal};
use radio_server_core::scheduling::{SchedulingService, generation_lock};
use radio_server_core::secours::{SecoursCoverage, SecoursWatch};
use radio_server_data::{AlertSeverity, AlertWebhookRow, DbProvider, RadioDb};

const QUICK: Duration = Duration::from_millis(100);

/// Longueur des textes d'un message Discord.
const LONG: usize = 1000;

#[derive(Default)]
struct Signals(Mutex<Vec<AlertSignal>>);

impl Signals {
    fn raise(self: &Arc<Self>) -> RaiseAlert {
        let signals = self.clone();
        Arc::new(move |signal| signals.0.lock().unwrap().push(signal))
    }

    fn of(&self, event: &AlertEventDefinition, code: &str) -> Vec<AlertSignal> {
        let mut all = self.0.lock().unwrap().clone();
        all.retain(|s| s.event.key == event.key && s.station_code.as_deref() == Some(code));
        all
    }

    fn phases(&self, event: &AlertEventDefinition, code: &str, phase: AlertPhase) -> usize {
        self.of(event, code).iter().filter(|s| s.phase == phase).count()
    }

    async fn seen(&self, event: &AlertEventDefinition, phase: AlertPhase, code: &str) {
        let what = format!("{} {phase:?} pour {code}", event.key);
        eventually(&what, 60, async || self.phases(event, code, phase) > 0).await;
    }
}

fn detail(signal: &AlertSignal) -> &str {
    signal.detail.as_deref().unwrap()
}

fn quick() -> StationAlertWatcherOptions {
    StationAlertWatcherOptions {
        period: QUICK,
        health_period: QUICK,
        hosting_period: QUICK,
        secours_period: QUICK,
        ..Default::default()
    }
}

struct Watch {
    bed: HostingBed,
    signals: Arc<Signals>,
    watcher: StationAlertWatcher,
}

impl Watch {
    async fn start(codes: &[&str], change: impl FnOnce(&mut StationAlertWatcherOptions)) -> Option<Self> {
        Some(Self::on(HostingBed::new(&["RADIO", "AUTRE"]).await?, codes, change).await)
    }

    async fn on(mut bed: HostingBed, codes: &[&str], change: impl FnOnce(&mut StationAlertWatcherOptions)) -> Self {
        let station = StationHostOptions {
            silence_seconds: 1,
            ..bed.options(true)
        };
        let manager = bed.start_manager(station, listed(codes)).await;
        let signals = Arc::<Signals>::default();
        let mut options = quick();
        change(&mut options);
        let watcher = StationAlertWatcher::new(manager, &bed.database.db, signals.raise(), options);
        watcher.start().await;
        Watch { bed, signals, watcher }
    }

    async fn stop(self) {
        self.watcher.dispose().await;
        self.bed.stop().await;
    }

    async fn enable(&self, code: &str, enabled: bool) {
        let enabled = i32::from(enabled);
        self.bed
            .sql(&format!("UPDATE Stations SET IsEnabled = {enabled} WHERE Code = '{code}'"))
            .await;
        self.bed.manager().refresh();
    }
}

fn listed(codes: &[&str]) -> StationHostingOptions {
    StationHostingOptions {
        codes: Some(codes.iter().map(|c| (*c).to_owned()).collect()),
        poll_interval: Duration::from_millis(200),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_silence_with_the_server_on_air_is_signalled_once() {
    let Some(watch) = Watch::start(&["RADIO"], |_| {}).await else {
        return;
    };
    watch.signals.seen(&events::SILENCE, AlertPhase::Problem, "RADIO").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let silences = watch.signals.of(&events::SILENCE, "RADIO");
    assert_eq!(silences.len(), 1, "seul un changement d'etat fait un signal");
    assert_eq!(detail(&silences[0]), "Plus aucun son à l'antenne.");
    assert!(silences[0].since_utc.is_some());
    watch.stop().await;
}

/// Incident reel : plus de source pour le secours, et rien ne le disait. Sans adresse dans le texte qui part vers Discord, seulement pour une station couverte, avec
/// sa fin.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_covered_station_that_loses_its_local_output_is_signalled_then_its_recovery() {
    let Some(bed) = HostingBed::new(&["RADIO", "AUTRE"]).await else {
        return;
    };
    let secours = SecoursWatch::new(&bed.database.db, SecoursCoverage::parse(Some("RADIO")), Some(bed.house()));
    let watch = Watch::on(bed, &["RADIO", "AUTRE"], |o| o.secours = Some(secours)).await;
    let (lost, signals) = (&events::SECOURS_INACTIVE, &watch.signals);
    eventually("sortie locale de RADIO", 60, async || {
        let runtime = watch.bed.manager().get("RADIO");
        runtime.is_some_and(|r| r.encoders.as_ref().is_some_and(|e| !e.statuses().is_empty()))
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(signals.of(lost, "RADIO").is_empty(), "la sortie locale est la");
    let outputs = async |enabled: i32| watch.bed.sql(&format!("UPDATE EncoderProfiles SET IsEnabled = {enabled}")).await;

    outputs(0).await;
    signals.seen(lost, AlertPhase::Problem, "RADIO").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let problems = signals.of(lost, "RADIO");
    assert_eq!(problems.len(), 1, "seul un changement d'etat fait un signal");
    let text = detail(&problems[0]);
    assert!(
        text.contains("vers /radio est désactivée") && text.contains("flux de secours"),
        "{text}"
    );
    assert!(!text.contains("127.0.0.1") && !text.contains("hackme"), "{text}");
    assert!(
        signals.of(lost, "AUTRE").is_empty(),
        "AUTRE n'est pas couverte, meme sans sortie active"
    );

    outputs(1).await;
    signals.seen(lost, AlertPhase::Resolved, "RADIO").await;

    // Station desactivee : arretee, son secours aussi : le suivi se clot sans message, meme si sa sortie est coupee.
    outputs(0).await;
    eventually("de nouveau sans source", 30, async || signals.of(lost, "RADIO").len() == 3).await;
    watch.enable("RADIO", false).await;
    signals.seen(lost, AlertPhase::Cancelled, "RADIO").await;
    assert_eq!(
        signals.phases(lost, "RADIO", AlertPhase::Resolved),
        1,
        "elle n'est pas revenue : aucune fin annoncee"
    );
    watch.stop().await;
}

/// Stockage S3 des piges (ADR-0057) : retard, disque bas, heures disparues font un seul evenement, la fin part quand tout est revenu.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_late_s3_upload_is_one_event_with_its_end_and_nothing_while_it_lasts() {
    let ok = AircheckArchiveStatus {
        station_code: "RADIO".into(),
        active: true,
        uploads: true,
        pending_files: 0,
        pending_bytes: 0,
        oldest_pending_utc: None,
        last_upload_utc: None,
        last_upload_file: None,
        last_error_utc: None,
        last_error: None,
        free_bytes: 1 << 40,
        remote_hours: 0,
        remote_bytes: 0,
        missing_hours: 0,
        late: false,
        low_disk: false,
        problem: None,
        uploaded_files: 0,
        uploaded_bytes: 0,
        failures: 0,
        retry_at_utc: None,
    };
    let status = Arc::new(Mutex::new(ok.clone()));
    let read = status.clone();
    let archive = move |code: &str| (code == "RADIO").then(|| read.lock().unwrap().clone());
    let Some(watch) = Watch::start(&["RADIO"], |o| o.archive = Some(Arc::new(archive))).await else {
        return;
    };
    let (late, signals) = (&events::AIRCHECK_ARCHIVE, &watch.signals);
    let set = |new: AircheckArchiveStatus| *status.lock().unwrap() = new;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(signals.of(late, "RADIO").is_empty(), "tout va bien");

    let problem = AircheckArchiveStatus {
        late: true,
        pending_files: 3,
        problem: Some("3 fichier(s) de piges en attente d'envoi sur S3, depuis 2 h 10 min : Service S3 injoignable (réseau).".into()),
        ..ok.clone()
    };
    set(problem.clone());
    signals.seen(late, AlertPhase::Problem, "RADIO").await;
    let seen = signals.of(late, "RADIO");
    assert!(seen.len() == 1 && detail(&seen[0]).contains("3 fichier(s)") && detail(&seen[0]).contains("injoignable"));
    set(AircheckArchiveStatus {
        low_disk: true,
        free_bytes: 3 << 30,
        ..problem
    });
    eventually("le disque baisse : un autre sujet du meme evenement", 30, async || {
        signals.of(late, "RADIO").len() == 2
    })
    .await;
    let disk = signals.of(late, "RADIO").remove(1);
    assert_eq!(disk.subject, "disque");
    assert!(detail(&disk).contains("3 Go libres"), "{}", detail(&disk));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(signals.of(late, "RADIO").len(), 2, "pas de repetition tant que rien ne change");

    set(ok.clone());
    eventually("fin des deux sujets", 30, async || {
        signals.phases(late, "RADIO", AlertPhase::Resolved) == 2
    })
    .await;

    set(AircheckArchiveStatus { missing_hours: 4, ..ok });
    eventually("heures disparues du bucket", 30, async || {
        let all = signals.of(late, "RADIO");
        all.iter().any(|s| s.subject == "absentes" && detail(s).contains("4 heure(s)"))
    })
    .await;
    watch.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_covered_stations_the_watcher_reads_nothing_about_the_secours() {
    let Some(watch) = Watch::start(&["RADIO"], |_| {}).await else {
        return;
    };
    watch.bed.sql("UPDATE EncoderProfiles SET IsEnabled = 0").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let signals = watch.signals.of(&events::SECOURS_INACTIVE, "RADIO");
    assert!(signals.is_empty(), "le flux de secours n'est pas deploye");
    watch.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_station_that_does_not_start_is_signalled_with_its_reason_then_its_recovery() {
    let Some(bed) = HostingBed::new(&["RADIO", "AUTRE"]).await else {
        return;
    };
    bed.fail("AUTRE", "dossier /srv/interne/secret inaccessible (essai)");
    let watch = Watch::on(bed, &["RADIO", "AUTRE"], |_| {}).await;
    watch.signals.seen(&events::STATION_DOWN, AlertPhase::Problem, "AUTRE").await;
    let problem = watch.signals.of(&events::STATION_DOWN, "AUTRE").remove(0);
    assert!(detail(&problem).contains("ne démarre pas"), "{}", detail(&problem));
    let sent = alert_text::clean(problem.detail.as_deref(), LONG);
    assert!(!sent.contains("/srv/interne"), "le chemin ne sort pas du serveur : {sent}");

    watch.bed.repair();
    watch.bed.manager().retry("AUTRE").await.unwrap();
    watch.signals.seen(&events::STATION_DOWN, AlertPhase::Resolved, "AUTRE").await;
    watch.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_station_disabled_then_enabled_is_stopped_then_restarted_and_its_other_problems_close_quietly() {
    let Some(watch) = Watch::start(&["RADIO", "AUTRE"], |_| {}).await else {
        return;
    };
    let signals = &watch.signals;
    // Antenne vide : silence en cours.
    signals.seen(&events::SILENCE, AlertPhase::Problem, "RADIO").await;

    watch.enable("RADIO", false).await;
    signals.seen(&events::STATION_STOPPED, AlertPhase::Problem, "RADIO").await;
    let stopped = signals.of(&events::STATION_STOPPED, "RADIO").remove(0);
    assert!(detail(&stopped).contains("désactivée"));
    assert_ne!(
        signals.phases(&events::SILENCE, "RADIO", AlertPhase::Cancelled),
        0,
        "son silence ne « revient » pas : il n'a plus de sens"
    );
    assert_eq!(signals.phases(&events::SILENCE, "RADIO", AlertPhase::Resolved), 0);

    watch.enable("RADIO", true).await;
    signals.seen(&events::STATION_STOPPED, AlertPhase::Resolved, "RADIO").await;
    watch.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_output_that_loses_its_server_is_signalled_without_its_address() {
    let Some(mut watch) = Watch::start(&["RADIO"], |_| {}).await else {
        return;
    };
    eventually("sortie connectée", 60, async || {
        let runtime = watch.bed.manager().get("RADIO");
        let statuses = runtime.and_then(|r| r.encoders.as_ref().map(|e| e.statuses())).unwrap_or_default();
        statuses.iter().any(|s| s.state == EncoderState::Streaming)
    })
    .await;
    // Le serveur de flux tombe.
    let other = radio_server_encoders::diagnostics::MiniIcecastServer::new(0, "source", "hackme");
    drop(std::mem::replace(&mut watch.bed.icecast, other));
    watch.signals.seen(&events::OUTPUT_DOWN, AlertPhase::Problem, "RADIO").await;
    let problem = watch.signals.of(&events::OUTPUT_DOWN, "RADIO").remove(0);
    let text = detail(&problem);
    assert!(!problem.subject.is_empty() && text.contains(&problem.subject), "{text}");
    assert!(!text.contains("127.0.0.1") && !text.contains("hackme"), "{text}");
    watch.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_what_the_server_saw_counts_as_an_unreadable_file_and_the_path_stays_home() {
    let Some(watch) = Watch::start(&["RADIO"], |_| {}).await else {
        return;
    };
    let service = watch.bed.manager().get("RADIO").unwrap().service.clone();
    for (kind, message, source) in [
        ("fichier", "Fichier illisible : /srv/audio/secret/titre.mp3", "server"),
        ("fichier", "texte libre d'un poste", "client:julie"),
        ("playlist", "autre genre d'incident", "server"),
    ] {
        service.raise_incident(IncidentDto {
            at_utc: DateTime::utc_now(),
            kind: kind.into(),
            message: message.into(),
            entry_id: Some(1),
            source: source.into(),
        });
    }
    let files = watch.signals.of(&events::UNREADABLE_FILE, "RADIO");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].phase, AlertPhase::Occurred);
    assert_eq!(alert_text::clean(files[0].detail.as_deref(), LONG), "Fichier illisible : titre.mp3");
    drop(service);
    watch.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn generation_failures_and_a_short_horizon_become_alerts_with_their_end() {
    let Some(mut bed) = HostingBed::new(&["RADIO"]).await else { return };
    let id = bed.station("RADIO").await.id;
    let db = bed.database.db.clone();
    let host = start_host(&db, id, bed.options(true)).await;
    let mut runtime = copy(host.runtime());
    runtime.generation_signals = Arc::new(Event::default());
    let signalled = runtime.generation_signals.clone();
    let now = DateTime::parse("2026-09-21T01:00:00Z").unwrap();
    let auto = AutoGenerationService::new(
        id,
        "RADIO",
        find_time_zone(Some("Europe/Paris")),
        db.clone(),
        SchedulingService::new(db.clone()),
    )
    .with_clock(Arc::new(move || now))
    .with_signal(Arc::new(move |signal: AutoGenerationSignal, text: &str| {
        signalled.raise(&(signal, text.to_owned()));
    }));
    let hosting = Arc::new(SingleStationHosting::new(Some(Arc::new(runtime))));
    let signals = Arc::<Signals>::default();
    let watcher = StationAlertWatcher::new(hosting, &db, signals.raise(), quick());
    watcher.start().await;
    let settings = |alert_days| AutoGenerateSettings {
        days: 1,
        alert_days,
        ..Default::default()
    };
    let failures = || signals.of(&events::GENERATION_FAILED, "RADIO");
    let horizon = || signals.of(&events::LOW_HORIZON, "RADIO");

    let taken = generation_lock::try_acquire(&db, id, "un collègue", DateTime::utc_now())
        .await
        .unwrap();
    let generation_lock::LockAttempt::Taken(lease) = taken else {
        panic!("verrou de generation pris")
    };
    auto.run("essai", &settings(7)).await;
    assert_eq!(failures().len(), 1);
    assert_eq!(failures()[0].phase, AlertPhase::Problem);
    let text = detail(&failures()[0]).to_owned();
    assert!(text.contains("une autre génération est en cours"), "{text}");
    assert!(!text.contains("un collègue"), "le nom d'un poste reste au journal : {text}");

    lease.release().await;
    auto.run("essai", &settings(7)).await;
    assert_eq!(failures().len(), 2);
    assert_eq!(failures()[1].phase, AlertPhase::Resolved);
    assert_eq!(horizon().len(), 1, "rien de planifie sur cette station : horizon sous le seuil");
    assert!(detail(&horizon()[0]).contains("seuil 7 j"), "{}", detail(&horizon()[0]));

    auto.run("essai", &settings(0)).await;
    assert_eq!(
        horizon().last().unwrap().phase,
        AlertPhase::Resolved,
        "seuil abaisse : l'horizon suffit"
    );
    watcher.dispose().await;
    host.dispose().await;
    bed.manager = None;
    bed.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn single_station_mode_follows_its_station_without_reading_the_table_of_stations() {
    let Some(bed) = HostingBed::new(&["RADIO", "AUTRE"]).await else {
        return;
    };
    let id = bed.station("RADIO").await.id;
    let options = StationHostOptions {
        silence_seconds: 1,
        ..bed.options(false)
    };
    let host = start_host(&bed.database.db, id, options).await;
    let hosting = Arc::new(SingleStationHosting::new(Some(host.runtime().clone())));
    // La table n'a pas a etre lue : cette base ne s'ouvre pas.
    let absent = bed.database.dir.join("absent/radio.db");
    let db = RadioDb::open(DbProvider::Sqlite, &format!("Data Source={}", absent.display())).unwrap();
    let signals = Arc::<Signals>::default();
    let watcher = StationAlertWatcher::new(hosting, &db, signals.raise(), quick());
    watcher.start().await;
    signals.seen(&events::SILENCE, AlertPhase::Problem, "RADIO").await;
    let all = signals.0.lock().unwrap().clone();
    assert!(
        all.iter().all(|s| s.station_code.as_deref() == Some("RADIO")),
        "ce processus ne tient que RADIO"
    );
    watcher.dispose().await;
    host.dispose().await;
    bed.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_whole_chain_from_a_real_station_to_discord_never_touches_the_air() {
    let Some(mut bed) = HostingBed::new(&["RADIO"]).await else { return };
    let received = Arc::new(Mutex::new(Vec::<String>::new()));
    let kept = received.clone();
    // Discord lent : l'antenne continue.
    let discord = HttpServer::start(Arc::new(move |request: Request| {
        let mut all = kept.lock().unwrap();
        all.push(request.text());
        let wait = Duration::from_millis(if all.len() == 1 { 300 } else { 0 });
        Reply::Later(wait, Response::status(204))
    }))
    .await;
    let mut webhook = AlertWebhookRow {
        name: "salon".into(),
        url: "https://discord.com/api/webhooks/112233445566778899/jeton-secret_DE-TEST-0123456789".into(),
        events: "silence,fichier".into(),
        min_severity: AlertSeverity::Info,
        group_seconds: 60,
        ..Default::default()
    };
    bed.database.db.context().add(&mut webhook).await.unwrap();
    let client = Arc::new(DiscordWebhookClient::redirected(discord.port, Duration::from_secs(5)));
    let options = AlertHubOptions {
        tick: QUICK,
        ..Default::default()
    };
    let hub = Arc::new(AlertHub::new(&bed.database.db, client, options));
    hub.start().await;
    let station = StationHostOptions {
        silence_seconds: 1,
        decoders: Some(Arc::new(SyntheticDecoderFactory::new())),
        ..bed.options(true)
    };
    let manager = bed.start_manager(station, listed(&["RADIO"])).await;
    let raise = hub.clone();
    let watcher = StationAlertWatcher::new(
        manager.clone(),
        &bed.database.db,
        Arc::new(move |signal| raise.raise(signal)),
        quick(),
    );
    watcher.start().await;

    let silence = || {
        let all = received.lock().unwrap();
        all.iter().find(|body| body.contains("Silence à l'antenne")).cloned()
    };
    eventually("le salon apprend le silence", 60, async || silence().is_some()).await;
    let body = silence().unwrap();
    assert!(
        body.contains("Radio RADIO (RADIO)") && body.contains("Heure de la station"),
        "{body}"
    );
    let health = manager.get("RADIO").unwrap().health.clone().unwrap().evaluate();
    let audio = health.checks.iter().find(|c| c.name == "audio").unwrap();
    assert_eq!(audio.status, HealthStatus::Ok, "l'horloge audio tourne");
    watcher.dispose().await;
    hub.dispose().await;
    bed.stop().await;
}
