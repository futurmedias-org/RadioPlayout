use std::{
    fmt,
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use radio_audio::{AudioError, recording::AudioInputBackend};
use radio_automation::{
    PlaylistEntry,
    voice_tracking::{VoiceOverSession, VoiceTrackOptions, VoiceTrackSession},
};
use radio_client_core::{
    SharedConfig, StudioVoiceTrackAudio, audio_api_policy,
    cue_store::CueAudition,
    listen_volume::{ListenVolumes, ListenedMixAudition},
    mix_auditioner::{MixAudition, MixAuditioner},
    voice_track_audio::VoiceTrackAudioOptions,
};

use super::{
    StationAudio, VoiceOverFactory, VoiceOverTake, VoiceSessions, VoiceTrackFactory, VoiceTrackTake,
    voice_sessions::{demo_voice_over, demo_voice_track},
};
use crate::{abstractions::Answer, services::local_now};

type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// Micro du voice tracking, ouvert a la premiere prise et garde.
struct Voices {
    audio: Arc<StationAudio>,
    microphone: Option<Arc<dyn AudioInputBackend>>,
    config: Option<SharedConfig>,
    takes: PathBuf,
    log: Option<Log>,
    opened: Mutex<Option<Arc<StudioVoiceTrackAudio>>>,
    /// Reglages changes : la prochaine session rouvre l'entree.
    stale: AtomicBool,
    closed: AtomicBool,
}

impl Voices {
    fn say(&self, message: &str) {
        if let Some(log) = &self.log {
            log(message);
        }
    }

    fn audio(&self) -> Option<Arc<StudioVoiceTrackAudio>> {
        let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        if self.stale.swap(false, Ordering::AcqRel) {
            // Une prise en cours tient encore l'ancienne entree et garde ses reglages.
            *opened = None;
        }
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        if opened.is_none() {
            let input = self.microphone.as_deref()?;
            let (settings, processing) = self
                .config
                .as_ref()
                .map(|config| {
                    let config = config.snapshot();
                    let format = self.audio.engine.format();
                    (
                        config.microphone.to_input_settings(audio_api_policy::default_api(), format),
                        config.voice_tracking.to_processor_settings(),
                    )
                })
                .unwrap_or_else(|| {
                    let defaults = radio_client_core::ClientConfig::default();
                    (
                        defaults
                            .microphone
                            .to_input_settings(audio_api_policy::default_api(), self.audio.engine.format()),
                        VoiceTrackAudioOptions::default().processing,
                    )
                });
            let listen = self.audio.listen.clone();
            let options = VoiceTrackAudioOptions {
                input: Some(settings),
                processing,
                before_listen: Some(Box::new(move || listen.begin_neutral())),
                ..VoiceTrackAudioOptions::default()
            };
            match StudioVoiceTrackAudio::new(self.audio.engine.clone(), self.audio.pfl_bus.clone(), input, options) {
                Ok(audio) => *opened = Some(Arc::new(audio)),
                Err(error) => self.say(&format!("Micro indisponible : {error}")),
            }
        }
        opened.clone()
    }

    /// La session sur le vrai micro, ou `None` : une session de demonstration la remplace.
    fn session<T>(&self, what: &str, open: impl FnOnce(Arc<StudioVoiceTrackAudio>, PathBuf) -> Result<T, AudioError>) -> Option<T> {
        let audio = self.audio()?;
        let opened = std::fs::create_dir_all(&self.takes)
            .map_err(|error| error.to_string())
            .and_then(|()| {
                let take = self.takes.join(format!("prise-{}.wav", local_now().format("%Y%m%d-%H%M%S")));
                open(audio, take).map_err(|error| error.to_string())
            });
        opened
            .inspect_err(|error| self.say(&format!("{what} : session de demonstration ({error})")))
            .ok()
    }

    /// Les prises du poste : micro reel si possible, sinon demonstration, et `simulated` le dit.
    fn sessions(self: &Arc<Self>, simulated: &Arc<AtomicBool>) -> VoiceSessions {
        let (voices, says) = (self.clone(), simulated.clone());
        let tracks: VoiceTrackFactory = Arc::new(move |previous, next| {
            let real = voices.session("Voice track", |audio, take| {
                let session = VoiceTrackSession::new(previous.clone(), next.clone(), audio.clone(), take, VoiceTrackOptions::default())?;
                Ok(VoiceTrackTake {
                    session: Arc::new(session),
                    live_wave: Some(audio.clone()),
                    replay: Some(audio.clone()),
                    audio: Some(audio),
                })
            });
            says.store(real.is_none(), Ordering::Release);
            real.map_or_else(|| demo_voice_track(previous, next), Ok)
        });
        let (voices, says) = (self.clone(), simulated.clone());
        let overs: VoiceOverFactory = Arc::new(move |host| {
            let real = voices.session("Voix posée", |audio, take| {
                let session = VoiceOverSession::new(host.clone(), audio.clone(), take, VoiceTrackOptions::default())?;
                Ok(VoiceOverTake {
                    session: Arc::new(session),
                    live_wave: Some(audio.clone()),
                    replay: Some(audio),
                })
            });
            says.store(real.is_none(), Ordering::Release);
            Ok(real.unwrap_or_else(|| demo_voice_over(host)))
        });
        VoiceSessions::new(tracks, overs)
    }
}

/// D'ou viennent les outils : le moteur du poste, ou des outils fournis (tests, poste sans audio).
enum Tools {
    Studio(Arc<Voices>),
    Fixed(Arc<dyn MixAudition>),
}

/// Outils d'ecoute et de prise des editeurs (cue, mix, voice track), sur le bus PFL : jamais a l'antenne. Sans micro, les sessions de demonstration prennent
/// le relais et [`last_session_simulated`](Self::last_session_simulated) le dit.
pub struct StationStudio {
    /// Pre-ecoute de l'editeur de cue (volume du cue).
    pub cue_audition: Arc<dyn CueAudition>,
    /// Le meme auditionneur pour les autres ecoutes au casque, au volume de la PFL.
    pub pfl_audition: Arc<dyn CueAudition>,
    pub listen: Arc<ListenVolumes>,
    tools: Tools,
    sessions: VoiceSessions,
    simulated: Arc<AtomicBool>,
    mix: OnceLock<(Arc<MixAuditioner>, Arc<dyn MixAudition>)>,
}

impl fmt::Debug for StationStudio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StationStudio(micro : {})", self.has_microphone())
    }
}

