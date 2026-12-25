use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::player_state::PlayerCommand;
use super::{OverlayCue, PlayerState};
use crate::audio_format::AudioFormat;
use crate::buffers::{RingConsumer, RingMonitor, RingProducer, SpscRingBuffer, next_power_of_two};
use crate::decoding::{AudioDecoderFactory, PlayerItem};
use crate::error::{AudioError, RenderFault};
use crate::events::{AudioEvent, AudioEventKind};
use crate::fades::{FadeCurve, FadeShapes};
use crate::mixing::RtEventSink;
use crate::monotonic_clock::stopwatch;
use crate::sync::{AtomicF32, RtCell, RtExclusive, ThreadPriority, join_timeout, lock, spawn};
use crate::time_span::TimeSpan;

const DECODE_CHUNK_FRAMES: usize = 4096;
const COMMAND_QUEUE_SIZE: usize = 64;
/// Aucun segue avant la fin.
const NO_SEGUE: i64 = i64::MAX;

/// Rappel des evenements emis hors thread audio (erreurs de decodage), appele depuis le thread decodeur.
pub(crate) type NonRtEventHandler = Box<dyn Fn(AudioEvent) + Send + Sync>;

/// Point d'injection de panne des tests du contrat RT.
type RenderHook = Box<dyn Fn() -> Result<(), RenderFault> + Send + Sync>;

/// Un player (deck). Trois contextes d'execution cohabitent, sans verrou partage :
///  - thread de controle (UI, scheduler) : load / play / stop / fade_out, via un ring de commandes ;
///  - thread decodeur (un par player)   : lit le fichier, reechantillonne, remplit le ring audio ;
///  - thread audio (RT)                 : consomme le ring, applique gain et enveloppe, additionne dans le bus.
///
/// Le thread audio ne fait ni allocation, ni verrou, ni I/O. Voir la documentation du crate.
///
/// Se partage en `Arc<Player>` : toutes les methodes prennent `&self`. Le bus qui le cadence en garde un exemplaire tant que le moteur vit.
pub struct Player {
    shared: Arc<Shared>,
    /// Ecriture des commandes : contention possible uniquement entre threads de controle.
    commands: Mutex<RingProducer<PlayerCommand>>,
    ring_level: RingMonitor<f32>,
    decoder_thread: Mutex<Option<JoinHandle<()>>>,

    armed_next: RtCell<Player>,
    /// Voix posee sur cet element (ecrit par le controle, lu par le RT).
    overlay_cue: RtCell<OverlayCue>,
    /// Baisse sous un voice track voisin (idem).
    duck_cue: RtCell<OverlayCue>,
    /// Point d'injection de panne pour les tests du contrat RT (vide en production).
    test_hook: RtCell<RenderHook>,

    // --- Depart en attente : ecrit par le RT de ce bus, ou par celui d'un autre bus dont un player enchaine sur celui-ci ---
    play_pending: AtomicBool,
    play_issued_ticks: AtomicI64,
    pending_start_offset: AtomicI32, // demarrage sample-accurate depuis un segue ; -1 = aucun
    pending_fade_in_frames: AtomicI32,
    pending_fade_in_curve: AtomicI32,

    // --- Ecrits par le RT, lus partout ---
    position_frames: AtomicI64,
    paused: AtomicBool,
    duck_gain: AtomicF32,
    underruns: AtomicI64,
    peak_left: AtomicF32,
    peak_right: AtomicF32,
}

/// Ce que le thread decodeur partage avec le player. Il ne tient pas le `Player` lui-meme : celui-ci se libere donc meme si le decodeur est
/// bloque dans une lecture.
struct Shared {
    id: i32,
    format: AudioFormat,
    decoders: Arc<dyn AudioDecoderFactory>,
    non_rt_event: NonRtEventHandler,
    ready_threshold_frames: i64,

    // --- Etat partage (acces atomiques) ---
    state: AtomicI32,                // PlayerState
    decode_complete: AtomicBool,     // vrai quand le decodeur a tout ecrit
    load_generation: AtomicI32,      // incremente a chaque load : le decodeur abandonne une generation perimee
    load: Mutex<Option<PlayerItem>>, // element a ouvrir
    load_signal: Condvar,
    current_item: Mutex<Option<Arc<PlayerItem>>>,
    disposed: AtomicBool,

    // --- Parametres de l'element courant, ecrits par le decodeur avant Ready, lus par le RT apres ---
    segue_frame: AtomicI64,
    total_frames: AtomicI64,
    fade_out_frames: AtomicI32,
    item_gain: AtomicF32,

    /// Etat du thread audio. Occupe pendant tout `render_add` : c'est aussi l'indicateur « en cours de rendu » que le decodeur attend.
    rt: RtExclusive<PlayerRt>,
    /// Lecture du ring audio : au RT pendant la lecture, au decodeur le temps de vider l'ancien element.
    ring: RtExclusive<RingConsumer<f32>>,
}

/// Etat RT (proprietaire exclusif : thread audio).
struct PlayerRt {
    commands: RingConsumer<PlayerCommand>,
    scratch: Box<[f32]>,
    user_gain: f32,
    envelope: Envelope,
    segue_emitted: bool,
    /// Enveloppe de baisse (voix posee, complement ADR-0014 du 2026-10-01) : multiplie le gain, independante des fondus.
    duck: DuckEnvelope,
    overlay: CueTrack,
    duck_track: CueTrack,
    /// Position du dernier manque signale ; `None` = aucun depuis le depart.
    last_underrun_frame: Option<i64>,
}

/// Fondu en cours. Copie locale pendant le mixage.
#[derive(Clone, Copy)]
struct Envelope {
    gain: f32,
    start: f32,
    target: f32,
    total: i32,
    elapsed: i32,
    curve: FadeCurve,
}

