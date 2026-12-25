//! Sorties et entrees son de Windows : WASAPI partage et exclusif, ASIO, capture WASAPI, et decodeur de secours. Portage de
//! `src/Client/Radio.Client.Audio` (C#) et de ce qu'il utilisait de NAudio 2.2.1.
//!
//! Le poste ouvre WASAPI par `radio-client-native-audio` ; il ne confie a cette crate que l'ASIO ([`NAudioBackend`]) et les fichiers quand
//! FFmpeg manque ([`NAudioDecoderFactory`]). Les noms gardent « NAudio » : ils apparaissent dans le journal du poste.
//!
//! ```no_run
//! use std::sync::Arc;
//! use radio_client_audio::{NAudioBackend, NAudioDecoderFactory};
//!
//! let asio = Arc::new(NAudioBackend::new());
//! let drivers = NAudioBackend::asio_output_devices();   // « asio:Nom », lus dans le registre
//! let fallback_decoders = NAudioDecoderFactory;
//! # let _ = (asio, drivers, fallback_decoders);
//! ```
//!
//! # Threads
//!
//! Une sortie ASIO s'ouvre depuis un thread en STA (`CoInitializeEx(COINIT_APARTMENTTHREADED)`), en pratique celui de l'interface : beaucoup
//! de pilotes refusent les autres. WASAPI et les decodeurs s'ouvrent depuis n'importe quel thread.
//!
//! # Hors de Windows
//!
//! La crate compile partout : les listes sont vides, les ouvertures refusees, les fichiers WAV PCM et AIFF lus. Toute la logique (negociation,
//! conversions, tampons, perte du peripherique) y est testee avec de faux pilotes.

mod backends;
mod capture;
mod decoding;
mod naudio;
mod render;
mod rt_cell;
mod system;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows;

pub use backends::NAudioBackend;
pub use capture::{NAudioInputBackend, WasapiInput};
pub use decoding::NAudioDecoderFactory;

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Verrou entre threads de controle ; une panique qui le tenait ne le condamne pas.
fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
