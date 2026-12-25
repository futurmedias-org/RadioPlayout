//! Peripheriques et clients WASAPI.

use std::slice;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE, S_FALSE, S_OK};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE, AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_SHAREMODE_SHARED,
    DEVICE_STATE_ACTIVE, EDataFlow, IAudioCaptureClient, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, eCapture, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_LPWSTR;

use super::keep_com_alive;
use crate::naudio::core_audio::{AudioClient, DataFlow, DeviceEnumerator, DeviceError, Endpoint, Packet, ShareMode};
use crate::naudio::wave_format::{HEADER_BYTES, WaveFormat};

pub(crate) fn device_enumerator() -> Arc<dyn DeviceEnumerator> {
    Arc::new(Enumerator)
}

/// Les objets de MMDevice et de WASAPI n'appartiennent a aucun thread (`ThreadingModel = Both`, sans affinite) : la documentation de WASAPI
/// les fait passer d'un thread a l'autre. La crate `windows` ne peut pas le savoir.
struct Shared<T>(T);

// SAFETY: voir ci-dessus.
unsafe impl<T> Send for Shared<T> {}
// SAFETY: voir ci-dessus.
unsafe impl<T> Sync for Shared<T> {}

struct Enumerator;

impl Enumerator {
    fn open(&self) -> Result<IMMDeviceEnumerator, DeviceError> {
        keep_com_alive();
        // SAFETY: COM est actif pour tout le processus.
        Ok(unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }?)
    }
}

fn data_flow(flow: DataFlow) -> EDataFlow {
    match flow {
        DataFlow::Render => eRender,
        DataFlow::Capture => eCapture,
    }
}

impl DeviceEnumerator for Enumerator {
    fn default_endpoint(&self, flow: DataFlow) -> Result<Arc<dyn Endpoint>, DeviceError> {
        // SAFETY: appel COM sans adresse.
        let device = unsafe { self.open()?.GetDefaultAudioEndpoint(data_flow(flow), eMultimedia) }?;
        Ok(Arc::new(Device(Shared(device))))
    }

    fn active_endpoints(&self, flow: DataFlow) -> Result<Vec<Arc<dyn Endpoint>>, DeviceError> {
        // SAFETY: appels COM sans adresse.
        let devices = unsafe { self.open()?.EnumAudioEndpoints(data_flow(flow), DEVICE_STATE_ACTIVE) }?;
        // SAFETY: idem.
        let count = unsafe { devices.GetCount() }?;
        (0..count)
            .map(|index| {
                // SAFETY: idem.
                let device = unsafe { devices.Item(index) }?;
                Ok(Arc::new(Device(Shared(device))) as Arc<dyn Endpoint>)
            })
            .collect()
    }
}

struct Device(Shared<IMMDevice>);

impl Endpoint for Device {
    fn id(&self) -> Result<String, DeviceError> {
        // SAFETY: le texte rendu, termine par un zero, est lu puis libere ici.
        unsafe {
            let id = self.0.0.GetId()?;
            let text = String::from_utf16_lossy(id.as_wide());
            CoTaskMemFree(Some(id.0.cast_const().cast()));
            Ok(text)
        }
    }

    fn friendly_name(&self) -> Result<String, DeviceError> {
        // SAFETY: cle statique ; la valeur rendue est a nous et se libere au `drop`.
        let value = unsafe { self.0.0.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName) }?;
        // SAFETY: `vt` dit quel membre de l'union est rempli ; un texte est termine par un zero.
        let name = unsafe {
            let content = &value.Anonymous.Anonymous;
            (content.vt == VT_LPWSTR && !content.Anonymous.pwszVal.is_null())
                .then(|| String::from_utf16_lossy(content.Anonymous.pwszVal.as_wide()))
        };
        Ok(name.unwrap_or_else(|| "Unknown".to_owned()))
    }

    fn audio_client(&self) -> Result<Arc<dyn AudioClient>, DeviceError> {
        // SAFETY: appel COM sans adresse.
        let client = unsafe { self.0.0.Activate::<IAudioClient>(CLSCTX_ALL, None) }?;
        Ok(Arc::new(Client {
            client: Shared(client),
            event: OnceLock::new(),
            render: OnceLock::new(),
            capture: OnceLock::new(),
            frame_bytes: AtomicUsize::new(0),
        }))
    }
}

