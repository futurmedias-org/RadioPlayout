//! Surveillance d'une racine, avec temporisation (un fichier en cours de copie change plusieurs fois) et file de travail serialisee. Une rafale de
//! changements ne provoque qu'un scan par fichier.

use std::collections::HashMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use radio_audio::CancellationToken;
use tokio::task::JoinHandle;

use super::media_scanner::{MediaScanner, ScanError, is_scannable, walk};
use crate::entities::{MediaItem, ScanRoot};

const TICK: Duration = Duration::from_millis(500);

/// Appele apres traitement d'un fichier (chemin, element ou `None` si supprime).
pub type FileProcessed = Arc<dyn Fn(&str, Option<&MediaItem>) + Send + Sync>;

#[derive(Default)]
struct Shared {
    pending: Mutex<HashMap<String, Instant>>,
    /// Dossiers apparus : leurs fichiers ont pu arriver avant que le systeme ne les surveille.
    directories: Mutex<Vec<PathBuf>>,
    overflow: AtomicBool,
    excluded: Vec<String>,
}

impl Shared {
    fn touch(&self, path: String) {
        if is_scannable(&path, None) && !MediaScanner::is_under_any(&path, &self.excluded) {
            self.pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(path, Instant::now());
        }
    }

    fn handle(&self, event: notify::Result<Event>) {
        let event = match event {
            Ok(event) if event.need_rescan() => {
                tracing::warn!("Surveillance : tampon deborde, rescan complet conseille");
                self.overflow.store(true, Ordering::Relaxed);
                return;
            }
            Ok(event) => event,
            Err(error) => {
                tracing::warn!("Surveillance : {error}, rescan complet conseille");
                self.overflow.store(true, Ordering::Relaxed);
                return;
            }
        };
        if !matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)) {
            return;
        }
        for path in event.paths {
            if !matches!(event.kind, EventKind::Remove(_)) && path.is_dir() {
                self.directories.lock().unwrap_or_else(PoisonError::into_inner).push(path);
            } else {
                self.touch(path.to_string_lossy().into_owned());
            }
        }
    }

    /// Fichiers des dossiers apparus depuis le dernier tour.
    fn explore(&self) {
        for directory in std::mem::take(&mut *self.directories.lock().unwrap_or_else(PoisonError::into_inner)) {
            let walked = walk(&directory, true, &self.excluded, &mut |path| {
                self.touch(path);
                true
            });
            if let Err(error) = walked {
                tracing::debug!("Surveillance : {} : {error}", directory.display());
            }
        }
    }

    /// Fichiers stables depuis `debounce`, retires de l'attente.
    fn ready(&self, debounce: Duration) -> Vec<String> {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let ready: Vec<String> = pending
            .iter()
            .filter(|(_, at)| at.elapsed() >= debounce)
            .map(|(path, _)| path.clone())
            .collect();
        for path in &ready {
            pending.remove(path);
        }
        ready
    }
}

/// Surveillance d'une racine ; elle s'arrete quand cette valeur est liberee.
pub struct MediaWatcher {
    shared: Arc<Shared>,
    cancel: CancellationToken,
    /// Le systeme n'envoie plus rien une fois celui-ci libere.
    watcher: Option<RecommendedWatcher>,
    work: JoinHandle<()>,
}

impl MediaWatcher {
    /// `debounce` : 3 s par defaut. `excluded` : racines d'autres stations rangees sous celle-ci ([`MediaScanner::foreign_roots_under`]), ignorees
    /// (ADR-0049). A appeler dans un executeur tokio.
    pub fn new(
        root: ScanRoot,
        scanner: MediaScanner,
        debounce: Option<Duration>,
        excluded: Vec<String>,
        processed: Option<FileProcessed>,
    ) -> Result<Self, notify::Error> {
        let shared = Arc::new(Shared {
            excluded,
            ..Default::default()
        });
        let mut watcher = notify::recommended_watcher({
            let shared = Arc::clone(&shared);
            move |event| shared.handle(event)
        })?;
        let mode = if root.recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        watcher.watch(Path::new(&root.path), mode)?;
        let cancel = CancellationToken::new();
        let work = tokio::spawn(watch(
            root,
            scanner,
            debounce.unwrap_or(Duration::from_secs(3)),
            Arc::clone(&shared),
            processed,
            cancel.clone(),
        ));
        Ok(Self {
            shared,
            cancel,
            watcher: Some(watcher),
            work,
        })
    }

    /// Vrai si des changements ont ete perdus : un scan complet est conseille.
    pub fn overflow_detected(&self) -> bool {
        self.shared.overflow.load(Ordering::Relaxed)
    }

    pub fn pending_count(&self) -> usize {
        self.shared.pending.lock().unwrap_or_else(PoisonError::into_inner).len()
    }

    /// Arrete la surveillance et attend la fin du fichier en cours, 5 s au plus.
    pub async fn stop(mut self) {
        self.watcher = None;
        self.cancel.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(5), &mut self.work).await;
    }
}

impl Drop for MediaWatcher {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.work.abort();
    }
}

async fn watch(
    root: ScanRoot,
    scanner: MediaScanner,
    debounce: Duration,
    shared: Arc<Shared>,
    processed: Option<FileProcessed>,
    cancel: CancellationToken,
) {
    while !cancel.is_canceled() {
        tokio::time::sleep(TICK).await;
        let ready = tokio::task::spawn_blocking({
            let (shared, recursive) = (Arc::clone(&shared), root.recursive);
            move || {
                if recursive {
                    shared.explore();
                }
                let mut ready = shared.ready(debounce);
                ready.retain(|path| {
                    let locked = is_locked(path);
                    if locked {
                        // copie encore en cours
                        shared.touch(path.clone());
                    }
                    !locked
                });
                ready
            }
        });
        for path in ready.await.unwrap_or_default() {
            match scanner.scan_file(&root, &path, true, false, &cancel).await {
                Ok(item) => {
                    if let Some(processed) = &processed {
                        processed(&path, item.as_ref());
                    }
                }
                Err(ScanError::Canceled) => return,
                Err(error) => tracing::error!("Surveillance : echec sur {path} : {error}"),
            }
        }
    }
}

/// Vrai pour un fichier qu'un autre programme ecrit encore.
fn is_locked(path: &str) -> bool {
    if !Path::new(path).is_file() {
        return false;
    }
    match open_shared(path) {
        Ok(file) => matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)),
        // Un fichier interdit de lecture ne se liberera pas : le scan notera l'erreur.
        Err(error) => error.kind() != ErrorKind::PermissionDenied && error.kind() != ErrorKind::NotFound,
    }
}

/// Ouvre en lecture en refusant les ecrivains, comme `FileShare.Read`.
fn open_shared(path: &str) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1);
    options.open(path)
}
