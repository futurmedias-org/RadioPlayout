//! Ce que la version C# prenait dans .NET.

mod event;
mod http;
pub(crate) mod like;
mod text;

use std::sync::{Mutex, MutexGuard, PoisonError};

pub(crate) use event::Event;
pub(crate) use http::{HttpFailure, http_client, http_failure, http_message};
pub(crate) use text::{
    convert_from_base64, decode_text, extension, file_message, file_stem, full_path, full_text_path, hex, io_message, minutes_seconds,
    modified_utc, read_text, replace_ignore_case, round_trip, with_path, xml_attribute,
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

/// Verrou entre taches ; un abonne qui a panique en le tenant ne bloque pas les autres.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
