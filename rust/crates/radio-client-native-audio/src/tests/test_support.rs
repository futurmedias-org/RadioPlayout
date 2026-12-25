use std::cell::Cell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use radio_audio::recording::AudioCaptureCallback;
use radio_audio::{AudioError, AudioRenderCallback};

use super::alloc_counter::heap_total;
use crate::MiniaudioLibrary;

/// Binaire livre dans le depot pour ce systeme.
const RUNTIME: Option<&str> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some("win-x64")
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    Some("osx-arm64")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")) {
    Some("linux-x64")
} else {
    None
};

/// La bibliotheque native est-elle livree pour ce systeme ? Sinon les tests natifs s'ignorent, en le disant. La ou elle est livree, un echec
/// de chargement est un echec du test.
pub(crate) fn native_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let Some(runtime) = RUNTIME else {
            eprintln!("radioaudio n'est pas livree pour ce systeme : tests natifs ignores.");
            return false;
        };
        let runtimes = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../src/Client/Radio.Client.NativeAudio/runtimes");
        MiniaudioLibrary::search_in(runtimes.join(runtime).join("native"));
        MiniaudioLibrary::ensure_loaded().expect("la bibliotheque livree se charge");
        true
    })
}

/// Sort du test si la bibliotheque n'est pas livree pour ce systeme.
macro_rules! require_native {
    () => {
        if !crate::tests::test_support::native_available() {
            return;
        }
    };
}
pub(crate) use require_native;

pub(crate) const FIVE_SECONDS: Duration = Duration::from_secs(5);
pub(crate) const TEN_SECONDS: Duration = Duration::from_secs(10);

/// Attend une condition (pas de sommeil fixe : on sonde toutes les 5 ms jusqu'au delai).
pub(crate) fn wait_until(timeout: Duration, condition: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    condition()
}

/// L'erreur d'une ouverture qui doit echouer.
#[track_caller]
pub(crate) fn refused<T>(result: Result<T, AudioError>) -> AudioError {
    match result {
        Ok(_) => panic!("aurait du etre refuse"),
        Err(e) => e,
    }
}

pub(crate) const CAPACITY: usize = 512;

/// Mesures d'un callback, dans des tableaux pre-alloues : a l'entree de chaque bloc, le nombre d'appels au tas deja faits par le thread
/// courant, le thread, et la taille du bloc.
pub(crate) struct Probe {
    count: AtomicUsize,
    heap: Box<[AtomicU64]>,
    threads: Box<[AtomicU64]>,
    frames: Box<[AtomicUsize]>,
    samples: Box<[AtomicUsize]>,
    peak: AtomicU32,
    /// Paniquer dans le callback (le flux doit continuer).
    pub panics: AtomicBool,
    /// Allouer a chaque bloc : temoin que la mesure voit bien une allocation sur le thread du pilote.
    pub allocates: AtomicBool,
}

fn table<T: Default>() -> Box<[T]> {
    std::iter::repeat_with(T::default).take(CAPACITY).collect()
}

/// Numero du thread courant, sans allocation.
fn thread_number() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    thread_local!(static NUMBER: Cell<u64> = const { Cell::new(0) });
    NUMBER.with(|n| {
        if n.get() == 0 {
            n.set(NEXT.fetch_add(1, Ordering::Relaxed));
        }
        n.get()
    })
}

impl Probe {
    pub fn new() -> Self {
        Probe {
            count: AtomicUsize::new(0),
            heap: table(),
            threads: table(),
            frames: table(),
            samples: table(),
            peak: AtomicU32::new(0),
            panics: AtomicBool::new(false),
            allocates: AtomicBool::new(false),
        }
    }

    pub fn count(&self) -> usize {
        self.count.load(Ordering::Acquire)
    }

    fn recorded(&self) -> usize {
        self.count().min(CAPACITY)
    }

    pub fn frames(&self) -> Vec<usize> {
        self.frames[..self.recorded()].iter().map(|v| v.load(Ordering::Relaxed)).collect()
    }

    pub fn samples(&self) -> Vec<usize> {
        self.samples[..self.recorded()].iter().map(|v| v.load(Ordering::Relaxed)).collect()
    }

    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak.load(Ordering::Relaxed))
    }

    /// Appels au tas (allocations et liberations) du thread du pilote entre deux blocs, qui doivent venir du meme thread.
    #[track_caller]
    pub fn heap_calls_between(&self, first: usize, last: usize) -> u64 {
        let thread = |i: usize| self.threads[i].load(Ordering::Relaxed);
        assert!((first..=last).all(|i| thread(i) == thread(first)), "un seul thread de pilote");
        self.heap[last].load(Ordering::Relaxed) - self.heap[first].load(Ordering::Relaxed)
    }

    pub fn last_recorded(&self) -> usize {
        self.recorded() - 1
    }

    fn record(&self, samples: usize, frames: usize) {
        let i = self.count.load(Ordering::Relaxed);
        if i < CAPACITY {
            let calls = heap_total();
            self.heap[i].store(calls.allocations + calls.frees, Ordering::Relaxed);
            self.threads[i].store(thread_number(), Ordering::Relaxed);
            self.frames[i].store(frames, Ordering::Relaxed);
            self.samples[i].store(samples, Ordering::Relaxed);
        }
        self.count.store(i + 1, Ordering::Release);
        if self.allocates.load(Ordering::Relaxed) {
            drop(std::hint::black_box(Box::new([0u8; 64])));
        }
        if self.panics.load(Ordering::Relaxed) {
            // Sans le message de la panique : elle est voulue.
            std::panic::resume_unwind(Box::new("callback en panne (test)"));
        }
    }
}

/// Rendu instrumente ; delegue au rendu reel ou rend du silence.
pub(crate) struct RenderProbe {
    pub probe: Probe,
    inner: Option<Arc<dyn AudioRenderCallback>>,
}

impl RenderProbe {
    pub fn new() -> Arc<Self> {
        Arc::new(RenderProbe {
            probe: Probe::new(),
            inner: None,
        })
    }

    pub fn around(inner: Arc<dyn AudioRenderCallback>) -> Arc<Self> {
        Arc::new(RenderProbe {
            probe: Probe::new(),
            inner: Some(inner),
        })
    }
}

impl std::ops::Deref for RenderProbe {
    type Target = Probe;
    fn deref(&self) -> &Probe {
        &self.probe
    }
}

impl AudioRenderCallback for RenderProbe {
    fn render(&self, interleaved: &mut [f32], frames: usize) {
        self.probe.record(interleaved.len(), frames);
        match &self.inner {
            Some(inner) => inner.render(interleaved, frames),
            None => interleaved.fill(0.0),
        }
    }
}

/// Capture instrumentee, avec la plus grande valeur absolue recue.
pub(crate) struct CaptureProbe {
    pub probe: Probe,
}

impl CaptureProbe {
    pub fn new() -> Arc<Self> {
        Arc::new(CaptureProbe { probe: Probe::new() })
    }
}

impl std::ops::Deref for CaptureProbe {
    type Target = Probe;
    fn deref(&self) -> &Probe {
        &self.probe
    }
}

impl AudioCaptureCallback for CaptureProbe {
    fn capture(&self, interleaved: &[f32], frames: usize) {
        let peak = interleaved.iter().fold(self.probe.peak(), |peak, v| peak.max(v.abs()));
        self.probe.peak.store(peak.to_bits(), Ordering::Relaxed);
        self.probe.record(interleaved.len(), frames);
    }
}
