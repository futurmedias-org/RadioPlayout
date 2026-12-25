//! Generation suivie en tache de fond (contrat 1.27) : portage de ce que `Scheduling/GenerationJobsTests.cs` prouve du suivi lui-meme (l'avancement heure par
//! heure et la plage d'heures sont avec `radio-server-core`).

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use radio_contracts::{DateTime, GenerationJobDto, GenerationJobState, GenerationRequestDto, GenerationStep, tracked_generation};
use radio_server_api::generation_jobs::{GenerationJobs, GenerationStart};
use radio_server_api::security::AuditService;
use radio_server_core::grid_time::find_time_zone;
use radio_server_core::scheduling::{SchedulingError, generation_lock};
use radio_server_data::{LogHourRow, ServerSettingRow, Station, params};
use tokio::time::timeout;

use crate::common::audit;
use crate::library_station::{LibraryStation, hours};
use crate::{MAIN, wait_until};

/// Mardi 10/11 00:00 a Paris.
pub fn from() -> DateTime {
    DateTime::utc(2026, 11, 9, 23, 0, 0)
}

/// Retient une generation au point voulu, jusqu'a ce que le test la relache (trente secondes au plus).
#[derive(Clone, Default)]
pub struct Hold(Arc<(Mutex<bool>, Condvar)>, Arc<AtomicBool>);

impl Hold {
    /// A appeler par le crochet d'avancement.
    pub fn wait(&self) {
        self.1.store(true, Ordering::SeqCst);
        let (open, bell) = &*self.0;
        let open = open.lock().unwrap();
        drop(bell.wait_timeout_while(open, Duration::from_secs(30), |open| !*open).unwrap());
    }

    pub fn entered(&self) -> bool {
        self.1.load(Ordering::SeqCst)
    }

    pub fn release(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }

    /// Retient chaque fois que `when` est vrai.
    pub fn on(&self, jobs: &GenerationJobs, when: impl Fn(&GenerationJobDto) -> bool + Send + Sync + 'static) {
        let hold = self.clone();
        jobs.set_progress_hook(Arc::new(move |job| {
            if when(job) {
                hold.wait();
            }
        }));
    }
}

struct World {
    st: LibraryStation,
    station: Station,
    jobs: GenerationJobs,
}

/// `n` heures de toutes les listes.
fn request(n: i64, seed: i32) -> GenerationRequestDto {
    GenerationRequestDto {
        from_utc: from(),
        to_utc: from() + hours(n),
        seed: Some(seed),
        all_lists: Some(true),
        ..Default::default()
    }
}

fn token(token: &str, request: GenerationRequestDto) -> GenerationRequestDto {
    GenerationRequestDto {
        job_token: Some(token.into()),
        ..request
    }
}

#[track_caller]
fn started(start: GenerationStart) -> (GenerationJobDto, bool) {
    match start {
        GenerationStart::Job { job, existing } => (job, existing),
        GenerationStart::Refused { refusal, .. } => panic!("generation refusee : {refusal}"),
    }
}

impl World {
    async fn new() -> Self {
        Self::with(|st| GenerationJobs::new(st.db(), AuditService::new(st.db()))).await
    }

    async fn with(jobs: impl FnOnce(&LibraryStation) -> GenerationJobs) -> Self {
        let st = LibraryStation::with_screens().await;
        let mut db = st.context();
        let station = db.query::<Station>().filter("`Id` = ?", params![st.id]).first().await;
        World {
            station: station.unwrap().unwrap(),
            jobs: jobs(&st),
            st,
        }
    }

    async fn start(&self, request: &GenerationRequestDto, user: &str, remote: Option<&str>) -> GenerationStart {
        self.jobs.start(&self.station, request, user, remote).await.unwrap()
    }

    async fn finished(&self, id: &str) -> GenerationJobDto {
        let done = timeout(Duration::from_secs(60), self.jobs.wait(id)).await;
        done.expect("la generation ne finit pas").unwrap()
    }

    async fn locks(&self) -> i64 {
        locks(&self.st).await
    }

    async fn hours_of(&self, filter: &str) -> i64 {
        self.st
            .context()
            .query::<LogHourRow>()
            .filter(filter, params![])
            .count()
            .await
            .unwrap()
    }
}

