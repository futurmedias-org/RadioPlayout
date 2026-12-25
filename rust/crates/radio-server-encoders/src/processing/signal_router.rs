use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::buffers::{RingConsumer, RingProducer};
use radio_audio::{AudioFormat, MonotonicClock, SpscRingBuffer, stopwatch};
use radio_contracts::EncoderSignalSource;
use tokio::sync::watch;

use super::frame_history::FrameHistory;
use super::processor_link::ProcessorLink;
use crate::pcm_source::{BoxFuture, PcmSource};
use crate::support::{AtomicF64, Worker, lock};

/// Reglages du routeur de signal (valeurs par defaut = production).
#[derive(Debug, Clone, PartialEq)]
pub struct SignalRouterOptions {
    /// Granularite des decisions (trames) : 480 = 10 ms a 48 kHz.
    pub block_frames: usize,
    /// Historique du brut et du traite (trames, arrondi a la puissance de deux) : couvre le retard de sortie et la mesure de latence.
    pub history_frames: usize,
    pub output_ring_seconds: f64,
    pub poll_ms: u64,
    /// Fondu d'un bypass demande ou d'un retour au traite (200 a 500 ms).
    pub bypass_fade_ms: i32,
    /// Fondu court du secours automatique, quand la sortie de Stereo Tool va manquer.
    pub failsafe_fade_ms: i32,
    /// Avance minimale de la sortie traitee sur le besoin : en dessous, bascule immediate sur le brut (fondu court).
    pub guard_ms: i32,
    /// Apres un secours automatique, duree de bonne sante exigee avant de revenir au traite.
    pub recover_hold_ms: i32,
    /// Sans aucune trame du bus pendant ce delai, le routeur fabrique du silence au rythme reel (la chaine reste vivante et alignee).
    pub silence_after_ms: i32,
    /// Rampe d'un changement de niveau des sorties « traité » ([`SignalRouter::set_processed_gain_db`]) : duree d'un ecart de gain lineaire de 1.
    pub trim_ramp_ms: i32,
    /// Crete (lineaire, −60 dBFS) a partir de laquelle un bloc du bus est du son : en dessous, il ne suffit pas a ouvrir les sorties.
    pub first_sound_level: f32,
    /// Attente maximale du premier son au-dela du retard commun : les sorties partent alors quand meme, en silence. Au-dela du delai du verrou
    /// d'antenne (10 s) ; une station vraiment muette prend son montage un peu plus tard, sans rien faire entendre de moins.
    pub first_sound_grace_ms: i32,
}

impl Default for SignalRouterOptions {
    fn default() -> Self {
        SignalRouterOptions {
            block_frames: 480,
            history_frames: 1 << 18,
            output_ring_seconds: 4.0,
            poll_ms: 2,
            bypass_fade_ms: 300,
            failsafe_fade_ms: 40,
            guard_ms: 80,
            recover_hold_ms: 1000,
            silence_after_ms: 200,
            trim_ramp_ms: 100,
            first_sound_level: 0.001,
            first_sound_grace_ms: 12_000,
        }
    }
}

/// Etat publie du routeur (lecture sans attente, valeurs approximatives mais coherentes pour l'affichage).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SignalRouterSnapshot {
    pub gain: f64,
    pub processed_available: bool,
    pub lookahead_ms: Option<f64>,
    pub min_lookahead_ms: Option<f64>,
    pub input_frames: i64,
    pub hard_switches: i64,
    pub synthesizing: bool,
    pub outputs: usize,
    pub output_delay_ms: f64,
}

/// Routeur de signal entre le bus d'antenne et les encodeurs (ADR-0041). Un thread dedie (jamais le thread audio) lit la prise du bus, garde
/// l'historique du brut, donne chaque bloc au processeur rattache (stereo_tool_cmd), relit sa sortie, et sert deux signaux aux encodeurs abonnes,
/// tous deux retardes de [`output_delay_frames`](Self::output_delay_frames) pour rester alignes : « traité » (sortie du processeur, ou le brut
/// pendant un bypass, un secours, un demarrage) et « brut ». Le passage de l'un a l'autre est un fondu (300 ms pour un bypass, 40 ms pour un
/// secours automatique) entre deux signaux alignes a l'echantillon ; il est decide bloc par bloc : si la sortie du processeur va manquer
/// (avance sous [`SignalRouterOptions::guard_ms`]), le brut prend la main avant le trou. Chaque encodeur a son propre anneau (un seul lecteur
/// par anneau) : plusieurs encodeurs ne se partagent plus une prise.
///
/// Calibration (complement du 2026-10-03) : les premieres trames donnees a une instance neuve sont son signal de calibration, et la sortie
/// correspondante n'est jamais servie : seul le traite dont l'entree est a partir de [`ProcessorLink::live_input_index`] peut atteindre les
/// encodeurs, quoi que veuille le superviseur.
///
/// Premier son (ADR-0051, complement du 2026-11-05) : les prises ne recoivent rien tant que le retard commun n'est pas ecoule et que le bus se
/// tait. Un encodeur attend ce moment ([`PcmSource::wait_for_sound`]) pour lancer FFmpeg et prendre le point de montage, sans jamais retenir le
/// moteur : ses auditeurs restent sur le flux de secours au lieu de quitter une musique pour du silence.
pub struct SignalRouter {
    shared: Arc<Shared>,
    thread: Mutex<Option<Worker>>,
}

