use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};

use super::{DspStage, SharedStage};
use crate::audio_format::AudioFormat;
use crate::buffers::{RingConsumer, RingProducer, SpscRingBuffer, next_power_of_two};
use crate::error::AudioError;
use crate::recording::AudioCaptureCallback;
use crate::sync::{AtomicF32, AtomicF64, RtCell, RtExclusive};

/// Reglages d'une entree en direct ([`LiveInputSource`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveInputOptions {
    /// Remplissage vise de l'anneau entre la capture et le rendu (20 a 40 ms) ; releve au besoin a un bloc de capture plus un bloc de rendu.
    pub target_latency_ms: f64,
    /// Duree de la rampe d'ouverture et de fermeture (sans clic).
    pub ramp_ms: f64,
    /// Ecart relatif maximal du reechantillonnage de rattrapage (0,005 = 0,5 %, inaudible sur une voix).
    pub max_correction: f64,
    /// Capacite de l'anneau : au-dela (sortie arretee, rendu bloque), les blocs de capture sont perdus et comptes.
    pub capacity_ms: f64,
}

impl Default for LiveInputOptions {
    fn default() -> Self {
        LiveInputOptions {
            target_latency_ms: 30.0,
            ramp_ms: 10.0,
            max_correction: 0.005,
            capacity_ms: 500.0,
        }
    }
}

const CAPTURE_CHUNK_FRAMES: usize = 1024;
/// Correction relative par unite d'ecart relatif de remplissage (boucle proportionnelle, amortie, ~2 s).
const CONTROLLER_GAIN: f64 = 0.01;
const FILL_SMOOTHING_SECONDS: f64 = 0.5;

/// Entree en direct (micro, ligne) melangee par un [`super::MixBus`] apres ses players ([`super::MixBus::add_live_input`]). Deux threads
/// temps reel, sans verrou ni allocation apres la construction :
/// - le thread de capture du pilote d'entree ([`capture`](Self::capture)) : traitement optionnel en place
///   ([`set_processing`](Self::set_processing), par exemple [`crate::recording::VoiceProcessor`]), depot dans un anneau SPSC ; anneau plein =
///   bloc perdu et compte ;
/// - le thread de rendu du bus ([`render_add`](Self::render_add)) : lecture de l'anneau, rattrapage de la derive d'horloge entre la carte
///   d'entree et la carte de sortie, gain avec rampe, addition au melange.
///
/// Derive d'horloge : le remplissage de l'anneau est tenu pres d'une cible faible ([`LiveInputOptions::target_latency_ms`]) par un
/// reechantillonnage fractionnaire minime (interpolation cubique, ecart borne par [`LiveInputOptions::max_correction`]) proportionnel
/// a l'ecart de remplissage lisse. Un ecart grossier (sortie restee arretee, rafale du pilote) est rattrape par un saut, encadre d'un fondu
/// de 5 ms. Un sous-remplissage donne du silence, sans erreur : le rendu attend que la cible soit de nouveau atteinte, puis reprend en fondu.
///
/// Le gain (ouverture × niveau) suit une rampe lineaire d'environ [`LiveInputOptions::ramp_ms`] : ouvrir ou fermer ne claque pas.
pub struct LiveInputSource {
    name: String,
    format: AudioFormat,
    options: LiveInputOptions,
    max_render_frames: usize,
    ramp_frames: i32,
    cont_ramp_frames: i32,
    config_target_frames: usize,
    margin_frames: usize,
    resync_margin_frames: usize,
    max_target_frames: usize,
    max_correction: f64,

    // Controle (thread d'interface) -> rendu
    open: AtomicBool,
    level_linear: AtomicF32,
    target_gain: AtomicF32,
    processing: RtCell<SharedStage>,
    processing_faulted: AtomicBool,

    capture_state: RtExclusive<CaptureState>,
    render_state: RtExclusive<RenderState>,

    // Mesures (un ecrivain chacune)
    last_capture_frames: AtomicUsize,
    captured_frames: AtomicI64,
    dropped_frames: AtomicI64,
    underruns: AtomicI64,
    resyncs: AtomicI64,
    render_faults: AtomicI64,
    fill_frames: AtomicUsize,
    target_frames: AtomicUsize,
    streaming: AtomicBool,
    ratio: AtomicF64,
    current_gain: AtomicF32,
    input_peak: AtomicF32,
    output_peak: AtomicF32,
}

/// Thread de capture seul.
struct CaptureState {
    ring: RingProducer<f32>,
    scratch: Box<[f32]>,
}

