//! Chaine Stereo Tool complete en temps simule : dix minutes d'antenne en quelques secondes, de facon deterministe.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use radio_audio::AudioFormat;
use radio_audio::stopwatch::FREQUENCY;
use radio_contracts::EncoderSignalSource;
use radio_server_encoders::PcmSource;
use radio_server_encoders::processing::{
    ProcessorLink, RouterOutput, SignalRouter, SignalRouterOptions, StereoToolEngine, StereoToolEngineOptions, StereoToolInstance,
    StereoToolLaunch, TickClock,
};
use radio_server_encoders::testing::{FakeProcessing, FakeProcessingSettings};

/// Horloge simulee en ticks de `stopwatch` (jamais 0 : le superviseur s'en sert comme « pas encore »).
pub struct SimClock(AtomicI64);

impl SimClock {
    pub fn new() -> Arc<Self> {
        Arc::new(SimClock(AtomicI64::new(FREQUENCY * 1000)))
    }

    pub fn now(&self) -> i64 {
        self.0.load(Ordering::Acquire)
    }

    pub fn advance_ms(&self, ms: f64) {
        self.0.fetch_add((ms * FREQUENCY as f64 / 1000.0) as i64, Ordering::AcqRel);
    }

    pub fn ticks(self: &Arc<Self>) -> TickClock {
        let clock = Arc::clone(self);
        Arc::new(move || clock.now())
    }
}

/// Faux stereo_tool_cmd dans le meme processus : a chaque [`pump`](Self::pump), il lit tout ce que le routeur lui a donne, le traite (meme code
/// que le faux programme) et rend autant de trames, horodatees par l'horloge simulee.
pub struct SimulatedStereoTool {
    launch: StereoToolLaunch,
    clock: Arc<SimClock>,
    settings: FakeProcessingSettings,
    link: Arc<ProcessorLink>,
    process_id: u32,
    started_ticks: AtomicI64,
    disposed: AtomicBool,
    pause_reading: AtomicBool,
    padded_frames: AtomicI64,
    state: Mutex<PumpState>,
}

struct PumpState {
    processing: FakeProcessing,
    input: Vec<f32>,
    output: Vec<f32>,
    last_input_ticks: i64,
    started: bool,
}

impl SimulatedStereoTool {
    pub fn new(launch: StereoToolLaunch, clock: &Arc<SimClock>, settings: FakeProcessingSettings, feed_seconds: f64) -> Self {
        static NEXT_PID: AtomicU32 = AtomicU32::new(41001);
        SimulatedStereoTool {
            launch,
            clock: clock.clone(),
            link: Arc::new(ProcessorLink::with_clock(2, settings.sample_rate, feed_seconds, 8.0, clock.ticks())),
            process_id: NEXT_PID.fetch_add(1, Ordering::Relaxed),
            started_ticks: AtomicI64::new(0),
            disposed: AtomicBool::new(false),
            pause_reading: AtomicBool::new(false),
            padded_frames: AtomicI64::new(0),
            state: Mutex::new(PumpState {
                processing: FakeProcessing::new(settings.clone(), 2),
                input: vec![0.0; 8192 * 2],
                output: vec![0.0; 8192 * 2],
                last_input_ticks: 0,
                started: false,
            }),
            settings,
        }
    }

    pub fn disposed(&self) -> bool {
        self.disposed.load(Ordering::Acquire)
    }

    /// Ne lit plus son entree (l'anneau d'entree du routeur deborde : trames perdues).
    pub fn set_pause_reading(&self, value: bool) {
        self.pause_reading.store(value, Ordering::Release);
    }

    pub fn padded_frames(&self) -> i64 {
        self.padded_frames.load(Ordering::Acquire)
    }

