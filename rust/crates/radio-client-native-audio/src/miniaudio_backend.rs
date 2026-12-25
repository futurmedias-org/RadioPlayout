use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use radio_audio::{
    AudioApi, AudioBackend, AudioDeviceInfo, AudioError, AudioFormat, AudioOutput, AudioOutputSettings, AudioRenderCallback,
};

use crate::interop::{NativeStream, RtBuffer, StreamRequest, lock};
use crate::miniaudio_context::{MiniaudioContext, NativeAudioBackend, NativeAudioError};

/// Taille maximale d'un appel au rendu ou au callback de capture : sous la taille de bloc maximale du moteur.
pub(crate) const MAX_CHUNK_FRAMES: usize = 4096;

/// Sorties audio natives par miniaudio (bibliotheque radioaudio) : WASAPI partage et exclusif sous Windows, Core Audio sous macOS, backend
/// null pour les tests. Meme comportement que le backend NAudio : identifiants de peripheriques identiques sous WASAPI, repli de l'exclusif
/// vers le partage (dit par [`AudioOutput::effective_api`]), periode = latence demandee bornee, callback qui remplit toujours tout le tampon.
/// miniaudio convertit vers le format du peripherique ; le moteur tourne a la frequence de mixage du peripherique
/// ([`shared_mix_format`](Self::shared_mix_format)), ce qui evite tout reechantillonnage. ASIO n'en fait pas partie (voir
/// [`ApiRoutingBackend`](crate::ApiRoutingBackend)).
pub struct MiniaudioBackend {
    context: Arc<MiniaudioContext>,
    owns_context: bool,
    name: String,
    opened: Mutex<Vec<Weak<MiniaudioOutput>>>,
}

impl MiniaudioBackend {
    /// Periode minimale (ms) : en dessous, les pilotes en partage arrondissent de toute facon a leur propre periode.
    pub const MIN_PERIOD_MS: u32 = 3;

    /// Periode maximale (ms) : au-dela, la latence n'a plus de sens a l'antenne.
    pub const MAX_PERIOD_MS: u32 = 200;

    /// Frequence retenue quand le pilote n'en impose aucune (backend null).
    pub const DEFAULT_SAMPLE_RATE: u32 = 48000;

    /// Backend sur son propre contexte : pilote du systeme.
    pub fn new() -> Result<Self, NativeAudioError> {
        Ok(Self::on(MiniaudioContext::new()?, true))
    }

    /// Backend sur son propre contexte : backend null (tests sans carte son).
    pub fn null() -> Result<Self, NativeAudioError> {
        Ok(Self::on(MiniaudioContext::null()?, true))
    }

    /// Backend sur un contexte partage (avec [`MiniaudioInputBackend`](crate::MiniaudioInputBackend)) ; le contexte reste a l'appelant.
    pub fn with_context(context: Arc<MiniaudioContext>) -> Self {
        Self::on(context, false)
    }

    fn on(context: Arc<MiniaudioContext>, owns_context: bool) -> Self {
        MiniaudioBackend {
            name: format!("miniaudio ({})", context.backend_name()),
            context,
            owns_context,
            opened: Mutex::default(),
        }
    }

    pub fn context(&self) -> &Arc<MiniaudioContext> {
        &self.context
    }

    /// Sorties du pilote ; sous WASAPI, chaque point de terminaison est propose en partage et en exclusif (comme NAudio).
    pub fn output_devices(&self) -> Result<Vec<AudioDeviceInfo>, AudioError> {
        let apis: &[AudioApi] = match self.context.backend() {
            NativeAudioBackend::Wasapi => &[AudioApi::WasapiShared, AudioApi::WasapiExclusive],
            _ => &[self.context.shared_api()],
        };
        let devices = self.context.devices(false, true)?;
        Ok(devices
            .iter()
            .flat_map(|d| {
                apis.iter().map(|&api| AudioDeviceInfo {
                    id: d.id.clone(),
                    name: d.name.clone(),
                    api,
                    is_default: d.is_default,
                    channels: d.channels,
                })
            })
            .collect())
    }

    /// Format de mixage partage d'une sortie (`None` = celle par defaut ; identifiant ou partie du nom) : la frequence que le systeme impose
    /// en partage (WASAPI) ou la frequence nominale du peripherique (Core Audio). Le moteur s'y aligne. Echoue si la sortie est absente.
    pub fn shared_mix_format(&self, device_id_or_name: Option<&str>) -> Result<AudioFormat, AudioError> {
        let id = self.context.resolve_id(false, device_id_or_name)?;
        let (channels, rate) = self.context.mix_format(false, id.as_deref())?;
        Ok(AudioFormat::new(
            if rate > 0 { rate } else { Self::DEFAULT_SAMPLE_RATE },
            if channels > 0 { channels } else { 2 },
        ))
    }