/// Enveloppe de baisse en cours.
#[derive(Clone, Copy)]
struct DuckEnvelope {
    gain: f32,
    start: f32,
    target: f32,
    total: i32,
    elapsed: i32,
    /// Frames a attendre avant le debut de la rampe (declenchement au milieu d'un bloc).
    delay: i32,
    /// La rampe en cours eteint l'element : a 0, la lecture se termine (FadeCompleted).
    finish_on_silence: bool,
}

/// Avancement d'une cue armee.
#[derive(Clone, Copy, Default)]
struct CueTrack {
    /// Identite de la derniere cue vue ; 0 = aucune.
    seen: u64,
    stage: u8,
}

impl Envelope {
    const UNITY: Envelope = Envelope {
        gain: 1.0,
        start: 1.0,
        target: 1.0,
        total: 0,
        elapsed: 0,
        curve: FadeCurve::Linear,
    };

    fn start(&mut self, target: f32, frames: i32, curve: FadeCurve) {
        self.start = self.gain;
        self.target = target;
        self.total = frames;
        self.elapsed = 0;
        self.curve = curve;
    }

    #[inline]
    fn next(&mut self) -> f32 {
        if self.total == 0 {
            return self.gain;
        }
        if self.elapsed >= self.total {
            self.gain = self.target;
            return self.gain;
        }
        let t = self.elapsed as f32 / self.total as f32;
        // Poids du niveau de depart : 1 -> 0 selon la courbe. Vaut pour un fade-out (1 -> 0) comme pour un fade-in (0 -> 1).
        let shape = FadeShapes::fade_out(self.curve, t);
        self.gain = self.target + (self.start - self.target) * shape;
        self.elapsed += 1;
        self.gain
    }
}

impl DuckEnvelope {
    const UNITY: DuckEnvelope = DuckEnvelope {
        gain: 1.0,
        start: 1.0,
        target: 1.0,
        total: 0,
        elapsed: 0,
        delay: 0,
        finish_on_silence: false,
    };

    fn start(&mut self, target: f32, frames: i32, delay: i32, finish_on_silence: bool) {
        self.delay = delay.max(0);
        self.finish_on_silence = finish_on_silence;
        self.target = target;
        self.elapsed = 0;
        if frames <= 0 && self.delay == 0 {
            self.gain = target; // saut immediat (baisse deja en place au depart)
            self.start = target;
            self.total = 0;
            return;
        }
        self.start = self.gain;
        self.total = frames.max(1);
    }

    /// Une frame : attente du delai, puis rampe en S (smoothstep) de `start` a `target`.
    #[inline]
    fn next(&mut self) -> f32 {
        if self.delay > 0 {
            self.delay -= 1;
            return self.gain;
        }
        if self.total == 0 {
            return self.gain;
        }
        if self.elapsed >= self.total {
            self.gain = self.target;
            return self.gain;
        }
        let t = self.elapsed as f32 / self.total as f32;
        let s = t * t * (3.0 - 2.0 * t);
        self.gain = self.start + (self.target - self.start) * s;
        self.elapsed += 1;
        self.gain
    }
}

impl Player {
    pub(crate) fn new(
        id: i32,
        format: AudioFormat,
        decoders: Arc<dyn AudioDecoderFactory>,
        max_buffer_frames: usize,
        ring_seconds: usize,
        non_rt_event: NonRtEventHandler,
    ) -> Result<Player, AudioError> {
        let capacity = next_power_of_two(format.sample_rate as usize * format.channels * ring_seconds);
        let (ring_producer, ring_consumer) = SpscRingBuffer::new(capacity)?.split();
        let (command_producer, command_consumer) = SpscRingBuffer::new(COMMAND_QUEUE_SIZE)?.split();
        let ring_level = ring_producer.monitor();
        let shared = Arc::new(Shared {
            id,
            format,
            decoders,
            non_rt_event,
            // 1 s ou moitie du ring
            ready_threshold_frames: (format.sample_rate as usize).min(capacity / format.channels / 2) as i64,
            state: AtomicI32::new(PlayerState::Empty as i32),
            decode_complete: AtomicBool::new(false),
            load_generation: AtomicI32::new(0),
            load: Mutex::new(None),
            load_signal: Condvar::new(),
            current_item: Mutex::new(None),
            disposed: AtomicBool::new(false),
            segue_frame: AtomicI64::new(NO_SEGUE),
            total_frames: AtomicI64::new(-1),
            fade_out_frames: AtomicI32::new(0),
            item_gain: AtomicF32::new(1.0),
            rt: RtExclusive::new(PlayerRt {
                commands: command_consumer,
                scratch: vec![0.0; max_buffer_frames * format.channels].into_boxed_slice(),
                user_gain: 1.0,
                envelope: Envelope::UNITY,
                segue_emitted: false,
                duck: DuckEnvelope::UNITY,
                overlay: CueTrack::default(),
                duck_track: CueTrack::default(),
                last_underrun_frame: None,
            }),
            ring: RtExclusive::new(ring_consumer),
        });
        let decoder = shared.clone();
        let thread = spawn(format!("Player{id}-Decoder"), ThreadPriority::AboveNormal, move || {
            decoder.decoder_loop(ring_producer)
        })
        .map_err(|e| AudioError::io(format!("Démarrage du décodeur du player {id} impossible"), e))?;
        Ok(Player {
            shared,
            commands: Mutex::new(command_producer),
            ring_level,
            decoder_thread: Mutex::new(Some(thread)),
            armed_next: RtCell::new(None),
            overlay_cue: RtCell::new(None),
            duck_cue: RtCell::new(None),
            test_hook: RtCell::new(None),
            play_pending: AtomicBool::new(false),
            play_issued_ticks: AtomicI64::new(0),
            pending_start_offset: AtomicI32::new(-1),
            pending_fade_in_frames: AtomicI32::new(0),
            pending_fade_in_curve: AtomicI32::new(FadeCurve::Linear as i32),
            position_frames: AtomicI64::new(0),
            paused: AtomicBool::new(false),
            duck_gain: AtomicF32::new(1.0),
            underruns: AtomicI64::new(0),
            peak_left: AtomicF32::new(0.0),
            peak_right: AtomicF32::new(0.0),
        })
    }

