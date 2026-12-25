//! Audio du poste : le moteur natif sous Windows et macOS, l'horloge logicielle ailleurs ou quand il manque. Les Parametres y lisent les peripheriques, rouvrent
//! les sorties PFL et cartwall, et y jouent un bip.

use std::{
    collections::{BTreeMap, HashMap},
    f64::consts::PI,
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    time::Duration,
};

use radio_audio::{
    AudioApi, AudioDeviceInfo, AudioError, AudioOutput, AudioOutputSettings, MixBus, TimeSpan,
    decoding::{AudioDecoderFactory, FfmpegDecoderFactory, PlayerItem},
    players::Player,
    recording::{AudioInputBackend, AudioInputDeviceInfo},
};
use radio_client_core::{
    SharedConfig, audio_api_policy,
    client_config::AudioBusConfig,
    live_microphone::{LiveMicrophone, SimulatedLiveMicrophone, StudioMicrophone},
    settings::{AudioDeviceCatalog, BusKind},
};
use radio_client_presentation::{
    abstractions::{Answer, blocking},
    session::{StationAudio, StationStudio},
};
use radio_ui::model::delay;

use super::output_watch::OutputWatch;
use crate::{
    log::Log,
    platform::audio::{self, PlatformAudio},
};

pub struct AudioHost {
    config: SharedConfig,
    log: Log,
    data_dir: PathBuf,
    /// Charge a la demande : en audio logiciel, seulement si les Parametres listent les peripheriques.
    native: OnceLock<Option<PlatformAudio>>,
    pub decoders: Arc<dyn AudioDecoderFactory>,
    pub station: Arc<StationAudio>,
    /// Le moteur tourne sur une carte son.
    is_hardware: bool,
    opened: Mutex<Opened>,
    watch: Mutex<OutputWatch>,
}

#[derive(Default)]
struct Opened {
    /// Bus d'antenne et les reglages de leur sortie.
    air: BTreeMap<String, (Arc<MixBus>, AudioBusConfig)>,
    outputs: HashMap<String, Arc<dyn AudioOutput>>,
    testers: HashMap<BusKind, Arc<Player>>,
}

/// Micro a l'antenne du studio local, a fermer avec sa session.
#[derive(Clone)]
pub enum StudioMic {
    Real(Arc<StudioMicrophone>),
    Simulated(Arc<SimulatedLiveMicrophone>),
}

impl StudioMic {
    pub fn device(&self) -> Arc<dyn LiveMicrophone> {
        match self {
            Self::Real(microphone) => microphone.clone(),
            Self::Simulated(microphone) => microphone.clone(),
        }
    }

    pub fn dispose(&self) {
        if let Self::Real(microphone) = self {
            microphone.dispose();
        }
    }
}

const ONLY_LISTENING: &str = "seuls la pré-écoute et le cartwall se rouvrent à chaud";

impl AudioHost {
    /// Ouvre les sorties : sur le fil de l'interface, avant sa fenetre (un pilote ASIO refuse les autres).
    pub fn new(config: &SharedConfig, log: &Log, software_only: bool, data_dir: &Path) -> Result<Arc<Self>, AudioError> {
        let ffmpeg = || Arc::new(FfmpegDecoderFactory::new("ffmpeg")) as Arc<dyn AudioDecoderFactory>;
        let decoders = match FfmpegDecoderFactory::locate() {
            Some(path) => Arc::new(FfmpegDecoderFactory::new(path)) as Arc<dyn AudioDecoderFactory>,
            None => audio::fallback_decoders().unwrap_or_else(ffmpeg),
        };
        let native = OnceLock::new();
        let mut opened = Opened::default();
        let hardware = if software_only || !audio::IS_SUPPORTED {
            None
        } else {
            let platform = native.get_or_init(|| PlatformAudio::new(log)).as_ref();
            platform.and_then(|platform| platform.open(&config.snapshot(), &decoders, log))
        };
        let is_hardware = hardware.is_some();
        let station = match hardware {
            Some(open) => {
                opened.outputs.insert("PFL".to_owned(), open.pfl);
                opened.outputs.insert("CARTWALL".to_owned(), open.cartwall);
                open.station
            }
            None => StationAudio::create_software(decoders.clone())?,
        };
        Ok(Arc::new(Self {
            config: config.clone(),
            log: log.clone(),
            data_dir: data_dir.to_owned(),
            native,
            decoders,
            station,
            is_hardware,
            opened: Mutex::new(opened),
            watch: Mutex::default(),
        }))
    }

    fn opened(&self) -> MutexGuard<'_, Opened> {
        self.opened.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn native(&self) -> Option<&PlatformAudio> {
        audio::IS_SUPPORTED
            .then(|| self.native.get_or_init(|| PlatformAudio::new(&self.log)).as_ref())
            .flatten()
    }

