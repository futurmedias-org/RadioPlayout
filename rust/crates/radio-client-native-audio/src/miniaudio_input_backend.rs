use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

use radio_audio::recording::{
    AudioCaptureCallback, AudioInput, AudioInputBackend, AudioInputDeviceInfo, AudioInputSettings, InputChannelMap,
};
use radio_audio::{AudioApi, AudioError, AudioFormat};

use crate::interop::{NO_DEVICE, NativeStream, RtBuffer, StreamRequest};
use crate::miniaudio_backend::{MAX_CHUNK_FRAMES, MiniaudioBackend, buffer_frames};
use crate::miniaudio_context::{MiniaudioContext, NativeAudioError};

/// Entrees audio natives par miniaudio (micro du voice tracking et micro a l'antenne) : WASAPI partage sous Windows, Core Audio sous macOS,
/// backend null pour les tests (blocs de silence a la cadence demandee). L'entree livre du float32 entrelace au format demande : miniaudio
/// convertit les canaux (stereo moyennee vers mono, mono recopie) et la frequence. Un peripherique absent ou un format refuse echouent a
/// l'ouverture, jamais dans le callback ; une panique du callback est avalee et comptee.
pub struct MiniaudioInputBackend {
    context: Arc<MiniaudioContext>,
    owns_context: bool,
    name: String,
}

impl MiniaudioInputBackend {
    /// Backend sur son propre contexte : pilote du systeme.
    pub fn new() -> Result<Self, NativeAudioError> {
        Ok(Self::on(MiniaudioContext::new()?, true))
    }

    /// Backend sur son propre contexte : backend null (tests sans carte son).
    pub fn null() -> Result<Self, NativeAudioError> {
        Ok(Self::on(MiniaudioContext::null()?, true))
    }

    /// Backend sur un contexte partage (avec [`MiniaudioBackend`]) ; le contexte reste a l'appelant.
    pub fn with_context(context: Arc<MiniaudioContext>) -> Self {
        Self::on(context, false)
    }

    fn on(context: Arc<MiniaudioContext>, owns_context: bool) -> Self {
        MiniaudioInputBackend {
            name: format!("miniaudio ({}, capture)", context.backend_name()),
            context,
            owns_context,
        }
    }

    pub fn context(&self) -> &Arc<MiniaudioContext> {
        &self.context
    }

    /// Entrees du pilote, avec leur format de mixage partage (2 canaux / 48 kHz quand le pilote ne le dit pas).
    pub fn input_devices(&self) -> Result<Vec<AudioInputDeviceInfo>, AudioError> {
        let api = self.context.shared_api();
        let devices = self.context.devices(true, true)?;
        Ok(devices
            .into_iter()
            .map(|d| AudioInputDeviceInfo {
                id: d.id,
                name: d.name,
                api,
                is_default: d.is_default,
                channels: if d.channels > 0 { d.channels } else { 2 },
                sample_rate: if d.sample_rate > 0 {
                    d.sample_rate
                } else {
                    MiniaudioBackend::DEFAULT_SAMPLE_RATE
                },
            })
            .collect())
    }