/// Ce que le thread du routeur, le superviseur et les prises partagent.
struct Shared {
    input: Arc<dyn PcmSource>,
    format: AudioFormat,
    options: SignalRouterOptions,
    capacity_frames: usize,
    core: Mutex<Core>,
    /// Liste remplacee en bloc : le routeur la lit sans allouer.
    outputs: Mutex<Arc<[Arc<OutputState>]>>,
    stopped: AtomicBool,
    attached: Mutex<Option<Arc<ProcessorLink>>>,
    current: Mutex<Option<Arc<ProcessorLink>>>,
    delay_frames: AtomicI64,
    want_processed: AtomicBool,
    fast_release: AtomicBool,
    trim_target: AtomicF64,
    trim_target_db: AtomicF64,
    outputs_open: AtomicBool,
    first_sound: watch::Sender<bool>,
    capture: Mutex<Option<Arc<LatencyCapture>>>,

    // Publication
    pub_gain: AtomicF64,
    pub_processed_available: AtomicBool,
    pub_lookahead_ms: AtomicF64,
    pub_min_lookahead_ms: AtomicF64,
    input_frames: AtomicI64,
    hard_switches: AtomicI64,
    synthesizing: AtomicBool,
    pub_served_index: AtomicI64,
}

/// Etat du thread du routeur : son verrou n'est jamais dispute (le thread, ou le test qui le remplace).
struct Core {
    dry: FrameHistory,
    processed: FrameHistory,
    dry_buf: Vec<f32>,
    proc_buf: Vec<f32>,
    mix_buf: Vec<f32>,
    feed_buf: Vec<f32>,
    drain: Vec<f32>,
    gain: f64,
    trim: f64,
    health_fault: bool,
    healthy_frames: i64,
    window_frames: i64,
    window_min_lookahead: f64,
}

impl SignalRouter {
    pub fn new(input: Arc<dyn PcmSource>, options: SignalRouterOptions) -> Self {
        let format = input.format();
        let ch = format.channels;
        let dry = FrameHistory::new(ch, options.history_frames);
        let block = || vec![0f32; options.block_frames * ch];
        let core = Core {
            processed: FrameHistory::new(ch, options.history_frames),
            dry_buf: block(),
            proc_buf: block(),
            mix_buf: block(),
            feed_buf: block(),
            drain: vec![0f32; 8192 * ch],
            gain: 0.0,
            trim: 1.0,
            health_fault: false,
            healthy_frames: 0,
            window_frames: 0,
            window_min_lookahead: f64::MAX,
            dry,
        };
        SignalRouter {
            shared: Arc::new(Shared {
                input,
                format,
                capacity_frames: core.dry.capacity_frames(),
                core: Mutex::new(core),
                options,
                outputs: Mutex::new(Arc::new([])),
                stopped: AtomicBool::new(false),
                attached: Mutex::new(None),
                current: Mutex::new(None),
                delay_frames: AtomicI64::new(0),
                want_processed: AtomicBool::new(false),
                fast_release: AtomicBool::new(false),
                trim_target: AtomicF64::new(1.0),
                trim_target_db: AtomicF64::new(0.0),
                outputs_open: AtomicBool::new(false),
                first_sound: watch::channel(false).0,
                capture: Mutex::new(None),
                pub_gain: AtomicF64::new(0.0),
                pub_processed_available: AtomicBool::new(false),
                pub_lookahead_ms: AtomicF64::new(-1.0),
                pub_min_lookahead_ms: AtomicF64::new(-1.0),
                input_frames: AtomicI64::new(0),
                hard_switches: AtomicI64::new(0),
                synthesizing: AtomicBool::new(false),
                pub_served_index: AtomicI64::new(i64::MIN),
            }),
            thread: Mutex::new(None),
        }
    }

    pub fn format(&self) -> AudioFormat {
        self.shared.format
    }

    pub fn options(&self) -> &SignalRouterOptions {
        &self.shared.options
    }

