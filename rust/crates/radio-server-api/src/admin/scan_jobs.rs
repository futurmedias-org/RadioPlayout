//! Porte de `Admin/ScanJobs.cs` : scans de mediatheque lances depuis l'administration (ADR-0044), en tache de fond, un a la fois par station, avec le meme
//! scanner que `radio-server scan` sur les racines actives. Chaque passage laisse sa ligne dans `ScanRuns` ; l'etat en cours vit en memoire, perdu au
//! redemarrage comme le scan lui-meme. Jamais sur le chemin de l'antenne.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use radio_audio::CancellationToken;
use radio_audio::analysis::AudioAnalyzer;
use radio_contracts::DateTime;
use radio_server_core::administration::MediaAdminService;
use radio_server_data::scanning::{MediaScanner, ScanError, ScanOptions, ScanProgress, ScanProgressCallback};
use radio_server_data::{DbError, RadioDb, ScanRoot};
use radio_server_encoders::BoxFuture;

use crate::support::Lock;

/// Attente avant chaque scan, pour les tests.
pub type BeforeScan = Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>;

/// Etat d'un scan lance depuis l'administration.
#[derive(Clone, Debug)]
pub struct ScanJobStatus {
    pub started_by: String,
    pub started_utc: DateTime,
    pub finished_utc: Option<DateTime>,
    pub analyze: bool,
    pub roots_done: usize,
    pub roots_total: usize,
    pub current_root: Option<String>,
    pub seen: i32,
    pub added: i32,
    pub updated: i32,
    pub duplicates: i32,
    pub errors: i32,
    pub current_file: Option<String>,
    pub error: Option<String>,
    pub cancelled: bool,
}

impl ScanJobStatus {
    pub fn running(&self) -> bool {
        self.finished_utc.is_none()
    }
}

struct Job {
    station_code: String,
    cancel: CancellationToken,
    /// Les racines terminees ; ce que lit la racine en cours est a part.
    status: Lock<ScanJobStatus>,
    progress: Lock<Option<ScanProgress>>,
}

impl Job {
    fn running(&self) -> bool {
        self.status.lock().running()
    }
}

pub struct ScanJobs {
    db: RadioDb,
    analyzer: Option<Arc<AudioAnalyzer>>,
    before_scan: Option<BeforeScan>,
    jobs: Lock<HashMap<i32, Arc<Job>>>,
}

const ALREADY_RUNNING: &str = "Un scan est déjà en cours pour cette station.";

impl ScanJobs {
    pub fn new(db: &RadioDb, analyzer: Option<Arc<AudioAnalyzer>>, before_scan: Option<BeforeScan>) -> Self {
        Self {
            db: db.clone(),
            analyzer,
            before_scan,
            jobs: Lock::default(),
        }
    }

    /// L'analyse (sonie, marqueurs, forme d'onde) est possible : FFmpeg a ete trouve.
    pub fn can_analyze(&self) -> bool {
        self.analyzer.is_some()
    }

    pub fn status(&self, station_id: i32) -> Option<ScanJobStatus> {
        let job = self.jobs.lock().get(&station_id).cloned()?;
        let mut status = job.status.lock().clone();
        if let Some(progress) = &*job.progress.lock() {
            status.seen += progress.seen;
            status.added += progress.added;
            status.updated += progress.updated;
            status.duplicates += progress.duplicates;
            status.errors += progress.errors;
            status.current_file = progress.current_file.clone().filter(|_| status.running());
        }
        Some(status)
    }