/// Thread du bus seul.
struct RenderState {
    ring: RingConsumer<f32>,
    work: Box<[f32]>,
    running: bool,
    have: usize,
    phase: f64,
    fill_avg: f64,
    gain: f32,
    cont: f32,
    cont_target: f32,
    skip_pending: bool,
}

impl RenderState {
    /// Retour a l'amorce : silence jusqu'a la cible, puis fondu de reprise.
    fn restart(&mut self) {
        self.running = false;
        self.have = 0;
        self.phase = 0.0;
        self.cont = 0.0;
        self.skip_pending = false;
    }

    /// Jette `frames` frames de l'anneau (consommateur), par le tampon de travail.
    fn skip(&mut self, mut frames: usize, channels: usize) {
        let chunk = self.work.len() / channels;
        while frames > 0 {
            let n = frames.min(chunk);
            let read = self.ring.read(&mut self.work[..n * channels]);
            if read == 0 {
                break;
            }
            frames = frames.saturating_sub(read / channels);
        }
    }

    /// Bloc sans entree : rien n'est ajoute, la rampe de gain avance comme le temps.
    fn idle(&mut self, frames: usize, target: f32, step: f32) {
        self.gain = approach(self.gain, target, step * frames as f32);
    }
}

/// Avance `value` vers `target` d'au plus `step`.
#[inline]
fn approach(value: f32, target: f32, step: f32) -> f32 {
    let d = target - value;
    if d > step {
        value + step
    } else if d < -step {
        value - step
    } else {
        target
    }
}

impl LiveInputSource {
    pub const DEFAULT_MAX_RENDER_FRAMES: usize = 8192;

    /// - `name` : nom pour le journal (« MICRO ») ;
    /// - `format` : format du bus (et des blocs de capture : le pilote d'entree convertit frequence et canaux) ;
    /// - `max_render_frames` : plus grand bloc rendu d'un coup ([`super::MixBus::max_buffer_frames`]) ; un bloc plus grand est rendu en
    ///   morceaux ;
    /// - `processing` : traitement applique sur le thread de capture (coupe-bas, porte, compresseur…) ; prepare ici.
    pub fn new(
        name: impl Into<String>,
        format: AudioFormat,
        max_render_frames: usize,
        options: LiveInputOptions,
        processing: Option<Arc<dyn DspStage>>,
    ) -> Result<Self, AudioError> {
        if !format.is_valid() {
            return Err(AudioError::InvalidArgument("Format d'entrée invalide.".to_owned()));
        }
        if max_render_frames == 0 {
            return Err(AudioError::InvalidArgument("Taille de bloc de rendu invalide.".to_owned()));
        }
        let channels = format.channels;
        let rate = f64::from(format.sample_rate);
        let max_correction = options.max_correction.clamp(0.0, 0.05);
        let samples = (options.capacity_ms * rate / 1000.0).max(1024.0) as usize * channels;
        let capacity = next_power_of_two(samples);
        let (producer, consumer) = SpscRingBuffer::new(capacity)?.split();
        let work_frames = max_render_frames + (max_render_frames as f64 * max_correction).ceil() as usize + 8;
        let config_target_frames = ((options.target_latency_ms * rate / 1000.0) as usize).max(1);
        let source = LiveInputSource {
            name: name.into(),
            format,
            options,
            max_render_frames,
            ramp_frames: ((options.ramp_ms * rate / 1000.0) as i32).max(1),
            cont_ramp_frames: (format.sample_rate * 5 / 1000).max(1) as i32,
            config_target_frames,
            margin_frames: format.sample_rate as usize * 2 / 1000,
            resync_margin_frames: format.sample_rate as usize * 40 / 1000,
            max_target_frames: config_target_frames.max(capacity / channels / 4),
            max_correction,
            open: AtomicBool::new(false),
            level_linear: AtomicF32::new(1.0),
            target_gain: AtomicF32::new(0.0),
            processing: RtCell::new(None),
            processing_faulted: AtomicBool::new(false),
            capture_state: RtExclusive::new(CaptureState {
                ring: producer,
                scratch: vec![0.0; CAPTURE_CHUNK_FRAMES * channels].into_boxed_slice(),
            }),
            render_state: RtExclusive::new(RenderState {
                ring: consumer,
                work: vec![0.0; work_frames * channels].into_boxed_slice(),
                running: false,
                have: 0,
                phase: 0.0,
                fill_avg: 0.0,
                gain: 0.0,
                cont: 0.0,
                cont_target: 1.0,
                skip_pending: false,
            }),
            last_capture_frames: AtomicUsize::new(0),
            captured_frames: AtomicI64::new(0),
            dropped_frames: AtomicI64::new(0),
            underruns: AtomicI64::new(0),
            resyncs: AtomicI64::new(0),
            render_faults: AtomicI64::new(0),
            fill_frames: AtomicUsize::new(0),
            target_frames: AtomicUsize::new(config_target_frames),
            streaming: AtomicBool::new(false),
            ratio: AtomicF64::new(1.0),
            current_gain: AtomicF32::new(0.0),
            input_peak: AtomicF32::new(0.0),
            output_peak: AtomicF32::new(0.0),
        };
        source.set_processing(processing);
        Ok(source)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn format(&self) -> AudioFormat {
        self.format
    }

    pub fn options(&self) -> LiveInputOptions {
        self.options
    }

    /// Plus grand bloc rendu d'un coup sans decoupage.
    pub fn max_render_frames(&self) -> usize {
        self.max_render_frames
    }

    // ------------------------------------------------------------------ controle (hors temps reel)

    /// Entree ouverte a l'antenne (etat vise ; le gain y arrive par la rampe).
    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }

