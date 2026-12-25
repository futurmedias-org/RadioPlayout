//! Porte de `DurableWriter.cs`.

use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::FutureExt;
use radio_server_data::{DbError, RadioDb, RadioDbContext, is_refused_write};
use radio_server_encoders::BoxFuture;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use crate::support::{Event, lock};

/// Essais d'une ecriture que la base refuse avant de l'ecarter (une ligne referencee peut arriver juste apres).
const MAX_REFUSALS: u32 = 3;
/// Ecritures traitees sur un seul contexte, pour limiter les allers-retours.
const BATCH: usize = 200;
const MAX_BACKOFF: Duration = Duration::from_secs(5);

/// Une ecriture, rejouee tant que la base ne repond pas : elle relit ce dont elle a besoin.
pub type WriteOp = Arc<dyn for<'c> Fn(&'c mut RadioDbContext) -> BoxFuture<'c, Result<(), DbError>> + Send + Sync>;

pub struct DurableWriterOptions {
    /// Ecritures en attente au plus ; au-dela, les nouvelles sont perdues et journalisees.
    pub max_pending: usize,
    pub interval: Duration,
}

impl Default for DurableWriterOptions {
    fn default() -> Self {
        DurableWriterOptions {
            max_pending: 50_000,
            interval: Duration::from_millis(250),
        }
    }
}

struct Pending {
    key: String,
    op: WriteOp,
}

struct Shared {
    db: RadioDb,
    options: DurableWriterOptions,
    queue: Mutex<VecDeque<Arc<Pending>>>,
    degraded: AtomicBool,
    last_error: Mutex<Option<String>>,
    written: AtomicU64,
    dropped: AtomicU64,
    degraded_changed: Event<bool>,
    stop: CancellationToken,
}

/// Ecriture differee vers la base. L'antenne n'attend jamais la base : les operations sont mises en file et rejouees dans l'ordre ; si MariaDB tombe,
/// la file grossit (bornee), l'etat passe en degrade et tout est rejoue au retour. Une operation qui echoue reste en tete de file, sauf si la base a
/// repondu en la refusant ([`is_refused_write`]) : apres quelques essais elle est ecartee et journalisee, sinon elle bloquerait tout ce qui la suit
/// (playlist, as-run, incidents) jusqu'au redemarrage, et la base passerait pour injoignable alors qu'elle repond.
///
/// A creer dans un runtime tokio. L'abandonner arrete la file sans attendre ; [`dispose`](Self::dispose) lui laisse deux secondes pour se vider.
pub struct DurableWriter {
    shared: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl DurableWriter {
    pub fn new(db: RadioDb, options: DurableWriterOptions) -> Self {
        let shared = Arc::new(Shared {
            db,
            options,
            queue: Mutex::new(VecDeque::new()),
            degraded: AtomicBool::new(false),
            last_error: Mutex::new(None),
            written: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            degraded_changed: Event::new(),
            stop: CancellationToken::new(),
        });
        let worker = tokio::spawn(
            {
                let shared = Arc::clone(&shared);
                async move {
                    let stop = shared.stop.clone();
                    stop.run_until_cancelled(shared.run()).await;
                }
            }
            .in_current_span(),
        );
        DurableWriter {
            shared,
            worker: Mutex::new(Some(worker)),
        }
    }

    pub fn is_degraded(&self) -> bool {
        self.shared.degraded.load(Ordering::Acquire)
    }

    pub fn last_error(&self) -> Option<String> {
        lock(&self.shared.last_error).clone()
    }

    pub fn pending_count(&self) -> usize {
        lock(&self.shared.queue).len()
    }

    pub fn written(&self) -> u64 {
        self.shared.written.load(Ordering::Acquire)
    }

    pub fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Acquire)
    }

    /// Appele a chaque passage en mode degrade (vrai) et a chaque retour (faux).
    pub fn on_degraded_changed(&self, handler: impl Fn(&bool) + Send + Sync + 'static) {
        self.shared.degraded_changed.subscribe(handler);
    }

    /// Met une ecriture en file. `key` dit sa nature, pour le journal.
    pub fn enqueue<F>(&self, key: impl Into<String>, op: F)
    where
        F: for<'c> Fn(&'c mut RadioDbContext) -> BoxFuture<'c, Result<(), DbError>> + Send + Sync + 'static,
    {
        let key = key.into();
        let mut queue = lock(&self.shared.queue);
        if queue.len() >= self.shared.options.max_pending {
            drop(queue);
            self.shared.dropped.fetch_add(1, Ordering::AcqRel);
            tracing::error!(
                "File d'ecriture saturee ({}) : operation {key} perdue",
                self.shared.options.max_pending
            );
            return;
        }
        queue.push_back(Arc::new(Pending { key, op: Arc::new(op) }));
    }

    /// Attend que tout ce qui est en file soit ecrit : vrai seulement si la file est vide dans le delai et qu'aucune ecriture n'a ete ecartee par la base
    /// (ou perdue, file saturee) pendant l'attente : une ecriture refusee n'est pas une ecriture faite.
    pub async fn flush_written(&self, timeout: Duration) -> bool {
        let dropped = self.dropped();
        self.flush(timeout).await && self.dropped() == dropped
    }

    /// Vide la file (tests, arret propre). Faux si la base est toujours injoignable.
    pub async fn flush(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while self.pending_count() > 0 && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.pending_count() == 0
    }

    /// Arret propre : deux secondes au plus pour vider la file, puis fin de la boucle.
    pub async fn dispose(&self) {
        self.flush(Duration::from_secs(2)).await;
        self.shared.stop.cancel();
        let worker = lock(&self.worker).take();
        if let Some(worker) = worker {
            drop(worker.await);
        }
    }
}

