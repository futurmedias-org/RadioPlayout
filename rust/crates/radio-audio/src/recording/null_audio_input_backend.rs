use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use super::{AudioCaptureCallback, AudioInput, AudioInputBackend, AudioInputDeviceInfo, AudioInputSettings};
use crate::audio_format::{AudioApi, AudioFormat};
use crate::error::AudioError;
use crate::monotonic_clock::stopwatch;
use crate::sync::{ThreadPriority, TimerResolution, join_timeout, lock, spawn};

/// Generateur d'entree logicielle : remplit le bloc (frames * canaux) et retourne le nombre de
/// frames produites ; le reste du bloc est mis a zero par le backend. Appele sur le thread de capture logiciel.
pub type AudioInputGenerator = Arc<dyn Fn(&mut [f32], usize) -> usize + Send + Sync>;

/// Entree logicielle : cadence un callback de capture avec une horloge haute resolution, sans micro.
/// Le signal vient d'un generateur injectable (silence par defaut). Usage : tests, machines sans peripherique
/// d'entree, demonstration.
#[derive(Default)]
pub struct NullAudioInputBackend {
    generator: Mutex<Option<AudioInputGenerator>>,
}

impl NullAudioInputBackend {
    /// Livre du silence.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_generator(generator: impl Fn(&mut [f32], usize) -> usize + Send + Sync + 'static) -> Self {
        let backend = Self::new();
        backend.set_generator(Some(Arc::new(generator)));
        backend
    }

    /// Source du signal ; `None` = silence. Peut etre remplacee entre deux ouvertures.
    pub fn set_generator(&self, generator: Option<AudioInputGenerator>) {
        *lock(&self.generator) = generator;
    }
}

impl AudioInputBackend for NullAudioInputBackend {
    fn name(&self) -> &str {
        "Null (entree logicielle)"
    }

    fn enumerate_input_devices(&self) -> Vec<AudioInputDeviceInfo> {
        vec![AudioInputDeviceInfo {
            id: "null".to_owned(),
            name: "Entrée logicielle".to_owned(),
            api: AudioApi::Null,
            is_default: true,
            channels: 2,
            sample_rate: 48000,
        }]
    }

    fn open_input(
        &self,
        settings: &AudioInputSettings,
        callback: Arc<dyn AudioCaptureCallback>,
    ) -> Result<Arc<dyn AudioInput>, AudioError> {
        let rate = settings.format.sample_rate as usize;
        Ok(Arc::new(NullAudioInput {
            callback,
            generator: lock(&self.generator).clone(),
            format: settings.format,
            buffer_frames: (rate * settings.latency_ms.max(1) as usize / 1000).max(32),
            running: Arc::new(AtomicBool::new(false)),
            thread: Mutex::new(None),
        }))
    }
}

struct NullAudioInput {
    callback: Arc<dyn AudioCaptureCallback>,
    generator: Option<AudioInputGenerator>,
    format: AudioFormat,
    buffer_frames: usize,
    running: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl AudioInput for NullAudioInput {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn buffer_frames(&self) -> usize {
        self.buffer_frames
    }

    fn device_name(&self) -> &str {
        "Entrée logicielle"
    }

    fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    fn start(&self) -> Result<(), AudioError> {
        let mut thread = lock(&self.thread);
        if self.running.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let (callback, generator, running) = (self.callback.clone(), self.generator.clone(), self.running.clone());
        let (format, buffer_frames) = (self.format, self.buffer_frames);
        let started = spawn("NullAudioInput", ThreadPriority::Highest, move || {
            capture_loop(&*callback, generator.as_ref(), &running, format, buffer_frames)
        });
        match started {
            Ok(handle) => {
                *thread = Some(handle);
                Ok(())
            }
            Err(e) => {
                self.running.store(false, Ordering::SeqCst);
                Err(AudioError::io("Démarrage de l'entrée logicielle impossible", e))
            }
        }
    }

    fn stop(&self) {
        let mut thread = lock(&self.thread);
        self.running.store(false, Ordering::SeqCst);
        if let Some(handle) = thread.take() {
            let _ = join_timeout(handle, Duration::from_secs(2));
        }
    }
}

impl Drop for NullAudioInput {
    fn drop(&mut self) {
        self.stop();
    }
}

fn capture_loop(
    callback: &dyn AudioCaptureCallback,
    generator: Option<&AudioInputGenerator>,
    running: &AtomicBool,
    format: AudioFormat,
    buffer_frames: usize,
) {
    let _timer = TimerResolution::one_millisecond();
    let mut buffer = vec![0f32; buffer_frames * format.channels];
    let period_ticks = buffer_frames as i64 * stopwatch::FREQUENCY / i64::from(format.sample_rate);
    let mut next = stopwatch::timestamp();
    while running.load(Ordering::Relaxed) {
        let produced = generator.map_or(0, |generate| {
            catch_unwind(AssertUnwindSafe(|| generate(&mut buffer, buffer_frames)))
                .unwrap_or(0)
                .min(buffer_frames)
        });
        buffer[produced * format.channels..].fill(0.0);
        // Le callback a echoue : on ne tue pas le flux.
        let _ = catch_unwind(AssertUnwindSafe(|| callback.capture(&buffer, buffer_frames)));

        next += period_ticks;
        // Attente hybride : sommeil grossier puis attente active sur la derniere milliseconde.
        while running.load(Ordering::Relaxed) {
            let remaining = next - stopwatch::timestamp();
            if remaining <= 0 {
                break;
            }
            if remaining > stopwatch::FREQUENCY / 1000 {
                std::thread::sleep(Duration::from_millis(1));
            } else {
                for _ in 0..50 {
                    std::hint::spin_loop();
                }
            }
        }
        // Tres en retard (debugger, machine saturee) : on ne rattrape pas en rafale.
        let now = stopwatch::timestamp();
        if now - next > period_ticks * 4 {
            next = now;
        }
    }
}
