//! Micro à l'antenne du poste. Porte de `LiveMicrophone.cs`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use radio_audio::mixing::LiveInputOptions;
use radio_audio::recording::{AudioInput, AudioInputBackend, VoiceProcessor};
use radio_audio::{AudioApi, AudioError, LiveInputSource, MixBus};

use crate::client_config::{MicrophoneConfig, VoiceTrackingConfig};
use crate::error::Result;
use crate::files::lock;

/// Micro à l'antenne, vu par l'écran Antenne : ouvrir, fermer, lire son niveau, appliquer les réglages. Studio local : [`StudioMicrophone`] (entrée réelle mélangée au bus antenne du player A) ;
/// démonstration ou poste sans entrée : [`SimulatedLiveMicrophone`] (l'écran écrit « micro simulé »).
pub trait LiveMicrophone: Send + Sync {
    /// Aucune entrée réelle : l'ouverture et le niveau sont simulés (démonstration, horloge logicielle).
    fn is_simulated(&self) -> bool;

    fn is_open(&self) -> bool;

    /// Ouvre le micro à l'antenne (rampe de 10 ms) ; `None` si c'est fait, sinon la raison (entrée absente, canal hors du périphérique…).
    fn open(&self) -> Option<String>;

    /// Ferme le micro (rampe de 10 ms).
    fn close(&self);

    /// Crête de ce qui part à l'antenne depuis la dernière lecture, en dBFS (moins l'infini = rien) ; un seul lecteur (l'écran).
    fn take_peak_dbfs(&self) -> f64;

    /// Entrée lue, écrite pour l'écran (« Canal 2 · Dante AVIO », « micro simulé »).
    fn description(&self) -> String;

    /// Réglages changés dans Paramètres : applique à chaud ce qui peut l'être et rend la phrase pour le pied des Paramètres.
    fn apply(&self, microphone: &MicrophoneConfig, voice: &VoiceTrackingConfig) -> String;
}

/// Micro réel du studio local : une [`LiveInputSource`] (traitement de la voix des voice tracks sur le thread de capture, niveau à l'antenne, rattrapage de dérive) ajoutée au bus antenne du
/// player A, jamais au PFL ; l'entrée (WASAPI partagé sous Windows, Core Audio sous macOS, canal choisi) est ouverte dès la construction pour que l'ouverture à l'antenne soit immédiate,
/// rouverte à la demande si elle a échoué. Niveau et traitement s'appliquent à chaud ; un autre périphérique, canal ou latence rouvre l'entrée (un court silence du micro).
pub struct StudioMicrophone {
    bus: Arc<MixBus>,
    backend: Arc<dyn AudioInputBackend>,
    api: AudioApi,
    source: Arc<LiveInputSource>,
    state: Mutex<State>,
}

struct State {
    mic: MicrophoneConfig,
    voice: VoiceTrackingConfig,
    input: Option<Arc<dyn AudioInput>>,
    last_error: Option<String>,
    disposed: bool,
}

impl StudioMicrophone {
    /// - `air_bus` : bus antenne du player A (« AIR ») : le seul où part le micro, jamais le PFL (larsen) ;
    /// - `backend` : pilote d'entrée du poste ;
    /// - `api` : pilote d'entrée (WASAPI partagé, Core Audio) ; l'ASIO n'est pas pris en charge en entrée.
    pub fn new(
        air_bus: Arc<MixBus>,
        backend: Arc<dyn AudioInputBackend>,
        api: AudioApi,
        microphone: &MicrophoneConfig,
        voice: &VoiceTrackingConfig,
    ) -> Result<Self> {
        let source = Arc::new(LiveInputSource::new(
            "MICRO",
            air_bus.format(),
            air_bus.max_buffer_frames(),
            LiveInputOptions::default(),
            Some(Arc::new(VoiceProcessor::new(voice.to_processor_settings()))),
        )?);
        source.set_level_db(microphone.on_air_level_db);
        air_bus.add_live_input(Arc::clone(&source))?;
        let mic = StudioMicrophone {
            bus: air_bus,
            backend,
            api,
            source,
            state: Mutex::new(State {
                mic: microphone.clone(),
                voice: voice.clone(),
                input: None,
                last_error: None,
                disposed: false,
            }),
        };
        if let Err(e) = mic.open_input(&mut lock(&mic.state)) {
            tracing::warn!("Micro à l'antenne : {e}");
        }
        Ok(mic)
    }

    /// Source mélangée par le bus (mesures : remplissage, dérive, sous-remplissages).
    pub fn source(&self) -> &Arc<LiveInputSource> {
        &self.source
    }

    /// Entrée ouverte (`None` : elle a échoué, [`last_error`](Self::last_error) dit pourquoi).
    pub fn input(&self) -> Option<Arc<dyn AudioInput>> {
        lock(&self.state).input.clone()
    }

    pub fn last_error(&self) -> Option<String> {
        lock(&self.state).last_error.clone()
    }

    /// Ferme le micro avec la session.
    pub fn dispose(&self) {
        let mut state = lock(&self.state);
        if state.disposed {
            return;
        }
        state.disposed = true;
        self.source.close();
        self.bus.remove_live_input(&self.source);
        close_input(&mut state);
    }

