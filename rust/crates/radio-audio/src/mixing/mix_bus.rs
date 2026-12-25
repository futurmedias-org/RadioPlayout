use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use super::{BusTap, DspChain, LiveInputSource};
use crate::audio_format::AudioFormat;
use crate::backends::AudioRenderCallback;
use crate::buffers::{RingConsumer, RingProducer, SpscRingBuffer};
use crate::error::AudioError;
use crate::events::{AudioEvent, AudioEventKind};
use crate::monotonic_clock::stopwatch;
use crate::players::Player;
use crate::sync::{AtomicF32, RtCell, RtExclusive, lock};

const EVENT_QUEUE_SIZE: usize = 1024;

/// Evenements RT d'un bus : le producteur unique est le thread audio qui le rend.
pub(crate) struct RtEventSink<'a> {
    queue: &'a mut RingProducer<AudioEvent>,
    stats: &'a RenderStats,
}

impl<'a> RtEventSink<'a> {
    #[cfg(test)]
    pub fn new(queue: &'a mut RingProducer<AudioEvent>, stats: &'a RenderStats) -> Self {
        RtEventSink { queue, stats }
    }

    /// Depose l'evenement ; file pleine (pompe bloquee) : il est perdu et compte.
    pub fn post(&mut self, event: AudioEvent) {
        if !self.queue.try_push(event) {
            add(&self.stats.dropped_events, 1);
        }
    }
}

/// Un bus de mixage = une sortie physique (ON AIR, PFL, enregistrement, encodeur).
/// Il additionne ses players puis ses entrees en direct ([`add_live_input`](Self::add_live_input) : micro), applique le gain master et
/// alimente le pilote. Un player appartient a un seul bus (celui qui le cadence). Le routage secondaire (encodeur, vumetre, ecoute) se fait
/// par prise ([`add_tap`](Self::add_tap)).
///
/// Se cree par [`crate::AudioEngine::create_bus`] et se partage en `Arc<MixBus>`.
pub struct MixBus {
    name: String,
    format: AudioFormat,
    max_buffer_frames: usize,
    // Players et prises : places posees une fois, jamais retirees tant que le bus vit ; le RT lit jusqu'au compteur, sans verrou.
    players: Box<[OnceLock<Arc<Player>>]>,
    player_count: AtomicUsize,
    taps: [OnceLock<Arc<BusTap>>; MixBus::MAX_TAPS],
    tap_count: AtomicUsize,
    dsp: RtCell<DspChain>,
    /// Entrees en direct (micro) : tableau remplace d'un coup hors RT (copie a l'ajout), lu sans verrou ni allocation par le RT.
    live_inputs: RtCell<Vec<Arc<LiveInputSource>>>,
    /// Ajouts et retraits, entre threads de controle.
    control: Mutex<()>,
    events: Mutex<RingConsumer<AudioEvent>>,
    stats: RenderStats,
    buffer_budget_ticks: AtomicI64,
    master_gain: AtomicF32,
    muted: AtomicBool,
    peak_left: AtomicF32,
    peak_right: AtomicF32,
    rt: RtExclusive<BusRt>,
}

/// Etat du thread audio.
struct BusRt {
    events: RingProducer<AudioEvent>,
    late_starts: Box<[usize]>,
    last_callback_ticks: i64,
}

impl MixBus {
    pub const MAX_TAPS: usize = 4;

