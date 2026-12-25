//! Porte de `SyncBroadcaster.cs`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use indexmap::IndexMap;
use radio_contracts::{DateTime, SyncVersionsDto};
use radio_server_data::{RadioDb, SyncSignal, sync_versions};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::support::Lock;

type Versions = IndexMap<String, i64>;
pub type PublishSync = Arc<dyn Fn(SyncVersionsDto) + Send + Sync>;

/// Diffusion des versions de synchronisation d'une station (contrat 1.14, ADR-0048) aux postes connectes au WebSocket. Deux sources : le signal en memoire quand
/// l'enregistrement vient de ce processus, et une lecture de la table a intervalle fixe pour ce qui vient d'un autre (ligne de commande). Les changements
/// rapproches partent dans un seul message. La reference (dernieres versions diffusees) n'est tenue que tant qu'un poste ecoute : aucune lecture de la base sans
/// poste. Un poste qui arrive la recoit sous le meme verrou que les diffusions : il ne rate aucun changement et n'en recoit aucun en double.
pub struct SyncBroadcaster {
    shared: Arc<Shared>,
    _signal: SyncSignal,
    task: Lock<Option<JoinHandle<()>>>,
}

struct Shared {
    db: RadioDb,
    station_id: i32,
    station_code: String,
    publish: PublishSync,
    poll: Duration,
    coalesce: Duration,
    wake: Notify,
    signaled: AtomicBool,
    stop: CancellationToken,
    state: Lock<State>,
    read_failed: AtomicBool,
    published: AtomicUsize,
}

#[derive(Default)]
struct State {
    baseline: Option<Versions>,
    members: usize,
}

impl SyncBroadcaster {
    pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(2);
    pub const DEFAULT_COALESCE: Duration = Duration::from_millis(500);

    pub fn new(db: &RadioDb, station_id: i32, station_code: &str, publish: PublishSync) -> Self {
        Self::with_intervals(
            db,
            station_id,
            station_code,
            publish,
            Self::DEFAULT_POLL_INTERVAL,
            Self::DEFAULT_COALESCE,
        )
    }

    pub fn with_intervals(
        db: &RadioDb,
        station_id: i32,
        station_code: &str,
        publish: PublishSync,
        poll: Duration,
        coalesce: Duration,
    ) -> Self {
        let shared = Arc::new(Shared {
            db: db.clone(),
            station_id,
            station_code: station_code.to_owned(),
            publish,
            poll,
            coalesce,
            wake: Notify::new(),
            signaled: AtomicBool::new(false),
            stop: CancellationToken::new(),
            state: Lock::default(),
            read_failed: AtomicBool::new(false),
            published: AtomicUsize::new(0),
        });
        let woken = Arc::clone(&shared);
        let signal = SyncSignal::subscribe(move |station| {
            if station == woken.station_id {
                woken.signaled.store(true, Ordering::Release);
                woken.wake.notify_one();
            }
        });
        Self {
            shared,
            _signal: signal,
            task: Lock::default(),
        }
    }

    pub fn start(&self) {
        let mut task = self.task.lock();
        if task.is_none() {
            *task = Some(tokio::spawn(run(Arc::clone(&self.shared))));
        }
    }

    /// Messages « sync » diffuses depuis le demarrage.
    pub fn published(&self) -> usize {
        self.shared.published.load(Ordering::Relaxed)
    }

    /// Un poste arrive : la reference est lue si besoin, puis `join` s'execute sous le verrou des diffusions avec les versions completes (`None` si la base ne
    /// repond pas) : il ajoute le poste et lui poste ces versions.
    pub async fn join(&self, join: impl FnOnce(Option<SyncVersionsDto>)) {
        let needed = self.shared.state.lock().baseline.is_none();
        let fresh = if needed { self.shared.read().await } else { None };
        let mut state = self.shared.state.lock();
        if state.baseline.is_none() {
            state.baseline = fresh;
        }
        state.members += 1;
        join(state.baseline.clone().map(|versions| self.shared.dto(versions, true)));
    }

    /// Un poste part ; sans poste, la reference est oubliee.
    pub fn leave(&self) {
        let mut state = self.shared.state.lock();
        state.members = state.members.saturating_sub(1);
        if state.members == 0 {
            state.baseline = None;
        }
    }

    /// Versions completes lues dans la base ; `None` si elle ne repond pas.
    pub async fn read_full(&self) -> Option<SyncVersionsDto> {
        let versions = self.shared.read().await?;
        Some(self.shared.dto(versions, true))
    }

    /// Lit la table et diffuse les domaines dont la version a change depuis la reference.
    pub async fn check(&self) {
        self.shared.check().await;
    }

    pub async fn dispose(&self) {
        self.shared.stop.cancel();
        let task = self.task.lock().take();
        if let Some(task) = task {
            let _ = task.await;
        }
    }
}

impl Drop for SyncBroadcaster {
    fn drop(&mut self) {
        self.shared.stop.cancel();
    }
}

impl Shared {
    fn dto(&self, versions: Versions, full: bool) -> SyncVersionsDto {
        SyncVersionsDto {
            station_id: self.station_id,
            station_code: self.station_code.clone(),
            versions,
            full,
            at_utc: DateTime::utc_now(),
        }
    }

    async fn read(&self) -> Option<Versions> {
        match sync_versions::read(&mut self.db.context(), self.station_id).await {
            Ok(versions) => {
                if self.read_failed.swap(false, Ordering::Relaxed) {
                    tracing::info!("Synchronisation : versions de nouveau lisibles");
                }
                Some(versions)
            }
            // Une seule ligne tant que l'echec dure : la lecture suivante reessaie.
            Err(error) => {
                if !self.read_failed.swap(true, Ordering::Relaxed) {
                    tracing::warn!(
                        "Synchronisation : versions illisibles ({error}) ; lancez « radio-server migrate » si la table SyncVersions manque"
                    );
                }
                None
            }
        }
    }

    async fn check(&self) {
        let Some(fresh) = self.read().await else { return };
        let mut state = self.state.lock();
        if state.members == 0 {
            return;
        }
        let Some(baseline) = &mut state.baseline else {
            state.baseline = Some(fresh);
            return;
        };
        let changed: Versions = fresh
            .into_iter()
            .filter(|(domain, version)| baseline.get(domain) != Some(version))
            .collect();
        if changed.is_empty() {
            return;
        }
        baseline.extend(changed.iter().map(|(domain, version)| (domain.clone(), *version)));
        self.published.fetch_add(1, Ordering::Relaxed);
        (self.publish)(self.dto(changed, false));
    }
}

async fn run(shared: Arc<Shared>) {
    let work = async {
        loop {
            let _ = tokio::time::timeout(shared.poll, shared.wake.notified()).await;
            if shared.state.lock().members == 0 {
                shared.signaled.store(false, Ordering::Release);
                continue;
            }
            // Regroupement : ce qui arrive pendant ce delai part dans le meme message.
            if shared.signaled.load(Ordering::Acquire) {
                tokio::time::sleep(shared.coalesce).await;
            }
            shared.signaled.store(false, Ordering::Release);
            shared.check().await;
        }
    };
    tokio::select! {
        () = shared.stop.cancelled() => {}
        () = work => {}
    }
}