    /// Retard commun des deux signaux servis (trames) : couvre la latence de Stereo Tool et sa gigue. 0 sans traitement integre.
    pub fn output_delay_frames(&self) -> i64 {
        self.shared.delay_frames.load(Ordering::Acquire)
    }

    pub fn set_output_delay_frames(&self, frames: i64) {
        let max = self.shared.capacity_frames as i64 - 4 * self.shared.options.block_frames as i64;
        self.shared.delay_frames.store(frames.clamp(0, max), Ordering::Release);
    }

    /// Le superviseur veut le traite (processeur sain, aligne, pas de bypass) ; le routeur le donne seulement si la sortie est la a temps.
    pub fn want_processed(&self) -> bool {
        self.shared.want_processed.load(Ordering::Acquire)
    }

    pub fn set_want_processed(&self, value: bool) {
        self.shared.want_processed.store(value, Ordering::Release);
    }

    /// Prochain retour au brut en fondu court ([`SignalRouterOptions::failsafe_fade_ms`]) au lieu du fondu de bypass : secours automatique apres
    /// une panne (processus arrete). Remis a faux par le superviseur quand il redemande le traite.
    pub fn fast_release(&self) -> bool {
        self.shared.fast_release.load(Ordering::Acquire)
    }

    pub fn set_fast_release(&self, value: bool) {
        self.shared.fast_release.store(value, Ordering::Release);
    }

    /// Niveau des sorties « traité », en dB (0 = pas de reduction, -60 au plus bas) : la reduction reglee dans l'administration (complement
    /// ADR-0041 du 2026-11-05). Appliquee apres le fondu traite / brut, donc aussi au brut qui remplace Stereo Tool (demarrage, calibration,
    /// secours, bypass) : ni un clic sur bypass ni une panne n'envoient plus fort a l'antenne. Acquise d'emblee tant que rien n'est parti,
    /// ensuite par une rampe ([`SignalRouterOptions::trim_ramp_ms`]). Les sorties « brut » n'y passent pas : elles recoivent le bus intact.
    pub fn processed_gain_db(&self) -> f64 {
        self.shared.trim_target_db.load()
    }

    pub fn set_processed_gain_db(&self, value: f64) {
        let db = if value.is_finite() { value.clamp(-60.0, 0.0) } else { 0.0 };
        self.shared.trim_target_db.store(db);
        self.shared.trim_target.store(10f64.powf(db / 20.0));
    }

    /// Processeur a alimenter (`None` = aucun). Pris en compte au bloc suivant ; son index de depart est pose a ce moment-la.
    pub fn attach(&self, link: Option<Arc<ProcessorLink>>) {
        *lock(&self.shared.attached) = link;
    }

    /// Processeur que le thread du routeur alimente en ce moment (apres prise en compte de [`attach`](Self::attach)).
    pub fn current(&self) -> Option<Arc<ProcessorLink>> {
        lock(&self.shared.current).clone()
    }

    pub fn snapshot(&self) -> SignalRouterSnapshot {
        let s = &self.shared;
        let known = |ms: f64| (ms >= 0.0).then_some(ms);
        SignalRouterSnapshot {
            gain: s.pub_gain.load(),
            processed_available: s.pub_processed_available.load(Ordering::Acquire),
            lookahead_ms: known(s.pub_lookahead_ms.load()),
            min_lookahead_ms: known(s.pub_min_lookahead_ms.load()),
            input_frames: s.input_frames.load(Ordering::Acquire),
            hard_switches: s.hard_switches.load(Ordering::Acquire),
            synthesizing: s.synthesizing.load(Ordering::Acquire),
            outputs: lock(&s.outputs).len(),
            output_delay_ms: self.output_delay_frames() as f64 * 1000.0 / f64::from(s.format.sample_rate),
        }
    }

    /// Gain courant du traite (0 = brut, 1 = traite) ; le superviseur attend 0 avant d'arreter un processeur sans couture.
    pub fn gain(&self) -> f64 {
        self.shared.pub_gain.load()
    }

    /// Index absolu du brut du dernier bloc servi aux encodeurs (entree d'il y a [`output_delay_frames`](Self::output_delay_frames) trames).
    pub(crate) fn served_input_index(&self) -> i64 {
        self.shared.pub_served_index.load(Ordering::Acquire)
    }

    // ------------------------------------------------------------------ abonnes