    pub fn open(&self) {
        self.open.store(true, Ordering::Release);
        self.publish_target();
    }

    pub fn close(&self) {
        self.open.store(false, Ordering::Release);
        self.publish_target();
    }

    /// Niveau a l'antenne en dB ; −60 = muet.
    pub fn level_db(&self) -> f64 {
        let l = self.level_linear.load();
        if l <= 0.0 { -60.0 } else { 20.0 * f64::from(l).log10() }
    }

    /// Change le niveau (borne a −60…+20 dB ; −60 = muet), applique par la rampe.
    pub fn set_level_db(&self, level_db: f64) {
        let db = if level_db.is_finite() { level_db.clamp(-60.0, 20.0) } else { 0.0 };
        self.level_linear
            .store(if db <= -60.0 { 0.0 } else { 10f64.powf(db / 20.0) as f32 });
        self.publish_target();
    }

    fn publish_target(&self) {
        self.target_gain.store(if self.is_open() { self.level_linear.load() } else { 0.0 });
    }

    pub fn processing(&self) -> Option<Arc<dyn DspStage>> {
        self.processing.get().map(|stage| stage.0.clone())
    }

    /// Traitement du thread de capture (`None` = aucun) ; remplace d'un coup, prepare ici (hors temps reel). Un etage qui echoue est
    /// contourne jusqu'au prochain remplacement : le son passe sans traitement, jamais de coupure.
    pub fn set_processing(&self, stage: Option<Arc<dyn DspStage>>) {
        if let Some(stage) = &stage {
            stage.prepare(self.format);
        }
        self.processing.store(stage.map(|stage| Arc::new(SharedStage(stage))));
        self.processing_faulted.store(false, Ordering::Release);
    }

    pub fn is_processing_faulted(&self) -> bool {
        self.processing_faulted.load(Ordering::Acquire)
    }

    // ------------------------------------------------------------------ mesures

    /// Gain courant (rampe comprise), lineaire.
    pub fn current_gain(&self) -> f32 {
        self.current_gain.load()
    }

    /// Le rendu lit l'anneau (faux pendant l'amorce : silence jusqu'a la cible).
    pub fn is_streaming(&self) -> bool {
        self.streaming.load(Ordering::Acquire)
    }

    /// Remplissage mesure au dernier rendu, en frames (anneau + reserve d'interpolation).
    pub fn fill_frames(&self) -> usize {
        self.fill_frames.load(Ordering::Acquire)
    }

    pub fn fill_ms(&self) -> f64 {
        self.fill_frames() as f64 * 1000.0 / f64::from(self.format.sample_rate)
    }

    /// Remplissage vise au dernier rendu, en frames.
    pub fn target_frames(&self) -> usize {
        self.target_frames.load(Ordering::Acquire)
    }

    pub fn target_ms(&self) -> f64 {
        self.target_frames() as f64 * 1000.0 / f64::from(self.format.sample_rate)
    }

    /// Pas de lecture du dernier rendu (1 = aucune correction ; > 1 : la capture va plus vite que la sortie).
    pub fn ratio(&self) -> f64 {
        self.ratio.load()
    }

    pub fn captured_frames(&self) -> i64 {
        self.captured_frames.load(Ordering::Acquire)
    }

    /// Frames de capture perdues faute de place (sortie arretee, rendu en retard).
    pub fn dropped_frames(&self) -> i64 {
        self.dropped_frames.load(Ordering::Acquire)
    }