/// Evenement a remise automatique.
struct Event(Shared<HANDLE>);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: cree par `set_event` et ferme ici seulement. Un echec ne laisserait qu'un descripteur ouvert.
        let _ = unsafe { CloseHandle(self.0.0) };
    }
}

/// Les services et le client se liberent avant l'evenement.
struct Client {
    render: OnceLock<Shared<IAudioRenderClient>>,
    capture: OnceLock<Shared<IAudioCaptureClient>>,
    client: Shared<IAudioClient>,
    event: OnceLock<Event>,
    /// Taille d'une frame du format initialise.
    frame_bytes: AtomicUsize,
}

fn share_mode(mode: ShareMode) -> AUDCLNT_SHAREMODE {
    match mode {
        ShareMode::Shared => AUDCLNT_SHAREMODE_SHARED,
        ShareMode::Exclusive => AUDCLNT_SHAREMODE_EXCLUSIVE,
    }
}

fn not_open() -> DeviceError {
    DeviceError::new("Le flux audio n'est pas ouvert.")
}

impl AudioClient for Client {
    fn mix_format(&self) -> Result<WaveFormat, DeviceError> {
        // SAFETY: Windows rend un `WAVEFORMATEX` suivi de `cbSize` octets, lu puis libere ici.
        let bytes = unsafe {
            let format = self.client.0.GetMixFormat()?;
            let size = HEADER_BYTES + usize::from((*format).cbSize);
            let bytes = slice::from_raw_parts(format.cast::<u8>(), size).to_vec();
            CoTaskMemFree(Some(format.cast_const().cast()));
            bytes
        };
        WaveFormat::from_bytes(&bytes).ok_or_else(|| DeviceError::new("Format de mixage illisible."))
    }

    fn is_format_supported(&self, mode: ShareMode, format: &WaveFormat) -> Result<bool, DeviceError> {
        let format = format.to_bytes();
        let mut closest = std::ptr::null_mut::<WAVEFORMATEX>();
        // SAFETY: `format` a la disposition de `WAVEFORMATEX` (sans alignement) et ses `cbSize` octets. L'exclusif ne propose rien : l'adresse
        // du format voisin doit y etre nulle.
        let code = unsafe {
            let closest = (mode == ShareMode::Shared).then_some(&raw mut closest);
            self.client.0.IsFormatSupported(share_mode(mode), format.as_ptr().cast(), closest)
        };
        if !closest.is_null() {
            // SAFETY: alloue par Windows pour l'appelant ; NAudio ne regarde pas non plus la proposition.
            unsafe { CoTaskMemFree(Some(closest.cast_const().cast())) };
        }
        match code {
            S_OK => Ok(true),
            S_FALSE | AUDCLNT_E_UNSUPPORTED_FORMAT => Ok(false),
            code => Err(windows::core::Error::from_hresult(code).into()),
        }
    }

    fn initialize(&self, mode: ShareMode, flags: u32, duration: i64, period: i64, format: &WaveFormat) -> Result<(), DeviceError> {
        let bytes = format.to_bytes();
        // SAFETY: voir `is_format_supported` ; sans session, WASAPI prend celle du processus.
        unsafe {
            self.client
                .0
                .Initialize(share_mode(mode), flags, duration, period, bytes.as_ptr().cast(), None)
        }?;
        self.frame_bytes.store(format.bytes_per_frame(), Ordering::Release);
        Ok(())
    }

    fn set_event(&self) -> Result<(), DeviceError> {
        let event = match self.event.get() {
            Some(event) => event.0.0,
            None => {
                // SAFETY: remise automatique, non signale, sans nom.
                let event = unsafe { CreateEventW(None, false, false, None) }?;
                self.event.get_or_init(|| Event(Shared(event))).0.0
            }
        };
        // SAFETY: l'evenement vit plus longtemps que le client (ordre des champs).
        Ok(unsafe { self.client.0.SetEventHandle(event) }?)
    }