impl StationStudio {
    /// Outils fournis tels quels.
    pub fn fixed(
        cue: Arc<dyn CueAudition>,
        mix: Arc<dyn MixAudition>,
        voice_tracks: VoiceTrackFactory,
        voice_overs: VoiceOverFactory,
    ) -> Self {
        let sessions = VoiceSessions::new(voice_tracks, voice_overs);
        Self::build(cue.clone(), cue, Arc::new(ListenVolumes::new()), Tools::Fixed(mix), sessions)
    }

    /// Outils du poste sur son moteur audio. `microphone` : pilote d'entree, `None` pour des prises simulees ; `config` : entree et traitement du micro,
    /// dossier des prises.
    pub fn for_audio(
        audio: &Arc<StationAudio>,
        data_dir: &std::path::Path,
        microphone: Option<Arc<dyn AudioInputBackend>>,
        config: Option<SharedConfig>,
        log: Option<Log>,
    ) -> Self {
        let chosen = config.as_ref().and_then(|c| c.read(|c| c.voice_tracking.takes_directory.clone()));
        let takes = chosen
            .filter(|dir| !dir.trim().is_empty())
            .map_or_else(|| data_dir.join("vt"), PathBuf::from);
        let voices = Arc::new(Voices {
            audio: audio.clone(),
            microphone,
            config,
            takes,
            log,
            opened: Mutex::default(),
            stale: AtomicBool::default(),
            closed: AtomicBool::default(),
        });
        let simulated = Arc::default();
        let sessions = voices.sessions(&simulated);
        let studio = Self::build(
            audio.cue_audition.clone(),
            audio.pfl_audition.clone(),
            audio.listen.clone(),
            Tools::Studio(voices),
            sessions,
        );
        Self { simulated, ..studio }
    }

    fn build(
        cue: Arc<dyn CueAudition>,
        pfl: Arc<dyn CueAudition>,
        listen: Arc<ListenVolumes>,
        tools: Tools,
        sessions: VoiceSessions,
    ) -> Self {
        Self {
            cue_audition: cue,
            pfl_audition: pfl,
            listen,
            tools,
            sessions,
            simulated: Arc::default(),
            mix: OnceLock::new(),
        }
    }

    /// Un micro reel est branche : les prises enregistrent vraiment.
    pub fn has_microphone(&self) -> bool {
        match &self.tools {
            Tools::Studio(voices) => voices.microphone.is_some(),
            Tools::Fixed(_) => true,
        }
    }

    /// La derniere session ouverte est une session de demonstration : l'ecran l'ecrit.
    pub fn last_session_simulated(&self) -> bool {
        self.simulated.load(Ordering::Acquire)
    }

    /// Ecoute des transitions de l'editeur de mix (deux players sur le bus PFL).
    pub fn mix_audition(&self) -> Arc<dyn MixAudition> {
        let voices = match &self.tools {
            Tools::Fixed(mix) => return mix.clone(),
            Tools::Studio(voices) => voices,
        };
        let (_, listened) = self.mix.get_or_init(|| {
            let mix = Arc::new(MixAuditioner::new(voices.audio.engine.clone(), voices.audio.pfl_bus.clone()));
            let listened = Arc::new(ListenedMixAudition::new(mix.clone(), self.listen.clone()));
            (mix, listened)
        });
        listened.clone()
    }

    /// Prises de voix du poste, et le fil de leurs ordres.
    pub fn sessions(&self) -> VoiceSessions {
        self.sessions.clone()
    }

    /// Voix entre deux elements (ou sur un seul) : micro reel si possible, sinon demonstration.
    pub fn voice_track_session(
        &self,
        previous: Option<PlaylistEntry>,
        next: Option<PlaylistEntry>,
    ) -> Answer<Result<VoiceTrackTake, AudioError>> {
        self.sessions.track(previous, next)
    }

    /// Voix posee pendant un element : micro reel si possible, sinon demonstration.
    pub fn voice_over_session(&self, host: PlaylistEntry) -> Answer<Result<VoiceOverTake, AudioError>> {
        self.sessions.over(host)
    }

    /// Micro ou traitement de la voix changes dans Paramètres : la prochaine session rouvre l'entree (la prise en cours garde les siens).
    pub fn voice_settings_changed(&self) {
        if let Tools::Studio(voices) = &self.tools {
            voices.stale.store(true, Ordering::Release);
        }
    }

    /// Rend le micro et arrete les ecoutes, hors du fil de l'interface.
    pub fn dispose(&self) {
        let mix = self.mix.get().map(|(mix, _)| mix.clone());
        let voices = match &self.tools {
            Tools::Studio(voices) => Some(voices.clone()),
            Tools::Fixed(_) => None,
        };
        drop(self.sessions.run(move || {
            if let Some(voices) = voices {
                voices.closed.store(true, Ordering::Release);
                voices.opened.lock().unwrap_or_else(PoisonError::into_inner).take();
            }
            if let Some(mix) = mix {
                mix.dispose();
            }
        }));
    }
}