    pub fn pump(&self) {
        if self.disposed() || self.pause_reading.load(Ordering::Acquire) {
            return;
        }
        let now = self.clock.now();
        let mut state = self.state.lock().unwrap();
        let s = &mut *state;
        let mut any = false;
        loop {
            let n = self.link.read_feed(&mut s.input, 0);
            if n == 0 {
                break;
            }
            self.link.mark_fed(n);
            s.processing.process(&s.input[..n], &mut s.output);
            self.link.write_output(&s.output[..n]);
            s.last_input_ticks = now;
            s.started = true;
            any = true;
        }
        let late_ms = (now - s.last_input_ticks) as f64 * 1000.0 / FREQUENCY as f64;
        if !any && s.started && self.settings.pad_late_ms > 0 && late_ms >= self.settings.pad_late_ms as f64 {
            // Entree en retard : du silence est rendu a sa place (trames ajoutees), comme on le soupconne de -l.
            let frames = self.settings.pad_frames;
            s.processing.pad(&mut s.output, frames);
            self.link.write_output(&s.output[..frames * 2]);
            self.padded_frames.fetch_add(frames as i64, Ordering::AcqRel);
            s.last_input_ticks = now;
        }
    }
}

impl StereoToolInstance for SimulatedStereoTool {
    fn launch(&self) -> &StereoToolLaunch {
        &self.launch
    }

    fn link(&self) -> &Arc<ProcessorLink> {
        &self.link
    }

    fn process_id(&self) -> Option<u32> {
        Some(self.process_id)
    }

    fn started_ticks(&self) -> i64 {
        self.started_ticks.load(Ordering::Acquire)
    }

    fn has_exited(&self) -> bool {
        false
    }

    fn exit_code(&self) -> Option<i32> {
        None
    }

    fn last_stderr(&self) -> Option<String> {
        None
    }

    fn start(&self) -> io::Result<()> {
        self.started_ticks.store(self.clock.now(), Ordering::Release);
        Ok(())
    }

    fn stop(&self) {
        self.disposed.store(true, Ordering::Release);
    }
}

/// Source muette : le routeur simule recoit ses blocs par `process_for_tests`, pas par sa prise.
pub struct SilentSource;

impl PcmSource for SilentSource {
    fn format(&self) -> AudioFormat {
        AudioFormat::new(48000, 2)
    }

    fn read(&self, _: &mut [f32]) -> usize {
        0
    }

    fn is_live(&self) -> bool {
        true
    }
}

pub type Signal = fn(i64) -> f32;
type Instances = Arc<Mutex<Vec<Arc<SimulatedStereoTool>>>>;

/// Bus (signal fonction de l'index absolu), routeur pas a pas (blocs de 10 ms), faux Stereo Tool dans le meme processus, superviseur appele
/// toutes les 50 ms simulees, calculs (calibration, mesures) attendus sans faire avancer le temps.
pub struct SimulatedStereoToolChain {
    signal: Signal,
    clock: Arc<SimClock>,
    pub router: Arc<SignalRouter>,
    pub processed_out: RouterOutput,
    pub dry_out: RouterOutput,
    pub engine: StereoToolEngine,
    instances: Instances,
    incidents: Arc<Mutex<Vec<(String, bool)>>>,
    /// Le bus se tait pour le routeur (blocs gardes, rendus d'un coup a la reprise : entree en retard pour Stereo Tool).
    pub hold_input: bool,
    block: Vec<f32>,
    drain: Vec<f32>,
    drain_dry: Vec<f32>,
    frame: i64,
    blocks: Arc<AtomicI64>,
}

pub const BLOCK: usize = 480;

impl SimulatedStereoToolChain {
    pub fn new(
        signal: Signal,
        settings_for_instance: impl Fn(usize) -> FakeProcessingSettings + Send + Sync + 'static,
        options: StereoToolEngineOptions,
        output_delay_ms: i32,
        feed_seconds: f64,
    ) -> Self {
        let clock = SimClock::new();
        let router = Arc::new(SignalRouter::new(Arc::new(SilentSource), SignalRouterOptions::default()));
        let processed_out = router.subscribe(EncoderSignalSource::Processed, None);
        let dry_out = router.subscribe(EncoderSignalSource::Dry, None);
        let instances: Instances = Arc::default();
        let (made, sim) = (instances.clone(), clock.clone());
        let factory = Arc::new(move |launch: &StereoToolLaunch| {
            let mut made = made.lock().unwrap();
            let settings = settings_for_instance(made.len());
            let instance = Arc::new(SimulatedStereoTool::new(launch.clone(), &sim, settings, feed_seconds));
            made.push(instance.clone());
            instance as Arc<dyn StereoToolInstance>
        });
        let engine = StereoToolEngine::with_clock_and_factory(router.clone(), options, clock.ticks(), factory);
        engine.set_output_delay_ms(output_delay_ms);
        let incidents: Arc<Mutex<Vec<(String, bool)>>> = Arc::default();
        let seen = incidents.clone();
        engine.on_incident(move |i| seen.lock().unwrap().push((i.message.clone(), i.recovered)));
        // Le superviseur verifie que le programme existe : n'importe quel fichier present fait l'affaire.
        let program = std::env::current_exe().unwrap().to_string_lossy().into_owned();
        engine.configure(Some(StereoToolLaunch::new(program, None, None, 0)));
        SimulatedStereoToolChain {
            signal,
            clock,
            router,
            processed_out,
            dry_out,
            engine,
            instances,
            incidents,
            hold_input: false,
            block: vec![0.0; BLOCK * 2],
            drain: vec![0.0; 48000 * 2],
            drain_dry: vec![0.0; 48000 * 2],
            frame: 0,
            blocks: Arc::default(),
        }
    }

