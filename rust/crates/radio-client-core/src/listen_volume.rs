//! Volumes d'écoute au casque. Porte de `ListenVolume.cs`.

use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use radio_audio::{AudioFormat, DspStage, RenderFault};

use crate::client_config::ListenVolumeConfig;
use crate::cue_store::CueAudition;
use crate::error::Result;
use crate::files::lock;
use crate::mix_auditioner::{MixAudition, MixAuditionRequest};

/// Ce qu'on écoute au casque, et donc le réglage de volume qui s'applique : éditeur de cue, éditeur de mix, pré-écoute (PFL, piges, voix enregistrées).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenChannel {
    Cue,
    Mix,
    Pfl,
}

/// Nombre réel partagé entre le thread audio et le thread de contrôle.
#[derive(Debug, Default)]
struct AtomicF32(AtomicU32);

impl AtomicF32 {
    fn new(value: f32) -> Self {
        AtomicF32(AtomicU32::new(value.to_bits()))
    }

    fn get(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Acquire))
    }

    fn set(&self, value: f32) {
        self.0.store(value.to_bits(), Ordering::Release);
    }
}

/// Étage de volume d'écoute, inséré en sortie du seul bus casque (jamais sur un bus d'antenne) : le gain suit sa cible par une rampe courte, échantillon par échantillon, pour qu'un curseur
/// déplacé pendant l'écoute ne s'entende ni comme une coupure ni comme un clic. Il mesure aussi la crête avant le volume : un vumètre de pré-écoute montre le niveau du son, pas la position du
/// curseur (une saturation pendant un chevauchement reste visible, volume baissé). Contrat temps réel : aucune allocation, aucun verrou.
#[derive(Debug)]
pub struct ListenVolumeStage {
    target: AtomicF32,
    gain: AtomicF32,
    step_per_frame: AtomicF32,
    peak_left: AtomicF32,
    peak_right: AtomicF32,
}

impl Default for ListenVolumeStage {
    fn default() -> Self {
        ListenVolumeStage {
            target: AtomicF32::new(1.0),
            gain: AtomicF32::new(1.0),
            step_per_frame: AtomicF32::new(Self::step(48_000)),
            peak_left: AtomicF32::default(),
            peak_right: AtomicF32::default(),
        }
    }
}

impl ListenVolumeStage {
    /// Durée de la rampe pour traverser toute l'échelle (0 à 1) ; un petit déplacement du curseur est proportionnellement plus court.
    pub const RAMP_MS: f64 = 30.0;

    pub fn new() -> Self {
        Self::default()
    }

    fn step(sample_rate: u32) -> f32 {
        (1000.0 / (Self::RAMP_MS * f64::from(sample_rate))) as f32
    }

    /// Gain linéaire visé (0 à 1), écrit par le thread de contrôle.
    pub fn target_gain(&self) -> f32 {
        self.target.get()
    }

    pub fn set_target_gain(&self, gain: f32) {
        self.target.set(if gain.is_finite() { gain.clamp(0.0, 1.0) } else { 1.0 });
    }

    /// Gain linéaire appliqué à la fin du dernier bloc.
    pub fn current_gain(&self) -> f32 {
        self.gain.get()
    }

    /// Crête linéaire du dernier bloc avant le volume, par canal.
    pub fn input_peak(&self) -> (f32, f32) {
        (self.peak_left.get(), self.peak_right.get())
    }
}

impl DspStage for ListenVolumeStage {
    fn name(&self) -> &str {
        "Volume d'écoute"
    }

    fn prepare(&self, format: AudioFormat) {
        self.step_per_frame.set(Self::step(format.sample_rate));
    }

    fn process(&self, interleaved: &mut [f32], frames: usize) -> std::result::Result<(), RenderFault> {
        let channels = interleaved.len().checked_div(frames).unwrap_or(0);
        if channels == 0 {
            return Ok(());
        }
        let (target, step) = (self.target.get(), self.step_per_frame.get());
        let mut gain = self.gain.get();
        let (mut peak_left, mut peak_right) = (0f32, 0f32);
        for frame in interleaved.chunks_exact_mut(channels).take(frames) {
            if gain < target {
                gain = (gain + step).min(target);
            } else if gain > target {
                gain = (gain - step).max(target);
            }
            for (c, sample) in frame.iter_mut().enumerate() {
                let peak = if c == 0 { &mut peak_left } else { &mut peak_right };
                *peak = peak.max(sample.abs());
                *sample *= gain;
            }
        }
        self.gain.set(gain);
        self.peak_left.set(peak_left);
        self.peak_right.set(peak_right);
        Ok(())
    }
}