    /// Nouvelle prise pour un encodeur : son propre anneau, un seul lecteur ; l'abandonner desabonne. `name` : le nom de la sortie dans le
    /// journal et la sante (anneau plein, lecteur muet).
    pub fn subscribe(&self, source: EncoderSignalSource, name: Option<&str>) -> RouterOutput {
        let s = &self.shared;
        let samples = (s.options.output_ring_seconds * f64::from(s.format.sample_rate)) as usize * s.format.channels;
        let name = name.unwrap_or(if source == EncoderSignalSource::Dry { "brut" } else { "traité" });
        let state = Arc::new(OutputState::new(source, s.format, samples, name));
        let mut outputs = lock(&s.outputs);
        *outputs = outputs.iter().cloned().chain([Arc::clone(&state)]).collect();
        drop(outputs);
        RouterOutput {
            router: Arc::clone(s),
            state,
        }
    }

    /// Prises abonnees en ce moment (sante des sorties : anneau plein, lecteur muet).
    pub fn outputs(&self) -> Vec<Arc<OutputState>> {
        lock(&self.shared.outputs).to_vec()
    }

    // ------------------------------------------------------------------ premier son

    /// Les prises recoivent le son : le retard est ecoule et le bus a parle, ou l'attente bornee est finie. Ne se referme pas.
    pub fn outputs_open(&self) -> bool {
        self.shared.outputs_open.load(Ordering::Acquire)
    }

    /// Tests : prises ouvertes tout de suite, comme apres l'attente bornee.
    #[cfg(any(test, feature = "testing"))]
    pub fn open_outputs_for_tests(&self) {
        self.shared.open_outputs();
    }

    // ------------------------------------------------------------------ cycle de vie

    /// Lance le thread du routeur ; sans effet s'il tourne deja.
    pub fn start(&self) {
        let mut thread = lock(&self.thread);
        if thread.is_none() {
            let shared = Arc::clone(&self.shared);
            *thread = Some(Worker::spawn("st-router", move || shared.run()).expect("thread du routeur"));
        }
    }

    /// Tests en temps simule : un pas du thread du routeur (demande de mesure en attente, puis un bloc d'au plus
    /// [`SignalRouterOptions::block_frames`] trames), sans le thread ni l'horloge. A ne pas melanger avec [`start`](Self::start).
    #[cfg(any(test, feature = "testing"))]
    pub fn process_for_tests(&self, block: &[f32]) {
        let mut core = lock(&self.shared.core);
        self.shared.serve_capture(&core);
        if !block.is_empty() {
            self.shared.process(&mut core, block);
        }
    }

    /// Tests en temps simule : sert une demande de mesure en attente (sinon servie a chaque bloc).
    #[cfg(any(test, feature = "testing"))]
    pub fn serve_capture_for_tests(&self) {
        let core = lock(&self.shared.core);
        self.shared.serve_capture(&core);
    }

    /// Arrete le thread (attendu 2 s au plus). Les prises restent lisibles, plus rien n'y arrive.
    pub fn dispose(&self) {
        self.shared.stopped.store(true, Ordering::Release);
        if let Some(thread) = lock(&self.thread).as_mut() {
            thread.join(Duration::from_millis(2000));
        }
    }

    // ------------------------------------------------------------------ mesure de latence

    /// Fenetre pour la mesure de latence, copiee par le thread du routeur : les `frames` dernieres trames de sortie du processeur courant (mono)
    /// et l'entree correspondante elargie de `max_lag_frames` vers le passe (mono). `None` si le processeur n'a pas encore assez produit ou si le
    /// routeur ne repond pas.
    pub fn capture(&self, link: &Arc<ProcessorLink>, frames: usize, max_lag_frames: usize, timeout: Duration) -> Option<LatencyWindow> {
        let (reply, answer) = sync_channel(1);
        let request = Arc::new(LatencyCapture {
            link: Arc::clone(link),
            frames,
            max_lag: max_lag_frames,
            reply,
        });
        *lock(&self.shared.capture) = Some(Arc::clone(&request));
        let window = answer.recv_timeout(timeout).ok().flatten();
        let mut pending = lock(&self.shared.capture);
        if pending.as_ref().is_some_and(|p| Arc::ptr_eq(p, &request)) {
            *pending = None;
        }
        window
    }
}

impl Drop for SignalRouter {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl Shared {
    fn open_outputs(&self) -> bool {
        if self.outputs_open.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.first_sound.send_replace(true);
        true
    }

    fn has_sound(&self, block: &[f32]) -> bool {
        block.iter().any(|sample| sample.abs() >= self.options.first_sound_level)
    }

