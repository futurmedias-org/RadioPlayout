use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use radio_audio::recording::{
    AudioCaptureCallback, AudioInput, AudioInputBackend, AudioInputDeviceInfo, AudioInputSettings, InputChannelMap,
};
use radio_audio::{AudioApi, AudioError, AudioFormat};
use radio_contracts::text::is_blank;

use crate::backends::{buffer_frames, find_endpoint, unknown_api};
use crate::naudio::core_audio::{DataFlow, DeviceEnumerator, DeviceError, Endpoint};
use crate::naudio::wasapi_capture::{CaptureSink, WasapiCapture};
use crate::naudio::wave_format::{SampleKind, WaveFormat, decode};
use crate::naudio::wdl_resampler::{FeedMode, WdlResampler};
use crate::{lock, system};

/// Entree Windows : WASAPI capture en mode partage. Le peripherique livre son format de mixage (float32, frequence et canaux imposes par
/// Windows) ; la conversion vers le format demande (canaux, puis reechantillonnage WDL si la frequence differe) est faite ici, sur le thread
/// de capture, avant d'appeler le callback. Toute erreur de peripherique ou de format echoue a l'ouverture, jamais dans le callback.
pub struct NAudioInputBackend {
    devices: Arc<dyn DeviceEnumerator>,
}

impl Default for NAudioInputBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl NAudioInputBackend {
    pub fn new() -> Self {
        Self::on(system::device_enumerator())
    }

    pub(crate) fn on(devices: Arc<dyn DeviceEnumerator>) -> Self {
        NAudioInputBackend { devices }
    }

    /// Entrees actives, avec leur format de mixage (2 canaux / 48 kHz quand le peripherique ne le donne pas).
    pub fn input_devices(&self) -> Result<Vec<AudioInputDeviceInfo>, AudioError> {
        let default = self.devices.default_endpoint(DataFlow::Capture).and_then(|d| d.id()).ok();
        let mut list = Vec::new();
        for device in self.devices.active_endpoints(DataFlow::Capture)? {
            let mix = device.audio_client().and_then(|c| c.mix_format());
            let (channels, sample_rate) = mix.map_or((2, 48000), |m| (m.channels.into(), m.sample_rate));
            let id = device.id()?;
            list.push(AudioInputDeviceInfo {
                is_default: default.as_ref() == Some(&id),
                id,
                name: device.friendly_name()?,
                api: AudioApi::WasapiShared,
                channels,
                sample_rate,
            });
        }
        Ok(list)
    }

    fn resolve_device(&self, id_or_name: Option<&str>) -> Result<Arc<dyn Endpoint>, AudioError> {
        match id_or_name.filter(|t| !is_blank(Some(t))) {
            None => self.devices.default_endpoint(DataFlow::Capture).map_err(|_| {
                AudioError::InvalidOperation(
                    "Aucun périphérique d'entrée par défaut : branchez un micro ou choisissez une entrée.".to_owned(),
                )
            }),
            Some(wanted) => find_endpoint(&*self.devices, DataFlow::Capture, wanted)?
                .ok_or_else(|| AudioError::InvalidArgument(format!("Périphérique d'entrée introuvable : « {wanted} »."))),
        }
    }

    /// Ouvre une entree, comme [`AudioInputBackend::open_input`], en rendant son type exact.
    pub fn open(&self, settings: &AudioInputSettings, callback: Arc<dyn AudioCaptureCallback>) -> Result<Arc<WasapiInput>, AudioError> {
        match settings.api {
            // L'exclusif n'apporte rien a une prise micro et bloque les autres applications : toujours en partage.
            AudioApi::WasapiShared | AudioApi::WasapiExclusive => Ok(Arc::new(WasapiInput::open(self, settings, callback)?)),
            AudioApi::Null => Err(AudioError::InvalidArgument(
                "Utiliser NullAudioInputBackend pour l'entrée logicielle.".to_owned(),
            )),
            AudioApi::Asio => Err(AudioError::NotSupported(
                "La capture ASIO n'est pas prise en charge : utiliser l'entrée WASAPI du périphérique.".to_owned(),
            )),
            AudioApi::CoreAudio => Err(unknown_api(settings.api)),
        }
    }
}

impl AudioInputBackend for NAudioInputBackend {
    fn name(&self) -> &str {
        "NAudio (WASAPI capture)"
    }

    /// Comme [`input_devices`](Self::input_devices), vide si l'enumeration echoue.
    fn enumerate_input_devices(&self) -> Vec<AudioInputDeviceInfo> {
        self.input_devices().unwrap_or_default()
    }

    fn open_input(
        &self,
        settings: &AudioInputSettings,
        callback: Arc<dyn AudioCaptureCallback>,
    ) -> Result<Arc<dyn AudioInput>, AudioError> {
        Ok(self.open(settings, callback)?)
    }
}