    /// Ouvre une entree, comme [`AudioInputBackend::open_input`], en rendant son type exact.
    pub fn open(&self, settings: &AudioInputSettings, callback: Arc<dyn AudioCaptureCallback>) -> Result<Arc<MiniaudioInput>, AudioError> {
        if settings.api == AudioApi::Asio {
            return Err(AudioError::NotSupported(
                "La capture ASIO n'est pas prise en charge : utiliser l'entrée du périphérique (WASAPI ou Core Audio).".to_owned(),
            ));
        }
        if settings.api == AudioApi::Null && self.context.is_system_driver() {
            return Err(AudioError::InvalidArgument(
                "Utiliser NullAudioInputBackend pour l'entrée logicielle. (Parameter 'settings')".to_owned(),
            ));
        }
        if settings.format.sample_rate == 0 || settings.format.channels == 0 {
            return Err(AudioError::InvalidArgument(
                "Format d'entrée demandé invalide. (Parameter 'settings')".to_owned(),
            ));
        }

        // L'exclusif n'apporte rien a une prise micro et bloque les autres applications : toujours en partage.
        let id = self.context.resolve_id(true, settings.device_id.as_deref())?;
        let id = id.as_deref();
        let wanted = settings.device_id.as_deref().unwrap_or_default();
        let period_ms = settings
            .latency_ms
            .clamp(MiniaudioBackend::MIN_PERIOD_MS, MiniaudioBackend::MAX_PERIOD_MS);

        // Canal ou paire choisis (Dante, matrice virtuelle, VBAN) : flux ouvert avec tous les canaux du peripherique, la selection extraite au
        // format demande sur le thread de capture. Sans selection : miniaudio convertit tous les canaux, comme avant.
        let mut selection = None;
        if settings.selects_channels() {
            let mut device_channels = self.context.device_channels(true, id)?;
            let what = if id.is_none() {
                "L'entrée par défaut".to_owned()
            } else {
                format!("L'entrée « {wanted} »")
            };
            let channels = InputChannelMap::phrase(settings.channel_offset, settings.channel_count);
            if device_channels == 0 {
                // Canaux inconnus (backend null, pilote muet) : la stereo de mixage est sure, au-dela on refuse plutot que de deviner.
                if settings.last_channel() > 2 {
                    return Err(AudioError::InvalidOperation(format!(
                        "{what} n'annonce pas son nombre de canaux : impossible de lire {channels} (choisir le canal 1, le canal 2 ou la paire 1-2)."
                    )));
                }
                device_channels = 2;
            }
            if device_channels < settings.last_channel() {
                return Err(AudioError::InvalidOperation(format!(
                    "{what} n'a que {device_channels} canaux : impossible de lire {channels}."
                )));
            }
            selection = Some(ChannelSelection {
                offset: settings.channel_offset,
                count: settings.channel_count,
                device_channels,
            });
        }

        let capture = Arc::new(CaptureState::new(callback, settings.format, selection));
        let stream = CaptureState::try_open(&capture, &self.context, id, period_ms)?.map_err(|code| {
            AudioError::InvalidOperation(match id {
                None if code == NO_DEVICE => {
                    "Aucun périphérique d'entrée par défaut : branchez un micro ou choisissez une entrée.".to_owned()
                }
                None => format!(
                    "Impossible d'ouvrir l'entrée par défaut : {}.",
                    self.context.native().describe(code)
                ),
                Some(_) => format!(
                    "Impossible d'ouvrir l'entrée « {wanted} » : {}.",
                    self.context.native().describe(code)
                ),
            })
        })?;
        Ok(Arc::new(MiniaudioInput {
            buffer_frames: buffer_frames(stream.period_frames, settings.format.sample_rate, period_ms),
            capture,
            stream,
        }))
    }

    /// Ferme le contexte s'il appartient a ce backend (les entrees encore ouvertes avec lui).
    pub fn dispose(&self) {
        if self.owns_context {
            self.context.dispose();
        }
    }
}