    fn run(&self) {
        let ch = self.format.channels;
        let mut core = lock(&self.core);
        let mut block = vec![0f32; self.options.block_frames * ch];
        let silence = vec![0f32; self.options.block_frames * ch];
        let mut last_input_ticks = stopwatch::timestamp();
        let (mut synth_from, mut synth_frames) = (0, 0);
        let mut synthesizing = false;
        while !self.stopped.load(Ordering::Acquire) {
            self.serve_capture(&core);
            let got = self.input.read(&mut block);
            let got = got - got % ch;
            if got > 0 {
                if synthesizing {
                    synthesizing = false;
                    self.synthesizing.store(false, Ordering::Release);
                    tracing::info!("Routeur : le bus d'antenne rend de nouveau du son");
                }
                self.process(&mut core, &block[..got]);
                last_input_ticks = stopwatch::timestamp();
                continue;
            }
            let now = stopwatch::timestamp();
            // Conversions sans debordement (MonotonicClock::scale) : un produit ticks * taux deborde au bout de 53 h sous Linux (complement ADR-0013 du 2026-10-08).
            if MonotonicClock::scale(now - last_input_ticks, 1000, stopwatch::FREQUENCY) > i64::from(self.options.silence_after_ms) {
                if !synthesizing {
                    // Silence au rythme reel depuis la derniere trame recue : la chaine (Stereo Tool, encodeurs) reste alimentee et alignee.
                    synthesizing = true;
                    self.synthesizing.store(true, Ordering::Release);
                    synth_from = last_input_ticks;
                    synth_frames = 0;
                    tracing::warn!(
                        "Routeur : plus rien du bus d'antenne depuis {} ms, silence fabrique au rythme reel",
                        self.options.silence_after_ms
                    );
                }
                let mut due =
                    MonotonicClock::scale(now - synth_from, i64::from(self.format.sample_rate), stopwatch::FREQUENCY) - synth_frames;
                while due > 0 {
                    let n = due.min(self.options.block_frames as i64);
                    self.process(&mut core, &silence[..n as usize * ch]);
                    synth_frames += n;
                    due -= n;
                }
            }
            std::thread::sleep(Duration::from_millis(self.options.poll_ms));
        }
    }