    pub fn id(&self) -> i32 {
        self.shared.id
    }

    pub fn format(&self) -> AudioFormat {
        self.shared.format
    }

    pub fn state(&self) -> PlayerState {
        self.shared.state()
    }

    pub fn current_item(&self) -> Option<Arc<PlayerItem>> {
        lock(&self.shared.current_item).clone()
    }

    /// Frames lues depuis le depart de la lecture.
    pub fn position_frames(&self) -> i64 {
        self.position_frames.load(Ordering::Acquire)
    }

    pub fn position(&self) -> TimeSpan {
        self.shared.format.duration_from_frames(self.position_frames())
    }

    /// Longueur de l'element en frames ; -1 = inconnue.
    pub fn total_frames(&self) -> i64 {
        self.shared.total_frames.load(Ordering::Acquire)
    }

    pub fn remaining(&self) -> Option<TimeSpan> {
        let total = self.total_frames();
        (total >= 0).then(|| self.shared.format.duration_from_frames((total - self.position_frames()).max(0)))
    }

    pub fn buffered_frames(&self) -> usize {
        self.ring_level.count() / self.shared.format.channels
    }

    pub fn underruns(&self) -> i64 {
        self.underruns.load(Ordering::Acquire)
    }

    pub fn peak_left(&self) -> f32 {
        self.peak_left.load()
    }

    pub fn peak_right(&self) -> f32 {
        self.peak_right.load()
    }

    // ------------------------------------------------------------------
    // API de controle
    // ------------------------------------------------------------------

    /// Charge un element : ouverture, seek au cue-in et pre-remplissage sur le thread decodeur. Non bloquant.
    /// Refuse seulement sur un player libere.
    pub fn load(&self, item: PlayerItem) -> Result<(), AudioError> {
        let shared = &*self.shared;
        let mut pending = lock(&shared.load);
        if shared.disposed.load(Ordering::Acquire) {
            return Err(AudioError::Disposed("Player"));
        }
        *pending = Some(item);
        shared.load_generation.fetch_add(1, Ordering::SeqCst);
        // Invalide tout de suite l'etat Ready / Playing de l'element precedent : un play() qui suit ce load()
        // attendra le nouvel element au lieu de demarrer l'ancien tampon (course load-play).
        shared.set_state(PlayerState::Loading);
        shared.load_signal.notify_one();
        Ok(())
    }

    /// Demarre la lecture. Si le chargement n'est pas termine, demarre des que Ready.
    pub fn play(&self) -> Result<(), AudioError> {
        self.enqueue(PlayerCommand::Play {
            issued_ticks: stopwatch::timestamp(),
            fade_in_frames: 0,
            curve: FadeCurve::Linear,
        })
    }

    /// Demarre avec un fondu d'entree (reprise d'antenne, bascule serveur/client).
    pub fn play_with_fade_in(&self, fade_in: TimeSpan, curve: FadeCurve) -> Result<(), AudioError> {
        self.enqueue(PlayerCommand::Play {
            issued_ticks: stopwatch::timestamp(),
            fade_in_frames: self.frames(fade_in),
            curve,
        })
    }

    pub fn stop(&self) -> Result<(), AudioError> {
        self.enqueue(PlayerCommand::Stop)
    }

    pub fn fade_out(&self, duration: TimeSpan, curve: FadeCurve) -> Result<(), AudioError> {
        self.enqueue(PlayerCommand::FadeOut {
            frames: self.frames(duration),
            curve,
        })
    }

    pub fn set_gain(&self, linear: f32) -> Result<(), AudioError> {
        self.enqueue(PlayerCommand::SetGain(linear))
    }

    /// Amene l'enveloppe de baisse au gain lineaire `target_linear` en `duration` (rampe en S), depuis sa valeur courante. Independante du
    /// fader ([`set_gain`](Self::set_gain)) et des fondus : elle sert a baisser un element sous une voix (ecoute pendant la prise, retour a
    /// l'unite quand une voix posee s'arrete avant l'heure). Remise a l'unite a chaque depart.
    pub fn ramp_gain(&self, target_linear: f32, duration: TimeSpan) -> Result<(), AudioError> {
        self.enqueue(PlayerCommand::RampGain {
            target: if target_linear.is_finite() {
                target_linear.clamp(0.0, 4.0)
            } else {
                1.0
            },
            frames: self.shared.format.frames_from_duration(duration).max(0) as i32,
        })
    }

    /// Arme la voix posee sur cet element ([`OverlayCue`]) : baisse avant la voix, depart de la voix a l'echantillon pres, remontee
    /// apres. `None` = desarme (une voix pas encore partie ne partira plus, une baisse en cours reste ou elle est : voir
    /// [`ramp_gain`](Self::ramp_gain)). A poser avant le depart ; les positions de la cue comptent depuis le depart de la lecture. La voix
    /// doit etre chargee ([`load`](Self::load)) avant : la baisse n'est engagee que lorsqu'elle est prete, une voix illisible ou pas prete a
    /// son depart ne fait rien baisser.
    pub fn arm_overlay(&self, cue: Option<Arc<OverlayCue>>) {
        self.overlay_cue.store(cue);
    }

    pub fn armed_overlay(&self) -> Option<Arc<OverlayCue>> {
        self.overlay_cue.get()
    }

    /// Arme une baisse sans voix propre (element joue sous un voice track pose avant / apres lui). Meme mecanique que
    /// [`arm_overlay`](Self::arm_overlay).
    pub fn arm_duck(&self, cue: Option<Arc<OverlayCue>>) {
        self.duck_cue.store(cue);
    }

    pub fn armed_duck(&self) -> Option<Arc<OverlayCue>> {
        self.duck_cue.get()
    }

    /// Valeur courante de l'enveloppe de baisse (1 = aucune baisse), a la fin du dernier bloc rendu.
    pub fn duck_gain(&self) -> f32 {
        self.duck_gain.load()
    }