    /// Sous-remplissages : blocs rendus en silence faute d'entree.
    pub fn underruns(&self) -> i64 {
        self.underruns.load(Ordering::Acquire)
    }

    /// Sauts de rattrapage (ecart de remplissage trop grand pour le reechantillonnage).
    pub fn resyncs(&self) -> i64 {
        self.resyncs.load(Ordering::Acquire)
    }

    /// Pannes du rendu isolees par le bus.
    pub fn render_faults(&self) -> i64 {
        self.render_faults.load(Ordering::Acquire)
    }

    /// Crete lineaire de l'entree (apres traitement, avant niveau) depuis le dernier appel, puis remise a zero (un seul lecteur).
    pub fn take_input_peak(&self) -> f32 {
        self.input_peak.swap(0.0)
    }

    /// Crete lineaire de ce qui est ajoute au melange (gain compris) depuis le dernier appel, puis remise a zero (un seul lecteur).
    pub fn take_output_peak(&self) -> f32 {
        self.output_peak.swap(0.0)
    }

    // ------------------------------------------------------------------ thread de capture

    /// Thread de capture : traitement en place dans un tampon pre-alloue, puis depot dans l'anneau (tout ou rien par morceau).
    pub fn capture(&self, interleaved: &[f32], frames: usize) {
        let channels = self.format.channels;
        let frames = frames.min(interleaved.len() / channels);
        if frames == 0 {
            return;
        }
        let Some(mut guard) = self.capture_state.try_enter() else { return };
        let state: &mut CaptureState = &mut guard;
        self.last_capture_frames.store(frames, Ordering::Release);
        let processing = self.processing.read();
        let mut peak = 0f32;
        let (mut captured, mut dropped) = (0i64, 0i64);
        for source in interleaved[..frames * channels].chunks(CAPTURE_CHUNK_FRAMES * channels) {
            let n = source.len() / channels;
            let chunk = &mut state.scratch[..source.len()];
            chunk.copy_from_slice(source);
            if let Some(stage) = processing.get()
                && !self.is_processing_faulted()
                && !stage.process(chunk, n)
            {
                self.processing_faulted.store(true, Ordering::Release);
                chunk.copy_from_slice(source); // etage en panne : le son brut passe
            }
            for v in chunk.iter() {
                let a = v.abs();
                if a > peak {
                    peak = a;
                }
            }
            if state.ring.try_write(chunk) {
                captured += n as i64;
            } else {
                dropped += n as i64;
            }
        }
        self.captured_frames.fetch_add(captured, Ordering::Release);
        self.dropped_frames.fetch_add(dropped, Ordering::Release);
        self.input_peak.accumulate_max(peak);
    }

    // ------------------------------------------------------------------ thread de rendu du bus

    /// Thread de rendu : ajoute `frames` frames de l'entree a `mix` (entrelace, au format du bus).
    pub fn render_add(&self, mix: &mut [f32], frames: usize) {
        let channels = self.format.channels;
        let frames = frames.min(mix.len() / channels);
        let Some(mut guard) = self.render_state.try_enter() else { return };
        let state: &mut RenderState = &mut guard;
        for chunk in mix[..frames * channels].chunks_mut(self.max_render_frames * channels) {
            self.render_chunk(state, chunk, chunk.len() / channels);
            self.streaming.store(state.running, Ordering::Release);
        }
    }

    /// Une panne du rendu a ete isolee par le bus : l'etat repart de l'amorce (silence puis fondu).
    pub(crate) fn fault_from_render(&self) {
        self.render_faults.fetch_add(1, Ordering::Release);
        if let Some(mut state) = self.render_state.try_enter() {
            state.restart();
            state.cont_target = 1.0;
        }
        self.streaming.store(false, Ordering::Release);
    }

