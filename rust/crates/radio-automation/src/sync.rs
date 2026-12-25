use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Verrou entre threads de controle ; un abonne qui a panique en le tenant n'empoisonne pas l'automation.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Attend la fin d'un thread, au plus `timeout` ; au-dela il finit seul.
pub(crate) fn join_timeout(thread: JoinHandle<()>, timeout: Duration) {
    let limit = Instant::now() + timeout;
    while !thread.is_finished() {
        if Instant::now() >= limit {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let _ = thread.join(); // une panique du thread a deja ete ecrite sur la sortie d'erreur
}

/// Demande d'arret d'un thread, qui interrompt ses attentes.
#[derive(Debug, Default)]
pub(crate) struct StopSignal {
    stopped: Mutex<bool>,
    changed: Condvar,
}

impl StopSignal {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stop(&self) {
        *lock(&self.stopped) = true;
        self.changed.notify_all();
    }

    pub fn is_stopped(&self) -> bool {
        *lock(&self.stopped)
    }

    /// Attend au plus `timeout` ; vrai si l'arret a ete demande.
    pub fn wait(&self, timeout: Duration) -> bool {
        let guard = lock(&self.stopped);
        let (guard, _) = self
            .changed
            .wait_timeout_while(guard, timeout, |stopped| !*stopped)
            .unwrap_or_else(PoisonError::into_inner);
        *guard
    }
}

/// Demarre un thread nomme, dans le contexte de journal de l'appelant (la station) ; `above_normal` : priorite relevee (Windows seulement, comme .NET ailleurs).
pub(crate) fn spawn(name: &str, above_normal: bool, body: impl FnOnce() + Send + 'static) -> JoinHandle<()> {
    let station = tracing::Span::current();
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            if above_normal {
                raise_priority();
            }
            station.in_scope(body);
        })
        .expect("le systeme refuse un nouveau thread")
}

#[cfg(windows)]
fn raise_priority() {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut c_void;
        fn SetThreadPriority(thread: *mut c_void, priority: i32) -> i32;
    }
    const THREAD_PRIORITY_ABOVE_NORMAL: i32 = 1;
    // SAFETY: GetCurrentThread rend un pseudo-identifiant toujours valide pour le thread appelant ; aucun autre argument n'est un pointeur.
    // Un refus laisse la priorite normale : l'automation marche quand meme.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };
}

#[cfg(not(windows))]
fn raise_priority() {}