impl AudioInputBackend for MiniaudioInputBackend {
    fn name(&self) -> &str {
        &self.name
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

/// Une entree miniaudio ouverte. Le callback natif (thread de capture du pilote) livre des blocs de taille fixe au format demande ; rien n'est
/// livre tant que l'entree est arretee.
///
/// Fermee par [`dispose`](AudioInput::dispose), au `drop`, ou avec son contexte.
pub struct MiniaudioInput {
    capture: Arc<CaptureState>,
    stream: NativeStream,
    buffer_frames: usize,
}

impl MiniaudioInput {
    /// Canal ou paire lus (« Canal 2 », « 3-4 ») ; « tous les canaux » sans selection.
    pub fn channel_label(&self) -> String {
        match &self.capture.selection {
            Some((s, _)) => InputChannelMap::label(s.offset, s.count),
            None => InputChannelMap::label(0, 0),
        }
    }

    /// Canaux du flux ouvert sur le pilote (ceux du peripherique quand une selection est faite).
    pub fn stream_channels(&self) -> usize {
        self.capture.stream_format.channels
    }

    /// Format natif du peripherique (diagnostic).
    pub fn device_format(&self) -> AudioFormat {
        self.stream.device_format
    }

    /// Blocs livres au callback depuis l'ouverture.
    pub fn blocks(&self) -> i64 {
        self.capture.blocks.load(Ordering::Relaxed)
    }

    /// Paniques du callback avalees (le flux continue).
    pub fn callback_faults(&self) -> i64 {
        self.capture.faults.load(Ordering::Relaxed)
    }
}

impl AudioInput for MiniaudioInput {
    /// Format livre au callback (celui demande : miniaudio convertit si le peripherique differe).
    fn format(&self) -> AudioFormat {
        self.capture.format
    }

    /// Taille fixe des blocs de capture, en frames : borne de la latence d'entree.
    fn buffer_frames(&self) -> usize {
        self.buffer_frames
    }

    fn device_name(&self) -> &str {
        &self.stream.device_name
    }

    /// Vrai entre `start` et `stop` tant que le pilote tourne (faux si le peripherique a disparu).
    fn is_running(&self) -> bool {
        self.capture.is_running() && self.stream.is_started()
    }

    fn start(&self) -> Result<(), AudioError> {
        if !self.stream.is_open() {
            return Err(AudioError::Disposed("MiniaudioInput"));
        }
        if self.is_running() {
            return Ok(());
        }
        self.capture.set_running(true);
        self.stream.start().map_err(|e| {
            self.capture.set_running(false);
            AudioError::InvalidOperation(format!("Démarrage de la capture sur « {} » impossible : {e}", self.device_name()))
        })
    }

    fn stop(&self) {
        if self.capture.is_running() {
            self.capture.set_running(false);
            self.stream.stop();
        }
    }

    fn dispose(&self) {
        self.capture.set_running(false);
        self.stream.close();
    }
}

/// Canal ou paire a extraire d'un flux ouvert avec les canaux du peripherique.
pub(crate) struct ChannelSelection {
    pub offset: usize,
    pub count: usize,
    pub device_channels: usize,
}

/// Ce que le callback natif lit : partage avec l'entree, garde en vie par le flux jusqu'a sa fermeture.
pub(crate) struct CaptureState {
    callback: Arc<dyn AudioCaptureCallback>,
    format: AudioFormat,
    stream_format: AudioFormat,
    /// Selection et son tampon au format demande (`None` : flux au format demande, livre tel quel). Alloue a l'ouverture.
    selection: Option<(ChannelSelection, RtBuffer)>,
    running: AtomicBool,
    blocks: AtomicI64,
    faults: AtomicI64,
}

impl CaptureState {
    pub fn new(callback: Arc<dyn AudioCaptureCallback>, format: AudioFormat, selection: Option<ChannelSelection>) -> Self {
        CaptureState {
            callback,
            format,
            stream_format: selection
                .as_ref()
                .map_or(format, |s| AudioFormat::new(format.sample_rate, s.device_channels)),
            selection: selection.map(|s| (s, RtBuffer::new(MAX_CHUNK_FRAMES * format.channels))),
            running: AtomicBool::new(false),
            blocks: AtomicI64::new(0),
            faults: AtomicI64::new(0),
        }
    }

    fn try_open(
        this: &Arc<Self>,
        context: &Arc<MiniaudioContext>,
        device_id: Option<&str>,
        period_ms: u32,
    ) -> Result<Result<NativeStream, i32>, AudioError> {
        let request = StreamRequest::Input { capture: on_capture };
        // SAFETY: `on_capture` lit son `user` comme un `&CaptureState`, le type de `this`.
        unsafe { NativeStream::try_open(context, this.clone(), device_id, request, this.stream_format, period_ms as i32) }
    }

    pub fn set_running(&self, running: bool) {
        self.running.store(running, Ordering::SeqCst);
    }

    fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    // ------------------------------------------------------ thread de capture du pilote : zero allocation, aucune panique sortante

    fn deliver(&self, input: &[f32], frames: usize, channels: usize) {
        self.blocks.fetch_add(1, Ordering::Relaxed);
        if catch_unwind(AssertUnwindSafe(|| self.deliver_block(input, frames, channels))).is_err() {
            self.faults.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn deliver_block(&self, input: &[f32], frames: usize, channels: usize) {
        let Some((selection, selected)) = &self.selection else {
            self.callback.capture(input, frames);
            return;
        };
        // Canal ou paire choisis : extraits par morceaux dans le tampon pre-alloue, au nombre de canaux demande. Le flux est ouvert avec
        // les canaux du peripherique ; s'il en livrait moins (ceinture et bretelles), la selection est ramenee dans le bloc.
        let count = selection.count.min(channels);
        let offset = selection.offset.min(channels - count);
        let out_channels = self.format.channels;
        // Un second thread de capture serait une faute du pilote : son bloc est perdu.
        let _ = selected.with(|selected| {
            for block in input.chunks(MAX_CHUNK_FRAMES * channels) {
                let n = block.len() / channels;
                let target = &mut selected[..n * out_channels];
                InputChannelMap::extract(block, channels, target, out_channels, n, offset, count);
                self.callback.capture(target, n);
            }
        });
    }
}

/// Callback natif de capture (`ra_capture_proc`).
///
/// # Safety
/// `user` pointe un [`CaptureState`] vivant ; `input` a `frames * channels` echantillons, que personne n'ecrit pendant l'appel.
pub(crate) unsafe extern "C" fn on_capture(user: *mut c_void, input: *const f32, frames: u32, channels: u32) {
    let (frames, channels) = (frames as usize, channels as usize);
    if input.is_null() || frames == 0 || channels == 0 {
        return;
    }
    // SAFETY: contrat de la fonction.
    let (state, input) = unsafe {
        (
            &*user.cast_const().cast::<CaptureState>(),
            std::slice::from_raw_parts(input, frames * channels),
        )
    };
    if state.is_running() {
        // `deliver` compte deja les pannes du callback ; rien ne doit remonter vers le pilote.
        let _ = catch_unwind(AssertUnwindSafe(|| state.deliver(input, frames, channels)));
    }
}