    fn process(&self, core: &mut Core, input: &[f32]) {
        let o = &self.options;
        let ch = self.format.channels;
        let sr = f64::from(self.format.sample_rate);
        let k = input.len() / ch;
        let n0 = core.dry.written();
        core.dry.append(input);
        self.input_frames.fetch_add(k as i64, Ordering::AcqRel);

        // Processeur : prise en compte d'un rattachement, puis entree et sortie.
        let link = lock(&self.attached).clone();
        {
            let mut current = lock(&self.current);
            if link.as_ref().map(Arc::as_ptr) != current.as_ref().map(Arc::as_ptr) {
                core.processed.reset();
                if let Some(link) = &link {
                    link.set_start_input_index(n0);
                }
                *current = link.clone();
            }
        }
        if let Some(link) = &link {
            // Les premieres trames donnees a une instance neuve sont le signal de calibration, pas l'antenne (meme index, autre contenu). Un bloc
            // perdu (anneau plein) est compte par le lien ; le superviseur en juge.
            link.try_feed(link.prepare_feed(input, &mut core.feed_buf, n0));
            loop {
                let n = link.read_output(&mut core.drain);
                if n == 0 {
                    break;
                }
                core.processed.append(&core.drain[..n]);
                link.record_output(&core.drain[..n]);
            }
        }

        let delay = self.delay_frames.load(Ordering::Acquire);
        let first = n0 - delay;
        let dry = &mut core.dry_buf[..k * ch];
        let proc = &mut core.proc_buf[..k * ch];
        let mix = &mut core.mix_buf[..k * ch];
        core.dry.read(first, dry);

        let mut proc_ok = false;
        let mut lookahead_frames = 0.0;
        // Jamais la sortie de la calibration : seulement des trames traitees dont l'entree etait le son de l'antenne.
        if let Some(link) = &link
            && let Some(latency) = link.latency_frames()
            && link.start_input_index() >= 0
            && first >= link.live_input_index()
        {
            let m0 = first - link.start_input_index() + i64::from(latency);
            if core.processed.contains(m0, k) {
                core.processed.read(m0, proc);
                proc_ok = true;
                lookahead_frames = (core.processed.written() - (m0 + k as i64)) as f64;
            }
        }

        // Premier son : jamais les zeros d'avant le debut de l'historique (retard pas encore ecoule), ni un bus qui se tait.
        let was_open = self.outputs_open.load(Ordering::Acquire);
        let first_sound = !was_open && first >= 0 && self.has_sound(dry);
        let open = was_open || first_sound;

        let want = self.want_processed.load(Ordering::Acquire);
        let guard_ok = proc_ok && lookahead_frames >= f64::from(o.guard_ms) * sr / 1000.0;
        if want && !guard_ok && core.gain > 0.0 {
            core.health_fault = true;
        }
        if want && guard_ok {
            core.healthy_frames += k as i64;
        } else {
            core.healthy_frames = 0;
        }
        if core.health_fault && core.healthy_frames >= i64::from(o.recover_hold_ms) * i64::from(self.format.sample_rate) / 1000 {
            core.health_fault = false;
        }
        let target = if want && guard_ok && !core.health_fault { 1.0 } else { 0.0 };
        if !proc_ok && core.gain > 0.0 {
            // Plus rien a fondre : coupure franche (ne devrait pas arriver, la garde bascule avant).
            core.gain = 0.0;
            self.hard_switches.fetch_add(1, Ordering::AcqRel);
        }
        let short = target < core.gain && (!guard_ok || self.fast_release.load(Ordering::Acquire));
        let fade_frames = f64::from(if short { o.failsafe_fade_ms } else { o.bypass_fade_ms }) * sr / 1000.0;
        let step = 1.0 / fade_frames.max(1.0);
        let mut g = core.gain;
        if g == 0.0 && target == 0.0 {
            mix.copy_from_slice(dry);
        } else if g == 1.0 && target == 1.0 {
            mix.copy_from_slice(proc);
        } else {
            for ((mix, proc), dry) in mix.chunks_exact_mut(ch).zip(proc.chunks_exact(ch)).zip(dry.chunks_exact(ch)) {
                if g < target {
                    g = f64::min(target, g + step);
                } else if g > target {
                    g = f64::max(target, g - step);
                }
                // Courbe en S (somme des gains = 1) : deux signaux alignes et correles, pas de creux ni de bosse au milieu.
                let w = (g * g * (3.0 - 2.0 * g)) as f32;
                for c in 0..ch {
                    mix[c] = w * proc[c] + (1.0 - w) * dry[c];
                }
            }
        }
        core.gain = g;

        // Niveau des sorties « traité » (reduction reglee dans l'administration), apres le fondu : traite et brut de remplacement restent alignes
        // et au meme gain. mix est le tampon de ces seules sorties, dry reste intact pour les sorties « brut ». Rien n'est encore parti : acquis
        // d'emblee, pas de rampe depuis 1.
        let trim_target = self.trim_target.load();
        if !was_open {
            core.trim = trim_target;
        }
        if open && (core.trim != 1.0 || trim_target != 1.0) {
            core.trim = apply_trim(
                mix,
                ch,
                core.trim,
                trim_target,
                1.0 / (f64::from(o.trim_ramp_ms) * sr / 1000.0).max(1.0),
            );
        }

        // Publication (lecture sans attente par le superviseur et l'etat).
        self.pub_gain.store(g);
        self.pub_served_index.store(first, Ordering::Release);
        self.pub_processed_available.store(proc_ok, Ordering::Release);
        let la_ms = if proc_ok { lookahead_frames * 1000.0 / sr } else { -1.0 };
        self.pub_lookahead_ms.store(la_ms);
        if proc_ok && la_ms < core.window_min_lookahead {
            core.window_min_lookahead = la_ms;
        }
        core.window_frames += k as i64;
        if core.window_frames >= 10 * i64::from(self.format.sample_rate) {
            let min = core.window_min_lookahead;
            self.pub_min_lookahead_ms.store(if min == f64::MAX { -1.0 } else { min });
            core.window_min_lookahead = f64::MAX;
            core.window_frames = 0;
        }

        if !open {
            return;
        }
        let outputs = Arc::clone(&lock(&self.outputs));
        for output in outputs.iter() {
            // Anneau plein = le lecteur (pompe de l'encodeur) ne suit plus : dit une fois au debut et une fois a la fin de l'episode
            // (complement ADR-0013 du 2026-10-08 : l'anneau d'icecast est reste plein deux jours sans un mot).
            match output.write(if output.source == EncoderSignalSource::Dry { &*dry } else { &*mix }) {
                WriteResult::OverflowStarted => tracing::warn!(
                    "Routeur : la sortie « {} » ne lit plus (anneau de {} s plein, aucune lecture depuis {} ms) : son perdu pour elle",
                    output.name,
                    o.output_ring_seconds,
                    output.consumer_idle_ms()
                ),
                WriteResult::OverflowEnded => tracing::info!(
                    "Routeur : la sortie « {} » lit de nouveau ({} trames perdues au total)",
                    output.name,
                    output.dropped_frames()
                ),
                WriteResult::Ok | WriteResult::Dropped => {}
            }
        }
        // Apres les ecritures : l'encodeur qui attendait trouve deja du son dans sa prise.
        if first_sound && self.open_outputs() {
            tracing::info!(
                "Routeur : premier son a la sortie (retard de {} ms ecoule), les sorties partent",
                delay * 1000 / i64::from(self.format.sample_rate)
            );
        }
    }