    pub fn instances(&self) -> Vec<Arc<SimulatedStereoTool>> {
        self.instances.lock().unwrap().clone()
    }

    pub fn current(&self) -> Option<Arc<SimulatedStereoTool>> {
        self.instances.lock().unwrap().last().cloned()
    }

    pub fn incidents(&self) -> Vec<(String, bool)> {
        self.incidents.lock().unwrap().clone()
    }

    pub fn simulated_seconds(&self) -> f64 {
        self.time().seconds()
    }

    /// Le temps simule, a garder dans un abonne.
    pub fn time(&self) -> SimulatedTime {
        SimulatedTime(self.blocks.clone())
    }

    /// Fait tourner la chaine pendant `seconds` secondes simulees.
    pub fn run(&mut self, seconds: f64) {
        self.run_with(seconds, |_| {}, |_, _| {});
    }

    /// `on_tick` est appele apres chaque pas du superviseur ; `on_output` recoit les echantillons servis aux encodeurs (traite, brut ;
    /// entrelaces stereo).
    pub fn run_with(&mut self, seconds: f64, mut on_tick: impl FnMut(&Self), mut on_output: impl FnMut(&[f32], &[f32])) {
        let steps = (seconds * 1000.0 / 10.0).round_ties_even() as i64;
        let mut held = 0;
        for _ in 0..steps {
            self.clock.advance_ms(10.0);
            let blocks = self.blocks.fetch_add(1, Ordering::AcqRel) + 1;
            if self.hold_input {
                held += 1;
            } else {
                // Reprise apres une retenue : les blocs en retard arrivent d'un coup, puis le bloc courant.
                for _ in 0..=held {
                    self.push_block();
                }
                held = 0;
            }
            if let Some(tool) = self.current() {
                tool.pump();
            }
            let p = self.processed_out.read(&mut self.drain);
            let d = self.dry_out.read(&mut self.drain_dry);
            on_output(&self.drain[..p], &self.drain_dry[..d]);
            if blocks % 5 == 0 {
                self.engine.tick();
                self.wait_analysis();
                on_tick(self);
            }
        }
    }

    fn push_block(&mut self) {
        for (n, frame) in (self.frame..).zip(self.block.as_chunks_mut::<2>().0) {
            let v = (self.signal)(n);
            *frame = [v, 0.8 * v];
        }
        self.frame += BLOCK as i64;
        self.router.process_for_tests(&self.block);
    }

    /// Attend la calibration ou la mesure lancee par le superviseur (le temps simule ne bouge pas), en servant les demandes de fenetre.
    fn wait_analysis(&self) {
        let guard = Instant::now();
        while self.engine.analysis_pending() {
            self.router.serve_capture_for_tests();
            std::thread::sleep(Duration::from_micros(200));
            assert!(guard.elapsed() < Duration::from_secs(60), "calcul du superviseur trop long");
        }
    }
}

impl Drop for SimulatedStereoToolChain {
    fn drop(&mut self) {
        self.engine.dispose();
        self.router.dispose();
    }
}

#[derive(Clone)]
pub struct SimulatedTime(Arc<AtomicI64>);

impl SimulatedTime {
    pub fn seconds(&self) -> f64 {
        (self.0.load(Ordering::Acquire) * BLOCK as i64) as f64 / 48000.0
    }
}