    /// Aucun son : tout avance au bon rythme sur l'horloge logicielle.
    pub fn is_software(&self) -> bool {
        !self.is_hardware
    }

    /// Entree micro du poste ; `None` sans moteur reel : les prises sont simulees et l'ecran le dit.
    pub fn microphone(&self) -> Option<Arc<dyn AudioInputBackend>> {
        self.is_hardware.then(|| self.native().map(PlatformAudio::microphone)).flatten()
    }

    /// Micro a l'antenne, sur le bus du player A, jamais sur la pre-ecoute.
    pub fn live_microphone(&self, air_bus: &Arc<MixBus>) -> StudioMic {
        if let Some(backend) = self.microphone() {
            let config = self.config.snapshot();
            let api = audio_api_policy::default_api();
            match StudioMicrophone::new(air_bus.clone(), backend, api, &config.microphone, &config.voice_tracking) {
                Ok(microphone) => return StudioMic::Real(Arc::new(microphone)),
                Err(error) => self.log.write(&format!("Micro à l'antenne : simulé ({error})")),
            }
        }
        StudioMic::Simulated(Arc::default())
    }

    /// Outils d'ecoute et de prise des editeurs.
    pub fn studio(&self, data_dir: &Path) -> StationStudio {
        StationStudio::for_audio(
            &self.station,
            data_dir,
            self.microphone(),
            Some(self.config.clone()),
            Some(self.log.sink()),
        )
    }

    /// Bus d'antenne du studio local (« AIR », « AIR B »), ouvert a la premiere demande et garde.
    pub fn air_bus(&self, name: &str, config: &AudioBusConfig) -> Result<Arc<MixBus>, AudioError> {
        let mut opened = self.opened();
        if let Some((bus, _)) = opened.air.get(name) {
            return Ok(bus.clone());
        }
        let engine = &self.station.engine;
        let bus = engine.create_bus(name)?;
        opened.air.insert(name.to_owned(), (bus.clone(), config.clone()));
        match self.native().filter(|_| self.is_hardware) {
            Some(native) => {
                let output = native.open_configured(engine, &bus, name, config, &self.log)?;
                opened.outputs.insert(name.to_owned(), output);
            }
            None => drop(engine.open_output(&bus, &AudioOutputSettings::new(AudioApi::Null, None, engine.format(), 20))?),
        }
        Ok(bus)
    }

    // ---- sorties reouvertes depuis les Parametres

    fn listening_bus(&self, kind: BusKind) -> Option<(&'static str, &Arc<MixBus>)> {
        match kind {
            BusKind::Pfl => Some(("PFL", &self.station.pfl_bus)),
            BusKind::Cartwall => Some(("CARTWALL", &self.station.cartwall_bus)),
            BusKind::Air | BusKind::AirB => None,
        }
    }

    fn config_of(&self, kind: BusKind) -> AudioBusConfig {
        self.config
            .read(|c| if kind == BusKind::Pfl { c.pfl.clone() } else { c.cartwall.clone() })
    }

    /// Rouvre une sortie avec d'autres reglages et rend le nom du peripherique. En cas d'echec, l'ancienne revient : le bus ne reste jamais muet.
    pub fn reopen(&self, kind: BusKind, config: &AudioBusConfig) -> Result<String, AudioError> {
        let Some((name, bus)) = self.listening_bus(kind) else {
            return Err(AudioError::InvalidOperation(ONLY_LISTENING.to_owned()));
        };
        let engine = &self.station.engine;
        let mut opened = self.opened();
        let old = opened.outputs.get(name).cloned();
        if let Some(old) = &old {
            engine.close_output(old);
        }
        match engine.open_output(bus, &audio::settings(engine, config)) {
            Ok(output) => {
                let device = output.device_name().to_owned();
                opened.outputs.insert(name.to_owned(), output);
                Ok(device)
            }
            Err(error) => {
                let back = old.and_then(|old| {
                    let settings = AudioOutputSettings::new(old.effective_api(), None, engine.format(), 20);
                    engine.open_output(bus, &settings).ok()
                });
                match back {
                    Some(output) => opened.outputs.insert(name.to_owned(), output),
                    None => opened.outputs.remove(name),
                };
                Err(error)
            }
        }
    }