    fn render_chunk(&self, s: &mut RenderState, mix: &mut [f32], frames: usize) {
        let ch = self.format.channels;
        let target = self.target_gain.load();
        let step = target.max(s.gain).max(1.0) / self.ramp_frames as f32;
        let mut ring_frames = s.ring.count() / ch;
        let target_frames = self.compute_target(frames);
        let fill = ring_frames + s.have.saturating_sub(2);
        self.fill_frames.store(fill, Ordering::Release);

        if !s.running {
            // Amorce (depart, apres un sous-remplissage) : silence jusqu'a la cible ; un trop-plein est jete (rien n'est encore audible).
            if fill < target_frames {
                s.idle(frames, target, step);
                self.current_gain.store(0.0);
                return;
            }
            s.restart();
            s.skip(ring_frames.saturating_sub(target_frames), ch);
            ring_frames = s.ring.count() / ch;
            s.fill_avg = target_frames as f64;
            s.running = true;
            s.cont_target = 1.0;
        } else if !s.skip_pending && fill > target_frames + target_frames.max(self.resync_margin_frames) {
            // Ecart grossier : fondu de 5 ms, puis saut a la cible a la fin du fondu (voir plus bas).
            s.skip_pending = true;
            s.cont_target = 0.0;
            self.resyncs.fetch_add(1, Ordering::Release);
        }

        // Derive d'horloge : pas de lecture proportionnel a l'ecart de remplissage lisse (~0,5 s), borne.
        let alpha = 1.0 - (-(frames as f64) / (FILL_SMOOTHING_SECONDS * f64::from(self.format.sample_rate))).exp();
        s.fill_avg += (fill as f64 - s.fill_avg) * alpha;
        let error = (s.fill_avg - target_frames as f64) / target_frames as f64;
        let ratio = 1.0 + (error * CONTROLLER_GAIN).clamp(-self.max_correction, self.max_correction);
        self.ratio.store(ratio);

        // Frames d'entree necessaires : la position la plus lointaine du bloc, plus les voisins de l'interpolation cubique.
        let need = (s.phase + (frames - 1) as f64 * ratio) as usize + 4;
        if need > s.have {
            let pull = need - s.have;
            if ring_frames < pull {
                // Sous-remplissage : silence, sans erreur ; reprise en fondu une fois la cible atteinte.
                self.underruns.fetch_add(1, Ordering::Release);
                s.restart();
                s.idle(frames, target, step);
                self.current_gain.store(0.0);
                return;
            }
            s.ring.read(&mut s.work[s.have * ch..need * ch]);
            s.have = need;
        }

        let w = &mut s.work;
        let mut pos = s.phase;
        let (mut gain, mut cont, cont_target) = (s.gain, s.cont, s.cont_target);
        let cont_step = 1.0 / self.cont_ramp_frames as f32;
        let mut peak = 0f32;
        for out in mix.chunks_exact_mut(ch) {
            if gain != target {
                gain = approach(gain, target, step);
            }
            if cont != cont_target {
                cont = approach(cont, cont_target, cont_step);
            }
            let g = gain * cont;
            if g != 0.0 {
                let i = pos as usize;
                let t = (pos - i as f64) as f32;
                let neighbours = &w[i * ch..(i + 4) * ch];
                for (c, o) in out.iter_mut().enumerate() {
                    let x0 = neighbours[c];
                    let x1 = neighbours[ch + c];
                    let x2 = neighbours[2 * ch + c];
                    let x3 = neighbours[3 * ch + c];
                    // Catmull-Rom entre x1 et x2 : exact a t = 0, constant conserve.
                    let y = x1 + 0.5 * t * (x2 - x0 + t * (2.0 * x0 - 5.0 * x1 + 4.0 * x2 - x3 + t * (3.0 * (x1 - x2) + x3 - x0)));
                    let v = y * g;
                    *o += v;
                    let a = v.abs();
                    if a > peak {
                        peak = a;
                    }
                }
            }
            pos += ratio;
        }

        let advance = pos as usize;
        s.phase = pos - advance as f64;
        if s.have > advance && advance > 0 {
            w.copy_within(advance * ch..s.have * ch, 0);
        }
        s.have = s.have.saturating_sub(advance);
        s.gain = gain;
        s.cont = cont;
        self.current_gain.store(gain * cont);
        self.output_peak.accumulate_max(peak);

        if s.skip_pending && cont == 0.0 {
            // Fin du fondu : saut a la cible (la reserve d'interpolation est abandonnee), puis fondu de reprise.
            s.have = 0;
            s.phase = 0.0;
            let ring_frames = s.ring.count() / ch;
            s.skip(ring_frames.saturating_sub(target_frames), ch);
            s.fill_avg = target_frames as f64;
            s.skip_pending = false;
            s.cont_target = 1.0;
        }
    }

    /// Remplissage vise : la cible des reglages, relevee a un bloc de capture plus un bloc de rendu (et 2 ms) quand ils sont plus grands.
    fn compute_target(&self, render_frames: usize) -> usize {
        let needed = self.last_capture_frames.load(Ordering::Acquire) + render_frames + self.margin_frames;
        let target = self.config_target_frames.max(needed).min(self.max_target_frames);
        self.target_frames.store(target, Ordering::Release);
        target
    }
}

impl AudioCaptureCallback for LiveInputSource {
    fn capture(&self, interleaved: &[f32], frames: usize) {
        LiveInputSource::capture(self, interleaved, frames);
    }
}
