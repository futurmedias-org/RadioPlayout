//! Lecture ASIO (`AsioOut` et `AsioDriverExt` de NAudio).

use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use radio_audio::{AudioError, AudioFormat};

use super::asio_driver::{AsioDriver, BufferInfo, Capabilities};
use super::callbacks::SlotGuard;
use super::sample_type::{ChannelKind, write_channel};
use crate::lock;
use crate::render::RenderWaveProvider;
use crate::rt_cell::RtCell;

/// Un pilote ouvert, pas encore regle.
pub(crate) struct AsioOut {
    driver: Arc<AsioDriver>,
    capabilities: Capabilities,
}

impl AsioOut {
    /// Initialise le pilote et lit ses capacites.
    pub fn new(driver: AsioDriver) -> Result<Self, AudioError> {
        if !driver.init() {
            return Err(AudioError::InvalidOperation(driver.error_message()));
        }
        Ok(AsioOut {
            capabilities: driver.capabilities()?,
            driver: Arc::new(driver),
        })
    }

    pub fn output_channels(&self) -> usize {
        usize::try_from(self.capabilities.outputs).unwrap_or(0)
    }

    /// Regle la frequence, cree les tampons du pilote et branche le rendu, sans demarrer. `offset` : premier canal de sortie.
    pub fn initialize(self, format: AudioFormat, offset: usize, provider: RenderWaveProvider) -> Result<AsioPlayer, AudioError> {
        let AsioOut { driver, mut capabilities } = self;
        // Le codage du premier canal vaut pour tous.
        let first = capabilities.output_types.first().copied();
        let kind =
            ChannelKind::of(first.ok_or_else(|| AudioError::InvalidOperation("Index was outside the bounds of the array.".to_owned()))?)?;
        let rate = f64::from(format.sample_rate);
        if !driver.can_sample_rate(rate)? {
            return Err(AudioError::InvalidArgument("SampleRate is not supported".to_owned()));
        }
        if capabilities.sample_rate != rate {
            driver.set_sample_rate(rate)?;
            capabilities = driver.capabilities()?;
        }

        let inputs = usize::try_from(capabilities.inputs).unwrap_or(0);
        let outputs = usize::try_from(capabilities.outputs).unwrap_or(0);
        if format.channels > outputs {
            return Err(AudioError::InvalidArgument(format!(
                "Invalid number of channels {}, must be in the range [0,{outputs}]",
                format.channels
            )));
        }
        let frames = capabilities.preferred_buffer_size;
        let slot =
            SlotGuard::reserve().ok_or_else(|| AudioError::InvalidOperation("Trop de sorties ASIO ouvertes en même temps.".to_owned()))?;

        // Des tampons pour tous les canaux du pilote, meme ceux que le moteur laisse muets.
        let info = |is_input: bool, channel: usize| BufferInfo {
            is_input: is_input.into(),
            channel: channel as i32,
            buffers: [std::ptr::null_mut(); 2],
        };
        let mut infos: Vec<BufferInfo> = (0..inputs)
            .map(|c| info(true, c))
            .chain((0..outputs).map(|c| info(false, c)))
            .collect();
        // SAFETY: la table de callbacks est statique ; sa place reste fermee (callbacks sans effet) jusqu'a `open`, plus bas.
        unsafe { driver.create_buffers(&mut infos, frames, slot.callbacks()) }?;
        let output_ready = driver.output_ready();
        if offset + format.channels > outputs {
            return Err(AudioError::InvalidArgument("Invalid channel offset".to_owned()));
        }

        let first = inputs + offset;
        let playback = Arc::new(Playback {
            targets: infos[first..first + format.channels].iter().map(|i| i.buffers).collect(),
            kind,
            channels: format.channels,
            frames: usize::try_from(frames).unwrap_or(0),
            provider: RtCell::new(provider),
            output_ready: output_ready.then(|| driver.clone()),
        });
        // SAFETY: `Output` garde `playback`, et ferme la place avant de le liberer.
        unsafe { slot.open(Arc::as_ptr(&playback)) };
        Ok(AsioPlayer {
            latency: driver.latencies().1,
            control: Mutex::new(Control {
                output: Some(Output {
                    slot,
                    _playback: playback,
                    driver,
                }),
                playing: false,
            }),
        })
    }
}