    /// Ouvre une sortie, comme [`AudioBackend::open_output`], en rendant son type exact.
    pub fn open(&self, settings: &AudioOutputSettings, callback: Arc<dyn AudioRenderCallback>) -> Result<Arc<MiniaudioOutput>, AudioError> {
        let AudioFormat { sample_rate, channels } = settings.format;
        if settings.api == AudioApi::Asio {
            return Err(AudioError::NotSupported(
                "ASIO ne passe pas par miniaudio : sous Windows, le poste le confie à NAudio.".to_owned(),
            ));
        }
        if settings.api == AudioApi::Null && self.context.is_system_driver() {
            return Err(AudioError::InvalidArgument(
                "Utiliser NullAudioBackend pour la sortie logicielle. (Parameter 'settings')".to_owned(),
            ));
        }
        if sample_rate == 0 || channels == 0 {
            return Err(AudioError::InvalidArgument(format!(
                "Format de sortie invalide : {sample_rate} Hz / {channels} canaux. (Parameter 'settings')"
            )));
        }

        let id = self.context.resolve_id(false, settings.device_id.as_deref())?;
        let id = id.as_deref();
        let wanted = settings.device_id.as_deref().unwrap_or_default();
        let period_ms = settings.latency_ms.clamp(Self::MIN_PERIOD_MS, Self::MAX_PERIOD_MS);
        // L'exclusif n'existe que sous WASAPI (et se simule sur le backend null) ; Core Audio est toujours partage.
        let exclusive = settings.api == AudioApi::WasapiExclusive
            && matches!(self.context.backend(), NativeAudioBackend::Wasapi | NativeAudioBackend::Null);

        // Canaux choisis sur un peripherique multicanal : flux ouvert avec tous ses canaux, la stereo du moteur deposee a channel_offset.
        let offset = settings.channel_offset;
        let mut device_channels = 0;
        if offset > 0 {
            device_channels = self.context.device_channels(false, id)?;
            let what = if id.is_none() {
                "La sortie par défaut".to_owned()
            } else {
                format!("La sortie « {wanted} »")
            };
            let pair = format!("{}-{}", offset + 1, offset + channels);
            if device_channels == 0 {
                return Err(AudioError::InvalidOperation(format!(
                    "{what} n'annonce pas son nombre de canaux : impossible de jouer sur les canaux {pair} (choisir 1-2, ou le pilote ASIO de la carte)."
                )));
            }
            if device_channels < offset + channels {
                return Err(AudioError::InvalidOperation(format!(
                    "{what} n'a que {device_channels} canaux : impossible de jouer sur les canaux {pair}."
                )));
            }
        }

        let render = Arc::new(RenderState::new(callback, settings.format, offset, device_channels));
        let mut fallback = None;
        let mut opened = RenderState::try_open(&render, &self.context, id, exclusive, period_ms)?;
        if exclusive && let Err(code) = opened {
            // Exclusif refuse (peripherique occupe, format, mode interdit) : repli en partage sur le meme peripherique.
            fallback = Some(self.context.native().describe(code));
            opened = RenderState::try_open(&render, &self.context, id, false, period_ms)?;
        }
        let stream = opened.map_err(|code| {
            let what = if id.is_none() {
                "la sortie par défaut".to_owned()
            } else {
                format!("la sortie « {wanted} »")
            };
            let reason = self.context.native().describe(code);
            AudioError::InvalidOperation(format!(
                "Impossible d'ouvrir {what} ({sample_rate} Hz, {channels} canaux) : {reason}."
            ))
        })?;

        let output = Arc::new(MiniaudioOutput {
            buffer_frames: buffer_frames(stream.period_frames, sample_rate, period_ms),
            effective_api: effective_api(self.context.backend(), settings.api, stream.is_exclusive),
            fallback_reason: fallback,
            render,
            stream,
        });
        let mut list = lock(&self.opened);
        list.retain(|o| o.strong_count() > 0);
        list.push(Arc::downgrade(&output));
        Ok(output)
    }

    /// La sortie de ce backend derriere un `Arc<dyn AudioOutput>` rendu par le moteur ; `None` si elle vient d'un autre backend.
    pub fn output(&self, output: &Arc<dyn AudioOutput>) -> Option<Arc<MiniaudioOutput>> {
        let address = Arc::as_ptr(output).cast::<()>();
        // Un `Weak` garde l'adresse reservee : deux sorties de la liste n'ont jamais la meme.
        lock(&self.opened).iter().find(|o| o.as_ptr().cast::<()>() == address)?.upgrade()
    }

    /// Ferme le contexte s'il appartient a ce backend (les sorties encore ouvertes avec lui).
    pub fn dispose(&self) {
        if self.owns_context {
            self.context.dispose();
        }
    }
}