    fn serve_capture(&self, core: &Core) {
        // Une demande n'est servie qu'une fois ; celui qui attend retire de lui-meme une demande restee sans reponse.
        let Some(request) = lock(&self.capture).take() else { return };
        // Plus personne n'attend (delai passe) : la reponse est perdue, comme en C#.
        drop(request.reply.try_send(self.window(core, &request)));
    }

    fn window(&self, core: &Core, request: &LatencyCapture) -> Option<LatencyWindow> {
        let link = lock(&self.current).clone()?;
        if !Arc::ptr_eq(&link, &request.link) || link.start_input_index() < 0 || core.processed.written() < request.frames as i64 {
            return None;
        }
        let a = core.processed.written() - request.frames as i64;
        let in_first = link.start_input_index() + a - request.max_lag as i64;
        // L'entree de la fenetre doit etre le son reellement donne au processeur (pas la plage remplacee par la calibration).
        if in_first < link.live_input_index() || in_first < core.dry.oldest() {
            return None;
        }
        let ch = self.format.channels;
        let mut stereo = vec![0f32; (request.frames + request.max_lag) * ch];
        core.dry.read(in_first, &mut stereo);
        let input = mono(&stereo, ch);
        stereo.truncate(request.frames * ch);
        core.processed.read(a, &mut stereo);
        Some(LatencyWindow {
            input,
            output: mono(&stereo, ch),
            max_lag: request.max_lag,
            sample_rate: self.format.sample_rate,
        })
    }
}

/// Gain lineaire des sorties « traité », en rampe vers `target` (jamais de saut audible quand le reglage change) ; rend le gain atteint.
fn apply_trim(samples: &mut [f32], channels: usize, from: f64, target: f64, step: f64) -> f64 {
    if from == target {
        let gain = from as f32;
        samples.iter_mut().for_each(|s| *s *= gain);
        return from;
    }
    let mut t = from;
    for frame in samples.chunks_exact_mut(channels) {
        t = if t < target {
            f64::min(target, t + step)
        } else {
            f64::max(target, t - step)
        };
        let gain = t as f32;
        frame.iter_mut().for_each(|s| *s *= gain);
    }
    t
}

fn mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    interleaved
        .chunks_exact(channels)
        .map(|frame| {
            let mut sum = 0.0;
            for v in frame {
                sum += v;
            }
            sum / channels as f32
        })
        .collect()
}

struct LatencyCapture {
    link: Arc<ProcessorLink>,
    frames: usize,
    max_lag: usize,
    reply: SyncSender<Option<LatencyWindow>>,
}

/// Fenetre de mesure : entree mono (longueur sortie + retard maximal, index 0 = `max_lag` trames avant la sortie a latence nulle) et sortie mono.
#[derive(Debug, Clone, PartialEq)]
pub struct LatencyWindow {
    pub input: Vec<f32>,
    pub output: Vec<f32>,
    pub max_lag: usize,
    pub sample_rate: u32,
}

/// Prise d'un encodeur sur le routeur : un anneau SPSC rempli par le thread du routeur, lu par la pompe de l'encodeur seule. Vivante tant que le
/// routeur ecrit (le routeur fabrique lui-meme du silence quand le bus se tait). L'abandonner la desabonne du routeur.
pub struct RouterOutput {
    router: Arc<Shared>,
    state: Arc<OutputState>,
}

/// Etat d'une prise, vu aussi du routeur et de la sante des sorties ([`SignalRouter::outputs`]).
pub struct OutputState {
    source: EncoderSignalSource,
    format: AudioFormat,
    name: String,
    writer: Mutex<RingProducer<f32>>,
    reader: Mutex<RingConsumer<f32>>,
    /// 0 : rien encore ecrit.
    last_write_ticks: AtomicI64,
    last_read_ticks: AtomicI64,
    dropped: AtomicI64,
    overflowing: AtomicBool,
    overflow_episodes: AtomicI64,
}

/// Issue d'une ecriture du routeur : debut ou fin d'un episode d'anneau plein (le reste du temps, rien a dire).
enum WriteResult {
    Ok,
    Dropped,
    OverflowStarted,
    OverflowEnded,
}

