//! Exécution des appels réseau. Pas d'équivalent dans `src/` : ce module tient lieu des tâches de .NET.
//!
//! L'interface est synchrone sur son thread : elle lance un travail avec [`spawn`] et le fait revenir chez elle par un message, ou l'attend avec [`block_on`] à la fermeture.
//! Les futurs de ce crate ont besoin de ces deux portes (réseau et minuteries de tokio) et ne font rien tant qu'on ne les lance pas, au contraire d'une `Task` du C#.

use std::future::Future;
use std::sync::LazyLock;

use tokio::runtime::{Handle, Runtime};
use tokio::task::JoinHandle;

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .thread_name("radio-client")
        .enable_all()
        .build()
        .expect("les threads du réseau n'ont pas pu démarrer")
});

/// Le tokio en cours s'il y en a un (tests, serveur), sinon celui du poste.
pub(crate) fn handle() -> Handle {
    Handle::try_current().unwrap_or_else(|_| RUNTIME.handle().clone())
}

/// Travail lancé en arrière-plan. Lâcher la valeur le laisse finir ; [`cancel`](Self::cancel) l'arrête à sa prochaine attente, comme un `CancellationToken`.
#[derive(Debug)]
pub struct Task<T>(JoinHandle<T>);

impl<T: Send + 'static> Task<T> {
    pub fn cancel(&self) {
        self.0.abort();
    }

    pub fn is_finished(&self) -> bool {
        self.0.is_finished()
    }

    /// Attend la fin ; `None` si le travail a été annulé (ou a paniqué, ce qui est déjà sur la sortie d'erreur).
    pub async fn join(self) -> Option<T> {
        self.0.await.ok()
    }

    /// Comme [`join`](Self::join), depuis un thread sans async.
    pub fn wait(self) -> Option<T> {
        block_on(self.join())
    }
}

/// Lance `future` sur les threads du poste ; se rappelle de n'importe quel thread, sans attendre.
pub fn spawn<F>(future: F) -> Task<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    Task(handle().spawn(future))
}

/// Attend un appel sur place, depuis un thread sans async. Jamais depuis le thread de l'interface pendant qu'elle sert, ni depuis un futur (panique).
pub fn block_on<F: Future>(future: F) -> F::Output {
    RUNTIME.block_on(future)
}

/// Travail bloquant (fichiers) hors des threads du réseau.
pub(crate) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(work).await {
        Ok(value) => value,
        Err(e) => std::panic::resume_unwind(e.into_panic()),
    }
}

/// Avancement rapporté à l'appelant (`IProgress<T>`), sur le thread qui fait le travail : à l'interface de le faire revenir chez elle.
pub type Progress<T> = std::sync::Arc<dyn Fn(T) + Send + Sync>;

pub(crate) fn report<T>(progress: Option<&Progress<T>>, value: T) {
    if let Some(progress) = progress {
        progress(value);
    }
}
