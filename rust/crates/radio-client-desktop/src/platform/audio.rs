//! Audio natif du poste, par miniaudio : WASAPI partage et exclusif sous Windows (ASIO a part), Core Audio sous macOS. La bibliotheque `radioaudio` est a cote
//! de l'executable ; si elle ne se charge pas, le journal le dit et le poste tourne sur l'horloge logicielle.

use std::sync::Arc;

use radio_audio::{
    AudioBackend, AudioDeviceInfo, AudioEngine, AudioEngineOptions, AudioError, AudioFormat, AudioOutput, AudioOutputSettings, MixBus,
    decoding::AudioDecoderFactory,
    recording::{AudioInputBackend, AudioInputDeviceInfo},
};
use radio_client_core::{ClientConfig, audio_api_policy, client_config::AudioBusConfig};
use radio_client_native_audio::{MiniaudioBackend, MiniaudioContext, MiniaudioInputBackend, MiniaudioLibrary, NativeAudioError};
use radio_client_presentation::session::StationAudio;

use crate::log::Log;

/// Systemes ou le poste a un moteur natif.
pub const IS_SUPPORTED: bool = cfg!(any(windows, target_os = "macos"));

pub struct PlatformAudio {
    context: Arc<MiniaudioContext>,
    miniaudio: Arc<MiniaudioBackend>,
    outputs: Arc<dyn AudioBackend>,
    microphone: Arc<MiniaudioInputBackend>,
}

impl PlatformAudio {
    /// Le moteur natif de ce systeme ; `None`, et une ligne au journal, s'il n'y en a pas.
    pub fn new(log: &Log) -> Option<Self> {
        if !IS_SUPPORTED {
            return None;
        }
        let refused = |error: &NativeAudioError| match error {
            NativeAudioError::LibraryNotLoaded(_) => log.write(&format!(
                "Audio natif indisponible (bibliothèque radioaudio non chargée), horloge logicielle : {error}"
            )),
            NativeAudioError::Audio(_) => log.write(&format!("Audio natif indisponible, horloge logicielle : {error}")),
        };
        Self::open_context().inspect_err(refused).ok()
    }

    fn open_context() -> Result<Self, NativeAudioError> {
        let context = MiniaudioContext::new()?;
        let miniaudio = Arc::new(MiniaudioBackend::with_context(context.clone()));
        Ok(Self {
            outputs: with_asio(miniaudio.clone()),
            microphone: Arc::new(MiniaudioInputBackend::with_context(context.clone())),
            miniaudio,
            context,
        })
    }

    pub fn microphone(&self) -> Arc<dyn AudioInputBackend> {
        self.microphone.clone()
    }

    pub fn output_devices(&self) -> Vec<AudioDeviceInfo> {
        self.outputs.enumerate_output_devices()
    }

    pub fn input_devices(&self) -> Vec<AudioInputDeviceInfo> {
        self.microphone.enumerate_input_devices()
    }

    /// Pour le journal : « miniaudio 0.11.26 (WASAPI), ASIO par NAudio ».
    fn description(&self) -> String {
        let version = MiniaudioLibrary::miniaudio_version().unwrap_or_default();
        let asio = if cfg!(windows) { ", ASIO par NAudio" } else { "" };
        format!("miniaudio {version} ({}){asio}", self.context.backend_name())
    }

    /// Moteur sur les peripheriques PFL et cartwall du poste, a la frequence de la sortie antenne : aucun reechantillonnage.
    pub fn open(&self, config: &ClientConfig, decoders: &Arc<dyn AudioDecoderFactory>, log: &Log) -> Option<OpenAudio> {
        let opened = self.open_engine(config, decoders, log);
        opened
            .inspect_err(|error| log.write(&format!("Audio natif indisponible, horloge logicielle : {error}")))
            .ok()
    }

    fn open_engine(&self, config: &ClientConfig, decoders: &Arc<dyn AudioDecoderFactory>, log: &Log) -> Result<OpenAudio, AudioError> {
        let rate = self.engine_rate(config, log)?;
        let options = AudioEngineOptions {
            max_players_per_bus: StationAudio::MAX_PLAYERS_PER_BUS,
            ..AudioEngineOptions::default()
        };
        let engine = Arc::new(AudioEngine::new(
            AudioFormat::new(rate, 2),
            self.outputs.clone(),
            decoders.clone(),
            options,
        )?);
        let open = || {
            let (pfl, carts) = (engine.create_bus("PFL")?, engine.create_bus("CARTWALL")?);
            let pfl_output = self.open_configured(&engine, &pfl, "PFL", &config.pfl, log)?;
            let carts_output = self.open_configured(&engine, &carts, "CARTWALL", &config.cartwall, log)?;
            log.write(&format!(
                "Audio : {}, moteur {rate} Hz ; PFL {} ; cartwall {}",
                self.description(),
                describe(&*pfl_output),
                describe(&*carts_output)
            ));
            Ok(OpenAudio {
                station: StationAudio::new(engine.clone(), pfl, carts, false),
                pfl: pfl_output,
                cartwall: carts_output,
            })
        };
        open().inspect_err(|_| engine.dispose())
    }