type Stop = Arc<dyn Fn() + Send + Sync>;

struct Volumes {
    percent: [i32; 3],
    active: Option<ListenChannel>,
    /// Ce qu'il faut arrêter quand une autre écoute démarre, et l'écoute à qui c'est (l'adresse de son auditionneur).
    stop_active: Option<(usize, Stop)>,
}

/// Les trois volumes d'écoute du poste sur l'unique bus casque. Cue, mix et PFL sortent par le même bus : il n'y a donc qu'un gain en service, celui de l'écoute lancée en dernier, et une seule
/// écoute à la fois ([`begin`](Self::begin) arrête la précédente) : le volume affiché sur l'écran est toujours celui qu'on entend. Ce qui passe sur le bus sans réglage propre (voice track, bip
/// de test) s'entend à 100 % ([`begin_neutral`](Self::begin_neutral)). Rien ici ne touche un bus d'antenne, ni un serveur, ni le gain d'un élément.
pub struct ListenVolumes {
    state: Mutex<Volumes>,
    stage: Arc<ListenVolumeStage>,
}

impl fmt::Debug for ListenVolumes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.state);
        f.debug_struct("ListenVolumes")
            .field("percent", &state.percent)
            .field("active", &state.active)
            .finish_non_exhaustive()
    }
}

impl Default for ListenVolumes {
    fn default() -> Self {
        ListenVolumes {
            state: Mutex::new(Volumes {
                percent: [ListenVolumeConfig::FULL_PERCENT; 3],
                active: None,
                stop_active: None,
            }),
            stage: Arc::default(),
        }
    }
}

impl ListenVolumes {
    pub fn new() -> Self {
        Self::default()
    }

    /// L'étage à poser sur le bus casque (`MixBus::set_dsp`).
    pub fn stage(&self) -> &Arc<ListenVolumeStage> {
        &self.stage
    }

    /// Le réglage en service ; `None` tant qu'aucune écoute réglable n'a démarré, ou pendant ce qui s'écoute à 100 %.
    pub fn active(&self) -> Option<ListenChannel> {
        lock(&self.state).active
    }

    pub fn percent(&self, channel: ListenChannel) -> i32 {
        lock(&self.state).percent[channel as usize]
    }

    /// Change un réglage (borné à 0-100) ; effet immédiat s'il est en service. Faux si la valeur était déjà celle-là.
    pub fn set_percent(&self, channel: ListenChannel, percent: i32) -> bool {
        let percent = percent.clamp(0, ListenVolumeConfig::FULL_PERCENT);
        let mut state = lock(&self.state);
        if state.percent[channel as usize] == percent {
            return false;
        }
        state.percent[channel as usize] = percent;
        if state.active == Some(channel) {
            self.stage.set_target_gain(Self::to_linear(percent));
        }
        true
    }

    /// Une écoute démarre : la précédente s'arrête si c'en est une autre, et le volume de `channel` passe en service. `owner` identifie l'écoute (deux réglages peuvent partager un player, qui
    /// ne doit pas s'arrêter lui-même) ; `stop` est rappelé quand une autre démarre.
    pub fn begin(&self, channel: ListenChannel, owner: usize, stop: impl Fn() + Send + Sync + 'static) {
        let previous = {
            let mut state = lock(&self.state);
            state.active = Some(channel);
            self.stage.set_target_gain(Self::to_linear(state.percent[channel as usize]));
            state.stop_active.replace((owner, Arc::new(stop)))
        };
        if let Some((_, stop)) = previous.filter(|(who, _)| *who != owner) {
            stop();
        }
    }

