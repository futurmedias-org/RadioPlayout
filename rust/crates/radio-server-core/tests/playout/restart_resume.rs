//! Porte de `RestartResumeServerTests.cs`. Redemarrage du service d'antenne (complement ADR-0008 du 2026-10-03) : vraie playlist persistante, vrai journal differe,
//! vrai verrou, base SQLite ; decodeur synthetique.

use std::sync::Arc;
use std::time::Duration;

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::{Clock, DateTimeSpans, EntryStatus, PlaylistEntry};
use radio_contracts::{DateTime, DateTimeKind, LockHolderKind, LockResult};
use radio_server_core::{AirLockService, LockRequest, ServerAirState, StationPlayoutOptions};
use radio_server_data::{AsRunEntry, IncidentRow, PlaylistEntryRow, RadioDb, params};
use regex::Regex;

use crate::common::playout::{JumpClock, Process, locks_on, seed, server_options, tone, wait_until};
use crate::common::{TestDatabase, add_station};

struct Fixture {
    database: TestDatabase,
    station: i32,
    clock: Arc<JumpClock>,
}

impl Fixture {
    async fn new() -> Self {
        let database = TestDatabase::new().await;
        let station = add_station(&database.db, "RST").await;
        Fixture {
            database,
            station,
            clock: Arc::default(),
        }
    }

    fn db(&self) -> &RadioDb {
        &self.database.db
    }

    fn now(&self) -> DateTime {
        self.clock.utc_now()
    }

    async fn seed(&self, entries: impl IntoIterator<Item = PlaylistEntry>) -> Vec<i64> {
        seed(self.db(), self.station, entries).await
    }

    async fn start(&self, secours_covers: bool) -> Process {
        let options = StationPlayoutOptions {
            secours_covers,
            ..server_options()
        };
        Process::start(self.db(), self.station, "RST", self.clock.clone(), options).await
    }

    /// Premiere vie : A passe ~1 s, puis arret propre (SIGTERM d'un redemarrage).
    async fn play_one_second_then_stop(&self, a: i64, secours_covers: bool) {
        let process = self.start(secours_covers).await;
        wait_until("A a l'antenne", 10.0, || process.current() == Some(a)).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        process.service.prepare_shutdown().await;
        process.stop().await;
    }

    fn locks(&self) -> AirLockService {
        locks_on(self.db(), &(self.clock.clone() as Arc<dyn Clock>))
    }

    async fn take(&self, holder_id: &str, kind: LockHolderKind, lease: Duration) -> LockResult {
        let request = LockRequest {
            station_id: self.station,
            holder_id,
            holder_name: "Studio A",
            kind,
            lease,
            force: false,
        };
        let taken = self.locks().try_acquire(&request).await.unwrap();
        assert!(taken.granted);
        taken
    }

    async fn row(&self, id: i64) -> PlaylistEntryRow {
        let mut db = self.db().context();
        let row = db.query::<PlaylistEntryRow>().filter("`Id` = ?", params![id]);
        row.first().await.unwrap().unwrap()
    }

    async fn as_run(&self, entry: i64) -> Vec<AsRunEntry> {
        let mut db = self.db().context();
        let rows = db.query::<AsRunEntry>().filter("`PlaylistEntryId` = ?", params![entry]);
        rows.to_list().await.unwrap()
    }

    async fn resumes(&self) -> Vec<String> {
        let mut db = self.db().context();
        let rows = db.query::<IncidentRow>().filter("`Kind` = 'reprise'", params![]);
        rows.columns("`Message`").await.unwrap()
    }
}

fn status(process: &Process, id: i64) -> EntryStatus {
    process.entry(id).status
}

/// L'as-run est mis en file par l'evenement de fin.
async fn written(process: &Process) {
    tokio::time::sleep(Duration::from_millis(150)).await;
    process.flushed().await;
}