impl AudioBackend for MiniaudioBackend {
    fn name(&self) -> &str {
        &self.name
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
        Ok(self.open(settings, callback)?)
    }
}

/// API reellement ouverte, selon le pilote et le mode obtenu.
pub(crate) fn effective_api(backend: NativeAudioBackend, requested: AudioApi, exclusive: bool) -> AudioApi {
    match backend {
        NativeAudioBackend::Wasapi if exclusive => AudioApi::WasapiExclusive,
        NativeAudioBackend::Wasapi => AudioApi::WasapiShared,
        NativeAudioBackend::CoreAudio => AudioApi::CoreAudio,
        // Backend null (tests) et pilotes Linux : l'API demandee, l'exclusif refuse devenant partage (meme regle que WASAPI).
        _ if requested == AudioApi::WasapiExclusive && !exclusive => AudioApi::WasapiShared,
        _ => requested,
    }
}

/// Taille des blocs : celle annoncee par le flux, sinon la periode demandee a la frequence du moteur.
pub(crate) fn buffer_frames(announced: i32, sample_rate: u32, period_ms: u32) -> usize {
    match usize::try_from(announced) {
        Ok(frames) if frames > 0 => frames,
        _ => (sample_rate as usize * period_ms as usize / 1000).max(1),
    }
}

/// Une sortie miniaudio ouverte. Le callback natif (thread du pilote) appelle [`AudioRenderCallback::render`] par blocs d'au plus 4096 frames,
/// sans allocation ni verrou ; une panique du rendu, ou une sortie arretee, donne du silence : le tampon est toujours rempli.
///
/// Fermee par [`dispose`](AudioOutput::dispose), au `drop`, ou avec son contexte.
pub struct MiniaudioOutput {
    render: Arc<RenderState>,
    stream: NativeStream,
    buffer_frames: usize,
    effective_api: AudioApi,
    fallback_reason: Option<String>,
}

impl MiniaudioOutput {
    /// Premier canal du peripherique ou part la stereo du moteur (0 = canaux 1-2).
    pub fn channel_offset(&self) -> usize {
        if self.render.routed.is_some() {
            self.render.channel_offset
        } else {
            0
        }
    }

    /// Format interne du peripherique (diagnostic).
    pub fn device_format(&self) -> AudioFormat {
        self.stream.device_format
    }

    /// Periode du peripherique en frames, a sa frequence (diagnostic).
    pub fn device_period_frames(&self) -> usize {
        usize::try_from(self.stream.device_period_frames).unwrap_or(0)
    }

    /// Raison du repli en partage quand l'exclusif a ete refuse ; `None` sinon.
    pub fn fallback_reason(&self) -> Option<&str> {
        self.fallback_reason.as_deref()
    }

    /// Callbacks rendus depuis l'ouverture (silence d'une sortie arretee non compte).
    pub fn callbacks(&self) -> i64 {
        self.render.callbacks.load(Ordering::Relaxed)
    }

    /// Paniques du rendu avalees (bloc rendu en silence).
    pub fn callback_faults(&self) -> i64 {
        self.render.faults.load(Ordering::Relaxed)
    }
}

impl AudioOutput for MiniaudioOutput {
    /// Format livre par le moteur (celui demande ; miniaudio convertit vers le peripherique).
    fn format(&self) -> AudioFormat {
        self.render.format
    }

    /// Taille fixe des blocs du callback, en frames : la periode demandee (latence bornee) a la frequence du moteur.
    fn buffer_frames(&self) -> usize {
        self.buffer_frames
    }

    fn effective_api(&self) -> AudioApi {
        self.effective_api
    }

    fn device_name(&self) -> &str {
        &self.stream.device_name
    }

    fn start(&self) -> Result<(), AudioError> {
        if !self.stream.is_open() {
            return Err(AudioError::Disposed("MiniaudioOutput"));
        }
        self.render.set_running(true);
        self.stream.start().map_err(|e| {
            self.render.set_running(false);
            AudioError::InvalidOperation(format!("Démarrage de la sortie « {} » impossible : {e}", self.device_name()))
        })
    }

    fn stop(&self) {
        self.render.set_running(false); // le callback rend du silence des maintenant
        self.stream.stop();
    }

    fn dispose(&self) {
        self.render.set_running(false);
        self.stream.close();
    }

    /// Taille reelle des blocs demandes par le pilote (0 tant qu'aucun callback n'a eu lieu).
    fn observed_callback_frames(&self) -> Option<usize> {
        Some(self.render.observed_frames())
    }
}

/// Ce que le callback natif lit : partage avec la sortie, garde en vie par le flux jusqu'a sa fermeture.
pub(crate) struct RenderState {
    callback: Arc<dyn AudioRenderCallback>,
    format: AudioFormat,
    stream_format: AudioFormat,
    channel_offset: usize,
    /// Stereo du moteur avant depot sur les canaux choisis (`None` : flux au format du moteur, rendu en place). Alloue a l'ouverture.
    routed: Option<RtBuffer>,
    running: AtomicBool,
    observed_frames: AtomicUsize,
    callbacks: AtomicI64,
    faults: AtomicI64,
}