    /// A appeler deux fois par seconde, sur le fil de l'interface : rouvre les sorties dont le pilote le demande, et rend ce qu'il faut dire a l'operateur
    /// quand une carte son ne repond plus.
    pub fn supervise(&self, now: Duration) -> Option<String> {
        if !self.is_hardware {
            return None;
        }
        self.reopen_on_request();
        let (mut buses, devices) = {
            let opened = self.opened();
            let air = opened.air.iter().map(|(name, (bus, _))| (name.clone(), bus.clone()));
            let devices: HashMap<_, _> = opened
                .outputs
                .iter()
                .map(|(name, output)| (name.clone(), output.device_name().to_owned()))
                .collect();
            (air.collect::<Vec<_>>(), devices)
        };
        buses.push(("PFL".to_owned(), self.station.pfl_bus.clone()));
        buses.push(("CARTWALL".to_owned(), self.station.cartwall_bus.clone()));
        // Une sortie qui n'a jamais joue n'a pas ete perdue : l'echec de son ouverture est deja dit.
        let blocks = buses.iter().map(|(name, bus)| (name.as_str(), bus.stats().callbacks()));
        let blocks: Vec<_> = blocks.filter(|(_, blocks)| *blocks > 0).collect();
        let lost = self.watch.lock().unwrap_or_else(PoisonError::into_inner).observe(now, &blocks);
        let lost: Vec<_> = lost.iter().map(|&name| (name, devices.get(name).map(String::as_str))).collect();
        lost_text(&lost)
    }

    /// Un pilote ASIO demande a etre rouvert quand un reglage de son panneau change (taille de tampon). Le poste C# ignorait la demande.
    fn reopen_on_request(&self) {
        let Some(native) = self.native() else { return };
        let asking: Vec<String> = {
            let opened = self.opened();
            let asking = opened.outputs.iter().filter(|(_, output)| output.take_reset_request());
            asking.map(|(name, _)| name.clone()).collect()
        };
        let engine = &self.station.engine;
        for name in asking {
            let mut opened = self.opened();
            let (bus, config) = match name.as_str() {
                "PFL" => (self.station.pfl_bus.clone(), self.config_of(BusKind::Pfl)),
                "CARTWALL" => (self.station.cartwall_bus.clone(), self.config_of(BusKind::Cartwall)),
                air => match opened.air.get(air) {
                    Some((bus, config)) => (bus.clone(), config.clone()),
                    None => continue,
                },
            };
            if let Some(old) = opened.outputs.remove(&name) {
                engine.close_output(&old);
            }
            match native.open_configured(engine, &bus, &name, &config, &self.log) {
                Ok(output) => {
                    self.log.write(&format!(
                        "Bus {name} : réglage changé dans le pilote, sortie rouverte sur « {} » (blocs de {} frames)",
                        output.device_name(),
                        output.buffer_frames()
                    ));
                    opened.outputs.insert(name, output);
                }
                Err(error) => self.log.write(&format!(
                    "Bus {name} : réglage changé dans le pilote, sortie non rouverte ({error})"
                )),
            }
        }
    }

    /// Joue un bip sur une sortie telle que choisie a l'ecran. `None` si tout va bien, sinon l'echec.
    pub fn test(self: &Arc<Self>, kind: BusKind, config: AudioBusConfig) -> Answer<Option<String>> {
        let host = self.clone();
        Box::pin(async move {
            if host.listening_bus(kind).is_none() {
                return Some("bus indisponible".to_owned());
            }
            let path = host.data_dir.join("bip-test.wav");
            let written = path.clone();
            match blocking(move || beep_file(&written)).await {
                Some(Ok(())) => {}
                Some(Err(error)) => return Some(error.to_string()),
                None => return Some("bip interrompu".to_owned()),
            }
            let mut temporary = None;
            let played = host.play_beep(kind, &config, &path, &mut temporary);
            if let Ok(player) = &played {
                delay(Duration::from_millis(900)).await;
                drop(player.stop());
            }
            if let Some(temporary) = temporary {
                host.restore(kind, &temporary);
            }
            played.err().map(|error| error.to_string())
        })
    }

    fn play_beep(
        &self,
        kind: BusKind,
        config: &AudioBusConfig,
        beep: &Path,
        temporary: &mut Option<Temporary>,
    ) -> Result<Arc<Player>, AudioError> {
        let Some((name, bus)) = self.listening_bus(kind) else {
            return Err(AudioError::InvalidOperation(ONLY_LISTENING.to_owned()));
        };
        // Un volume d'ecoute baisse ne doit pas faire croire que la sortie est muette.
        if kind == BusKind::Pfl {
            self.station.listen.begin_neutral();
        }
        let engine = &self.station.engine;
        let current = self.opened().outputs.get(name).cloned();
        let label = self.device_label(config);
        let is_same = current.as_ref().is_some_and(|output| {
            let device = output.device_name().to_lowercase();
            label.is_some_and(|label| label.to_lowercase() == device) && config.channel_offset == self.config_of(kind).channel_offset
        });
        if !is_same {
            if let Some(current) = &current {
                engine.close_output(current);
            }
            // Pose avant l'ouverture : si elle echoue, l'ancienne sortie revient quand meme.
            let temporary = temporary.insert(Temporary {
                had_output: current.is_some(),
                output: None,
            });
            temporary.output = Some(engine.open_output(bus, &audio::settings(engine, config))?);
        }
        let known = self.opened().testers.get(&kind).cloned();
        let player = match known {
            Some(player) => player,
            None => {
                let player = engine.create_player(bus)?;
                self.opened().testers.insert(kind, player.clone());
                player
            }
        };
        let mut item = PlayerItem::new(beep.to_string_lossy(), TimeSpan::ZERO, None, None, TimeSpan::ZERO);
        item.gain_db = -6.0;
        player.load(item)?;
        player.play()?;
        Ok(player)
    }