/// Sortie branchee. Les champs se liberent dans cet ordre : la place d'abord (plus aucun callback n'atteint le rendu), le rendu, puis le
/// pilote et ses tampons.
struct Output {
    slot: SlotGuard,
    _playback: Arc<Playback>,
    driver: Arc<AsioDriver>,
}

struct Control {
    /// `None` une fois libere.
    output: Option<Output>,
    playing: bool,
}

/// Sortie ASIO reglee. Les appels de controle sont serialises ; aucun ne doit venir du callback.
pub(crate) struct AsioPlayer {
    control: Mutex<Control>,
    /// Latence de sortie annoncee par le pilote, en frames.
    latency: i32,
}

impl AsioPlayer {
    pub fn latency(&self) -> i32 {
        self.latency
    }

    /// Sans effet si la lecture est en cours. Apres un refus du pilote, l'appel suivant reessaie (NAudio, lui, ne faisait plus rien).
    pub fn play(&self) -> Result<(), AudioError> {
        let mut control = lock(&self.control);
        let Control { output, playing } = &mut *control;
        let output = output.as_ref().ok_or(AudioError::Disposed("AsioOut"))?;
        if !*playing {
            output.driver.start()?;
            *playing = true;
        }
        Ok(())
    }

    /// Vrai une fois quand le pilote demande a etre rouvert.
    pub fn take_reset_request(&self) -> bool {
        lock(&self.control).output.as_ref().is_some_and(|output| output.slot.take_reset())
    }

    pub fn stop(&self) {
        let mut control = lock(&self.control);
        control.playing = false;
        if let Some(output) = &control.output {
            output.driver.stop();
        }
    }

    pub fn dispose(&self) {
        self.stop();
        lock(&self.control).output = None;
    }
}

impl Drop for AsioPlayer {
    fn drop(&mut self) {
        self.dispose();
    }
}

/// Ce que le callback du pilote utilise.
pub(super) struct Playback {
    /// Double tampon de chaque canal du moteur.
    targets: Vec<[*mut c_void; 2]>,
    kind: ChannelKind,
    channels: usize,
    frames: usize,
    provider: RtCell<RenderWaveProvider>,
    /// Le pilote, s'il veut savoir quand la sortie est ecrite.
    output_ready: Option<Arc<AsioDriver>>,
}

// SAFETY: les adresses de `targets` sont des tampons du pilote, valables tant que `Output` tient ce pilote ; seul son callback y ecrit, un a la
// fois (`RtCell`). Le reste est deja partageable.
unsafe impl Send for Playback {}
// SAFETY: voir ci-dessus.
unsafe impl Sync for Playback {}

impl Playback {
    /// Remplit la moitie `index` du double tampon. Thread du pilote : zero allocation.
    pub fn buffer_switch(&self, index: i32) {
        let half = usize::from(index != 0);
        let size = self.kind.bytes();
        // Un second callback en meme temps serait une faute du pilote : le premier remplit le tampon.
        let _ = self.provider.with(|provider| {
            provider.render(self.frames, &mut |start, block| {
                let bytes = block.len() / self.channels * size;
                for (channel, buffers) in self.targets.iter().enumerate() {
                    let buffer = buffers[half].cast::<u8>();
                    if buffer.is_null() {
                        continue;
                    }
                    // SAFETY: `createBuffers` a donne pour chaque canal deux tampons de `frames` echantillons de ce codage, valables
                    // jusqu'a `disposeBuffers`, qui suit la fermeture de la place ; `start` et `bytes` restent dans `frames`.
                    let target = unsafe { std::slice::from_raw_parts_mut(buffer.add(start * size), bytes) };
                    write_channel(self.kind, block, self.channels, channel, target);
                }
            });
        });
        if let Some(driver) = &self.output_ready {
            driver.output_ready();
        }
    }
}