    /// Un pilote ASIO, ou un peripherique absent, laisse la place a la sortie par defaut du systeme.
    fn engine_rate(&self, config: &ClientConfig, log: &Log) -> Result<u32, AudioError> {
        let chosen = config.air.device_id.as_deref().or(config.pfl.device_id.as_deref());
        let is_asio = |id: &str| id.get(..5).is_some_and(|start| start.eq_ignore_ascii_case("asio:"));
        if let Some(id) = chosen.filter(|id| !is_asio(id)) {
            match self.miniaudio.shared_mix_format(Some(id)) {
                Ok(format) => return Ok(format.sample_rate),
                Err(error) => log.write(&format!(
                    "Fréquence de « {id} » illisible ({error}) ; fréquence de la sortie par défaut"
                )),
            }
        }
        Ok(self.miniaudio.shared_mix_format(None)?.sample_rate)
    }

    /// Ouvre un bus sur son peripherique ; s'il manque ou refuse, sur la sortie par defaut en partage.
    pub fn open_configured(
        &self,
        engine: &AudioEngine,
        bus: &Arc<MixBus>,
        name: &str,
        config: &AudioBusConfig,
        log: &Log,
    ) -> Result<Arc<dyn AudioOutput>, AudioError> {
        match engine.open_output(bus, &settings(engine, config)) {
            Ok(output) => {
                let native = self.miniaudio.output(&output);
                if let Some(reason) = native.as_ref().and_then(|output| output.fallback_reason()) {
                    log.write(&format!("Bus {name} : mode exclusif refusé ({reason}) ; sortie en partagé"));
                }
                Ok(output)
            }
            Err(error) => {
                log.write(&format!(
                    "Bus {name} : périphérique configuré indisponible ({error}) ; repli sur le périphérique par défaut"
                ));
                engine.open_output(
                    bus,
                    &AudioOutputSettings::new(audio_api_policy::default_api(), None, engine.format(), 20),
                )
            }
        }
    }

    /// Apres le moteur, qui a deja ferme ses sorties.
    pub fn dispose(&self) {
        self.context.dispose();
    }
}

/// Le moteur ouvert et ses deux sorties, que les Parametres rouvrent a chaud.
pub struct OpenAudio {
    pub station: Arc<StationAudio>,
    pub pfl: Arc<dyn AudioOutput>,
    pub cartwall: Arc<dyn AudioOutput>,
}

/// Sortie telle que reglee pour un bus.
pub fn settings(engine: &AudioEngine, config: &AudioBusConfig) -> AudioOutputSettings {
    AudioOutputSettings {
        api: audio_api_policy::resolve(&config.api),
        device_id: config.device_id.clone(),
        format: engine.format(),
        latency_ms: config.latency_ms.clamp(5, 200).unsigned_abs(),
        channel_offset: config.channel_offset.clamp(0, 254).unsigned_abs() as usize,
    }
}

fn describe(output: &dyn AudioOutput) -> String {
    format!(
        "« {} » ({}, blocs de {} frames)",
        output.device_name(),
        audio_api_policy::name(output.effective_api()),
        output.buffer_frames()
    )
}

#[cfg(windows)]
fn with_asio(miniaudio: Arc<dyn AudioBackend>) -> Arc<dyn AudioBackend> {
    use radio_client_audio::NAudioBackend;
    use radio_client_native_audio::ApiRoutingBackend;
    let routed = ApiRoutingBackend::new(miniaudio);
    Arc::new(routed.route(
        radio_audio::AudioApi::Asio,
        Arc::new(NAudioBackend::new()),
        Some(Box::new(NAudioBackend::asio_output_devices)),
    ))
}

#[cfg(not(windows))]
fn with_asio(miniaudio: Arc<dyn AudioBackend>) -> Arc<dyn AudioBackend> {
    miniaudio
}

/// Decodeur de secours quand FFmpeg n'est pas trouve : Windows seulement.
pub fn fallback_decoders() -> Option<Arc<dyn AudioDecoderFactory>> {
    cfg!(windows).then(|| Arc::new(radio_client_audio::NAudioDecoderFactory) as Arc<dyn AudioDecoderFactory>)
}