    /// Gele la lecture a la position courante (rien n'est consomme, le mix recoit du silence) ; l'etat reste Playing.
    pub fn pause(&self) -> Result<(), AudioError> {
        self.enqueue(PlayerCommand::Pause)
    }

    /// Reprend apres une pause, a l'echantillon ou la lecture s'etait arretee.
    pub fn resume(&self) -> Result<(), AudioError> {
        self.enqueue(PlayerCommand::Resume)
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    /// Arme le player suivant : au point de segue de cet element, `next` demarre
    /// (a l'echantillon pres) et cet element entame son fade-out.
    pub fn arm_next(&self, next: Option<Arc<Player>>) {
        self.armed_next.store(next);
    }

    pub fn armed_next(&self) -> Option<Arc<Player>> {
        self.armed_next.get()
    }

    /// Deplace le point de segue de l'element en cours (editeur de mix pendant la diffusion) ; sans effet si le segue est deja passe.
    pub fn set_segue(&self, segue: Option<TimeSpan>) {
        let Some(item) = self.current_item() else { return };
        let format = self.shared.format;
        let cue_in = format.frames_from_duration(item.cue_in);
        let frame = segue.map_or(NO_SEGUE, |s| (format.frames_from_duration(s) - cue_in).max(0));
        self.shared.segue_frame.store(frame, Ordering::Release);
    }

    /// Duree du fondu de sortie declenche au segue (modifiable tant que le segue n'est pas passe).
    pub fn set_fade_out(&self, duration: TimeSpan) {
        self.shared.fade_out_frames.store(self.frames(duration), Ordering::Release);
    }

    /// Fondu d'entree applique au prochain demarrage (play ou depart arme par un segue). A poser avant le depart.
    pub fn set_start_fade_in(&self, fade_in: TimeSpan, curve: FadeCurve) {
        self.pending_fade_in_curve.store(curve as i32, Ordering::Release);
        self.pending_fade_in_frames.store(self.frames(fade_in), Ordering::Release);
    }

    /// Point de segue courant, depuis le debut du fichier (`None` = pas de segue avant la fin).
    pub fn segue_at(&self) -> Option<TimeSpan> {
        let frame = self.shared.segue_frame.load(Ordering::Acquire);
        let item = self.current_item()?;
        (frame != NO_SEGUE).then(|| self.shared.format.duration_from_frames(frame) + item.cue_in)
    }

    /// Attend l'etat Ready (faux : Error, ou delai passe). Usage : tests et outils, jamais depuis l'UI.
    pub fn wait_ready(&self, timeout: TimeSpan) -> bool {
        let limit = Instant::now() + timeout.to_duration();
        while Instant::now() < limit {
            match self.state() {
                PlayerState::Ready | PlayerState::Playing => return true,
                PlayerState::Error => return false,
                _ => std::thread::sleep(Duration::from_millis(2)),
            }
        }
        false
    }

    fn frames(&self, duration: TimeSpan) -> i32 {
        self.shared.format.frames_from_duration(duration) as i32
    }

    fn enqueue(&self, command: PlayerCommand) -> Result<(), AudioError> {
        if lock(&self.commands).try_push(command) {
            Ok(())
        } else {
            Err(AudioError::InvalidOperation(
                "File de commandes du player saturee : le thread audio ne tourne pas ?".to_owned(),
            ))
        }
    }

    /// Arrete le thread decodeur et lache les players armes. Appele par le moteur qui s'arrete ; sans effet la seconde fois.
    pub fn dispose(&self) {
        let shared = &*self.shared;
        {
            let _load = lock(&shared.load);
            if shared.disposed.swap(true, Ordering::SeqCst) {
                return;
            }
            shared.set_state(PlayerState::Empty);
            shared.load_signal.notify_all();
        }
        if let Some(thread) = lock(&self.decoder_thread).take() {
            // Encore occupe apres 2 s (lecture reseau bloquee) : il est abandonne, il s'arretera a la fin de cette lecture.
            let _ = join_timeout(thread, Duration::from_secs(2));
        }
        // Deux players qui s'enchainent l'un l'autre se tiennent mutuellement en vie : on coupe ici.
        self.arm_next(None);
        self.arm_overlay(None);
        self.arm_duck(None);
    }

    // ------------------------------------------------------------------
    // Thread audio
    // ------------------------------------------------------------------

    pub(crate) fn has_pending_start(&self) -> bool {
        self.pending_start_offset.load(Ordering::Acquire) >= 0
    }

    /// Point d'injection de panne pour les tests du contrat RT. Jamais en production.
    #[doc(hidden)]
    pub fn set_test_hook_before_render(&self, hook: Option<Box<dyn Fn() -> Result<(), RenderFault> + Send + Sync>>) {
        self.test_hook.store(hook.map(Arc::new));
    }

    /// Appele par le bus quand le rendu de ce player a echoue sur le thread audio.
    pub(crate) fn fault_from_rt(&self) {
        // Un load() vient de reprendre le player : la panne concerne l'ancien element.
        let failed = self.shared.state.try_update(Ordering::SeqCst, Ordering::SeqCst, |state| {
            (state != PlayerState::Loading as i32).then_some(PlayerState::Error as i32)
        });
        if failed.is_err() {
            return;
        }
        self.play_pending.store(false, Ordering::Release);
        self.pending_start_offset.store(-1, Ordering::Release);
    }

    /// Demarrage declenche depuis un thread audio (segue, voix posee). `offset_frames` = position dans le bloc courant.
    fn start_from_rt(&self, offset_frames: usize, now_ticks: i64) {
        self.play_issued_ticks.store(now_ticks, Ordering::Relaxed);
        self.pending_start_offset.store(offset_frames as i32, Ordering::Release);
        // En dernier : le player arme peut appartenir a un autre bus, rendu en ce moment meme par un autre thread audio.
        self.play_pending.store(true, Ordering::Release);
    }

    /// Additionne l'audio de ce player dans `mix`. Contrat RT strict. Une erreur (ou une panique) ne concerne que ce player : le bus l'isole.
    pub(crate) fn render_add(
        &self,
        mix: &mut [f32],
        frames: usize,
        now_ticks: i64,
        events: &mut RtEventSink<'_>,
    ) -> Result<(), RenderFault> {
        let shared = &*self.shared;
        let mut guard = shared.rt.try_enter().ok_or(RenderFault::Busy)?;
        let rt: &mut PlayerRt = &mut guard;

        if let Some(hook) = self.test_hook.read().get() {
            hook()?;
        }
        self.drain_commands(rt, events);
        let mut state = self.state();

        if state == PlayerState::Ready && self.play_pending.load(Ordering::Acquire) {
            if !self.begin_playback(rt, now_ticks, events) {
                return Ok(()); // un load() vient d'arriver : le nouvel element partira quand il sera pret
            }
            state = PlayerState::Playing;
        }
        if state != PlayerState::Playing {
            return Ok(());
        }
        // En pause : rien n'est lu ni compte, le mix recoit du silence ; un stop / fade_out restent honores par drain_commands.
        if self.is_paused() {
            self.peak_left.store(0.0);
            self.peak_right.store(0.0);
            return Ok(());
        }

        let mut start_offset = 0;
        let pending_offset = self.pending_start_offset.load(Ordering::Acquire);
        if pending_offset >= 0 {
            start_offset = (pending_offset as usize).min(frames);
            self.pending_start_offset.store(-1, Ordering::Release);
        }
        let frames_to_render = frames - start_offset;
        if frames_to_render == 0 {
            return Ok(());
        }

        let channels = shared.format.channels;
        let dest = mix
            .get_mut(start_offset * channels..frames * channels)
            .ok_or(RenderFault::BlockTooLarge)?;
        let read = {
            let scratch = rt
                .scratch
                .get_mut(..frames_to_render * channels)
                .ok_or(RenderFault::BlockTooLarge)?;
            // Toujours libre ici : le decodeur ne le prend qu'apres avoir quitte l'etat Playing et vu ce rendu termine.
            shared.ring.try_enter().ok_or(RenderFault::Busy)?.read(scratch) / channels
        };
        let position = self.position_frames.load(Ordering::Relaxed);

        // Segue : le suivant demarre a l'echantillon exact, ce player entame son fade.
        let segue_frame = shared.segue_frame.load(Ordering::Acquire);
        if !rt.segue_emitted && position + read as i64 >= segue_frame {
            rt.segue_emitted = true;
            let segue_offset = segue_frame.wrapping_sub(position).clamp(0, read as i64) as usize;
            let next = self.armed_next.read();
            if let Some(next) = next.get().filter(|n| !std::ptr::eq(*n, self)) {
                next.start_from_rt(start_offset + segue_offset, now_ticks);
            }
            // Une baisse armee qui s'eteint d'elle-meme (element tenu sous un voice track) remplace le fondu de segue.
            let held_under_voice = self.duck_cue.read().get().is_some_and(OverlayCue::release_to_silence);
            let fade_out_frames = shared.fade_out_frames.load(Ordering::Acquire);
            if fade_out_frames > 0 && rt.envelope.total == 0 && !held_under_voice {
                rt.envelope.start(0.0, fade_out_frames, FadeCurve::Logarithmic);
            }
            let next_id = next.get().map_or(-1, Player::id);
            events.post(AudioEvent::new(
                AudioEventKind::SegueReached,
                self.id(),
                segue_frame,
                now_ticks,
                i64::from(next_id),
            ));
        }

        // Voix posee et baisse sous un voice track voisin : rampes et depart de la voix a l'echantillon pres dans ce bloc.
        rt.overlay = self.process_cue(
            self.overlay_cue.read().get(),
            rt.overlay,
            &mut rt.duck,
            position,
            read,
            start_offset,
            now_ticks,
        );
        rt.duck_track = self.process_cue(
            self.duck_cue.read().get(),
            rt.duck_track,
            &mut rt.duck,
            position,
            read,
            start_offset,
            now_ticks,
        );

        self.mix_with_gain(rt, dest, read, channels);
        let position = position + read as i64;
        self.position_frames.store(position, Ordering::Release);

        if read < frames_to_render {
            if shared.decode_complete.load(Ordering::SeqCst) {
                self.finish_playback(now_ticks, AudioEventKind::PlayerEnded, events);
            } else {
                self.underruns.fetch_add(1, Ordering::Release);
                // 1 evenement par seconde de lecture au plus. La version C# n'en envoie jamais (soustraction qui deborde).
                let due = rt
                    .last_underrun_frame
                    .is_none_or(|last| position - last > i64::from(shared.format.sample_rate));
                if due {
                    rt.last_underrun_frame = Some(position);
                    let missing = (frames_to_render - read) as i64;
                    events.post(AudioEvent::new(AudioEventKind::Underrun, self.id(), position, now_ticks, missing));
                }
            }
        } else if rt.envelope.total > 0 && rt.envelope.elapsed >= rt.envelope.total && rt.envelope.target <= 0.0 {
            self.finish_playback(now_ticks, AudioEventKind::FadeCompleted, events);
        } else if rt.duck.finish_on_silence && rt.duck.delay == 0 && rt.duck.elapsed >= rt.duck.total && rt.duck.target <= 0.0 {
            // Fin d'un element eteint sous un voice track (baisse relachee vers le silence) : comme la fin d'un fondu.
            self.finish_playback(now_ticks, AudioEventKind::FadeCompleted, events);
        }
        Ok(())
    }

    fn drain_commands(&self, rt: &mut PlayerRt, events: &mut RtEventSink<'_>) {
        while let Some(command) = rt.commands.try_pop() {
            match command {
                PlayerCommand::Play {
                    issued_ticks,
                    fade_in_frames,
                    curve,
                } => {
                    self.play_issued_ticks.store(issued_ticks, Ordering::Relaxed);
                    self.pending_start_offset.store(-1, Ordering::Release);
                    self.pending_fade_in_frames.store(fade_in_frames, Ordering::Release);
                    self.pending_fade_in_curve.store(curve as i32, Ordering::Release);
                    self.play_pending.store(true, Ordering::Release);
                }
                PlayerCommand::Stop => {
                    self.play_pending.store(false, Ordering::Release);
                    if self.state() == PlayerState::Playing {
                        self.finish_playback(stopwatch::timestamp(), AudioEventKind::PlayerStopped, events);
                    }
                }
                PlayerCommand::FadeOut { frames, curve } => {
                    if self.state() == PlayerState::Playing {
                        rt.envelope.start(0.0, frames.max(1), curve);
                    }
                }
                PlayerCommand::SetGain(linear) => rt.user_gain = linear,
                PlayerCommand::Pause => {
                    if self.state() == PlayerState::Playing {
                        self.paused.store(true, Ordering::Release);
                    }
                }
                PlayerCommand::Resume => self.paused.store(false, Ordering::Release),
                PlayerCommand::RampGain { target, frames } => {
                    rt.duck.start(target, frames, 0, false);
                    self.duck_gain.store(rt.duck.gain);
                }
            }
        }
    }

    /// Avance une cue (voix posee ou baisse seule) sur le bloc courant : debut de la baisse, depart de la voix, remontee (ou extinction).
    /// Plusieurs etapes peuvent tomber dans le meme bloc ; chacune est placee a sa frame (delai avant rampe, decalage de depart du player).
    /// Une nouvelle cue (autre reference) repart de la premiere etape. Contrat RT : lectures de champs, aucune allocation.
    ///
    /// Voix posee : la baisse ne s'engage que sur une voix prete (premiers echantillons decodes : etat Ready ou Playing), jamais sur
    /// la seule foi du chargement. Encore en chargement au debut de la descente : la baisse attend (rampe raccourcie si la voix arrive
    /// avant son depart). Illisible, ou toujours pas prete a son depart : la voix ne passera pas, l'element reste a son niveau (une baisse
    /// deja engagee se defait) ; l'automation l'apprend par DecodeError ou a la fin de l'element. Ainsi l'antenne ne baisse jamais pour
    /// une voix qui ne partira pas, quel que soit le retard de l'evenement d'erreur du thread decodeur.
    #[allow(clippy::too_many_arguments)]
    fn process_cue(
        &self,
        cue: Option<&OverlayCue>,
        track: CueTrack,
        duck: &mut DuckEnvelope,
        position: i64,
        read: usize,
        start_offset: usize,
        now_ticks: i64,
    ) -> CueTrack {
        let id = cue.map_or(0, OverlayCue::id);
        let mut track = if id == track.seen { track } else { CueTrack { seen: id, stage: 0 } };
        let Some(cue) = cue else { return track };
        if track.stage >= 3 || read == 0 {
            return track;
        }
        let read = read as i64;
        let end = position + read;
        let voice = cue.voice().filter(|v| !std::ptr::eq(Arc::as_ptr(v), self));
        if track.stage < 2
            && end > cue.duck_start_frame()
            && let Some(pending) = voice
        {
            let voice_state = pending.state();
            if !matches!(voice_state, PlayerState::Ready | PlayerState::Playing) {
                if voice_state == PlayerState::Loading && end <= cue.voice_start_frame() {
                    return track; // la baisse attend la voix
                }
                if track.stage == 1 {
                    duck.start(1.0, cue.up_frames(), 0, false);
                }
                track.stage = 3; // la voix ne partira pas : ni baisse, ni depart decale
                return track;
            }
        }
        if track.stage == 0 && end > cue.duck_start_frame() {
            let from = position.max(cue.duck_start_frame());
            let delay = (from - position) as i32;
            // Armee en retard (position deja dans la descente) : la rampe est raccourcie pour finir au depart de la voix.
            let ramp = cue.voice_start_frame().wrapping_sub(from).clamp(0, i64::from(cue.down_frames())) as i32;
            if cue.duck_gain() < 1.0 || duck.gain < 1.0 {
                duck.start(cue.duck_gain(), ramp, delay, false);
            }
            track.stage = 1;
        }
        if track.stage == 1 && end > cue.voice_start_frame() {
            if let Some(voice) = voice {
                let offset = cue.voice_start_frame().wrapping_sub(position).clamp(0, read) as usize;
                voice.start_from_rt(start_offset + offset, now_ticks);
            }
            track.stage = 2;
        }
        if track.stage == 2 && end > cue.duck_end_frame() {
            let delay = cue.duck_end_frame().wrapping_sub(position).clamp(0, read) as i32;
            let target = if cue.release_to_silence() { 0.0 } else { 1.0 };
            duck.start(target, cue.up_frames(), delay, cue.release_to_silence());
            track.stage = 3;
        }
        track
    }

    /// Ready -> Playing. Faux si un `load()` a repris le player entre-temps : la demande de lecture (et son fondu d'entree) reste alors
    /// posee pour le nouvel element. La version C# ecrase l'etat Loading dans ce cas.
    fn begin_playback(&self, rt: &mut PlayerRt, now_ticks: i64, events: &mut RtEventSink<'_>) -> bool {
        self.play_pending.store(false, Ordering::Release);
        self.position_frames.store(0, Ordering::Release);
        self.paused.store(false, Ordering::Release);
        rt.envelope = Envelope::UNITY;
        // Baisse remise a l'unite : elle ne survit pas a l'element (les cues armees avant le depart repartent de leur premiere etape).
        rt.duck = DuckEnvelope::UNITY;
        self.duck_gain.store(1.0);
        rt.overlay = CueTrack {
            seen: self.overlay_cue.read().get().map_or(0, OverlayCue::id),
            stage: 0,
        };
        rt.duck_track = CueTrack {
            seen: self.duck_cue.read().get().map_or(0, OverlayCue::id),
            stage: 0,
        };
        rt.segue_emitted = false;
        rt.last_underrun_frame = None;
        let fade_in_frames = self.pending_fade_in_frames.load(Ordering::Acquire);
        if fade_in_frames > 0 {
            rt.envelope.gain = 0.0;
            let curve = FadeCurve::from_i32(self.pending_fade_in_curve.load(Ordering::Acquire));
            rt.envelope.start(1.0, fade_in_frames, curve);
        }
        if !self.shared.change_state(PlayerState::Ready, PlayerState::Playing) {
            self.play_pending.store(true, Ordering::Release);
            return false;
        }
        if fade_in_frames > 0 {
            self.pending_fade_in_frames.store(0, Ordering::Release);
        }
        let latency = now_ticks - self.play_issued_ticks.load(Ordering::Relaxed);
        events.post(AudioEvent::new(AudioEventKind::PlayerStarted, self.id(), 0, now_ticks, latency));
        true
    }

    /// Playing -> Ended. Sans effet si un `load()` a repris le player entre-temps : l'ancien element est deja remplace, et ecraser l'etat
    /// Loading ferait abandonner le nouveau par le decodeur (le player resterait bloque ; c'est le cas de la version C#).
    fn finish_playback(&self, now_ticks: i64, kind: AudioEventKind, events: &mut RtEventSink<'_>) {
        if !self.shared.change_state(PlayerState::Playing, PlayerState::Ended) {
            return;
        }
        self.pending_start_offset.store(-1, Ordering::Release);
        events.post(AudioEvent::new(
            kind,
            self.id(),
            self.position_frames.load(Ordering::Relaxed),
            now_ticks,
            0,
        ));
    }

    fn mix_with_gain(&self, rt: &mut PlayerRt, dest: &mut [f32], frames: usize, channels: usize) {
        let base_gain = self.shared.item_gain.load() * rt.user_gain;
        let (mut envelope, mut duck) = (rt.envelope, rt.duck);
        let (mut peak_left, mut peak_right) = (0f32, 0f32);
        let source = &rt.scratch[..frames * channels];
        for (src, out) in source.chunks_exact(channels).zip(dest.chunks_exact_mut(channels)) {
            let g = base_gain * envelope.next() * duck.next();
            for (c, (s, d)) in src.iter().zip(out).enumerate() {
                let v = s * g;
                *d += v;
                let a = if v < 0.0 { -v } else { v };
                if c == 0 {
                    if a > peak_left {
                        peak_left = a;
                    }
                } else if a > peak_right {
                    peak_right = a;
                }
            }
        }
        rt.envelope = envelope;
        rt.duck = duck;
        self.duck_gain.store(duck.gain);
        self.peak_left.store(peak_left);
        self.peak_right.store(peak_right);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.dispose();
    }
}

// ----------------------------------------------------------------------
// Thread decodeur
// ----------------------------------------------------------------------

impl Shared {
    fn state(&self) -> PlayerState {
        PlayerState::from_i32(self.state.load(Ordering::SeqCst))
    }

