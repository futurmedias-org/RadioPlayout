//! Moteur audio natif du poste : sorties et entrees par miniaudio (WASAPI partage et exclusif sous Windows, Core Audio sous macOS) derriere
//! [`AudioBackend`](radio_audio::AudioBackend) et [`AudioInputBackend`](radio_audio::recording::AudioInputBackend). Portage de
//! `src/Client/Radio.Client.NativeAudio` (C#).
//!
//! # La bibliotheque C
//!
//! Le C# n'appelle ni WASAPI ni Core Audio : il passe par `radioaudio`, une bibliotheque C maison au-dessus de miniaudio (`native/radioaudio`,
//! ADR-0045). Cette crate charge **le meme binaire**, a cote de l'executable. Identifiants, noms, conversions, periodes et suivi de la sortie
//! par defaut viennent donc du meme code que dans le poste C#. Le paquet du poste emporte `radioaudio.dll` (Windows) ou `libradioaudio.dylib`
//! (macOS), et `LICENSE-miniaudio.txt`.
//!
//! # Usage
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use std::sync::Arc;
//! use radio_audio::AudioApi;
//! use radio_client_native_audio::{ApiRoutingBackend, MiniaudioBackend, MiniaudioContext, MiniaudioInputBackend};
//!
//! let context = MiniaudioContext::new()?;                                  // un contexte partage par les sorties et le micro
//! let outputs = Arc::new(MiniaudioBackend::with_context(context.clone()));
//! let microphone = Arc::new(MiniaudioInputBackend::with_context(context.clone()));
//! let engine_rate = outputs.shared_mix_format(None)?.sample_rate;          // le moteur s'aligne : aucun reechantillonnage
//! // Sous Windows, ASIO va a la crate radio-client-audio :
//! // let outputs = ApiRoutingBackend::new(outputs).route(AudioApi::Asio, asio, Some(asio_devices));
//! # Ok(()) }
//! ```
//!
//! Le moteur rend ses sorties en `Arc<dyn AudioOutput>` ; [`MiniaudioBackend::output`] retrouve la [`MiniaudioOutput`] derriere, pour lire la
//! raison d'un repli ([`MiniaudioOutput::fallback_reason`]).
//!
//! # Threads sous Windows
//!
//! Le premier [`MiniaudioContext`] pose le modele de threads COM de son thread s'il ne l'est pas encore (multithread). Le thread de l'interface
//! doit donc etre en STA **avant** (`CoInitializeEx(COINIT_APARTMENTTHREADED)`, ce que `[STAThread]` fait dans le poste C#), sans quoi la fenetre
//! ne pourra plus l'y mettre. Les autres threads n'ont rien a faire.

mod api_routing_backend;
mod interop;
mod miniaudio_backend;
mod miniaudio_context;
mod miniaudio_input_backend;
#[cfg(test)]
mod tests;

pub use api_routing_backend::{ApiRoutingBackend, DeviceSource};
pub use miniaudio_backend::{MiniaudioBackend, MiniaudioOutput};
pub use miniaudio_context::{MiniaudioContext, MiniaudioLibrary, NativeAudioBackend, NativeAudioDevice, NativeAudioError};
pub use miniaudio_input_backend::{MiniaudioInput, MiniaudioInputBackend};
