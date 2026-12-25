use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use radio_audio::AudioFormat;

use super::{hash, unit};
use crate::PcmSource;
use crate::processing::StereoToolLaunch;
use crate::support::lock;

/// Faux stereo_tool_cmd : trouve son programme, prepare un dossier de travail (fichier de pilotage, journal des lignes de commande recues) et
/// fabrique un [`StereoToolLaunch`] qui le lance comme le vrai. Partage par les tests du moteur et de l'API.
pub struct FakeStereoToolHarness {
    work_dir: PathBuf,
    delay_frames: usize,
    gain: f32,
    /// Variables FAKE_ST_* en plus (traitement brutal, sortie muette au debut, remplissage) ; elles l'emportent sur le retard et le gain.
    extra_environment: BTreeMap<String, String>,
}

impl Default for FakeStereoToolHarness {
    fn default() -> Self {
        Self::new(2400, 0.5, BTreeMap::new())
    }
}

impl FakeStereoToolHarness {
    pub fn new(delay_frames: usize, gain: f32, environment: BTreeMap<String, String>) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("radio-fake-st-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let harness = FakeStereoToolHarness {
            work_dir: std::env::temp_dir().join(name),
            delay_frames,
            gain,
            extra_environment: environment,
        };
        fs::create_dir_all(&harness.work_dir).expect("dossier de travail");
        harness.set_control("run");
        harness
    }

    pub fn work_dir(&self) -> &Path {
        &self.work_dir
    }

    pub fn delay_frames(&self) -> usize {
        self.delay_frames
    }

    pub fn gain(&self) -> f32 {
        self.gain
    }

    fn file(&self, name: &str) -> String {
        self.work_dir.join(name).to_string_lossy().into_owned()
    }

    /// « run », « stall » ou « crash » (relu par le faux toutes les 10 ms).
    pub fn set_control(&self, state: &str) {
        fs::write(self.file("control.txt"), state).expect("fichier de pilotage");
    }

    /// Lignes de commande recues par les instances successives (une liste d'arguments par demarrage).
    pub fn starts(&self) -> Vec<Vec<String>> {
        let log = fs::read_to_string(self.file("args.log")).unwrap_or_default();
        log.lines()
            .filter(|l| !l.is_empty())
            .map(|l| l.split('\u{1f}').map(str::to_owned).collect())
            .collect()
    }

    pub fn write_preset(&self, name: &str, content: &str) -> String {
        let path = self.file(name);
        fs::write(&path, content).expect("preset");
        path
    }

    pub fn launch(&self) -> StereoToolLaunch {
        self.launch_with(None, None, 0)
    }

    pub fn launch_with(&self, sts: Option<&str>, key: Option<&str>, web_port: i32) -> StereoToolLaunch {
        let mut environment: BTreeMap<String, String> = [
            ("FAKE_ST_DELAY_FRAMES", self.delay_frames.to_string()),
            ("FAKE_ST_GAIN", self.gain.to_string()),
            ("FAKE_ST_CONTROL", self.file("control.txt")),
            ("FAKE_ST_ARGS_LOG", self.file("args.log")),
        ]
        .map(|(name, value)| (name.to_owned(), value))
        .into();
        environment.extend(self.extra_environment.clone());
        StereoToolLaunch {
            low_latency_samples: 1024,
            environment,
            ..StereoToolLaunch::new(Self::locate(), sts.map(str::to_owned), key.map(str::to_owned), web_port)
        }
    }

    /// Programme du faux : l'exemple `fake_stereo_tool` construit par `cargo test` dans le meme dossier `target`, quelle que soit la
    /// profondeur des tests.
    pub fn locate() -> String {
        let test = std::env::current_exe().expect("programme de test");
        let name = format!("fake_stereo_tool{}", std::env::consts::EXE_SUFFIX);
        let program = test.ancestors().map(|dir| dir.join("examples").join(&name)).find(|p| p.is_file());
        program
            .expect("faux stereo_tool_cmd non construit : cargo build --example fake_stereo_tool")
            .to_string_lossy()
            .into_owned()
    }
}

impl Drop for FakeStereoToolHarness {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.work_dir);
    }
}

/// Source cadencee comme un bus d'antenne : des trames au rythme de l'horloge, signal deterministe fonction de l'index absolu (bruit module par
/// une enveloppe irreguliere, pour que la mesure de latence trouve un pic net). Droite = 0,8 × gauche.
pub struct ClockedTestSource {
    format: AudioFormat,
    start: Instant,
    produced: AtomicI64,
    mute: AtomicBool,
}

impl Default for ClockedTestSource {
    fn default() -> Self {
        Self::new(48000)
    }
}

impl ClockedTestSource {
    pub fn new(sample_rate: u32) -> Self {
        ClockedTestSource {
            format: AudioFormat::new(sample_rate, 2),
            start: Instant::now(),
            produced: AtomicI64::new(0),
            mute: AtomicBool::new(false),
        }
    }

    pub fn set_mute(&self, value: bool) {
        self.mute.store(value, Ordering::Release);
    }

    pub fn sample(n: i64) -> f32 {
        let segment = n / 2400; // 50 ms
        let amplitude = 0.05 + 0.45 * (hash(segment * 7919 + 13) % 1000) as f64 / 1000.0;
        (amplitude * unit(hash(n))) as f32
    }
}

impl PcmSource for ClockedTestSource {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn is_live(&self) -> bool {
        true
    }

    fn read(&self, destination: &mut [f32]) -> usize {
        let produced = self.produced.load(Ordering::Acquire);
        let due = (self.start.elapsed().as_nanos() * u128::from(self.format.sample_rate) / 1_000_000_000) as i64 - produced;
        let frames = due.clamp(0, destination.len() as i64 / 2);
        let mute = self.mute.load(Ordering::Acquire);
        for (n, frame) in (produced..produced + frames).zip(destination.as_chunks_mut::<2>().0) {
            let v = if mute { 0.0 } else { Self::sample(n) };
            *frame = [v, 0.8 * v];
        }
        self.produced.store(produced + frames, Ordering::Release);
        frames as usize * 2
    }
}

/// Lit une prise du routeur en continu (thread dedie) et garde le canal gauche.
pub struct OutputRecorder {
    left: Arc<Mutex<Vec<f32>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl OutputRecorder {
    pub fn new(source: Arc<dyn PcmSource>) -> Self {
        let left = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (kept, stopped) = (left.clone(), stop.clone());
        let thread = thread::spawn(move || {
            let mut buf = [0f32; 4096];
            while !stopped.load(Ordering::Acquire) {
                match source.read(&mut buf) {
                    0 => thread::sleep(Duration::from_millis(2)),
                    n => lock(&kept).extend(buf[..n].iter().step_by(2)),
                }
            }
        });
        OutputRecorder {
            left,
            stop,
            thread: Some(thread),
        }
    }

    pub fn count(&self) -> usize {
        lock(&self.left).len()
    }

    pub fn snapshot(&self) -> Vec<f32> {
        lock(&self.left).clone()
    }
}

impl Drop for OutputRecorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