/// Verrous de generation tenus sur la station.
pub async fn locks(st: &LibraryStation) -> i64 {
    let mut db = st.context();
    let held = db
        .query::<ServerSettingRow>()
        .filter("`Key` = ?", params![generation_lock::key(st.id)]);
    held.count().await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_the_server_in_the_middle_of_a_long_list_stops_at_the_next_hour_and_releases_the_lock_at_once() {
    // 120 heures de la liste principale, arret a la cinquieme.
    let w = World::new().await;
    let (hold, last) = (Hold::default(), Arc::new(AtomicI32::new(0)));
    let (held, drawn) = (hold.clone(), last.clone());
    w.jobs.set_progress_hook(Arc::new(move |job| {
        if job.step == GenerationStep::Generating {
            drawn.fetch_max(job.hours_done, Ordering::SeqCst);
            if job.hours_done == 5 {
                held.wait();
            }
        }
    }));
    let main_only = GenerationRequestDto {
        all_lists: Some(false),
        ..request(5 * 24, 1)
    };
    let (job, _) = started(w.start(&main_only, "prog", None).await);
    assert_eq!(job.hours_total, 120);
    wait_until("la boucle des heures est atteinte", || hold.entered()).await;

    let begin = Instant::now();
    tokio::join!(w.jobs.dispose(), async { hold.release() });
    let elapsed = begin.elapsed();
    assert!(
        elapsed < Duration::from_secs(4),
        "l'arret est vu a l'heure suivante, pas a la fin de la liste : {elapsed:?}"
    );
    assert_eq!(last.load(Ordering::SeqCst), 5, "aucune heure n'est tiree apres l'ordre d'arret");
    let done = w.finished(&job.id).await;
    assert_eq!(done.state, GenerationJobState::Failed);
    let expected = "génération interrompue par l'arrêt du serveur ; rien n'a été écrit (« Liste principale » n'a pas été modifiée).";
    assert_eq!(done.error.as_deref(), Some(expected));
    assert_eq!(w.locks().await, 0, "le verrou est rendu avant la fin de l'attente d'arret");
    assert_eq!(w.hours_of("1 = 1").await, 0, "la transaction de la liste n'est pas validee");
    let rows = audit(w.st.db(), "log.generate").await;
    assert_eq!(rows.iter().map(|r| r.success).collect::<Vec<_>>(), [false]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_token_with_another_request_is_never_taken_for_the_first_generation() {
    let w = World::new().await;
    let (first, _) = started(w.start(&token("jeton", request(2, 1)), "prog", None).await);
    assert_eq!(w.finished(&first.id).await.state, GenerationJobState::Succeeded);
    let later = GenerationRequestDto {
        from_utc: from() + hours(2),
        to_utc: from() + hours(4),
        ..token("jeton", request(2, 1))
    };
    let (other, existing) = started(w.start(&later, "prog", None).await);
    assert!(!existing, "meme jeton, autre demande : une autre generation");
    assert_ne!(other.id, first.id);
    assert_eq!(other.request.from_utc, from() + hours(2));
    assert_eq!(w.finished(&other.id).await.state, GenerationJobState::Succeeded);
    let (replay, existing) = started(w.start(&later, "prog", None).await);
    assert_eq!(
        (replay.id, existing),
        (other.id, true),
        "meme jeton, meme demande : la meme generation"
    );
    w.jobs.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tracked_generation_runs_on_after_the_request_and_ends_with_its_report_and_one_audit_line() {
    let w = World::new().await;
    let hold = Hold::default();
    hold.on(&w.jobs, |j| {
        (j.step, j.list_index, j.hours_done) == (GenerationStep::Generating, 3, 14)
    });
    // La requete du poste finit ici (delai, mandataire, reseau) : la generation n'en depend pas.
    let (job, _) = started(w.start(&request(6, 1), "prog", Some("10.1.2.3")).await);
    assert_eq!((job.state, job.hours_total), (GenerationJobState::Running, 18));
    assert_eq!(job.requested_by, "prog");

    wait_until("la generation atteint la liste principale", || hold.entered()).await;
    let running = w.jobs.get(w.st.id, &job.id).unwrap();
    assert_eq!((running.state, running.hours_done), (GenerationJobState::Running, 14));
    assert_eq!(running.list_name.as_deref(), Some("Liste principale"));
    assert_eq!((running.list_index, running.list_count), (3, 3));
    let paris = find_time_zone(Some("Europe/Paris"));
    assert_eq!(
        tracked_generation::progress(&running, paris),
        "Liste principale (3/3) : 14 heures sur 18 · mar. 10/11 01:00"
    );

    hold.release();
    let done = w.finished(&job.id).await;
    assert_eq!(
        (done.state, done.hours_done, done.step),
        (GenerationJobState::Succeeded, 18, GenerationStep::Done)
    );
    let report = done.report.unwrap();
    assert_eq!(report.hours_generated, 18);
    let names: Vec<String> = report.lists.unwrap().into_iter().map(|l| l.name).collect();
    assert_eq!(names, ["Liste principale", "Écran pub H15", "Écran pub H45"]);
    assert!(done.finished_utc.is_some());
    let current = w.jobs.current(w.st.id).unwrap();
    assert_eq!(current.id, job.id, "la derniere generation reste lisible (poste qui revient)");
    assert!(w.jobs.running(w.st.id).is_none());
    assert_eq!(w.hours_of("1 = 1").await, 18);
    let rows = audit(w.st.db(), "log.generate").await;
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].user.as_str(), rows[0].success), ("prog", true));
    assert_eq!(rows[0].remote_address.as_deref(), Some("10.1.2.3"));
    let details = rows[0].details.as_deref().unwrap();
    let start = "toutes les listes 2026-11-09 23:00:00Z -> 2026-11-10 05:00:00Z : 18 h, ";
    assert!(details.starts_with(start), "{details}");
    assert_eq!(w.locks().await, 0, "le verrou est rendu");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_generation_is_refused_at_once_with_who_since_when_and_where_the_first_is() {
    let w = World::new().await;
    let hold = Hold::default();
    hold.on(&w.jobs, |j| (j.step, j.hours_done) == (GenerationStep::Generating, 4));
    let mine = token("poste-a", request(6, 1));
    let (first, _) = started(w.start(&mine, "prog", Some("10.1.2.3")).await);
    wait_until("la premiere generation tourne", || hold.entered()).await;

    let begin = Instant::now();
    let second = w.start(&token("poste-b", request(6, 2)), "mael", Some("10.9.9.9")).await;
    assert!(begin.elapsed() < Duration::from_secs(3), "le refus est immediat");
    let GenerationStart::Refused { refusal, running } = second else {
        panic!("generation refusee attendue")
    };
    assert_eq!(running.unwrap().id, first.id);
    let who = "Une génération est déjà en cours pour cette station : lancée par prog (10.1.2.3)";
    assert!(refusal.starts_with(&format!("{who} à ")), "{refusal}");
    assert!(
        refusal.contains(", 4 heures sur 18 (Écran pub H15). Attendez qu'elle se termine"),
        "{refusal}"
    );
    // Meme demande, meme jeton (reponse perdue, rejeu) : la meme generation, pas un refus.
    let (again, existing) = started(w.start(&mine, "prog", Some("10.1.2.3")).await);
    assert_eq!((again.id, existing), (first.id.clone(), true));
    // Les autres generations (nuit, ligne de commande, « Régénérer l'heure ») trouvent le verrou tenu.
    let elsewhere = generation_lock::acquire(w.st.db(), w.st.id, "génération automatique", Duration::from_millis(300)).await;
    match elsewhere.map(|_| ()) {
        Err(SchedulingError::GenerationBusy(text)) => assert!(text.contains("prog (10.1.2.3) depuis"), "{text}"),
        other => panic!("verrou tenu attendu, recu {other:?}"),
    }
    assert!(w.jobs.busy_text(&w.station).unwrap().starts_with(who));

    hold.release();
    assert_eq!(w.finished(&first.id).await.state, GenerationJobState::Succeeded);
    assert_eq!(w.jobs.busy_text(&w.station), None);
    let (third, _) = started(w.start(&request(1, 2), "mael", None).await);
    assert_eq!(w.finished(&third.id).await.state, GenerationJobState::Succeeded, "la suivante part");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lock_held_elsewhere_refuses_the_start_with_its_holder_and_nothing_runs() {
    let w = World::new().await;
    let lease = generation_lock::acquire(w.st.db(), w.st.id, "génération automatique", Duration::ZERO).await;
    let lease = lease.unwrap();
    let GenerationStart::Refused { refusal, running } = w.start(&request(2, 1), "prog", None).await else {
        panic!("generation refusee attendue")
    };
    lease.release().await;
    assert!(running.is_none(), "ce n'est pas une generation suivie");
    let expected = "Une génération est déjà en cours pour cette station (génération automatique depuis ";
    assert!(refusal.starts_with(expected), "{refusal}");
    assert!(w.jobs.current(w.st.id).is_none());
    assert_eq!(w.hours_of("1 = 1").await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_the_server_mid_way_keeps_the_written_lists_and_says_which() {
    let w = World::new().await;
    let hold = Hold::default();
    hold.on(&w.jobs, |j| (j.step, j.list_index) == (GenerationStep::Generating, 3));
    let (job, _) = started(w.start(&request(3, 1), "prog", None).await);
    wait_until("la liste principale commence", || hold.entered()).await;
    tokio::join!(w.jobs.dispose(), async { hold.release() });
    let done = w.finished(&job.id).await;
    assert_eq!(done.state, GenerationJobState::Failed);
    let expected = "génération interrompue par l'arrêt du serveur ; « Écran pub H15 », « Écran pub H45 » ont été écrites, « Liste principale » n'a pas été modifiée.";
    assert_eq!(done.error.as_deref(), Some(expected));
    assert_eq!(w.hours_of(&format!("`LogListId` <> {MAIN}")).await, 6);
    assert_eq!(
        w.hours_of(&format!("`LogListId` = {MAIN}")).await,
        0,
        "la transaction de la liste en cours n'est pas validee"
    );
    let rows = audit(w.st.db(), "log.generate").await;
    assert_eq!(rows.iter().map(|r| r.success).collect::<Vec<_>>(), [false]);
    assert_eq!(w.locks().await, 0, "le verrou est rendu, la nuit pourra generer");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_generation_that_does_not_stop_in_time_is_said_interrupted_and_its_lock_is_released_anyway() {
    // Ceinture : quoi qu'il arrive a la generation, l'arret du serveur ne laisse jamais le verrou pour une heure.
    let stop_wait = Duration::from_millis(200);
    let w = World::with(|st| GenerationJobs::with_stop_wait(st.db(), AuditService::new(st.db()), stop_wait)).await;
    let hold = Hold::default();
    hold.on(&w.jobs, |j| j.step == GenerationStep::Preparing);
    let (job, _) = started(w.start(&request(3, 1), "prog", None).await);
    wait_until("la generation est retenue", || hold.entered()).await;

    let begin = Instant::now();
    w.jobs.dispose().await;
    assert!(begin.elapsed() < Duration::from_secs(4), "{:?}", begin.elapsed());
    let done = timeout(Duration::from_secs(2), w.jobs.wait(&job.id)).await.unwrap().unwrap();
    assert_eq!(done.state, GenerationJobState::Failed);
    let error = done.error.unwrap();
    assert!(
        error.starts_with("génération interrompue par l'arrêt du serveur ; rien n'a été écrit"),
        "{error}"
    );
    assert_eq!(w.locks().await, 0, "le verrou est rendu meme si la generation tarde");
    hold.release();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let state = w.jobs.get(w.st.id, &job.id).map(|j| j.state);
    assert_eq!(state, Some(GenerationJobState::Failed), "l'etat final ne bouge plus");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_period_over_62_days_or_a_broken_hour_window_is_refused_before_anything_runs() {
    let w = World::new().await;
    let broken = GenerationRequestDto {
        hour_from: Some(9),
        hour_to: Some(6),
        ..request(24, 1)
    };
    let refusal = async |request| w.jobs.start(&w.station, &request, "prog", None).await.err().unwrap().to_string();
    assert_eq!(refusal(request(63 * 24, 1)).await, tracked_generation::TOO_LONG);
    refusal(broken).await;
    assert!(w.jobs.current(w.st.id).is_none());
    // 62 jours passent (un changement d'heure au milieu compte une heure de plus).
    let keep = GenerationRequestDto {
        overwrite: false,
        ..request(62 * 24 + 1, 1)
    };
    started(w.start(&keep, "prog", None).await);
    let begin = Instant::now();
    w.jobs.dispose().await;
    assert!(
        begin.elapsed() < Duration::from_secs(4),
        "l'arret du serveur l'interrompt : {:?}",
        begin.elapsed()
    );
}
