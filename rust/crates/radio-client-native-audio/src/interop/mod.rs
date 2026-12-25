//! Bibliotheque C `radioaudio` : chargement, signatures, et flux ouverts. Tout l'`unsafe` de la crate est ici, avec les deux callbacks natifs.

mod native_stream;
mod radio_audio_native;
mod rt_buffer;

pub(crate) use native_stream::{NativeStream, StreamHandle, StreamRequest};
pub(crate) use radio_audio_native::{
    CONTEXT_NULL_BACKEND, ContextPtr, DeviceKind, LibraryError, NO_DEVICE, RaDeviceInfo, RadioAudioNative, fixed_utf8, search_in,
};
pub(crate) use rt_buffer::RtBuffer;

#[cfg(test)]
pub(crate) use radio_audio_native::CONTEXT_DENY_EXCLUSIVE;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Verrou entre threads de controle ; une panique qui le tenait ne le condamne pas.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