    pub(crate) fn new(name: String, format: AudioFormat, max_players: usize, max_buffer_frames: usize) -> Result<Self, AudioError> {
        let (producer, consumer) = SpscRingBuffer::new(EVENT_QUEUE_SIZE)?.split();
        Ok(MixBus {
            name,
            format,
            max_buffer_frames,
            players: (0..max_players).map(|_| OnceLock::new()).collect(),
            player_count: AtomicUsize::new(0),
            taps: [const { OnceLock::new() }; MixBus::MAX_TAPS],
            tap_count: AtomicUsize::new(0),
            dsp: RtCell::new(None),
            live_inputs: RtCell::new(Some(Arc::new(Vec::new()))),
            control: Mutex::new(()),
            events: Mutex::new(consumer),
            stats: RenderStats::default(),
            buffer_budget_ticks: AtomicI64::new(stopwatch::FREQUENCY), // reajuste quand la sortie est ouverte
            master_gain: AtomicF32::new(1.0),
            muted: AtomicBool::new(false),
            peak_left: AtomicF32::new(0.0),
            peak_right: AtomicF32::new(0.0),
            rt: RtExclusive::new(BusRt {
                events: producer,
                late_starts: vec![0; max_players].into_boxed_slice(),
                last_callback_ticks: 0,
            }),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn format(&self) -> AudioFormat {
        self.format
    }

    pub fn max_buffer_frames(&self) -> usize {
        self.max_buffer_frames
    }

    pub fn stats(&self) -> &RenderStats {
        &self.stats
    }

    pub fn peak_left(&self) -> f32 {
        self.peak_left.load()
    }

    pub fn peak_right(&self) -> f32 {
        self.peak_right.load()
    }

    pub fn players(&self) -> Vec<Arc<Player>> {
        self.attached_players().cloned().collect()
    }

    /// Les players attaches, sans allocation : utilisable sur le thread audio.
    fn attached_players(&self) -> impl Iterator<Item = &Arc<Player>> {
        self.players[..self.player_count.load(Ordering::Acquire)]
            .iter()
            .filter_map(OnceLock::get)
    }

    pub fn master_gain(&self) -> f32 {
        self.master_gain.load()
    }

    pub fn set_master_gain(&self, linear: f32) {
        self.master_gain.store(linear);
    }

    /// Mute de sortie : tout le pipeline tourne, seule la sortie est mise a zero (soak silencieux).
    pub fn muted(&self) -> bool {
        self.muted.load(Ordering::Acquire)
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::Release);
    }

    /// Chaine DSP post-master (`None` = aucune).
    pub fn dsp(&self) -> Option<Arc<DspChain>> {
        self.dsp.get()
    }

    /// Remplace la chaine DSP d'un coup ; preparee ici, hors RT.
    pub fn set_dsp(&self, chain: Option<Arc<DspChain>>) {
        if let Some(chain) = &chain {
            chain.prepare(self.format);
        }
        self.dsp.store(chain);
    }

    /// Ajoute une prise de son sur la sortie du bus (encodeur, logger, PFL). Capacite en secondes d'audio (4 d'ordinaire).
    pub fn add_tap(&self, name: impl Into<String>, seconds: f64) -> Result<Arc<BusTap>, AudioError> {
        let _control = lock(&self.control);
        let index = self.tap_count.load(Ordering::Acquire);
        let Some(place) = self.taps.get(index) else {
            return Err(AudioError::InvalidOperation(format!(
                "Bus {} : nombre maximal de prises atteint ({}).",
                self.name,
                MixBus::MAX_TAPS
            )));
        };
        let capacity = (seconds * f64::from(self.format.sample_rate)) as usize * self.format.channels;
        let tap = place.get_or_init(|| Arc::new(BusTap::new(name, self.format, capacity))).clone();
        self.tap_count.store(index + 1, Ordering::Release);
        Ok(tap)
    }

    pub fn taps(&self) -> Vec<Arc<BusTap>> {
        self.attached_taps().cloned().collect()
    }

    fn attached_taps(&self) -> impl Iterator<Item = &Arc<BusTap>> {
        self.taps[..self.tap_count.load(Ordering::Acquire)].iter().filter_map(OnceLock::get)
    }

    /// Entrees en direct melangees par ce bus, apres les players et avant le gain master.
    pub fn live_inputs(&self) -> Vec<Arc<LiveInputSource>> {
        self.live_inputs.get().map_or_else(Vec::new, |inputs| inputs.to_vec())
    }

    /// Ajoute une entree en direct (micro) au melange du bus, apres les players, avant le gain master, la chaine DSP et les prises. Hors RT ;
    /// l'entree doit etre au format du bus et rendre au moins [`max_buffer_frames`](Self::max_buffer_frames) frames d'un coup. Ajouter deux
    /// fois ne fait rien.
    pub fn add_live_input(&self, input: Arc<LiveInputSource>) -> Result<(), AudioError> {
        if input.format() != self.format {
            return Err(AudioError::InvalidArgument(format!(
                "Bus {} : l'entrée « {} » ({}) n'est pas au format du bus ({}).",
                self.name,
                input.name(),
                input.format(),
                self.format
            )));
        }
        if input.max_render_frames() < self.max_buffer_frames {
            return Err(AudioError::InvalidArgument(format!(
                "Bus {} : l'entrée « {} » rend {} frames au plus, le bus jusqu'à {}.",
                self.name,
                input.name(),
                input.max_render_frames(),
                self.max_buffer_frames
            )));
        }
        let _control = lock(&self.control);
        let mut inputs = self.live_inputs();
        if !inputs.iter().any(|i| Arc::ptr_eq(i, &input)) {
            inputs.push(input);
            self.live_inputs.store(Some(Arc::new(inputs)));
        }
        Ok(())
    }

    /// Retire une entree en direct (hors RT) ; le bloc en cours de rendu peut encore la lire une fois. Faux si elle n'y etait pas.
    pub fn remove_live_input(&self, input: &Arc<LiveInputSource>) -> bool {
        let _control = lock(&self.control);
        let mut inputs = self.live_inputs();
        let before = inputs.len();
        inputs.retain(|i| !Arc::ptr_eq(i, input));
        let removed = inputs.len() < before;
        if removed {
            self.live_inputs.store(Some(Arc::new(inputs)));
        }
        removed
    }

    pub(crate) fn attach(&self, player: Arc<Player>) -> Result<(), AudioError> {
        let _control = lock(&self.control);
        let index = self.player_count.load(Ordering::Acquire);
        if self.players.get(index).is_none_or(|place| place.set(player).is_err()) {
            return Err(AudioError::InvalidOperation(format!(
                "Bus {} : nombre maximal de players atteint ({}).",
                self.name,
                self.players.len()
            )));
        }
        self.player_count.store(index + 1, Ordering::Release);
        Ok(())
    }

    pub(crate) fn set_buffer_budget(&self, buffer_frames: usize) {
        let ticks = buffer_frames as i64 * stopwatch::FREQUENCY / i64::from(self.format.sample_rate);
        self.buffer_budget_ticks.store(ticks, Ordering::Release);
    }

    /// Draine les evenements RT. Appele par le pump du moteur (thread non RT).
    pub(crate) fn drain(&self, destination: &mut [AudioEvent]) -> usize {
        lock(&self.events).read(destination)
    }

    /// Une panne d'un player ne coupe jamais le bus : le player passe en Error, les autres continuent.
    ///
    /// Le chemin prevu est la [`crate::RenderFault`] rendue par le player, sans cout. `catch_unwind` est la derniere defense, contre un bug :
    /// une panique alloue et ecrit sur stderr, mais elle ne remonte pas au pilote.
    fn safe_render(&self, player: &Player, mix: &mut [f32], frames: usize, now: i64, events: &mut RtEventSink<'_>) {
        let outcome = catch_unwind(AssertUnwindSafe(|| player.render_add(mix, frames, now, events)));
        if !matches!(outcome, Ok(Ok(()))) {
            player.fault_from_rt();
            add(&self.stats.player_faults, 1);
            events.post(AudioEvent::new(AudioEventKind::DecodeError, player.id(), 0, now, -1));
        }
    }

    /// Rend un bloc. Contrat RT strict ; appele par un seul thread, celui de la sortie (un second, en meme temps, recoit du silence).
    pub fn render(&self, interleaved: &mut [f32], frames: usize) {
        let now = stopwatch::timestamp();
        interleaved.fill(0.0);
        let Some(mut guard) = self.rt.try_enter() else { return };
        let rt: &mut BusRt = &mut guard;
        let stats = &self.stats;
        let mut events = RtEventSink {
            queue: &mut rt.events,
            stats,
        };

        if rt.last_callback_ticks != 0 {
            raise(&stats.max_callback_gap_ticks, now - rt.last_callback_ticks);
        }
        rt.last_callback_ticks = now;

        for player in self.attached_players() {
            self.safe_render(player, interleaved, frames, now, &mut events);
        }
        // Un player demarre par segue alors qu'il avait deja ete rendu ce bloc : second passage.
        let mut late = 0;
        for (i, _) in self.attached_players().enumerate().filter(|(_, p)| p.has_pending_start()) {
            if let Some(place) = rt.late_starts.get_mut(late) {
                *place = i;
                late += 1;
            }
        }
        for &i in &rt.late_starts[..late] {
            if let Some(player) = self.players[i].get() {
                self.safe_render(player, interleaved, frames, now, &mut events);
            }
        }

        // Entrees en direct (micro) apres les players : une panne est isolee, l'entree repart en silence, le bus continue.
        if let Some(inputs) = self.live_inputs.read().get() {
            for input in inputs {
                if catch_unwind(AssertUnwindSafe(|| input.render_add(interleaved, frames))).is_err() {
                    input.fault_from_render();
                    add(&stats.live_input_faults, 1);
                }
            }
        }

        let master = self.master_gain.load();
        if master != 1.0 {
            for v in interleaved.iter_mut() {
                *v *= master;
            }
        }

        // Chaine DSP post-master : un etage en defaut est contourne, jamais de coupure.
        if self.dsp.read().get().is_some_and(|dsp| !dsp.process(interleaved, frames)) {
            add(&stats.dsp_faults, 1);
            events.post(AudioEvent::new(AudioEventKind::DspFault, -1, 0, now, 0));
        }

        let (mut peak_left, mut peak_right) = (0f32, 0f32);
        for frame in interleaved.chunks(self.format.channels) {
            let l = frame[0].abs();
            if l > peak_left {
                peak_left = l;
            }
            if let Some(r) = frame.get(1).map(|r| r.abs())
                && r > peak_right
            {
                peak_right = r;
            }
        }
        self.peak_left.store(peak_left);
        self.peak_right.store(peak_right);

        // Prises de son (encodeur, logger) : ce qui sort, avant le mute de soak.
        for tap in self.attached_taps() {
            tap.write(interleaved, frames);
        }

        if self.muted() {
            interleaved.fill(0.0);
        }

        let elapsed = stopwatch::timestamp() - now;
        add(&stats.callbacks, 1);
        add(&stats.frames, frames as i64);
        stats.last_render_ticks.store(elapsed, Ordering::Release);
        add(&stats.total_render_ticks, elapsed);
        raise(&stats.max_render_ticks, elapsed);
        if elapsed > self.buffer_budget_ticks.load(Ordering::Acquire) {
            add(&stats.overruns, 1);
            events.post(AudioEvent::new(AudioEventKind::CallbackOverrun, -1, stats.frames(), now, elapsed));
        }
    }
}

impl AudioRenderCallback for MixBus {
    fn render(&self, interleaved: &mut [f32], frames: usize) {
        MixBus::render(self, interleaved, frames);
    }
}

fn add(counter: &AtomicI64, value: i64) {
    counter.fetch_add(value, Ordering::Release);
}

fn raise(maximum: &AtomicI64, value: i64) {
    maximum.fetch_max(value, Ordering::Release);
}

/// Compteurs du thread audio. Ecrits par le RT seul, lisibles partout.
#[derive(Debug, Default)]
pub struct RenderStats {
    callbacks: AtomicI64,
    frames: AtomicI64,
    overruns: AtomicI64,
    dropped_events: AtomicI64,
    player_faults: AtomicI64,
    dsp_faults: AtomicI64,
    live_input_faults: AtomicI64,
    last_render_ticks: AtomicI64,
    max_render_ticks: AtomicI64,
    total_render_ticks: AtomicI64,
    max_callback_gap_ticks: AtomicI64,
}

macro_rules! counters {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {
        $($(#[$doc])* pub fn $name(&self) -> i64 { self.$name.load(Ordering::Acquire) })*
    };
}

impl RenderStats {
    counters! {
        callbacks,
        frames,
        overruns,
        dropped_events,
        player_faults,
        dsp_faults,
        /// Paniques isolees dans le rendu d'une entree en direct (micro).
        live_input_faults,
        last_render_ticks,
        max_render_ticks,
        total_render_ticks,
        max_callback_gap_ticks,
    }

    pub fn snapshot(&self) -> RenderStatsSnapshot {
        let callbacks = self.callbacks();
        RenderStatsSnapshot {
            callbacks,
            frames: self.frames(),
            overruns: self.overruns(),
            dropped_events: self.dropped_events(),
            max_render_ms: ticks_to_ms(self.max_render_ticks()),
            avg_render_ms: if callbacks > 0 {
                ticks_to_ms(self.total_render_ticks()) / callbacks as f64
            } else {
                0.0
            },
            max_callback_gap_ms: ticks_to_ms(self.max_callback_gap_ticks()),
        }
    }
}

fn ticks_to_ms(ticks: i64) -> f64 {
    ticks as f64 * 1000.0 / stopwatch::FREQUENCY as f64
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RenderStatsSnapshot {
    pub callbacks: i64,
    pub frames: i64,
    pub overruns: i64,
    pub dropped_events: i64,
    pub max_render_ms: f64,
    pub avg_render_ms: f64,
    pub max_callback_gap_ms: f64,
}