    fn try_open(&self, state: &State) -> std::result::Result<Arc<dyn AudioInput>, AudioError> {
        let settings = state.mic.to_input_settings(self.api, self.bus.format());
        let input = self.backend.open_input(&settings, Arc::new(Capture(Arc::clone(&self.source))))?;
        input.start().inspect_err(|_| input.dispose())?;
        Ok(input)
    }

    fn open_input(&self, state: &mut State) -> std::result::Result<(), String> {
        match self.try_open(state) {
            Ok(input) => {
                state.input = Some(input);
                state.last_error = None;
                Ok(())
            }
            Err(e) => {
                let message = e.to_string();
                state.last_error = Some(message.clone());
                Err(message)
            }
        }
    }
}

/// Le pilote d'entrée remplit la source sur son thread de capture.
struct Capture(Arc<LiveInputSource>);

impl radio_audio::recording::AudioCaptureCallback for Capture {
    fn capture(&self, interleaved: &[f32], frames: usize) {
        self.0.capture(interleaved, frames);
    }
}

fn close_input(state: &mut State) {
    if let Some(input) = state.input.take() {
        input.dispose();
    }
}

fn describe(state: &State) -> String {
    let device = state
        .input
        .as_ref()
        .map(|i| i.device_name())
        .filter(|n| !n.is_empty())
        .unwrap_or("entrée indisponible");
    if state.mic.effective_channel_count() == 0 {
        device.to_owned()
    } else {
        format!("{} · {device}", state.mic.channel_label())
    }
}

impl Drop for StudioMicrophone {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl LiveMicrophone for StudioMicrophone {
    fn is_simulated(&self) -> bool {
        false
    }

    fn is_open(&self) -> bool {
        self.source.is_open()
    }

    fn open(&self) -> Option<String> {
        let mut state = lock(&self.state);
        if state.disposed {
            return Some("micro fermé avec la session".to_owned());
        }
        if state.input.is_none()
            && let Err(message) = self.open_input(&mut state)
        {
            return Some(message);
        }
        self.source.open();
        None
    }

    fn close(&self) {
        self.source.close();
    }

    fn take_peak_dbfs(&self) -> f64 {
        let peak = self.source.take_output_peak();
        if peak > 0.0 {
            20.0 * f64::from(peak).log10()
        } else {
            f64::NEG_INFINITY
        }
    }

    fn description(&self) -> String {
        describe(&lock(&self.state))
    }

    fn apply(&self, microphone: &MicrophoneConfig, voice: &VoiceTrackingConfig) -> String {
        let mut state = lock(&self.state);
        let mut parts = Vec::new();
        if microphone.on_air_level_db != state.mic.on_air_level_db {
            self.source.set_level_db(microphone.on_air_level_db);
            parts.push("niveau");
        }
        if !voice.same_as(&state.voice) {
            self.source
                .set_processing(Some(Arc::new(VoiceProcessor::new(voice.to_processor_settings()))));
            parts.push("traitement");
        }
        let reopen = !microphone.same_input_as(&state.mic);
        state.mic = microphone.clone();
        state.voice = voice.clone();
        if !reopen {
            return match parts.len() {
                0 => "Micro à l'antenne : inchangé".to_owned(),
                n => format!(
                    "Micro à l'antenne : {} appliqué{} tout de suite",
                    parts.join(" et "),
                    if n > 1 { "s" } else { "" }
                ),
            };
        }
        close_input(&mut state);
        match self.open_input(&mut state) {
            Err(message) => {
                tracing::warn!("Micro à l'antenne : {message}");
                format!("Micro à l'antenne : impossible à chaud ({message}) ; nouvel essai à la prochaine ouverture du micro")
            }
            Ok(()) => format!("Micro à l'antenne : entrée rouverte ({})", describe(&state)),
        }
    }
}

/// Micro simulé (démonstration, poste sans entrée, horloge logicielle) : s'ouvre et se ferme comme le vrai, avec un niveau de voix factice pour le vumètre ; rien ne part à l'antenne.
#[derive(Debug, Default)]
pub struct SimulatedLiveMicrophone {
    open: AtomicBool,
    reads: AtomicU64,
    last_applied: Mutex<Option<MicrophoneConfig>>,
}

impl SimulatedLiveMicrophone {
    pub fn last_applied(&self) -> Option<MicrophoneConfig> {
        lock(&self.last_applied).clone()
    }
}

impl LiveMicrophone for SimulatedLiveMicrophone {
    fn is_simulated(&self) -> bool {
        true
    }
    fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }
    fn open(&self) -> Option<String> {
        self.open.store(true, Ordering::Release);
        None
    }
    fn close(&self) {
        self.open.store(false, Ordering::Release);
    }

    /// Niveau de parole factice, déterministe (captures) : autour de −16 dBFS, quelques syllabes plus fortes.
    fn take_peak_dbfs(&self) -> f64 {
        if !self.is_open() {
            return f64::NEG_INFINITY;
        }
        let n = self.reads.fetch_add(1, Ordering::Relaxed) as f64;
        -16.0 + 5.0 * (n * 0.47).sin() + 3.0 * (n * 1.31 + 0.6).sin()
    }

    fn description(&self) -> String {
        "micro simulé".to_owned()
    }

    fn apply(&self, microphone: &MicrophoneConfig, _voice: &VoiceTrackingConfig) -> String {
        *lock(&self.last_applied) = Some(microphone.clone());
        "Micro à l'antenne : simulé sur ce poste (réglages notés)".to_owned()
    }
}