    /// Lance un scan des racines actives. Refus ecrit, et rien ne change, si un scan tourne deja pour cette station ou s'il n'y a aucune racine active.
    pub async fn start(&self, station_id: i32, station_code: &str, user: &str) -> Result<Result<String, &'static str>, DbError> {
        let busy = |jobs: &HashMap<i32, Arc<Job>>| jobs.get(&station_id).is_some_and(|j| j.running());
        if busy(&self.jobs.lock()) {
            return Ok(Err(ALREADY_RUNNING));
        }
        let roots = MediaAdminService::new(&self.db).enabled_roots(station_id).await?;
        if roots.is_empty() {
            return Ok(Err("Aucune racine active : ajoutez ou réactivez une racine de scan d'abord."));
        }
        let analyze = self.can_analyze();
        let total = roots.len();
        let job = Arc::new(Job {
            station_code: station_code.to_owned(),
            cancel: CancellationToken::new(),
            status: Lock::new(ScanJobStatus {
                started_by: user.to_owned(),
                started_utc: DateTime::utc_now(),
                finished_utc: None,
                analyze,
                roots_done: 0,
                roots_total: total,
                current_root: None,
                seen: 0,
                added: 0,
                updated: 0,
                duplicates: 0,
                errors: 0,
                current_file: None,
                error: None,
                cancelled: false,
            }),
            progress: Lock::default(),
        });
        {
            let mut jobs = self.jobs.lock();
            if busy(&jobs) {
                return Ok(Err(ALREADY_RUNNING));
            }
            jobs.insert(station_id, job.clone());
        }
        let scanner = MediaScanner::new(self.db.clone(), self.analyzer.clone());
        tokio::spawn(run(Running(job), scanner, roots, self.before_scan.clone()));
        let note = if analyze { "" } else { " (sans analyse : FFmpeg introuvable)" };
        Ok(Ok(format!("Scan lancé sur {total} racine(s){note}.")))
    }

    /// Demande l'arret du scan en cours : la racine en cours s'arrete proprement. Faux s'il n'y en a pas.
    pub fn cancel(&self, station_id: i32) -> bool {
        let Some(job) = self.jobs.lock().get(&station_id).cloned().filter(|j| j.running()) else {
            return false;
        };
        job.status.lock().cancelled = true;
        job.cancel.cancel();
        true
    }
}

/// Le serveur s'arrete : les scans aussi, a leur prochain fichier.
impl Drop for ScanJobs {
    fn drop(&mut self) {
        for job in self.jobs.lock().values() {
            job.cancel.cancel();
        }
    }
}

/// Un scan qui se termine, panique comprise, laisse la place au suivant.
struct Running(Arc<Job>);

impl Drop for Running {
    fn drop(&mut self) {
        let mut status = self.0.status.lock();
        status.current_root = None;
        status.finished_utc = Some(DateTime::utc_now());
    }
}

async fn run(running: Running, scanner: MediaScanner, roots: Vec<ScanRoot>, before_scan: Option<BeforeScan>) {
    let job = &running.0;
    if let Some(wait) = before_scan {
        tokio::select! {
            () = wait() => {}
            () = canceled(&job.cancel) => {}
        }
    }
    let options = ScanOptions {
        analyze: job.status.lock().analyze,
        ..Default::default()
    };
    for root in roots {
        if job.cancel.is_canceled() {
            job.status.lock().cancelled = true;
            return;
        }
        job.status.lock().current_root = Some(root.path.clone());
        let seen = job.clone();
        let progress: ScanProgressCallback = Arc::new(move |p| *seen.progress.lock() = Some(p));
        let result = scanner.scan(&root, &options, Some(progress), &job.cancel).await;
        let read = job.progress.lock().take();
        let mut status = job.status.lock();
        match result {
            Ok(run) => {
                status.seen += run.files_seen;
                status.added += run.added;
                status.updated += run.updated;
                status.duplicates += run.duplicates;
                status.errors += run.errors;
                status.roots_done += 1;
                tracing::info!(
                    "Scan {} {} (administration web, {}) : {} fichiers, +{} ~{}, {} erreur(s)",
                    job.station_code,
                    root.path,
                    status.started_by,
                    run.files_seen,
                    run.added,
                    run.updated,
                    run.errors
                );
            }
            Err(failure) => {
                // La racine interrompue compte pour ce qu'elle a lu.
                if let Some(read) = read {
                    status.seen += read.seen;
                    status.added += read.added;
                    status.updated += read.updated;
                    status.duplicates += read.duplicates;
                    status.errors += read.errors;
                }
                if let ScanError::Canceled = failure {
                    status.cancelled = true;
                } else {
                    tracing::warn!("Scan {} interrompu : {failure}", job.station_code);
                    status.error = Some(failure.to_string());
                }
                return;
            }
        }
    }
}

async fn canceled(cancel: &CancellationToken) {
    while !cancel.is_canceled() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