impl Drop for DurableWriter {
    fn drop(&mut self) {
        self.shared.stop.cancel();
    }
}

impl Shared {
    fn head(&self) -> Option<Arc<Pending>> {
        lock(&self.queue).front().cloned()
    }

    async fn run(&self) {
        let interval = self.options.interval;
        let mut backoff = interval;
        let mut refusals = 0;
        loop {
            if self.head().is_none() {
                tokio::time::sleep(interval).await;
                continue;
            }
            let (key, error) = match self.write_batch(&mut refusals).await {
                Ok(()) => {
                    self.back_to_normal();
                    backoff = interval;
                    continue;
                }
                Err(failure) => failure,
            };
            let Some(error) = error else {
                self.discard();
                tracing::error!("Ecriture {key} ecartee, son code a panique : la suite de la file continue");
                continue;
            };
            if is_refused_write(&error) {
                // La base repond : ce n'est pas une panne, et insister n'y changera rien.
                refusals += 1;
                if refusals >= MAX_REFUSALS {
                    refusals = 0;
                    backoff = interval;
                    self.discard();
                    tracing::error!("Ecriture {key} refusee par la base et ecartee : la suite de la file continue : {error}");
                    continue;
                }
            } else {
                *lock(&self.last_error) = Some(error.to_string());
                if !self.degraded.swap(true, Ordering::AcqRel) {
                    let pending = lock(&self.queue).len();
                    tracing::error!("Base injoignable : passage en mode degrade, {pending} ecriture(s) en attente : {error}");
                    self.degraded_changed.raise(&true);
                }
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(MAX_BACKOFF);
        }
    }

    /// Retire la tete de file sans l'avoir ecrite. Comptee avant de quitter la file : flush_written ne doit pas voir la file vide sans voir la perte.
    fn discard(&self) {
        self.dropped.fetch_add(1, Ordering::AcqRel);
        lock(&self.queue).pop_front();
    }

    /// Ecrit la tete de file, au plus un lot. En echec : l'ecriture en cause et l'erreur de la base, ou `None` si son code a panique.
    async fn write_batch(&self, refusals: &mut u32) -> Result<(), (String, Option<DbError>)> {
        let mut db = self.db.context();
        for _ in 0..BATCH {
            let Some(item) = self.head() else { break };
            match AssertUnwindSafe((item.op)(&mut db)).catch_unwind().await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => return Err((item.key.clone(), Some(error))),
                Err(_) => return Err((item.key.clone(), None)),
            }
            lock(&self.queue).pop_front();
            self.written.fetch_add(1, Ordering::AcqRel);
            *refusals = 0;
        }
        Ok(())
    }

    fn back_to_normal(&self) {
        if self.degraded.swap(false, Ordering::AcqRel) {
            *lock(&self.last_error) = None;
            tracing::info!("Base de nouveau joignable, file rejouee");
            self.degraded_changed.raise(&false);
        }
    }
}