impl RenderState {
    /// `channel_offset` : premier canal du peripherique (0 = canaux 1-2) ; au-dela de 0, flux ouvert a `device_channels`.
    pub fn new(callback: Arc<dyn AudioRenderCallback>, format: AudioFormat, channel_offset: usize, device_channels: usize) -> Self {
        let routes = channel_offset > 0 && device_channels >= channel_offset + format.channels;
        RenderState {
            callback,
            format,
            stream_format: if routes {
                AudioFormat::new(format.sample_rate, device_channels)
            } else {
                format
            },
            channel_offset,
            routed: routes.then(|| RtBuffer::new(MAX_CHUNK_FRAMES * format.channels)),
            running: AtomicBool::new(false),
            observed_frames: AtomicUsize::new(0),
            callbacks: AtomicI64::new(0),
            faults: AtomicI64::new(0),
        }
    }

    fn try_open(
        this: &Arc<Self>,
        context: &Arc<MiniaudioContext>,
        device_id: Option<&str>,
        exclusive: bool,
        period_ms: u32,
    ) -> Result<Result<NativeStream, i32>, AudioError> {
        let request = StreamRequest::Output {
            exclusive,
            render: on_render,
        };
        // SAFETY: `on_render` lit son `user` comme un `&RenderState`, le type de `this`.
        unsafe { NativeStream::try_open(context, this.clone(), device_id, request, this.stream_format, period_ms as i32) }
    }

    pub fn set_running(&self, running: bool) {
        self.running.store(running, Ordering::SeqCst);
    }

    pub fn observed_frames(&self) -> usize {
        self.observed_frames.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub fn faults(&self) -> i64 {
        self.faults.load(Ordering::Relaxed)
    }

    // -------------------------------------------------------------- thread du pilote : zero allocation, aucun verrou, aucune panique sortante

    fn render(&self, output: &mut [f32], frames: usize, channels: usize) {
        self.observed_frames.store(frames, Ordering::Release);
        self.callbacks.fetch_add(1, Ordering::Relaxed);
        for block in output.chunks_mut(MAX_CHUNK_FRAMES * channels) {
            let n = block.len() / channels;
            // Canaux choisis : rendu dans le tampon stereo, puis depot a channel_offset ; sinon rendu en place.
            let Some(routed) = &self.routed else {
                self.render_block(block, n);
                continue;
            };
            let source = self.format.channels;
            let done = routed.with(|engine| {
                let engine = &mut engine[..n * source];
                self.render_block(engine, n);
                route(engine, block, n, source, channels, self.channel_offset);
            });
            if done.is_none() {
                block.fill(0.0);
            }
        }
    }

    fn render_block(&self, target: &mut [f32], frames: usize) {
        if catch_unwind(AssertUnwindSafe(|| self.callback.render(target, frames))).is_err() {
            target.fill(0.0); // le bus a deja isole la panne ; ceinture et bretelles : silence, jamais de panique vers le pilote
            self.faults.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Callback natif de rendu (`ra_render_proc`).
///
/// # Safety
/// `user` pointe un [`RenderState`] vivant ; `output` a `frames * channels` echantillons initialises, a ce seul thread pendant l'appel.
pub(crate) unsafe extern "C" fn on_render(user: *mut c_void, output: *mut f32, frames: u32, channels: u32) {
    let (frames, channels) = (frames as usize, channels as usize);
    if output.is_null() || frames == 0 || channels == 0 {
        return;
    }
    // SAFETY: contrat de la fonction.
    let (state, output) = unsafe {
        (
            &*user.cast_const().cast::<RenderState>(),
            std::slice::from_raw_parts_mut(output, frames * channels),
        )
    };
    if state.running.load(Ordering::SeqCst) {
        // `render` isole deja chaque bloc ; rien ne doit remonter vers le pilote.
        if catch_unwind(AssertUnwindSafe(|| state.render(output, frames, channels))).is_ok() {
            return;
        }
    }
    output.fill(0.0);
}

/// Depose `source` canaux entrelaces sur les canaux `offset` et suivants d'un bloc de `channels` canaux ; les autres canaux sont mis a zero.
/// Sans allocation (thread du pilote).
pub(crate) fn route(engine: &[f32], device: &mut [f32], frames: usize, source: usize, channels: usize, offset: usize) {
    let device = &mut device[..frames * channels];
    device.fill(0.0);
    for (from, to) in engine.chunks_exact(source).zip(device.chunks_exact_mut(channels)) {
        to[offset..offset + source].copy_from_slice(from);
    }
}