/// Une entree WASAPI ouverte.
pub struct WasapiInput {
    /// `None` une fois liberee.
    capture: Mutex<Option<WasapiCapture>>,
    status: Arc<Status>,
    format: AudioFormat,
    device_format: AudioFormat,
    buffer_frames: usize,
    device_name: String,
}

/// Etat partage avec le thread de capture.
#[derive(Default)]
struct Status {
    running: AtomicBool,
    callback_faults: AtomicI64,
    last_error: Mutex<Option<String>>,
}

impl WasapiInput {
    fn open(
        backend: &NAudioInputBackend,
        settings: &AudioInputSettings,
        callback: Arc<dyn AudioCaptureCallback>,
    ) -> Result<Self, AudioError> {
        let device = backend.resolve_device(settings.device_id.as_deref())?;
        let device_name = device.friendly_name()?;
        let format = settings.format;
        if format.sample_rate == 0 || format.channels == 0 {
            return Err(AudioError::InvalidArgument(
                "Format d'entrée demandé invalide. (Parameter 'settings')".to_owned(),
            ));
        }
        let opened = device.audio_client().and_then(|client| Ok((client.mix_format()?, client)));
        let (mix, client) =
            opened.map_err(|e| AudioError::InvalidOperation(format!("Impossible d'ouvrir l'entrée « {device_name} » : {e}")))?;

        let device_format = mix.to_standard();
        let source_channels = usize::from(device_format.channels);
        // Canal ou paire choisis (Dante, matrice virtuelle, VBAN) : verifies ici, extraits sur le thread de capture.
        let mut selection = None;
        if settings.selects_channels() {
            if source_channels < settings.last_channel() {
                return Err(AudioError::InvalidOperation(format!(
                    "L'entrée « {device_name} » n'a que {source_channels} canaux : impossible de lire {}.",
                    InputChannelMap::phrase(settings.channel_offset, settings.channel_count)
                )));
            }
            selection = Some((settings.channel_offset, settings.channel_count));
        }
        let kind = SampleKind::of(&device_format).ok_or_else(|| {
            AudioError::InvalidOperation(format!(
                "Format de capture de « {device_name} » non pris en charge : {} bits {}.",
                device_format.bits_per_sample,
                device_format.encoding_name()
            ))
        })?;

        let status = Arc::<Status>::default();
        let sink = Sink {
            pipeline: CapturePipeline::new(&device_format, kind, format, selection),
            callback,
            status: status.clone(),
        };
        Ok(WasapiInput {
            capture: Mutex::new(Some(WasapiCapture::new(
                client,
                mix,
                settings.latency_ms.max(5),
                Arc::new(Mutex::new(sink)),
            ))),
            status,
            format,
            device_format: AudioFormat::new(device_format.sample_rate, source_channels),
            buffer_frames: buffer_frames(format.sample_rate, settings.latency_ms.max(1)),
            device_name,
        })
    }

    /// Format natif du peripherique (diagnostic).
    pub fn device_format(&self) -> AudioFormat {
        self.device_format
    }

    /// Paniques du callback avalees (le flux continue).
    pub fn callback_faults(&self) -> i64 {
        self.status.callback_faults.load(Ordering::Relaxed)
    }

    /// Derniere erreur du pilote ayant arrete la capture (`None` si arret normal).
    pub fn last_error(&self) -> Option<String> {
        lock(&self.status.last_error).clone()
    }
}

impl AudioInput for WasapiInput {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn buffer_frames(&self) -> usize {
        self.buffer_frames
    }

    fn device_name(&self) -> &str {
        &self.device_name
    }

    fn is_running(&self) -> bool {
        self.status.running.load(Ordering::SeqCst)
    }

    fn start(&self) -> Result<(), AudioError> {
        let capture = lock(&self.capture);
        let capture = capture.as_ref().ok_or(AudioError::Disposed("WasapiCapture"))?;
        if self.is_running() {
            return Ok(());
        }
        capture.start().map_err(|e| {
            self.status.running.store(false, Ordering::SeqCst);
            AudioError::InvalidOperation(format!("Démarrage de la capture sur « {} » impossible : {e}", self.device_name))
        })
    }

    /// Plus aucun nouveau bloc n'est livre ; le thread de capture finit un peu apres.
    fn stop(&self) {
        if self.status.running.swap(false, Ordering::SeqCst)
            && let Some(capture) = &*lock(&self.capture)
        {
            capture.stop();
        }
    }

    fn dispose(&self) {
        self.stop();
        *lock(&self.capture) = None;
    }
}

/// Reception sur le thread de capture : conversion, puis callback. Aucune E/S.
struct Sink {
    pipeline: CapturePipeline,
    callback: Arc<dyn AudioCaptureCallback>,
    status: Arc<Status>,
}

impl CaptureSink for Sink {
    /// Marque l'entree en marche ici, une fois la capture precedente finie : sa fin la marquerait arretee.
    fn prepare(&mut self, max_bytes: usize) {
        self.pipeline.reserve(max_bytes);
        *lock(&self.status.last_error) = None;
        self.status.running.store(true, Ordering::SeqCst);
    }

