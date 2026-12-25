use std::{fmt, sync::Arc};

use radio_audio::{
    AudioApi, AudioEngine, AudioEngineOptions, AudioError, AudioFormat, AudioOutputSettings, DspChain, DspStage, MixBus, NullAudioBackend,
    decoding::AudioDecoderFactory,
};
use radio_automation::cartwall::CartwallEngine;
use radio_client_core::{
    cue_auditioner::CueAuditioner,
    cue_store::CueAudition,
    listen_volume::{ListenChannel, ListenVolumes, ListenedCueAudition},
};

/// Audio du poste vu des ecrans : moteur partage, bus PFL (casque) et CARTWALL, auditionneur de cue et moteur de cartwall. Le client choisit le pilote et
/// donne le moteur deja ouvert.
pub struct StationAudio {
    pub engine: Arc<AudioEngine>,
    pub pfl_bus: Arc<MixBus>,
    pub cartwall_bus: Arc<MixBus>,
    pub auditioner: Arc<CueAuditioner>,
    pub cartwall: Arc<CartwallEngine>,
    /// Les trois volumes d'ecoute sur le bus casque.
    pub listen: Arc<ListenVolumes>,
    /// Auditionneur vu de l'editeur de cue : son volume est celui du cue.
    pub cue_audition: Arc<dyn CueAudition>,
    /// Auditionneur vu de la pre-ecoute (playlist, decks, mediatheque, piges, voix enregistrees) : son volume est celui de la PFL.
    pub pfl_audition: Arc<dyn CueAudition>,
    /// Aucun peripherique audio : rien ne s'entend, tout avance au bon rythme.
    pub is_software_clock: bool,
}

impl fmt::Debug for StationAudio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StationAudio(horloge logicielle : {})", self.is_software_clock)
    }
}

impl StationAudio {
    /// Joueurs par bus : assez pour toutes les cases d'un cartwall.
    pub const MAX_PLAYERS_PER_BUS: usize = 48;

    pub fn new(engine: Arc<AudioEngine>, pfl: Arc<MixBus>, cartwall: Arc<MixBus>, is_software_clock: bool) -> Arc<Self> {
        let auditioner = Arc::new(CueAuditioner::new(engine.clone(), pfl.clone()));
        let listen = Arc::new(ListenVolumes::new());
        // Volume d'ecoute : sur le seul bus casque. Les bus d'antenne n'ont jamais cet etage.
        let stage: Arc<dyn DspStage> = listen.stage().clone();
        pfl.set_dsp(Some(Arc::new(DspChain::new([stage]))));
        let audition =
            |channel| -> Arc<dyn CueAudition> { Arc::new(ListenedCueAudition::new(auditioner.clone(), listen.clone(), channel)) };
        Arc::new(Self {
            cue_audition: audition(ListenChannel::Cue),
            pfl_audition: audition(ListenChannel::Pfl),
            cartwall: Arc::new(CartwallEngine::new(engine.clone(), cartwall.clone())),
            auditioner,
            listen,
            engine,
            pfl_bus: pfl,
            cartwall_bus: cartwall,
            is_software_clock,
        })
    }

    /// Moteur sur horloge logicielle (tests, poste sans carte son) : memes bus, aucun son.
    pub fn create_software(decoders: Arc<dyn AudioDecoderFactory>) -> Result<Arc<Self>, AudioError> {
        let options = AudioEngineOptions {
            max_players_per_bus: Self::MAX_PLAYERS_PER_BUS,
            ..AudioEngineOptions::default()
        };
        let engine = Arc::new(AudioEngine::new(
            AudioFormat::STUDIO48,
            Arc::new(NullAudioBackend::new()),
            decoders,
            options,
        )?);
        let settings = AudioOutputSettings {
            api: AudioApi::Null,
            format: engine.format(),
            latency_ms: 20,
            ..AudioOutputSettings::default()
        };
        let pfl = engine.create_bus("PFL")?;
        let carts = engine.create_bus("CARTWALL")?;
        engine.open_output(&pfl, &settings)?;
        engine.open_output(&carts, &settings)?;
        Ok(Self::new(engine, pfl, carts, true))
    }

    /// A la fermeture du poste. Attend les fils du moteur : jamais sur celui de l'interface.
    pub fn dispose(&self) {
        self.auditioner.dispose();
        self.engine.dispose();
    }
}
