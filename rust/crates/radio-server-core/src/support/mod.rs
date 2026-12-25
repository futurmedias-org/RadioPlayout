//! Ce que la version C# prenait dans .NET.

mod event;
mod http;
pub(crate) mod like;
mod text;

use std::sync::{Mutex, MutexGuard, PoisonError};

pub(crate) use event::Event;
pub(crate) use http::{HttpFailure, http_client, http_failure, http_message};
pub(crate) use text::{
    convert_from_base64, decode_text, extension, file_message, file_stem, full_path, full_text_path, hex, io_message, lookup_message,
    minutes_seconds, modified_utc, read_text, replace_ignore_case, round_trip, with_path, xml_attribute,
};

/// Arrete une analyse dont plus personne n'attend le resultat.
pub(crate) struct CancelOnDrop(pub radio_audio::CancellationToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub(crate) const DAY_MS: i64 = 24 * 3_600_000;

/// Un `Count()` : la base compte en 64 bits, le contrat en 32.
pub(crate) fn count32(count: i64) -> i32 {
    i32::try_from(count).unwrap_or(i32::MAX)
}

/// `Distinct()` : l'ordre de premiere apparition.
pub(crate) fn distinct<T: Copy + Eq + std::hash::Hash>(values: &[T]) -> Vec<T> {
    values.iter().copied().collect::<indexmap::IndexSet<T>>().into_iter().collect()
}

/// Un calcul long dans une tache : les autres taches de ce fil passent a un autre. Sur un processeur, le tirage d'une heure retenait sinon les battements des
/// postes. Hors d'un executeur a plusieurs fils (tests), le calcul se fait sur place.
pub(crate) fn compute<T>(work: impl FnOnce() -> T) -> T {
    use tokio::runtime::{Handle, RuntimeFlavor};
    match Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(RuntimeFlavor::MultiThread) => tokio::task::block_in_place(work),
        _ => work(),
    }
}

/// Travail bloquant hors des fils du serveur, dans le contexte de journal de l'appelant (la station).
pub(crate) fn spawn_blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> tokio::task::JoinHandle<T> {
    let station = tracing::Span::current();
    tokio::task::spawn_blocking(move || station.in_scope(work))
}

/// Verrou entre taches ; un abonne qui a panique en le tenant ne bloque pas les autres.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn a_long_computation_never_holds_the_other_tasks() {
        let (said, heard) = std::sync::mpsc::channel();
        let computing = tokio::spawn(async move {
            // Sans la remise des taches, la seconde n'aurait jamais de fil.
            tokio::spawn(async move { said.send(()).unwrap() });
            super::compute(move || heard.recv_timeout(Duration::from_secs(20)).is_ok())
        });
        assert!(computing.await.unwrap());
    }

    #[tokio::test]
    async fn a_single_threaded_runtime_computes_in_place() {
        assert_eq!(super::compute(|| 7), 7);
    }
}
