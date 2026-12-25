use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use radio_audio::{
    AudioApi, AudioBackend, AudioDeviceInfo, AudioError, AudioFormat, AudioOutput, AudioOutputSettings, AudioRenderCallback,
};
use radio_contracts::text::{is_blank, upper};

use crate::naudio::asio::{AsioDriver, AsioOut, AsioPlayer};
use crate::naudio::core_audio::{DataFlow, DeviceEnumerator, Endpoint, ShareMode};
use crate::naudio::wasapi_out::WasapiOut;
use crate::naudio::wave_format::WaveFormat;
use crate::render::RenderWaveProvider;
use crate::{lock, system};

/// Pilotes ASIO de la machine.
pub(crate) struct AsioDrivers {
    pub names: fn() -> Result<Vec<String>, AudioError>,
    pub open: fn(&str) -> Result<AsioDriver, AudioError>,
}

/// Backend Windows : WASAPI partage / exclusif (event-driven) et ASIO. Le format est negocie ici, une fois, hors chemin temps reel. Aucun
/// reechantillonnage n'est insere sur le chemin de rendu : si le peripherique n'accepte pas la frequence du moteur, on refuse explicitement.
pub struct NAudioBackend {
    devices: Arc<dyn DeviceEnumerator>,
    asio: AsioDrivers,
}

impl Default for NAudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl NAudioBackend {
    pub fn new() -> Self {
        Self::on(
            system::device_enumerator(),
            AsioDrivers {
                names: system::asio_driver_names,
                open: system::open_asio_driver,
            },
        )
    }

    pub(crate) fn on(devices: Arc<dyn DeviceEnumerator>, asio: AsioDrivers) -> Self {
        NAudioBackend { devices, asio }
    }

    /// Sorties WASAPI (chacune en partage et en exclusif), puis pilotes ASIO.
    pub fn output_devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioError> {
        let mut list = Vec::new();
        // Sans sortie par defaut, aucune n'est marquee.
        let default = self.devices.default_endpoint(DataFlow::Render).and_then(|d| d.id()).ok();
        for device in self.devices.active_endpoints(DataFlow::Render)? {
            let (id, name) = (device.id()?, device.friendly_name()?);
            for api in [AudioApi::WasapiShared, AudioApi::WasapiExclusive] {
                list.push(AudioDeviceInfo {
                    is_default: default.as_ref() == Some(&id),
                    id: id.clone(),
                    name: name.clone(),
                    api,
                    channels: 0,
                });
            }
        }
        list.extend(asio_devices((self.asio.names)()?));
        Ok(list)
    }

    /// Pilotes ASIO installes (« asio:Nom »), lus dans le registre sans passer par WASAPI : le poste ouvre WASAPI par miniaudio et ne confie
    /// que l'ASIO a ce backend.
    pub fn asio_output_devices() -> Result<Vec<AudioDeviceInfo>, AudioError> {
        Ok(asio_devices(system::asio_driver_names()?))
    }

    /// Format de mixage partage du peripherique (frequence imposee par Windows en mode partage).
    pub fn shared_mix_format(&self, device_id_or_name: Option<&str>) -> Result<AudioFormat, AudioError> {
        let mix = self.resolve_device(device_id_or_name)?.audio_client()?.mix_format()?;
        Ok(AudioFormat::new(mix.sample_rate, mix.channels.into()))
    }

    fn resolve_device(&self, id_or_name: Option<&str>) -> Result<Arc<dyn Endpoint>, AudioError> {
        match id_or_name.filter(|t| !is_blank(Some(t))) {
            None => Ok(self.devices.default_endpoint(DataFlow::Render)?),
            Some(wanted) => find_endpoint(&*self.devices, DataFlow::Render, wanted)?
                .ok_or_else(|| AudioError::InvalidArgument(format!("Peripherique de sortie introuvable : '{wanted}'."))),
        }
    }
}

fn asio_devices(names: Vec<String>) -> Vec<AudioDeviceInfo> {
    let device = |name| AudioDeviceInfo {
        id: format!("asio:{name}"),
        name,
        api: AudioApi::Asio,
        is_default: false,
        channels: 0,
    };
    names.into_iter().map(device).collect()
}