    fn restore(&self, kind: BusKind, temporary: &Temporary) {
        let Some((name, bus)) = self.listening_bus(kind) else { return };
        let engine = &self.station.engine;
        if let Some(output) = &temporary.output {
            engine.close_output(output);
        }
        if temporary.had_output {
            let output = engine.open_output(bus, &audio::settings(engine, &self.config_of(kind)));
            let mut opened = self.opened();
            match output {
                Ok(output) => opened.outputs.insert(name.to_owned(), output),
                Err(_) => opened.outputs.remove(name),
            };
        }
    }

    fn device_label(&self, config: &AudioBusConfig) -> Option<String> {
        let id = config.device_id.as_deref()?;
        self.outputs().into_iter().find(|device| device.id == id).map(|device| device.name)
    }

    /// Le moteur, puis le contexte natif. Attend les fils audio : a la fermeture seulement.
    pub fn dispose(&self) {
        self.station.dispose();
        if let Some(Some(native)) = self.native.get() {
            native.dispose();
        }
    }
}

/// Ce que l'operateur lit quand des sorties (nom du bus, carte si elle est connue) se taisent.
fn lost_text(lost: &[(&str, Option<&str>)]) -> Option<String> {
    let mut lines = Vec::new();
    for &(name, device) in lost {
        let (what, remedy) = match name {
            "PFL" => ("Pré-écoute", "rouvrez la sortie dans les Paramètres"),
            "CARTWALL" => ("Cartwall", "rouvrez la sortie dans les Paramètres"),
            "AIR B" => ("Antenne, lecteur B", "relancez le poste"),
            _ => ("Antenne", "relancez le poste"),
        };
        let device = device.map(|device| format!(" « {device} »")).unwrap_or_default();
        lines.push(format!(
            "{what} : la carte son{device} ne répond plus ; rebranchez-la, puis {remedy}"
        ));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// La sortie ouverte le temps d'un bip, a la place de celle du poste.
struct Temporary {
    had_output: bool,
    output: Option<Arc<dyn AudioOutput>>,
}

impl AudioDeviceCatalog for AudioHost {
    fn outputs(&self) -> Vec<AudioDeviceInfo> {
        if let Some(native) = self.native() {
            return native.output_devices();
        }
        let mut devices = self.station.engine.backend().enumerate_output_devices();
        devices.retain(|device| device.api != AudioApi::Null);
        devices
    }

    fn inputs(&self) -> Vec<AudioInputDeviceInfo> {
        self.native().map(PlatformAudio::input_devices).unwrap_or_default()
    }
}

/// Bip de 0,4 s a 880 Hz (WAV 48 kHz stereo), ecrit une fois.
fn beep_file(path: &Path) -> io::Result<()> {
    const RATE: u32 = 48_000;
    const FRAMES: u32 = RATE * 4 / 10;
    if path.is_file() {
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut wav = Vec::with_capacity(44 + FRAMES as usize * 4);
    wav.extend(b"RIFF");
    wav.extend((36 + FRAMES * 4).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(RATE.to_le_bytes());
    wav.extend((RATE * 4).to_le_bytes());
    wav.extend(4u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((FRAMES * 4).to_le_bytes());
    for i in 0..FRAMES {
        let t = f64::from(i) / f64::from(RATE);
        let envelope = (t / 0.01).min((0.4 - t) / 0.02).min(1.0);
        let value = ((2.0 * PI * 880.0 * t).sin() * envelope * 0.4 * f64::from(i16::MAX)) as i16;
        wav.extend(value.to_le_bytes());
        wav.extend(value.to_le_bytes());
    }
    fs::write(path, wav)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_card_is_named_with_what_to_do() {
        assert_eq!(lost_text(&[]), None);
        assert_eq!(
            lost_text(&[("AIR", Some("Focusrite")), ("PFL", None)]).unwrap(),
            "Antenne : la carte son « Focusrite » ne répond plus ; rebranchez-la, puis relancez le poste\n\
             Pré-écoute : la carte son ne répond plus ; rebranchez-la, puis rouvrez la sortie dans les Paramètres"
        );
    }
}
