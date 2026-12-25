//! Petits outils des magasins de demonstration.

use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::TimeDelta;
use radio_client_core::Progress;
use radio_contracts::DateTime;
use radio_contracts::time::span_ticks;

/// Verrou repris meme apres la panique d'un autre fil.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Travail qui touche au disque, hors du fil de l'appelant. `None` s'il a panique.
pub(crate) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

pub(crate) fn report<T>(progress: Option<&Progress<T>>, value: T) {
    if let Some(progress) = progress {
        progress(value);
    }
}

/// `(long)(later - earlier).TotalMilliseconds`.
pub(crate) fn ms_between(later: DateTime, earlier: DateTime) -> i64 {
    span_ticks(later - earlier) / 10_000
}

pub(crate) fn hours(n: i64) -> TimeDelta {
    TimeDelta::hours(n)
}

pub(crate) fn days(n: i64) -> TimeDelta {
    TimeDelta::days(n)
}

pub(crate) fn owned(text: &str) -> Option<String> {
    Some(text.to_owned())
}

/// Nombre d'elements d'une liste, au format du contrat.
pub(crate) fn count(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}