/// L'identifiant exact (casse comprise), sinon le premier nom qui contient le texte, sans tenir compte de la casse.
pub(crate) fn find_endpoint(devices: &dyn DeviceEnumerator, flow: DataFlow, wanted: &str) -> Result<Option<Arc<dyn Endpoint>>, AudioError> {
    let all = devices.active_endpoints(flow)?;
    for device in &all {
        if device.id()? == wanted {
            return Ok(Some(device.clone()));
        }
    }
    let part = upper(wanted);
    for device in all {
        if upper(&device.friendly_name()?).contains(&part) {
            return Ok(Some(device));
        }
    }
    Ok(None)
}

impl AudioBackend for NAudioBackend {
    fn name(&self) -> &str {
        "NAudio (WASAPI / ASIO)"
    }

    /// Comme [`output_devices`](Self::output_devices), vide si l'enumeration echoue.
    fn enumerate_output_devices(&self) -> Vec<AudioDeviceInfo> {
        self.output_devices().unwrap_or_default()
    }

    fn open_output(
        &self,
        settings: &AudioOutputSettings,
        callback: Arc<dyn AudioRenderCallback>,
    ) -> Result<Arc<dyn AudioOutput>, AudioError> {
        match settings.api {
            AudioApi::WasapiShared => Ok(Arc::new(WasapiOutput::open(self, settings, ShareMode::Shared, callback)?)),
            AudioApi::WasapiExclusive => Ok(Arc::new(WasapiOutput::open(self, settings, ShareMode::Exclusive, callback)?)),
            AudioApi::Asio => Ok(Arc::new(AsioOutput::open(&self.asio, settings, callback)?)),
            AudioApi::Null => Err(AudioError::InvalidArgument(
                "Utiliser NullAudioBackend pour la sortie logicielle.".to_owned(),
            )),
            AudioApi::CoreAudio => Err(unknown_api(settings.api)),
        }
    }
}

/// `ArgumentOutOfRangeException` du C#, au mot pres.
pub(crate) fn unknown_api(api: AudioApi) -> AudioError {
    AudioError::InvalidArgument(format!("API inconnue (Parameter 'settings')\nActual value was {api:?}."))
}

fn channel_count(format: AudioFormat) -> Result<u16, AudioError> {
    u16::try_from(format.channels)
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(|| AudioError::InvalidArgument("Channels must be 1 or greater (Parameter 'channels')".to_owned()))
}

// ------------------------------------------------------------------
// WASAPI
// ------------------------------------------------------------------

struct WasapiOutput {
    /// `None` une fois libere : le peripherique est rendu aussitot (l'exclusif le bloque pour les autres).
    out: Mutex<Option<WasapiOut>>,
    observed_frames: Arc<AtomicUsize>,
    format: AudioFormat,
    buffer_frames: usize,
    effective_api: AudioApi,
    device_name: String,
}

/// Formats essayes, dans l'ordre. En partage, Windows ne prend que le float du mixage.
pub(crate) fn candidate_formats(sample_rate: u32, channels: u16, mode: ShareMode) -> Vec<WaveFormat> {
    let mut formats = vec![WaveFormat::ieee_float(sample_rate, channels)];
    if mode == ShareMode::Exclusive {
        formats.extend([32, 24, 16].map(|bits| WaveFormat::extensible(sample_rate, bits, channels)));
        formats.push(WaveFormat::pcm(sample_rate, 16, channels));
    }
    formats
}

impl WasapiOutput {
    fn open(
        backend: &NAudioBackend,
        settings: &AudioOutputSettings,
        mode: ShareMode,
        callback: Arc<dyn AudioRenderCallback>,
    ) -> Result<Self, AudioError> {
        let AudioFormat { sample_rate, channels } = settings.format;
        let device = backend.resolve_device(settings.device_id.as_deref())?;
        let device_name = device.friendly_name()?;
        let client = device.audio_client()?;

        let mut chosen = None;
        for candidate in candidate_formats(sample_rate, channel_count(settings.format)?, mode) {
            if client.is_format_supported(mode, &candidate)? {
                chosen = Some(candidate);
                break;
            }
        }
        let Some(chosen) = chosen else {
            let mix = client.mix_format()?;
            return Err(AudioError::NotSupported(format!(
                "'{device_name}' n'accepte pas {sample_rate} Hz / {channels} ch en {:?}. \
                 Format de mixage du peripherique : {} Hz / {} ch. Aligner la frequence du moteur.",
                settings.api, mix.sample_rate, mix.channels
            )));
        };
        drop(client);

        let provider = RenderWaveProvider::new(chosen, callback);
        let observed_frames = provider.observed_frames();
        Ok(WasapiOutput {
            out: Mutex::new(Some(WasapiOut::open(
                &*device,
                mode,
                settings.latency_ms,
                Arc::new(Mutex::new(provider)),
            )?)),
            observed_frames,
            format: settings.format,
            buffer_frames: buffer_frames(sample_rate, settings.latency_ms),
            effective_api: settings.api,
            device_name,
        })
    }
}