    fn data(&mut self, data: &[u8]) {
        if !self.status.running.load(Ordering::SeqCst) {
            return;
        }
        let Some((samples, frames)) = self.pipeline.process(data) else {
            return;
        };
        if catch_unwind(AssertUnwindSafe(|| self.callback.capture(samples, frames))).is_err() {
            self.status.callback_faults.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn stopped(&mut self, error: Option<DeviceError>) {
        if let Some(error) = error {
            *lock(&self.status.last_error) = Some(error.message);
        }
        self.status.running.store(false, Ordering::SeqCst);
    }
}

/// Octets du peripherique vers le format demande : decodage, canaux, reechantillonnage.
pub(crate) struct CapturePipeline {
    kind: SampleKind,
    block_align: usize,
    source_channels: usize,
    target_channels: usize,
    /// Premier canal et nombre de canaux lus ; `None` : tous.
    selection: Option<(usize, usize)>,
    /// Frequence demandee sur frequence du peripherique.
    ratio: f64,
    resampler: Option<WdlResampler>,
    decoded: Vec<f32>,
    mapped: Vec<f32>,
    resampled: Vec<f32>,
}

impl CapturePipeline {
    pub fn new(device: &WaveFormat, kind: SampleKind, target: AudioFormat, selection: Option<(usize, usize)>) -> Self {
        let resamples = device.sample_rate != target.sample_rate;
        CapturePipeline {
            kind,
            block_align: device.block_align.into(),
            source_channels: device.channels.into(),
            target_channels: target.channels,
            selection,
            ratio: f64::from(target.sample_rate) / f64::from(device.sample_rate),
            // Pilote par l'entree : on fournit N frames, il rend ce qu'il peut.
            resampler: resamples.then(|| WdlResampler::new(FeedMode::Input, device.sample_rate, target.sample_rate, target.channels)),
            decoded: Vec::new(),
            mapped: Vec::new(),
            resampled: Vec::new(),
        }
    }

    /// Alloue pour des blocs d'au plus `max_bytes` octets. Un bloc plus grand allouerait dans `process`.
    pub fn reserve(&mut self, max_bytes: usize) {
        let frames = max_bytes / self.block_align.max(1);
        grow(&mut self.decoded, frames * self.source_channels);
        grow(&mut self.mapped, frames * self.target_channels);
        let max_output = max_output(frames, self.ratio);
        if let Some(resampler) = &mut self.resampler {
            resampler.reserve(frames);
            grow(&mut self.resampled, max_output * self.target_channels);
        }
    }

    /// Convertit un bloc ; `None` s'il n'y a rien a livrer.
    pub fn process(&mut self, data: &[u8]) -> Option<(&[f32], usize)> {
        let frames = data.len().checked_div(self.block_align)?;
        if frames == 0 {
            return None;
        }
        let (from, to) = (self.source_channels, self.target_channels);
        grow(&mut self.decoded, frames * from);
        let decoded = &mut self.decoded[..frames * from];
        decode(self.kind, &data[..frames * self.block_align], decoded);

        let mapped = if let Some((offset, count)) = self.selection {
            grow(&mut self.mapped, frames * to);
            let mapped = &mut self.mapped[..frames * to];
            InputChannelMap::extract(decoded, from, mapped, to, frames, offset, count);
            mapped
        } else if from == to {
            decoded
        } else {
            grow(&mut self.mapped, frames * to);
            let mapped = &mut self.mapped[..frames * to];
            map_channels(decoded, from, mapped, to);
            mapped
        };

        let max_output = max_output(frames, self.ratio);
        let Some(resampler) = &mut self.resampler else {
            return Some((mapped, frames));
        };
        resampler.prepare(frames).copy_from_slice(mapped);
        grow(&mut self.resampled, max_output * to);
        let produced = resampler.process(&mut self.resampled, 0, frames, max_output);
        (produced > 0).then(|| (&self.resampled[..produced * to], produced))
    }
}

/// Frames que le reechantillonneur peut rendre pour ce bloc.
fn max_output(frames: usize, ratio: f64) -> usize {
    (frames as f64 * ratio).ceil() as usize + 64
}

fn grow(buffer: &mut Vec<f32>, samples: usize) {
    if buffer.len() < samples {
        buffer.resize(samples, 0.0);
    }
}

/// Mono : moyenne de tous les canaux. Sinon : mono duplique, canaux surnumeraires ignores.
fn map_channels(source: &[f32], from: usize, target: &mut [f32], to: usize) {
    if to == 1 {
        let norm = 1.0 / from as f32;
        for (out, frame) in target.iter_mut().zip(source.chunks_exact(from)) {
            *out = frame.iter().fold(0.0, |sum, v| sum + v) * norm;
        }
        return;
    }
    for (out, frame) in target.chunks_exact_mut(to).zip(source.chunks_exact(from)) {
        for (c, v) in out.iter_mut().enumerate() {
            *v = frame[c.min(from - 1)];
        }
    }
}