#[track_caller]
fn assert_matches(pattern: &str, text: Option<&str>) {
    let text = text.unwrap_or("<null>");
    assert!(Regex::new(pattern).unwrap().is_match(text), "« {text} » : attendu {pattern}");
}

#[track_caller]
fn assert_between(value: i32, low: i32, high: i32, why: &str) {
    assert!((low..=high).contains(&value), "{value} hors de {low}..{high} : {why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn service_restart_resumes_the_on_air_line_and_writes_one_as_run_line_for_it() {
    let fixture = Fixture::new().await;
    let ids = fixture.seed([tone("A", 10.0), tone("B", 30.0)]).await;
    let (a, b) = (ids[0], ids[1]);
    fixture.play_one_second_then_stop(a, false).await;

    let row = fixture.row(a).await;
    assert_eq!(
        row.status,
        EntryStatus::Playing.value(),
        "l'arret propre ne marque pas la ligne jouee"
    );
    let stopped = row.air_stopped_at_utc.expect("instant de l'arret");
    let anchor = row.air_anchor_utc.expect("position de la ligne");
    let heard = stopped.since(anchor).total_seconds();
    assert!(fixture.as_run(a).await.is_empty(), "rien n'est ecrit pour A a l'arret");

    // Le service reste arrete 3 s, puis repart : A reprend a sa position, B attend.
    fixture.clock.jump(TimeSpan::from_secs(3));
    let process = fixture.start(false).await;
    wait_until("A reprend", 10.0, || {
        process.service.state() == ServerAirState::OnAir && process.current() == Some(a)
    })
    .await;
    let resumed_at = process.service.engine().current_position().total_seconds();
    assert!(
        resumed_at > heard + 3.0 - 0.2,
        "position {resumed_at} : {heard} s jouees + 3 s d'arret"
    );
    assert!(process.entry(b).is_pending(), "le titre suivant n'est pas lance a la place");

    // A va a son terme ; B enchaine. Une seule ligne d'as-run pour A, au depart d'origine, sans le trou dans la duree jouee.
    wait_until("A finit, B enchaine", 15.0, || process.current() == Some(b)).await;
    wait_until("fin du fondu de A", 5.0, || status(&process, a) == EntryStatus::Played).await;
    written(&process).await;
    let as_run = fixture.as_run(a).await;
    assert_eq!(as_run.len(), 1, "une diffusion = une ligne, meme coupee par un redemarrage");
    // 3 s d'arret, plus le temps reel de l'arret et du demarrage.
    assert_matches(r"^repris après redémarrage \(arrêt de [3-6] s\)$", as_run[0].note.as_deref());
    assert_between(
        as_run[0].played_ms,
        3900,
        7600,
        "~9,95 s de fichier moins ce qui s'est perdu pendant l'arret",
    );
    let resumes = fixture.resumes().await;
    let expected = Regex::new(r"^Reprise après redémarrage : « A » à 0:0\d \(arrêt de [3-6] s\)$").unwrap();
    assert!(resumes.iter().any(|m| expected.is_match(m)), "{resumes:?}");
    process.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_left_by_a_warm_standby_is_closed_without_a_server_as_run_line() {
    // Le serveur precedent etait en veille chaude (un studio tient le verrou) : sa ligne « a l'antenne » n'etait pas diffusee par lui.
    let fixture = Fixture::new().await;
    let started = Some(fixture.now() - TimeDelta::minutes(2));
    let on_air = PlaylistEntry {
        status: EntryStatus::Playing,
        started_at_utc: started,
        air_anchor_utc: started,
        ..tone("A", 30.0)
    };
    let ids = fixture.seed([on_air, tone("B", 30.0)]).await;
    let studio = fixture.take("poste-A", LockHolderKind::Client, Duration::from_secs(300)).await;

    let process = fixture.start(false).await;
    wait_until("veille chaude", 5.0, || process.service.state() == ServerAirState::Standby).await;
    let token = studio.token.unwrap();
    assert!(fixture.locks().release(fixture.station, "poste-A", token).await.unwrap()); // le studio rend l'antenne
    wait_until("le serveur reprend sur la suite", 10.0, || process.current() == Some(ids[1])).await;
    written(&process).await;
    let note = fixture.row(ids[0]).await.note.unwrap();
    assert!(note.starts_with("interrompu (redémarrage)"), "{note}");
    assert!(
        fixture.as_run(ids[0]).await.is_empty(),
        "jouee en veille chaude : le studio a son propre as-run"
    );
    process.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_too_close_to_its_end_is_written_as_interrupted_and_the_next_one_starts() {
    let fixture = Fixture::new().await;
    let ids = fixture.seed([tone("A", 5.0), tone("B", 30.0)]).await;
    fixture.play_one_second_then_stop(ids[0], false).await;

    fixture.clock.jump(TimeSpan::from_secs(3)); // a la reprise il resterait ~0,8 s avant le segue de A
    let process = fixture.start(false).await;
    wait_until("B part", 10.0, || process.current() == Some(ids[1])).await;
    written(&process).await;
    let as_run = fixture.as_run(ids[0]).await;
    assert_eq!(as_run.len(), 1, "A a ete diffusee jusqu'a l'arret : elle figure au journal");
    assert_matches(r"^interrompu \(redémarrage\)", as_run[0].note.as_deref());
    assert_between(as_run[0].played_ms, 700, 2500, "la part diffusee");
    assert_eq!(fixture.row(ids[0]).await.status, EntryStatus::Played.value());
    process.stop().await;
}

/// La station est couverte par le flux de secours, qui a joue pendant l'arret. Ce qu'il a joue n'est pas rejoue, n'a pas d'as-run (il n'ecrit jamais, ADR-0051),
/// et se lit dans la note de la ligne et l'incident de reprise.
#[tokio::test(flavor = "multi_thread")]
async fn with_the_secours_a_line_finished_during_the_stop_hands_over_where_the_schedule_is_and_the_traces_say_so() {
    let fixture = Fixture::new().await;
    // Segue de A a 4,85 s, du sweeper a 2,85 s.
    let lines = [tone("A", 5.0), tone("SWEEPER", 3.0), tone("C", 12.0), tone("D", 30.0)];
    let ids = fixture.seed(lines).await;
    let (a, b, c) = (ids[0], ids[1], ids[2]);
    fixture.play_one_second_then_stop(a, true).await;
    let anchor = fixture.row(a).await.air_anchor_utc.unwrap().with_kind(DateTimeKind::Utc);

    fixture.clock.jump(TimeSpan::from_secs(9)); // A, puis le sweeper, finis pendant l'arret ; C depuis ~2,3 s
    let process = fixture.start(true).await;
    wait_until("reprise", 10.0, || {
        process.service.state() == ServerAirState::OnAir && process.current().is_some()
    })
    .await;
    assert_eq!(process.current(), Some(c), "le sweeper a ete diffuse par le secours");
    let expected = fixture
        .now()
        .since(anchor.plus(TimeSpan::from_secs_f64(4.85 + 2.85)))
        .total_seconds();
    let position = process.service.engine().current_position().total_seconds();
    assert!((position - expected).abs() < 0.8, "position {position}, attendue {expected}");

    wait_until("C finit", 20.0, || status(&process, c) == EntryStatus::Played).await;
    written(&process).await;
    assert!(
        fixture.as_run(b).await.is_empty(),
        "jamais diffuse par le serveur ; rien de compte deux fois"
    );
    assert_eq!(
        fixture.row(b).await.note.as_deref(),
        Some("passé pendant l'arrêt (flux de secours)")
    );
    let as_run_a = fixture.as_run(a).await;
    assert_eq!(as_run_a[0].note.as_deref(), Some("interrompu (redémarrage) : fini pendant l'arrêt"));
    let as_run_c = fixture.as_run(c).await;
    assert_eq!(as_run_c.len(), 1);
    assert_matches(
        r"^repris à 0:0\d après redémarrage \(début pendant l'arrêt\)$",
        as_run_c[0].note.as_deref(),
    );
    let own_part = ((11.85 - expected) * 1000.0) as i32;
    assert_between(
        as_run_c[0].played_ms,
        own_part - 900,
        own_part + 900,
        "la part diffusee par le serveur",
    );
    let resumes = fixture.resumes().await;
    assert!(
        resumes
            .iter()
            .any(|m| m.starts_with("Reprise d'antenne sur « C » à +00:0") && m.contains("passé pendant l'arrêt : « SWEEPER »")),
        "{resumes:?}"
    );
    process.stop().await;
}

/// Une identite par pod : apres un arret brutal, le verrou est encore au nom de l'ancien pod. Ce n'est pas un studio : le secours a joue, la suite reprend la ou
/// elle en est une fois le bail expire.
#[tokio::test(flavor = "multi_thread")]
async fn with_the_secours_and_one_identity_per_pod_a_hard_kill_still_continues_the_schedule() {
    let fixture = Fixture::new().await;
    let anchor = fixture.now() - TimeDelta::seconds(10);
    let on_air = PlaylistEntry {
        status: EntryStatus::Playing,
        started_at_utc: Some(anchor),
        air_anchor_utc: Some(anchor), // arret brutal : rien de note a l'arret
        ..tone("A", 5.0)
    };
    let ids = fixture.seed([on_air, tone("B", 3.0), tone("C", 60.0)]).await;
    fixture
        .take("ancien-pod:server", LockHolderKind::Server, Duration::from_secs(1))
        .await;

    let process = fixture.start(true).await;
    wait_until("reprise apres le bail de l'ancien pod", 10.0, || {
        process.service.state() == ServerAirState::OnAir && process.current().is_some()
    })
    .await;
    assert_eq!(process.current(), Some(ids[2]), "B est passee sur le secours pendant l'arret");
    let expected = fixture
        .now()
        .since(anchor.plus(TimeSpan::from_secs_f64(4.85 + 2.85)))
        .total_seconds();
    let position = process.service.engine().current_position().total_seconds();
    assert!((position - expected).abs() < 0.8, "position {position}, attendue {expected}");
    let note = process.entry(ids[1]).note;
    assert_eq!(note.as_deref(), Some("passé pendant l'arrêt (flux de secours)"));
    process.stop().await;
}

/// Un studio tenait l'antenne a l'arret : le secours n'a rien joue (le flux du serveur etait du silence). La suite part a son debut.
#[tokio::test(flavor = "multi_thread")]
async fn with_the_secours_a_server_that_was_in_warm_standby_does_not_continue_the_schedule() {
    let fixture = Fixture::new().await;
    let started = Some(fixture.now() - TimeDelta::seconds(35));
    let on_air = PlaylistEntry {
        status: EntryStatus::Playing,
        started_at_utc: started,
        air_anchor_utc: started,
        ..tone("A", 30.0)
    };
    let ids = fixture.seed([on_air, tone("B", 30.0)]).await;
    let studio = fixture.take("poste-A", LockHolderKind::Client, Duration::from_secs(300)).await;

    let process = fixture.start(true).await;
    wait_until("veille chaude", 5.0, || process.service.state() == ServerAirState::Standby).await;
    let token = studio.token.unwrap();
    assert!(fixture.locks().release(fixture.station, "poste-A", token).await.unwrap());
    wait_until("le serveur reprend sur la suite", 10.0, || process.current() == Some(ids[1])).await;
    let position = process.service.engine().current_position();
    assert!(
        position < TimeSpan::from_secs(1),
        "a son debut : personne ne l'a diffusee ({position:?})"
    );
    process.stop().await;
}