impl OutputState {
    fn new(source: EncoderSignalSource, format: AudioFormat, capacity_samples: usize, name: &str) -> Self {
        let (writer, reader) = SpscRingBuffer::<f32>::new(capacity_samples.max(2).next_power_of_two())
            .expect("taille en puissance de deux")
            .split();
        OutputState {
            source,
            format,
            name: name.to_owned(),
            writer: Mutex::new(writer),
            reader: Mutex::new(reader),
            last_write_ticks: AtomicI64::new(0),
            last_read_ticks: AtomicI64::new(stopwatch::timestamp()),
            dropped: AtomicI64::new(0),
            overflowing: AtomicBool::new(false),
            overflow_episodes: AtomicI64::new(0),
        }
    }

    pub fn source(&self) -> EncoderSignalSource {
        self.source
    }

    /// Nom de la sortie (encodeur) : journal et sante.
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn dropped_frames(&self) -> i64 {
        self.dropped.load(Ordering::Acquire)
    }

    /// L'anneau est plein en ce moment : le lecteur ne suit plus, le son de cette sortie est perdu.
    pub fn is_overflowing(&self) -> bool {
        self.overflowing.load(Ordering::Acquire)
    }

    /// Episodes d'anneau plein depuis l'abonnement.
    pub fn overflow_episodes(&self) -> i64 {
        self.overflow_episodes.load(Ordering::Acquire)
    }

    /// Millisecondes depuis le dernier appel du lecteur (une pompe vivante lit toutes les 10 ms).
    pub fn consumer_idle_ms(&self) -> i64 {
        MonotonicClock::default().ms_since(self.last_read_ticks.load(Ordering::Acquire))
    }

    /// Secondes de son en attente dans l'anneau.
    pub fn buffered_seconds(&self) -> f64 {
        lock(&self.reader).count() as f64 / self.format.channels as f64 / f64::from(self.format.sample_rate)
    }

    fn write(&self, block: &[f32]) -> WriteResult {
        let written = lock(&self.writer).try_write(block);
        self.last_write_ticks.store(stopwatch::timestamp(), Ordering::Release);
        if !written {
            self.dropped
                .fetch_add((block.len() / self.format.channels) as i64, Ordering::AcqRel);
            if self.overflowing.swap(true, Ordering::AcqRel) {
                return WriteResult::Dropped;
            }
            self.overflow_episodes.fetch_add(1, Ordering::AcqRel);
            return WriteResult::OverflowStarted;
        }
        if self.overflowing.swap(false, Ordering::AcqRel) {
            WriteResult::OverflowEnded
        } else {
            WriteResult::Ok
        }
    }
}

impl std::ops::Deref for RouterOutput {
    type Target = Arc<OutputState>;

    fn deref(&self) -> &Arc<OutputState> {
        &self.state
    }
}

impl PcmSource for RouterOutput {
    fn format(&self) -> AudioFormat {
        self.state.format
    }

    fn read(&self, destination: &mut [f32]) -> usize {
        self.state.last_read_ticks.store(stopwatch::timestamp(), Ordering::Release);
        let ch = self.state.format.channels;
        let mut reader = lock(&self.state.reader);
        let max = destination.len() - destination.len() % ch;
        let available = reader.count() - reader.count() % ch;
        reader.read(&mut destination[..max.min(available)])
    }

    fn is_live(&self) -> bool {
        let last = self.state.last_write_ticks.load(Ordering::Acquire);
        last != 0 && MonotonicClock::default().ms_since(last) < 500
    }

    /// Se termine quand les prises recoivent du son, au plus tard au bout du retard commun et de
    /// [`SignalRouterOptions::first_sound_grace_ms`] : les prises s'ouvrent alors quand meme. Ne depend ni de Stereo Tool (le brut est la tant
    /// qu'il manque) ni du thread du routeur.
    fn wait_for_sound(&self) -> Option<BoxFuture<'static, ()>> {
        if self.router.outputs_open.load(Ordering::Acquire) {
            return None;
        }
        let router = Arc::clone(&self.router);
        let mut sound = router.first_sound.subscribe();
        let delay = router.delay_frames.load(Ordering::Acquire) * 1000 / i64::from(router.format.sample_rate);
        let bound_ms = delay + i64::from(router.options.first_sound_grace_ms);
        let limit = std::time::Instant::now() + Duration::from_millis(bound_ms.max(0) as u64);
        Some(Box::pin(async move {
            let opened = tokio::time::timeout_at(limit.into(), sound.wait_for(|open| *open)).await.is_ok();
            if !opened && router.open_outputs() {
                tracing::warn!("Routeur : aucun son au bout de {bound_ms} ms, les sorties partent quand meme");
            }
        }))
    }
}

impl Drop for RouterOutput {
    fn drop(&mut self) {
        let mut outputs = lock(&self.router.outputs);
        *outputs = outputs.iter().filter(|o| !Arc::ptr_eq(o, &self.state)).cloned().collect();
    }
}
