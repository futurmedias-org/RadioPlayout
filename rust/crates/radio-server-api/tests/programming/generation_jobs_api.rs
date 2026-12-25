//! Routes de la generation suivie, et l'ancienne route des postes 1.26 : portage de `Api/GenerationJobsApiTests.cs`.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use radio_contracts::{
    GenerationJobDto, GenerationJobState, GenerationReportDto, GenerationRequestDto, GenerationStep, api_error_codes as codes,
    tracked_generation,
};
use radio_server_api::generation_jobs::GenerationJobs;
use radio_server_data::{LogHourRow, params};
use serde_json::json;
use tokio::time::timeout;

use crate::common::wire::Answer;
use crate::common::{Http, audit};
use crate::generation_jobs::{Hold, from, locks};
use crate::library_station::{LibraryStation, hours};
use crate::{Desk, MAIN, S, at, body, wait_until};

struct World {
    st: LibraryStation,
    desk: Desk,
}

fn request(n: i64, seed: i32) -> GenerationRequestDto {
    GenerationRequestDto {
        from_utc: from(),
        to_utc: from() + hours(n),
        seed: Some(seed),
        all_lists: Some(true),
        ..Default::default()
    }
}

impl World {
    async fn new() -> Self {
        let st = LibraryStation::with_screens().await;
        World {
            desk: Desk::start(st.db()).await,
            st,
        }
    }