    /// Ce qui s'écoute à 100 % démarre (voice track, bip de test) : la précédente écoute s'arrête, le bus repasse à l'unité.
    pub fn begin_neutral(&self) {
        let previous = {
            let mut state = lock(&self.state);
            state.active = None;
            self.stage.set_target_gain(1.0);
            state.stop_active.take()
        };
        if let Some((_, stop)) = previous {
            stop();
        }
    }

    /// Courbe d'un volume : le carré du pourcentage (50 % = −12 dB), pour que le curseur serve sur toute sa course ; 100 % laisse le son tel quel.
    pub fn to_linear(percent: i32) -> f32 {
        let x = percent.clamp(0, ListenVolumeConfig::FULL_PERCENT) as f32 / ListenVolumeConfig::FULL_PERCENT as f32;
        x * x
    }

    /// Le même réglage en dB ; moins l'infini à 0 %.
    pub fn to_db(percent: i32) -> f64 {
        let linear = Self::to_linear(percent);
        if linear <= 0.0 {
            f64::NEG_INFINITY
        } else {
            20.0 * f64::from(linear).log10()
        }
    }
}

/// L'identité d'une écoute pour [`ListenVolumes::begin`] : l'adresse de son auditionneur.
fn owner_of<T: ?Sized>(audition: &Arc<T>) -> usize {
    Arc::as_ptr(audition).cast::<()>() as usize
}

/// Pré-écoute par l'auditionneur de cue, annoncée sous un réglage de volume : c'est ce qui distingue le cue de la PFL, qui partagent le même player.
#[derive(Clone)]
pub struct ListenedCueAudition {
    inner: Arc<dyn CueAudition>,
    volumes: Arc<ListenVolumes>,
    channel: ListenChannel,
}

impl ListenedCueAudition {
    pub fn new(inner: Arc<dyn CueAudition>, volumes: Arc<ListenVolumes>, channel: ListenChannel) -> Self {
        ListenedCueAudition { inner, volumes, channel }
    }
}

impl CueAudition for ListenedCueAudition {
    fn play(&self, path: &str, start_ms: i32, end_ms: Option<i32>, gain_db: f32) -> Result<()> {
        let inner = Arc::clone(&self.inner);
        self.volumes.begin(self.channel, owner_of(&self.inner), move || inner.stop());
        self.inner.play(path, start_ms, end_ms, gain_db)
    }
    fn stop(&self) {
        self.inner.stop();
    }
    fn is_playing(&self) -> bool {
        self.inner.is_playing()
    }
    fn position_ms(&self) -> i32 {
        self.inner.position_ms()
    }
    fn is_available(&self) -> bool {
        self.inner.is_available()
    }
    fn peak(&self) -> (f32, f32) {
        self.inner.peak()
    }
}

/// Écoute des transitions sous le réglage du mix. La crête vient d'avant le volume : la somme des deux titres reste lisible, curseur baissé.
#[derive(Clone)]
pub struct ListenedMixAudition {
    inner: Arc<dyn MixAudition>,
    volumes: Arc<ListenVolumes>,
}

impl ListenedMixAudition {
    pub fn new(inner: Arc<dyn MixAudition>, volumes: Arc<ListenVolumes>) -> Self {
        ListenedMixAudition { inner, volumes }
    }
}

impl MixAudition for ListenedMixAudition {
    fn play_transition(&self, request: &MixAuditionRequest) -> Result<()> {
        let inner = Arc::clone(&self.inner);
        self.volumes.begin(ListenChannel::Mix, owner_of(&self.inner), move || inner.stop());
        self.inner.play_transition(request)
    }
    fn stop(&self) {
        self.inner.stop();
    }
    fn is_available(&self) -> bool {
        self.inner.is_available()
    }
    fn is_playing(&self) -> bool {
        self.inner.is_playing()
    }
    fn previous_position_ms(&self) -> Option<i32> {
        self.inner.previous_position_ms()
    }
    fn next_position_ms(&self) -> Option<i32> {
        self.inner.next_position_ms()
    }
    fn peak(&self) -> (f32, f32) {
        if self.inner.is_playing() {
            self.volumes.stage().input_peak()
        } else {
            (0.0, 0.0)
        }
    }
}
