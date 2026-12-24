use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use super::{AudioBackend, AudioOutput, AudioRenderCallback};
use crate::audio_format::{AudioApi, AudioDeviceInfo, AudioFormat, AudioOutputSettings};
use crate::error::AudioError;
use crate::monotonic_clock::stopwatch;
use crate::sync::{ThreadPriority, TimerResolution, join_timeout, lock, spawn};

/// Recoit chaque bloc rendu : echantillons entrelaces, nombre de frames.
pub type RenderedBlockTap = Arc<dyn Fn(&[f32], usize) + Send + Sync>;

/// Sortie logicielle : cadence le moteur avec une horloge haute resolution, sans carte son.
/// Usage : machine d'encodage sans peripherique, tests d'integration, tests d'endurance headless.
#[derive(Default)]
pub struct NullAudioBackend {
    tap: Mutex<Option<RenderedBlockTap>>,
}

impl NullAudioBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Optionnel : recoit chaque bloc rendu (tests, encodeur). Vaut pour les sorties ouvertes ensuite.
    pub fn set_tap(&self, tap: Option<RenderedBlockTap>) {
        *lock(&self.tap) = tap;
    }
}

impl AudioBackend for NullAudioBackend {
    fn name(&self) -> &str {
        "Null (horloge logicielle)"
    }

    fn enumerate_output_devices(&self) -> Vec<AudioDeviceInfo> {
        vec![AudioDeviceInfo {
            id: "null".to_owned(),
            name: "Sortie logicielle".to_owned(),
            api: AudioApi::Null,
            is_default: true,
            channels: 0,
        }]
    }

    fn open_output(
        &self,
        settings: &AudioOutputSettings,
        callback: Arc<dyn AudioRenderCallback>,
    ) -> Result<Arc<dyn AudioOutput>, AudioError> {
        let rate = settings.format.sample_rate as usize;
        Ok(Arc::new(NullAudioOutput {
            callback,
            tap: lock(&self.tap).clone(),
            format: settings.format,
            buffer_frames: (rate * settings.latency_ms as usize / 1000).max(32),
            running: Arc::new(AtomicBool::new(false)),
            thread: Mutex::new(None),
        }))
    }
}

struct NullAudioOutput {
    callback: Arc<dyn AudioRenderCallback>,
    tap: Option<RenderedBlockTap>,
    format: AudioFormat,
    buffer_frames: usize,
    running: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl AudioOutput for NullAudioOutput {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn buffer_frames(&self) -> usize {
        self.buffer_frames
    }

    fn effective_api(&self) -> AudioApi {
        AudioApi::Null
    }

    fn device_name(&self) -> &str {
        "Sortie logicielle"
    }

    fn start(&self) -> Result<(), AudioError> {
        let mut thread = lock(&self.thread);
        if self.running.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let (callback, tap, running) = (self.callback.clone(), self.tap.clone(), self.running.clone());
        let (format, buffer_frames) = (self.format, self.buffer_frames);
        let started = spawn("NullAudioOutput", ThreadPriority::Highest, move || {
            render_loop(&*callback, tap.as_ref(), &running, format, buffer_frames)
        });
        match started {
            Ok(handle) => {
                *thread = Some(handle);
                Ok(())
            }
            Err(e) => {
                self.running.store(false, Ordering::SeqCst);
                Err(AudioError::io("Démarrage de la sortie logicielle impossible", e))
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

impl Drop for NullAudioOutput {
    fn drop(&mut self) {
        self.stop();
    }
}

fn render_loop(
    callback: &dyn AudioRenderCallback,
    tap: Option<&RenderedBlockTap>,
    running: &AtomicBool,
    format: AudioFormat,
    buffer_frames: usize,
) {
    let _timer = TimerResolution::one_millisecond();
    let mut buffer = vec![0f32; buffer_frames * format.channels];
    let period_ticks = buffer_frames as i64 * stopwatch::FREQUENCY / i64::from(format.sample_rate);
    let mut next = stopwatch::timestamp();
    while running.load(Ordering::Relaxed) {
        callback.render(&mut buffer, buffer_frames);
        if let Some(tap) = tap {
            tap(&buffer, buffer_frames);
        }
        next += period_ticks;
        // Un seul sommeil par bloc, sans attente active : l'echeance est absolue, partir jusqu'a 1 ms en avance ne derive donc pas, et chaque
        // abonne a plusieurs blocs de marge. Mille reveils et une attente active par seconde coutaient 4 % d'un coeur par station, meme muette.
        let sleep_ms = (next - stopwatch::timestamp()) * 1000 / stopwatch::FREQUENCY;
        if sleep_ms > 0 && running.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(sleep_ms as u64));
        }
        // Si nous sommes tres en retard (debugger, machine saturee), on ne rattrape pas en rafale.
        let now = stopwatch::timestamp();
        if now - next > period_ticks * 4 {
            next = now;
        }
    }
}
