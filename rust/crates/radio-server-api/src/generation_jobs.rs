//! Porte de `GenerationJobs.cs`.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::TimeDelta;
use radio_contracts::{
    DateTime, DateTimeKind, GenerationJobDto, GenerationJobState, GenerationReportDto, GenerationRequestDto, GenerationStep,
    schedule_conflict_text, tracked_generation,
};
use radio_server_core::CoreError;
use radio_server_core::grid_time::{find_time_zone, floor_hour};
use radio_server_core::scheduling::SchedulingError;
use radio_server_core::scheduling::generation_lock::{self, GenerationLease};
use radio_server_core::scheduling::grid_resolver;
use radio_server_core::scheduling::scheduling_service::{GenerationOptions, GenerationStepReport, SchedulingService, holder};
use radio_server_data::{RadioDb, Station};
use tokio::sync::{Mutex, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::security::AuditService;
use crate::support::Lock;

/// Issue d'une demande : la generation lancee (ou retrouvee par son jeton : `existing`), ou le refus, avec la generation suivie en cours quand c'est elle qui
/// occupe la station (`None` : verrou tenu par la nuit, la ligne de commande, « Régénérer l'heure »…).
pub enum GenerationStart {
    Job {
        job: GenerationJobDto,
        existing: bool,
    },
    Refused {
        refusal: String,
        running: Option<GenerationJobDto>,
    },
}

/// Appele a chaque avancement, sur la tache de la generation.
pub type ProgressHook = Arc<dyn Fn(&GenerationJobDto) + Send + Sync>;

/// Generations suivies en tache de fond (contrat 1.27) : la requete qui lance rend la main tout de suite, le poste relit l'etat. La generation ne depend que de
/// l'arret du serveur, jamais de la requete qui l'a lancee. Une seule a la fois par station : le verrou de generation est pris avant de rendre la main, si bien
/// qu'une seconde demande, d'ou qu'elle vienne, est refusee tout de suite et en clair. L'audit log.generate est ecrit a la fin, reussie ou non. L'etat vit en
/// memoire ; une generation terminee reste lisible [`KEEP_FINISHED`](Self::KEEP_FINISHED).
pub struct GenerationJobs {
    shared: Arc<Shared>,
    /// Un lancement a la fois par station.
    starts: Lock<HashMap<i32, Arc<Mutex<()>>>>,
    stop_wait: Duration,
    disposed: AtomicBool,
}

struct Shared {
    db: RadioDb,
    scheduling: SchedulingService,
    audit: AuditService,
    jobs: Lock<Vec<Arc<Job>>>,
    hook: Lock<Option<ProgressHook>>,
    stop: CancellationToken,
}

struct Job {
    id: String,
    station_id: i32,
    token: Option<String>,
    state: Lock<JobState>,
    /// Verrou tenu par cette generation, rendu a sa fin, ou par l'arret du serveur si elle tarde.
    lease: Lock<Option<GenerationLease>>,
    done: watch::Sender<Option<GenerationJobDto>>,
}

struct JobState {
    snapshot: GenerationJobDto,
    lists: Vec<Option<String>>,
    written: usize,
}

fn all_lists(request: &GenerationRequestDto) -> String {
    match request.generates_all_lists() {
        true => "toutes les listes".to_owned(),
        false => format!("liste {}", request.log_list_id),
    }
}

/// « 2026-12-25 08:00:00Z ».
fn stamp(at: DateTime) -> String {
    at.naive().format("%Y-%m-%d %H:%M:%SZ").to_string()
}

fn int(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

impl Job {
    fn snapshot(&self) -> GenerationJobDto {
        self.state.lock().snapshot.clone()
    }

    fn is_running(&self) -> bool {
        self.state.lock().snapshot.state == GenerationJobState::Running
    }

    fn report(&self, r: GenerationStepReport) -> Option<GenerationJobDto> {
        let mut state = self.state.lock();
        // Deja dite finie (arret du serveur) : plus rien ne bouge.
        if state.snapshot.state != GenerationJobState::Running {
            return None;
        }
        if state.lists.len() < r.list_index {
            state.lists.resize(r.list_index, None);
        }
        if let (Some(place), Some(name)) = (r.list_index.checked_sub(1), &r.list_name) {
            state.lists[place] = Some(name.clone());
        }
        state.written = state.written.max(r.lists_written);
        let now = &mut state.snapshot;
        now.step = r.step;
        now.hours_done = int(r.hours_done);
        now.hours_total = int(r.hours_total);
        now.list_index = int(r.list_index);
        now.list_count = int(r.list_count);
        if r.list_name.is_some() {
            now.list_name = r.list_name;
        }
        if r.hour_utc.is_some() {
            now.hour_utc = r.hour_utc;
        }
        Some(now.clone())
    }

    /// Ce qui est ecrit pour de bon quand la generation s'arrete en route : les listes dont la transaction est validee.
    fn written(&self) -> String {
        let state = self.state.lock();
        let names: Vec<&str> = state
            .lists
            .iter()
            .take(state.written)
            .map(|name| name.as_deref().unwrap_or("une liste"))
            .collect();
        let current = state
            .snapshot
            .list_name
            .as_deref()
            .filter(|name| !names.contains(name) && state.snapshot.step != GenerationStep::Finishing);
        let done = match names.as_slice() {
            [] => {
                return match current {
                    None => "rien n'a été écrit".to_owned(),
                    Some(current) => format!("rien n'a été écrit (« {current} » n'a pas été modifiée)"),
                };
            }
            [name] => format!("« {name} » a été écrite"),
            names => {
                let names: Vec<_> = names.iter().map(|n| format!("« {n} »")).collect();
                format!("{} ont été écrites", names.join(", "))
            }
        };
        match current {
            None => done,
            Some(current) => format!("{done}, « {current} » n'a pas été modifiée"),
        }
    }

    /// Etat final, une seule fois : une generation deja dite finie le reste.
    fn finish(&self, outcome: Result<GenerationReportDto, String>) -> GenerationJobDto {
        let mut state = self.state.lock();
        let now = &mut state.snapshot;
        if now.state == GenerationJobState::Running {
            now.finished_utc = Some(DateTime::utc_now());
            match outcome {
                Ok(report) => {
                    now.state = GenerationJobState::Succeeded;
                    now.step = GenerationStep::Done;
                    now.hours_done = now.hours_total;
                    now.report = Some(report);
                }
                Err(error) => {
                    now.state = GenerationJobState::Failed;
                    now.error = Some(error);
                }
            }
        }
        now.clone()
    }

    async fn release(&self) {
        let lease = self.lease.lock().take();
        if let Some(lease) = lease {
            lease.release().await;
        }
    }
}

impl GenerationJobs {
    /// Attente du verrou de generation au lancement : moins que le delai ordinaire d'un poste (15 s), pour que le refus arrive avant lui.
    pub const START_LOCK_WAIT: Duration = Duration::from_secs(5);
    /// Une generation terminee reste lisible ce temps-la.
    pub const KEEP_FINISHED: TimeDelta = TimeDelta::hours(1);
    /// Ce que l'arret du serveur laisse a la generation en cours ; au-dela, son verrou est rendu quand meme.
    pub const DEFAULT_STOP_WAIT: Duration = Duration::from_secs(5);

    pub fn new(db: &RadioDb, audit: AuditService) -> Self {
        Self::with_stop_wait(db, audit, Self::DEFAULT_STOP_WAIT)
    }

    pub fn with_stop_wait(db: &RadioDb, audit: AuditService, stop_wait: Duration) -> Self {
        Self {
            shared: Arc::new(Shared {
                db: db.clone(),
                scheduling: SchedulingService::new(db.clone()),
                audit,
                jobs: Lock::default(),
                hook: Lock::default(),
                stop: CancellationToken::new(),
            }),
            starts: Lock::default(),
            stop_wait,
            disposed: AtomicBool::new(false),
        }
    }

    /// Un test peut ainsi retenir une generation a une etape pour la regarder tourner.
    pub fn set_progress_hook(&self, hook: ProgressHook) {
        *self.shared.hook.lock() = Some(hook);
    }

    /// La generation `id` de la station ; `None` si elle est inconnue (autre station, serveur redemarre, oubliee).
    pub fn get(&self, station_id: i32, id: &str) -> Option<GenerationJobDto> {
        self.purge();
        let jobs = self.shared.jobs.lock();
        jobs.iter().find(|j| j.id == id && j.station_id == station_id).map(|j| j.snapshot())
    }

    /// La generation suivie en cours pour la station, sinon la derniere terminee.
    pub fn current(&self, station_id: i32) -> Option<GenerationJobDto> {
        self.purge();
        let jobs = self.shared.jobs.lock();
        let mine = jobs.iter().filter(|j| j.station_id == station_id).map(|j| j.snapshot());
        mine.max_by_key(|j| (j.state == GenerationJobState::Running, j.finished_utc))
    }

    /// La generation suivie en cours pour la station.
    pub fn running(&self, station_id: i32) -> Option<GenerationJobDto> {
        let jobs = self.shared.jobs.lock();
        jobs.iter()
            .find(|j| j.station_id == station_id && j.is_running())
            .map(|j| j.snapshot())
    }

    /// Refus d'une seconde generation pendant une generation suivie (heure de la station) ; `None` si rien ne tourne.
    pub fn busy_text(&self, station: &Station) -> Option<String> {
        let running = self.running(station.id)?;
        Some(tracked_generation::busy(
            &running,
            find_time_zone(Some(&station.time_zone)),
            DateTime::utc_now(),
        ))
    }

    /// Lance une generation suivie : refusee si une generation tourne deja pour la station, suivie ou non ; retrouvee si le poste renvoie la meme demande avec le
    /// meme jeton. [`CoreError::Argument`] : periode trop longue, plage d'heures invalide.
    pub async fn start(
        &self,
        station: &Station,
        request: &GenerationRequestDto,
        user: &str,
        remote: Option<&str>,
    ) -> Result<GenerationStart, CoreError> {
        let from = floor_hour(request.from_utc.with_kind(DateTimeKind::Utc));
        let to = request.to_utc.with_kind(DateTimeKind::Utc);
        // Une heure de plus : changement d'heure.
        if to - from > TimeDelta::days(tracked_generation::MAX_DAYS.into()) + TimeDelta::hours(1) {
            return Err(CoreError::Argument(tracked_generation::TOO_LONG.to_owned()));
        }
        let window = tracked_generation::window(request).map_err(|e| CoreError::Argument(e.to_string()))?;
        let all = request.generates_all_lists();
        let normalized = GenerationRequestDto {
            from_utc: from,
            to_utc: to,
            all_lists: Some(all),
            hour_from: window.map(|w| w.0),
            hour_to: window.map(|w| w.1),
            ..request.clone()
        };
        let gate = Arc::clone(self.starts.lock().entry(station.id).or_default());
        let _gate = gate.lock().await;

        // Meme jeton et meme demande : la meme generation (reponse perdue, rejeu).
        let token = request.job_token.clone().filter(|token| !token.is_empty());
        if token.is_some() {
            let jobs = self.shared.jobs.lock();
            let same = jobs
                .iter()
                .find(|j| j.station_id == station.id && j.token == token && same_request(&j.state.lock().snapshot.request, &normalized));
            if let Some(same) = same {
                return Ok(GenerationStart::Job {
                    job: same.snapshot(),
                    existing: true,
                });
            }
        }
        let tz = find_time_zone(Some(&station.time_zone));
        if let Some(running) = self.running(station.id) {
            return Ok(GenerationStart::Refused {
                refusal: tracked_generation::busy(&running, tz, DateTime::utc_now()),
                running: Some(running),
            });
        }
        let options = GenerationOptions {
            overwrite: request.overwrite,
            seed: request.seed,
            log_list_id: request.log_list_id,
            keep_manual: request.keep_manual,
            requested_by: Some(user.to_owned()),
            requested_from: remote.map(str::to_owned),
            all_lists: all,
            local_hours: window,
            ..GenerationOptions::default()
        };
        let shared = &self.shared;
        let lease = match generation_lock::acquire(&shared.db, station.id, &holder(&options), Self::START_LOCK_WAIT).await {
            Ok(lease) => lease,
            Err(SchedulingError::GenerationBusy(refusal)) => return Ok(GenerationStart::Refused { refusal, running: None }),
            Err(error) => return Err(error.into()),
        };
        let lists = match shared.scheduling.lists(station.id).await {
            Ok(lists) => lists,
            Err(error) => {
                lease.release().await;
                return Err(error);
            }
        };
        let list_count = if all { lists.len() } else { 1 };
        let first_list = match all {
            true => lists.iter().find(|l| !l.is_main()).or(lists.first()),
            false => lists.iter().find(|l| l.id == request.log_list_id),
        };
        let hours = grid_resolver::hour_starts(from, to)
            .filter(|h| tracked_generation::in_window(*h, tz, window))
            .count();
        let job = Arc::new(Job {
            id: Uuid::new_v4().simple().to_string(),
            station_id: station.id,
            token,
            state: Lock::new(JobState {
                snapshot: GenerationJobDto {
                    id: String::new(),
                    station_id: station.id,
                    state: GenerationJobState::Running,
                    requested_by: user.to_owned(),
                    requested_from: remote.map(str::to_owned),
                    started_utc: DateTime::utc_now(),
                    finished_utc: None,
                    request: normalized,
                    step: GenerationStep::Preparing,
                    hours_total: int(hours * list_count),
                    hours_done: 0,
                    list_name: first_list.map(|l| l.name.clone()),
                    list_index: 1,
                    list_count: int(list_count),
                    hour_utc: None,
                    report: None,
                    error: None,
                },
                lists: Vec::new(),
                written: 0,
            }),
            lease: Lock::new(Some(lease)),
            done: watch::Sender::new(None),
        });
        job.state.lock().snapshot.id = job.id.clone();
        shared.jobs.lock().push(Arc::clone(&job));
        let snapshot = job.snapshot();
        tracing::info!(
            "Génération suivie {} station {} lancée par {user} ({}) : {} {} -> {}, {} heure(s) à parcourir",
            job.id,
            station.code,
            remote.unwrap_or("?"),
            all_lists(&snapshot.request),
            stamp(from),
            stamp(to),
            snapshot.hours_total
        );
        tokio::spawn(run(Arc::clone(shared), job, station.code.clone(), options));
        Ok(GenerationStart::Job {
            job: snapshot,
            existing: false,
        })
    }

    /// Attend la fin d'une generation ; abandonner l'attente n'arrete jamais la generation.
    pub async fn wait(&self, id: &str) -> Result<GenerationJobDto, CoreError> {
        let job = self.shared.jobs.lock().iter().find(|j| j.id == id).cloned();
        let job = job.ok_or_else(|| CoreError::NotFound(id.to_owned()))?;
        let mut done = job.done.subscribe();
        let last = done.wait_for(Option::is_some).await;
        Ok(last.ok().and_then(|last| last.clone()).unwrap_or_else(|| job.snapshot()))
    }

    fn purge(&self) {
        let limit = DateTime::utc_now() - Self::KEEP_FINISHED;
        self.shared
            .jobs
            .lock()
            .retain(|j| j.state.lock().snapshot.finished_utc.is_none_or(|done| done >= limit));
    }

    /// Arret du serveur : la generation en cours est interrompue et rend son verrou. Un verrou laisse pour une heure (son bail) refuserait les generations
    /// suivantes et le remplissage des heures vides avant leur chargement.
    pub async fn dispose(&self) {
        if self.disposed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.shared.stop.cancel();
        let jobs = self.shared.jobs.lock().clone();
        let deadline = Instant::now() + self.stop_wait;
        for job in jobs {
            let mut done = job.done.subscribe();
            if tokio::time::timeout_at(deadline, done.wait_for(Option::is_some)).await.is_ok() {
                continue;
            }
            let last = job.finish(Err(format!("génération interrompue par l'arrêt du serveur ; {}.", job.written())));
            tracing::warn!(
                "Génération suivie {} : pas finie {:.0} s après l'ordre d'arrêt, verrou rendu",
                job.id,
                self.stop_wait.as_secs_f64()
            );
            job.release().await;
            job.done.send_replace(Some(last));
        }
    }
}

impl Drop for GenerationJobs {
    fn drop(&mut self) {
        self.shared.stop.cancel();
    }
}

/// La meme demande, jeton mis a part.
fn same_request(a: &GenerationRequestDto, b: &GenerationRequestDto) -> bool {
    let bare = |r: &GenerationRequestDto| GenerationRequestDto {
        job_token: None,
        ..r.clone()
    };
    bare(a) == bare(b)
}

async fn generate(
    shared: Arc<Shared>,
    job: Arc<Job>,
    mut options: GenerationOptions,
) -> std::result::Result<GenerationReportDto, SchedulingError> {
    let hook = shared.hook.lock().clone();
    let (from, to) = {
        let state = job.state.lock();
        (state.snapshot.request.from_utc, state.snapshot.request.to_utc)
    };
    let station_id = job.station_id;
    options.progress = Some(Arc::new(move |report| {
        if let (Some(now), Some(hook)) = (job.report(report), &hook) {
            hook(&now);
        }
    }));
    // L'arret est vu ici a chaque heure, sans attendre que `run` se reveille : aucune heure n'est tiree apres. `run` finit la tache.
    tokio::select! {
        biased;
        () = shared.stop.cancelled() => std::future::pending().await,
        report = shared.scheduling.generate_held(station_id, from, to, &options) => report,
    }
}

async fn run(shared: Arc<Shared>, job: Arc<Job>, station: String, options: GenerationOptions) {
    let started = Instant::now();
    // Dans sa propre tache : une panique y reste, et le verrou est rendu.
    let mut work = tokio::spawn(generate(Arc::clone(&shared), Arc::clone(&job), options));
    // Seul l'arret du serveur l'interrompt.
    let outcome = tokio::select! {
        biased;
        done = &mut work => match done {
            Ok(Ok(report)) => Ok(report),
            Ok(Err(error)) => Err(error.to_string()),
            Err(failure) => {
                tracing::error!("Génération suivie {} : {failure}", job.id);
                Err("erreur interne".to_owned())
            }
        },
        () = shared.stop.cancelled() => {
            work.abort();
            let _ = work.await;
            Err("génération interrompue par l'arrêt du serveur".to_owned())
        }
    };
    let seconds = started.elapsed().as_secs_f64();
    let secs = format!("{seconds:.1}").replace('.', ",");
    let request = job.snapshot();
    let (by, remote, request) = (request.requested_by, request.requested_from, request.request);
    let window = match (request.hour_from, request.hour_to) {
        (Some(from), Some(to)) => format!(", de {from:02}:00 à {:02}:00 chaque jour", to + 1),
        _ => String::new(),
    };
    let scope = format!(
        "{} {} -> {}{window}",
        all_lists(&request),
        stamp(request.from_utc),
        stamp(request.to_utc)
    );
    let outcome = outcome.map_err(|why| {
        let error = format!("{why} ; {}.", job.written());
        tracing::warn!(
            "Génération suivie {} station {station} interrompue après {seconds:.1} s : {error}",
            job.id
        );
        error
    });
    let details = match &outcome {
        Ok(report) => {
            tracing::info!(
                "Génération suivie {} station {station} terminée en {seconds:.1} s : {}",
                job.id,
                schedule_conflict_text::describe(report)
            );
            format!("{scope} : {} h, {} erreur(s) en {secs} s", report.hours_generated, report.errors())
        }
        Err(error) => format!("{scope} : interrompue après {secs} s : {error}"),
    };
    let ok = outcome.is_ok();
    shared
        .audit
        .write(&by, "log.generate", Some(job.station_id), Some(&details), remote.as_deref(), ok)
        .await;
    // L'etat final d'abord, le verrou ensuite : une nouvelle demande qui suit de pres attend le verrou quelques millisecondes, jamais un faux « en cours ».
    let last = job.finish(outcome);
    job.release().await;
    job.done.send_replace(Some(last));
}