    fn wait_event(&self, timeout_ms: u32) {
        if let Some(event) = self.event.get() {
            // SAFETY: evenement ouvert. L'expiration n'est pas une erreur : le flux dira lui-meme s'il est perdu.
            unsafe { WaitForSingleObject(event.0.0, timeout_ms) };
        }
    }

    fn buffer_size(&self) -> Result<usize, DeviceError> {
        // SAFETY: appel COM sans adresse.
        Ok(unsafe { self.client.0.GetBufferSize() }? as usize)
    }

    fn stream_latency(&self) -> Result<i64, DeviceError> {
        // SAFETY: appel COM sans adresse.
        Ok(unsafe { self.client.0.GetStreamLatency() }?)
    }

    fn current_padding(&self) -> Result<usize, DeviceError> {
        // SAFETY: appel COM sans adresse.
        Ok(unsafe { self.client.0.GetCurrentPadding() }? as usize)
    }

    fn start(&self) -> Result<(), DeviceError> {
        // SAFETY: appel COM sans adresse.
        Ok(unsafe { self.client.0.Start() }?)
    }

    fn stop(&self) -> Result<(), DeviceError> {
        // SAFETY: appel COM sans adresse.
        Ok(unsafe { self.client.0.Stop() }?)
    }

    fn reset(&self) -> Result<(), DeviceError> {
        // SAFETY: appel COM sans adresse.
        Ok(unsafe { self.client.0.Reset() }?)
    }

    fn open_render(&self) -> Result<(), DeviceError> {
        if self.render.get().is_none() {
            // SAFETY: appel COM sans adresse.
            let service = unsafe { self.client.0.GetService() }?;
            self.render.get_or_init(|| Shared(service));
        }
        Ok(())
    }

    fn write(&self, frames: usize, data: &[u8]) -> Result<(), DeviceError> {
        let render = &self.render.get().ok_or_else(not_open)?.0;
        debug_assert_eq!(data.len(), frames * self.frame_bytes.load(Ordering::Relaxed));
        let frames = frames as u32;
        // SAFETY: WASAPI prete `frames` frames du format initialise, soit `data.len()` octets, jusqu'a `ReleaseBuffer`.
        unsafe {
            let buffer = render.GetBuffer(frames)?;
            buffer.copy_from_nonoverlapping(data.as_ptr(), data.len());
            Ok(render.ReleaseBuffer(frames, 0)?)
        }
    }

    fn open_capture(&self) -> Result<(), DeviceError> {
        if self.capture.get().is_none() {
            // SAFETY: appel COM sans adresse.
            let service = unsafe { self.client.0.GetService() }?;
            self.capture.get_or_init(|| Shared(service));
        }
        Ok(())
    }

    fn next_packet_size(&self) -> Result<usize, DeviceError> {
        // SAFETY: appel COM sans adresse.
        Ok(unsafe { self.capture.get().ok_or_else(not_open)?.0.GetNextPacketSize() }? as usize)
    }

    fn read_packet(&self, consume: &mut dyn FnMut(Packet<'_>) -> Result<(), DeviceError>) -> Result<(), DeviceError> {
        let capture = &self.capture.get().ok_or_else(not_open)?.0;
        let (mut buffer, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
        // SAFETY: adresses locales.
        unsafe { capture.GetBuffer(&mut buffer, &mut frames, &mut flags, None, None) }?;
        let count = frames as usize;
        let silent = buffer.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
        // SAFETY: hors silence, WASAPI prete `frames` frames du format initialise jusqu'a `ReleaseBuffer`, qui suit `consume`.
        let data =
            (!silent).then(|| unsafe { slice::from_raw_parts(buffer.cast_const(), count * self.frame_bytes.load(Ordering::Acquire)) });
        let consumed = consume(Packet { frames: count, data });
        // SAFETY: rend exactement ce qui vient d'etre prete.
        unsafe { capture.ReleaseBuffer(frames) }?;
        consumed
    }
}
