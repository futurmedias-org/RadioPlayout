//! Ce que la logique WASAPI demande au systeme : enumerateur, point de terminaison, client audio.

use std::fmt;
use std::sync::Arc;

use radio_audio::AudioError;

use super::wave_format::WaveFormat;

/// Refus d'un pilote ou de Windows. `code` : le HRESULT, quand il y en a un.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeviceError {
    pub message: String,
    pub code: Option<i32>,
}

/// `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED`.
pub(crate) const BUFFER_SIZE_NOT_ALIGNED: i32 = 0x8889_0019_u32 as i32;

impl DeviceError {
    pub fn new(message: impl Into<String>) -> Self {
        DeviceError {
            message: message.into(),
            code: None,
        }
    }

    #[cfg(any(windows, test))]
    /// Texte de `COMException` : celui de Windows et le code, ou le code seul quand Windows n'a pas de texte (codes de WASAPI).
    pub fn from_code(code: i32, system_text: &str) -> Self {
        let text = system_text.trim();
        DeviceError {
            message: if text.is_empty() {
                format!("Exception from HRESULT: 0x{code:08X}")
            } else {
                format!("{text} (0x{code:08X})")
            },
            code: Some(code),
        }
    }
}

impl fmt::Display for DeviceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<DeviceError> for AudioError {
    fn from(error: DeviceError) -> Self {
        AudioError::InvalidOperation(error.message)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DataFlow {
    Render,
    Capture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShareMode {
    Shared,
    Exclusive,
}

/// `AUDCLNT_STREAMFLAGS_EVENTCALLBACK`.
pub(crate) const EVENT_CALLBACK: u32 = 0x0004_0000;
/// `AUTOCONVERTPCM | SRC_DEFAULT_QUALITY` : en partage, Windows convertit ce que le mixage ne prend pas tel quel.
pub(crate) const AUTO_CONVERT: u32 = 0x8000_0000 | 0x0800_0000;

/// Unites de temps de WASAPI (100 ns) dans une milliseconde.
pub(crate) const REFTIMES_PER_MS: i64 = 10_000;

/// Peripheriques de Windows (`MMDeviceEnumerator`).
pub(crate) trait DeviceEnumerator: Send + Sync {
    /// Peripherique par defaut du role multimedia.
    fn default_endpoint(&self, flow: DataFlow) -> Result<Arc<dyn Endpoint>, DeviceError>;
    fn active_endpoints(&self, flow: DataFlow) -> Result<Vec<Arc<dyn Endpoint>>, DeviceError>;
}

/// Point de terminaison (`MMDevice`).
pub(crate) trait Endpoint: Send + Sync {
    fn id(&self) -> Result<String, DeviceError>;
    fn friendly_name(&self) -> Result<String, DeviceError>;
    /// Un nouveau client a chaque appel.
    fn audio_client(&self) -> Result<Arc<dyn AudioClient>, DeviceError>;
}

/// Bloc livre par la capture ; `data` vide : le pilote annonce du silence.
pub(crate) struct Packet<'a> {
    pub frames: usize,
    pub data: Option<&'a [u8]>,
}

/// Client audio (`IAudioClient`, `IAudioRenderClient` et `IAudioCaptureClient`). Les appels du thread audio n'allouent pas, sauf pour dire une
/// erreur, qui met fin au flux.
pub(crate) trait AudioClient: Send + Sync {
    fn mix_format(&self) -> Result<WaveFormat, DeviceError>;
    fn is_format_supported(&self, mode: ShareMode, format: &WaveFormat) -> Result<bool, DeviceError>;
    fn initialize(&self, mode: ShareMode, flags: u32, duration: i64, period: i64, format: &WaveFormat) -> Result<(), DeviceError>;
    /// Cree l'evenement du flux et le confie a WASAPI.
    fn set_event(&self) -> Result<(), DeviceError>;
    /// Attend l'evenement, au plus ce temps ; l'expiration n'est pas une erreur.
    fn wait_event(&self, timeout_ms: u32);
    fn buffer_size(&self) -> Result<usize, DeviceError>;
    /// En unites de 100 ns.
    fn stream_latency(&self) -> Result<i64, DeviceError>;
    fn current_padding(&self) -> Result<usize, DeviceError>;
    fn start(&self) -> Result<(), DeviceError>;
    fn stop(&self) -> Result<(), DeviceError>;
    fn reset(&self) -> Result<(), DeviceError>;

    /// Obtient le service de rendu.
    fn open_render(&self) -> Result<(), DeviceError>;
    /// Depose `frames` frames (`GetBuffer`, copie, `ReleaseBuffer`).
    fn write(&self, frames: usize, data: &[u8]) -> Result<(), DeviceError>;

    /// Obtient le service de capture.
    fn open_capture(&self) -> Result<(), DeviceError>;
    fn next_packet_size(&self) -> Result<usize, DeviceError>;
    /// Prete le bloc suivant, puis le rend au pilote.
    fn read_packet(&self, consume: &mut dyn FnMut(Packet<'_>) -> Result<(), DeviceError>) -> Result<(), DeviceError>;
}