    fn jobs(&self) -> &GenerationJobs {
        &self.desk.api.services().generations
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

/// La generation suivie, une fois finie.
async fn poll(http: &Http, id: &str) -> GenerationJobDto {
    let limit = Instant::now() + Duration::from_secs(60);
    loop {
        let job: GenerationJobDto = http.get(&format!("{S}/log/generate/jobs/{id}")).await.dto();
        if job.state != GenerationJobState::Running {
            return job;
        }
        assert!(Instant::now() < limit, "la generation ne finit pas");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn accepted(answer: &Answer) -> GenerationJobDto {
    assert_eq!(answer.status, 202, "{}", answer.text());
    serde_json::from_slice(&answer.body).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tracked_generation_answers_at_once_then_reads_hour_by_hour_up_to_its_report() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = seen.clone();
    w.jobs().set_progress_hook(Arc::new(move |job| {
        into.lock().unwrap().push(job.hours_done);
        std::thread::sleep(Duration::from_millis(5));
    }));
    let mine = GenerationRequestDto {
        keep_manual: true,
        job_token: Some("poste-1".into()),
        ..request(24, 3)
    };
    let route = format!("{S}/log/generate/jobs");
    let started = accepted(&prog.post(&route, body(&mine)).await);
    assert_eq!(
        started.state,
        GenerationJobState::Running,
        "la requete rend la main sans attendre la fin"
    );
    assert_eq!((started.hours_total, started.list_count), (72, 3));
    assert_eq!(started.request.job_token.as_deref(), Some("poste-1"));
    assert_eq!(started.request.all_lists, Some(true));

    // Le meme jeton une seconde fois (reponse perdue) : la meme generation, 200.
    let replay: GenerationJobDto = prog.post(&route, body(&mine)).await.dto();
    assert_eq!(replay.id, started.id);

    let done = poll(&prog, &started.id).await;
    assert_eq!((done.state, done.hours_done), (GenerationJobState::Succeeded, 72));
    assert_eq!(done.report.unwrap().hours_generated, 72);
    {
        let seen = seen.lock().unwrap();
        assert!(seen.is_sorted() && seen.contains(&72), "{seen:?}");
    }
    let current: GenerationJobDto = prog.get(&format!("{route}/current")).await.dto();
    assert_eq!((current.id, current.state), (started.id.clone(), GenerationJobState::Succeeded));
    // Lire l'etat demande seulement de voir la programmation.
    let visitor = w.desk.login("visiteur").await;
    let read: GenerationJobDto = visitor.get(&format!("{route}/{}", started.id)).await.dto();
    assert_eq!(read.state, GenerationJobState::Succeeded);
    let rows = audit(w.st.db(), "log.generate").await;
    let who: Vec<(&str, bool)> = rows.iter().map(|r| (r.user.as_str(), r.success)).collect();
    assert_eq!(who, [("prog", true)], "l'audit est ecrit une fois, par la generation");
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn while_a_generation_runs_every_other_generation_is_refused_at_once_with_the_stable_code() {
    let w = World::new().await;
    // Retenue entre deux listes, hors transaction : la base SQLite des tests n'a qu'un ecrivain a la fois.
    let hold = Hold::default();
    hold.on(w.jobs(), |j| (j.step, j.list_index) == (GenerationStep::Preparing, 2));
    let (prog, mael) = (w.desk.login("prog").await, w.desk.login("mael").await);
    let route = format!("{S}/log/generate/jobs");
    let started = accepted(&prog.post(&route, body(&request(24, 1))).await);
    wait_until("generation retenue", || hold.entered()).await;

    let running: GenerationJobDto = mael.get(&format!("{route}/current")).await.dto();
    assert_eq!((&running.id, running.state), (&started.id, GenerationJobState::Running));
    assert_eq!((running.hours_done, running.requested_by.as_str()), (24, "prog"));
    let one_hour = format!("{S}/log/hours/{}/regenerate?list=0", at(from() + hours(5)));
    for (target, body) in [
        (route, body(&request(24, 1))),
        (format!("{S}/log/generate"), body(&request(24, 1))),
        (one_hour, json!({})),
    ] {
        let begin = Instant::now();
        let refused = mael.post(&target, body).await.refusal(409);
        assert!(
            begin.elapsed() < Duration::from_secs(4),
            "le refus arrive bien avant le delai d'un poste : {target}"
        );
        assert_eq!(refused.code.as_deref(), Some(codes::GENERATION_BUSY), "{target}");
        let reason = refused.detail.unwrap();
        assert!(
            reason.starts_with("Une génération est déjà en cours pour cette station : lancée par prog (")
                && reason.contains("24 heures sur 72"),
            "{target} : {reason}"
        );
    }
    hold.release();
    assert_eq!(poll(&prog, &started.id).await.state, GenerationJobState::Succeeded);
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_1_26_post_keeps_the_old_route_and_its_report() {
    let w = World::new().await;
    let old = w.desk.login("prog").await.with("X-Radio-Contract", "1.26");
    let report: GenerationReportDto = old.post(&format!("{S}/log/generate"), body(&request(4, 2))).await.dto();
    assert_eq!((report.hours_generated, report.lists.map(|l| l.len())), (12, Some(3)));
    let rows = audit(w.st.db(), "log.generate").await;
    assert_eq!(rows.len(), 1);
    let details = rows[0].details.as_deref().unwrap();
    let start = "toutes les listes 2026-11-09 23:00:00Z -> 2026-11-10 03:00:00Z : 12 h, ";
    assert!(details.starts_with(start), "{details}");
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_post_that_gives_up_after_its_delay_does_not_stop_the_generation_which_ends_and_writes_its_audit() {
    // Le poste abandonne au bout de son delai (ici 500 ms au lieu de 15 s), la generation, elle, tourne encore.
    let w = World::new().await;
    let hold = Hold::default();
    hold.on(w.jobs(), |j| (j.step, j.hours_done) == (GenerationStep::Generating, 10));
    let old = w.desk.login("prog").await.with("X-Radio-Contract", "1.26");
    let target = format!("{S}/log/generate");
    let mut call = Box::pin(old.post(&target, body(&request(24, 2))));
    tokio::select! {
        _ = &mut call => panic!("la generation est retenue"),
        () = wait_until("generation retenue", || hold.entered()) => {}
    }
    assert!(timeout(Duration::from_millis(500), &mut call).await.is_err());
    drop(call);
    hold.release();
    let station = w.st.id;
    let ended = || w.jobs().current(station).is_some_and(|j| j.state != GenerationJobState::Running);
    wait_until("la generation va au bout", ended).await;
    assert_eq!(w.jobs().current(station).unwrap().state, GenerationJobState::Succeeded);
    assert_eq!(w.hours_of("1 = 1").await, 72, "toutes les heures sont ecrites");
    let rows = audit(w.st.db(), "log.generate").await;
    assert_eq!(rows.iter().map(|r| r.success).collect::<Vec<_>>(), [true]);
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_generation_is_a_written_404_and_no_generation_is_a_204() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    assert_eq!(prog.get(&format!("{S}/log/generate/jobs/current")).await.status, 204);
    let unknown = prog.get(&format!("{S}/log/generate/jobs/0123456789abcdef")).await.refusal(404);
    assert_eq!(
        unknown.error, "génération inconnue",
        "la route existe, la generation non (serveur redemarre)"
    );
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_the_server_during_a_generation_is_quick_and_leaves_no_lock() {
    // L'arret de l'API passe avant celui de l'antenne dans la marge de Kubernetes (30 s) : une generation en cours, et un poste 1.26 qui l'attend dans sa
    // requete, ne doivent pas le retenir.
    let w = World::new().await;
    let hold = Hold::default();
    hold.on(w.jobs(), |j| (j.step, j.list_index) == (GenerationStep::Generating, 3));
    let old = w.desk.login("prog").await.with("X-Radio-Contract", "1.26");
    let waiting = tokio::spawn(async move { old.post(&format!("{S}/log/generate"), body(&request(3 * 24, 2))).await.status });
    wait_until("la liste principale est en cours", || hold.entered()).await;

    let begin = Instant::now();
    tokio::join!(w.desk.stop(), async { hold.release() });
    let elapsed = begin.elapsed();
    // Moins d'une seconde seul ; la marge est pour une machine chargee.
    assert!(elapsed < Duration::from_secs(4), "arret complet de l'API en {elapsed:?}");
    assert_eq!(locks(&w.st).await, 0, "la nuit et le chargement des heures vides pourront generer");
    let mut db = w.st.context();
    let main = db.query::<LogHourRow>().filter("`LogListId` = ?", params![MAIN]).count().await;
    assert_eq!(main.unwrap(), 0, "la liste en cours n'est pas ecrite");
    // Le poste qui attendait apprend que la generation s'est arretee, ou sa liaison est fermee par l'arret.
    if let Ok(status) = waiting.await {
        assert_eq!(status, 500);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn more_than_62_days_is_a_written_400_on_both_routes() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    for route in [format!("{S}/log/generate/jobs"), format!("{S}/log/generate")] {
        let refused = prog.post(&route, body(&request(70 * 24, 1))).await.refusal(400);
        assert_eq!(refused.detail.as_deref(), Some(tracked_generation::TOO_LONG), "{route}");
    }
    assert!(w.jobs().current(w.st.id).is_none(), "rien n'est lance");
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn starting_a_generation_needs_the_right_to_generate() {
    let w = World::new().await;
    let visitor = w.desk.login("visiteur").await;
    let refused = visitor
        .post(&format!("{S}/log/generate/jobs"), body(&request(1, 1)))
        .await
        .refusal(403);
    assert_eq!(refused.code.as_deref(), Some(codes::PERMISSION_DENIED));
    w.desk.stop().await;
}