    fn set_state(&self, state: PlayerState) {
        self.state.store(state as i32, Ordering::SeqCst);
    }

    /// Passe de `from` a `to` ; faux, sans rien changer, si l'etat n'est plus `from`.
    fn change_state(&self, from: PlayerState, to: PlayerState) -> bool {
        self.state
            .compare_exchange(from as i32, to as i32, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    fn is_disposed(&self) -> bool {
        self.disposed.load(Ordering::Acquire)
    }

    fn generation(&self) -> i32 {
        self.load_generation.load(Ordering::SeqCst)
    }

    fn decoder_loop(&self, mut ring: RingProducer<f32>) {
        let mut scratch = vec![0f32; DECODE_CHUNK_FRAMES * self.format.channels];
        loop {
            let (item, generation) = {
                let guard = lock(&self.load);
                let mut pending = self
                    .load_signal
                    .wait_while(guard, |pending| pending.is_none() && !self.is_disposed())
                    .unwrap_or_else(PoisonError::into_inner);
                if self.is_disposed() {
                    return;
                }
                let Some(item) = pending.take() else { continue };
                (Arc::new(item), self.generation())
            };
            // Une panique du decodeur compte comme une erreur de decodage.
            let outcome = catch_unwind(AssertUnwindSafe(|| self.decode_item(&item, generation, &mut ring, &mut scratch)));
            if matches!(outcome, Ok(Ok(()))) {
                continue;
            }
            // Toute erreur de decodage rend le player Error : l'automation saute l'element. Element deja remplace (nouveau load) : son
            // erreur ne concerne plus personne, l'etat du nouvel element n'est pas touche.
            if self.generation() != generation {
                continue;
            }
            // L'evenement part AVANT l'etat : qui voit Error (thread audio, simulation qui attend les decodeurs) sait que l'erreur est deja
            // publiee, quel que soit l'ordonnancement de ce thread (CI Linux du 2026-10-30 : etat vu, evenement encore en route).
            (self.non_rt_event)(AudioEvent::new(
                AudioEventKind::DecodeError,
                self.id,
                0,
                stopwatch::timestamp(),
                item.tag,
            ));
            let _load = lock(&self.load);
            if self.generation() == generation && !self.is_disposed() {
                self.set_state(PlayerState::Error);
            }
        }
    }

    fn decode_item(
        &self,
        item: &Arc<PlayerItem>,
        generation: i32,
        ring: &mut RingProducer<f32>,
        scratch: &mut [f32],
    ) -> Result<(), AudioError> {
        let format = self.format;
        // 1. Sortir le RT du player, puis prendre possession du ring.
        self.set_state(PlayerState::Loading);
        self.decode_complete.store(false, Ordering::SeqCst);
        self.rt.wait_idle();
        self.ring.enter().clear();
        *lock(&self.current_item) = Some(item.clone());

        // 2. Ouverture, parametres de l'element.
        let mut decoder = self.decoders.open(&item.path, format)?;
        decoder.seek(item.cue_in)?;

        let cue_in_frames = format.frames_from_duration(item.cue_in);
        let end = item.cue_out.or_else(|| decoder.total_duration());
        let mut total = end.map(|end| (format.frames_from_duration(end) - cue_in_frames).max(0));

        // Boucle : l'element n'a plus de fin ni de segue automatique ; c'est l'operateur (ou une heure fixe) qui enchaine.
        let looped = item.loop_bounds();
        let loop_in_frames = looped.map_or(0, |(loop_in, _)| format.frames_from_duration(loop_in));
        let loop_out_frames = looped.map_or(i64::MAX, |(_, loop_out)| format.frames_from_duration(loop_out));
        if looped.is_some() {
            total = None;
        }

        let segue = match item.segue {
            Some(segue) if looped.is_none() => (format.frames_from_duration(segue) - cue_in_frames).max(0),
            _ => NO_SEGUE,
        };
        self.total_frames.store(total.unwrap_or(-1), Ordering::Release);
        self.segue_frame.store(segue, Ordering::Release);
        self.fade_out_frames
            .store(format.frames_from_duration(item.fade_out_duration) as i32, Ordering::Release);
        self.item_gain.store(FadeShapes::db_to_linear(item.gain_db));

        // 3. Remplissage du ring jusqu'a la fin de l'element (ou sans fin en boucle).
        let mut written: i64 = 0;
        let mut ready_signaled = false;
        let limit = match total {
            Some(total) if item.cue_out.is_some() => total,
            _ => i64::MAX,
        };
        let channels = format.channels;
        let mut file_position = cue_in_frames; // position de decodage dans le fichier (frames), pour la boucle

        while !self.is_disposed() {
            if self.generation() != generation {
                return Ok(()); // nouveau load : on abandonne
            }
            if matches!(self.state(), PlayerState::Ended | PlayerState::Error | PlayerState::Empty) {
                return Ok(());
            }

            let mut want = (limit - written).min(DECODE_CHUNK_FRAMES as i64);
            if looped.is_some() {
                want = want.min((loop_out_frames - file_position).max(1));
            }
            if want <= 0 {
                break;
            }
            let want = want as usize;

            if ring.free_space() < want * channels {
                if !ready_signaled {
                    self.signal_ready();
                    ready_signaled = true;
                }
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }

            let got = decoder.read(&mut scratch[..want * channels], want)?;
            if got == 0 {
                let Some((loop_in, _)) = looped else { break };
                decoder.seek(loop_in)?;
                file_position = loop_in_frames;
                continue;
            }
            file_position += got as i64;
            if let Some((loop_in, _)) = looped
                && file_position >= loop_out_frames
            {
                decoder.seek(loop_in)?;
                file_position = loop_in_frames;
            }
            if !ring.try_write(&scratch[..got * channels]) {
                return Err(AudioError::InvalidOperation(
                    "Ecriture ring impossible malgre l'espace libre (bug).".to_owned(),
                ));
            }
            written += got as i64;

            if !ready_signaled && written >= self.ready_threshold_frames {
                self.signal_ready();
                ready_signaled = true;
            }
        }

        if self.generation() != generation {
            return Ok(());
        }
        if total.is_none_or(|total| written < total) {
            self.total_frames.store(written, Ordering::Release);
        }
        self.decode_complete.store(true, Ordering::SeqCst);
        if !ready_signaled {
            self.signal_ready();
        }
        Ok(())
    }

    fn signal_ready(&self) {
        self.change_state(PlayerState::Loading, PlayerState::Ready);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoding::AudioDecoder;
    use crate::mixing::RenderStats;

    struct NoDecoder;
    impl AudioDecoderFactory for NoDecoder {
        fn supports(&self, _path: &str) -> bool {
            false
        }
        fn open(&self, path: &str, _target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
            Err(AudioError::InvalidData(path.to_owned()))
        }
    }

    /// Force l'ordre fautif : le thread audio a lu l'etat `seen`, un `load()` passe en Loading, puis le thread audio change d'etat.
    fn load_slips_in(seen: PlayerState, then: impl Fn(&Player, &mut PlayerRt, &mut RtEventSink<'_>)) -> (Player, usize) {
        let player = Player::new(1, AudioFormat::STUDIO48, Arc::new(NoDecoder), 512, 1, Box::new(|_| {})).unwrap();
        let (mut events, mut posted) = SpscRingBuffer::new(16).unwrap().split();
        let stats = RenderStats::default();
        player.play_pending.store(true, Ordering::Release);
        player.pending_fade_in_frames.store(480, Ordering::Release);
        player.shared.set_state(seen);
        player.shared.set_state(PlayerState::Loading);
        {
            let shared = player.shared.clone();
            let mut rt = shared.rt.try_enter().unwrap();
            then(&player, &mut rt, &mut RtEventSink::new(&mut events, &stats));
        }
        let count = std::iter::from_fn(|| posted.try_pop()).count();
        (player, count)
    }

    fn assert_new_item_kept((player, events): (Player, usize)) {
        assert_eq!(player.state(), PlayerState::Loading, "le nouvel element reste a charger");
        assert!(player.play_pending.load(Ordering::Acquire), "et partira des qu'il sera pret");
        assert_eq!(
            player.pending_fade_in_frames.load(Ordering::Acquire),
            480,
            "avec son fondu d'entree"
        );
        assert_eq!(events, 0, "rien n'est annonce pour l'element remplace");
    }

    #[test]
    fn a_load_during_the_end_of_an_item_keeps_the_new_item() {
        assert_new_item_kept(load_slips_in(PlayerState::Playing, |p, _, events| {
            p.finish_playback(0, AudioEventKind::PlayerEnded, events)
        }));
    }

    #[test]
    fn a_load_during_the_start_of_an_item_keeps_the_new_item() {
        assert_new_item_kept(load_slips_in(PlayerState::Ready, |p, rt, events| {
            assert!(!p.begin_playback(rt, 0, events));
        }));
    }

    #[test]
    fn a_load_during_a_render_fault_keeps_the_new_item() {
        assert_new_item_kept(load_slips_in(PlayerState::Playing, |p, _, _| p.fault_from_rt()));
    }
}