/// Bloc annonce au moteur pour cette latence : au moins 32 frames.
pub(crate) fn buffer_frames(sample_rate: u32, latency_ms: u32) -> usize {
    (sample_rate as usize * latency_ms as usize / 1000).max(32)
}

impl AudioOutput for WasapiOutput {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn buffer_frames(&self) -> usize {
        self.buffer_frames
    }

    fn effective_api(&self) -> AudioApi {
        self.effective_api
    }

    fn device_name(&self) -> &str {
        &self.device_name
    }

    fn start(&self) -> Result<(), AudioError> {
        lock(&self.out).as_ref().ok_or(AudioError::Disposed("WasapiOut"))?.play()
    }

    fn stop(&self) {
        if let Some(out) = &*lock(&self.out) {
            out.stop();
        }
    }

    fn dispose(&self) {
        *lock(&self.out) = None;
    }

    /// Taille reelle des blocs demandes par le pilote (0 tant qu'aucun callback n'a eu lieu).
    fn observed_callback_frames(&self) -> Option<usize> {
        Some(self.observed_frames.load(Ordering::Acquire))
    }
}

// ------------------------------------------------------------------
// ASIO
// ------------------------------------------------------------------

struct AsioOutput {
    player: AsioPlayer,
    format: AudioFormat,
    buffer_frames: usize,
    device_name: String,
}

/// Nom du pilote dans un identifiant : tous les « asio: » en sont retires, sans tenir compte de la casse.
pub(crate) fn driver_name(device_id: &str) -> String {
    const PREFIX: &str = "asio:";
    let mut name = String::with_capacity(device_id.len());
    let mut rest = device_id;
    while let Some(c) = rest.chars().next() {
        if rest.get(..PREFIX.len()).is_some_and(|p| p.eq_ignore_ascii_case(PREFIX)) {
            rest = &rest[PREFIX.len()..];
        } else {
            name.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    name
}

impl AsioOutput {
    fn open(drivers: &AsioDrivers, settings: &AudioOutputSettings, callback: Arc<dyn AudioRenderCallback>) -> Result<Self, AudioError> {
        let AudioFormat { sample_rate, channels } = settings.format;
        let mut driver = driver_name(settings.device_id.as_deref().unwrap_or_default());
        if is_blank(Some(&driver)) {
            driver = (drivers.names)()?
                .into_iter()
                .next()
                .ok_or_else(|| AudioError::InvalidOperation("Aucun pilote ASIO installe.".to_owned()))?;
        }
        let out = AsioOut::new((drivers.open)(&driver)?)?;
        // Canaux choisis (matrice virtuelle, Dante, VBAN) : la stereo part sur les canaux channel_offset+1 et suivants du pilote.
        let offset = settings.channel_offset;
        let available = out.output_channels();
        if offset > 0 && available < offset + channels {
            return Err(AudioError::InvalidOperation(format!(
                "Le pilote ASIO « {driver} » n'a que {available} sorties : impossible de jouer sur les canaux {}-{}.",
                offset + 1,
                offset + channels
            )));
        }
        let format = WaveFormat::ieee_float(sample_rate, channel_count(settings.format)?);
        let player = out.initialize(settings.format, offset, RenderWaveProvider::new(format, callback))?;
        Ok(AsioOutput {
            buffer_frames: usize::try_from(player.latency()).unwrap_or(0).max(32),
            player,
            format: settings.format,
            device_name: driver,
        })
    }
}

impl AudioOutput for AsioOutput {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn buffer_frames(&self) -> usize {
        self.buffer_frames
    }

    fn effective_api(&self) -> AudioApi {
        AudioApi::Asio
    }

    fn device_name(&self) -> &str {
        &self.device_name
    }

    fn start(&self) -> Result<(), AudioError> {
        self.player.play()
    }

    fn stop(&self) {
        self.player.stop();
    }

    fn dispose(&self) {
        self.player.dispose();
    }

    fn take_reset_request(&self) -> bool {
        self.player.take_reset_request()
    }
}
