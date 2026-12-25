use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};

/// Verrou entre threads de controle ; un abonne qui a panique en le tenant n'empoisonne pas le flux.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Travail bloquant hors des fils du serveur, dans le contexte de journal de l'appelant (la station).
pub(crate) fn spawn_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> tokio::task::JoinHandle<T> {
    let station = tracing::Span::current();
    tokio::task::spawn_blocking(move || station.in_scope(work))
}

/// Thread de fond (`IsBackground`) : l'abandonner ne l'arrete pas et n'attend rien. Garde le contexte de journal de l'appelant.
pub(crate) struct Worker(Option<JoinHandle<()>>);

impl Worker {
    pub fn spawn(name: impl Into<String>, body: impl FnOnce() + Send + 'static) -> io::Result<Self> {
        let station = tracing::Span::current();
        let body = move || station.in_scope(body);
        Ok(Worker(Some(Builder::new().name(name.into()).spawn(body)?)))
    }

    /// Vrai depuis ce thread lui-meme.
    pub fn is_current(&self) -> bool {
        self.0.as_ref().is_some_and(|h| h.thread().id() == std::thread::current().id())
    }

    /// `Thread.Join(delai)` : faux si le thread tourne encore. Un thread en panique est un thread fini.
    pub fn join(&mut self, timeout: Duration) -> bool {
        let Some(handle) = &self.0 else { return true };
        // Un abonne peut arreter l'encodeur depuis le thread qui l'appelle : il ne s'attend pas lui-meme.
        if self.is_current() {
            return false;
        }
        let limit = Instant::now() + timeout;
        while !handle.is_finished() {
            if Instant::now() >= limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        if let Some(handle) = self.0.take() {
            drop(handle.join());
        }
        true
    }
}

/// `volatile double`.
pub(crate) struct AtomicF64(AtomicU64);

impl AtomicF64 {
    pub const fn new(value: f64) -> Self {
        AtomicF64(AtomicU64::new(value.to_bits()))
    }

    pub fn load(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::Acquire))
    }

    pub fn store(&self, value: f64) {
        self.0.store(value.to_bits(), Ordering::Release);
    }
}
