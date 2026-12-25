//! Capture WASAPI partagee, pilotee par evenement (`WasapiCapture` de NAudio).

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use radio_audio::AudioError;

use super::core_audio::{AUTO_CONVERT, AudioClient, DeviceError, EVENT_CALLBACK, REFTIMES_PER_MS, ShareMode};
use super::wave_format::WaveFormat;
use crate::lock;

/// Ce qui recoit la capture, sur son thread.
pub(crate) trait CaptureSink: Send {
    /// Au depart, sur le thread de controle : aucun bloc ne depassera `max_bytes`.
    fn prepare(&mut self, max_bytes: usize);
    /// Un bloc, peut-etre vide.
    fn data(&mut self, data: &[u8]);
    /// La capture est finie ; `error` : ce qui l'a arretee, sauf arret demande.
    fn stopped(&mut self, error: Option<DeviceError>);
}

const STOPPED: u8 = 0;
const STARTING: u8 = 1;
const CAPTURING: u8 = 2;
const STOPPING: u8 = 3;

pub(crate) struct WasapiCapture {
    client: Arc<dyn AudioClient>,
    format: WaveFormat,
    buffer_ms: u32,
    state: Arc<AtomicU8>,
    control: Mutex<Control>,
    sink: Arc<Mutex<dyn CaptureSink>>,
}

#[derive(Default)]
struct Control {
    /// Taille du tampon de reception, une fois le client initialise.
    record_bytes: Option<usize>,
    thread: Option<JoinHandle<()>>,
}

impl WasapiCapture {
    /// Le flux n'est initialise qu'au premier depart. `format` : le format de mixage de `client`.
    pub fn new(client: Arc<dyn AudioClient>, format: WaveFormat, buffer_ms: u32, sink: Arc<Mutex<dyn CaptureSink>>) -> Self {
        WasapiCapture {
            client,
            format,
            buffer_ms,
            state: Arc::new(AtomicU8::new(STOPPED)),
            control: Mutex::default(),
            sink,
        }
    }

    fn initialize(&self, control: &mut Control) -> Result<usize, DeviceError> {
        if let Some(bytes) = control.record_bytes {
            return Ok(bytes);
        }
        let duration = i64::from(self.buffer_ms) * REFTIMES_PER_MS;
        self.client
            .initialize(ShareMode::Shared, EVENT_CALLBACK | AUTO_CONVERT, duration, 0, &self.format)?;
        self.client.set_event()?;
        let bytes = self.client.buffer_size()? * self.format.bytes_per_frame();
        control.record_bytes = Some(bytes);
        Ok(bytes)
    }

    /// Demarre la capture, apres la fin de la precedente si un arret est demande : `stop` ne l'attend pas. (NAudio refusait ce depart, et tous
    /// les suivants apres un depart rate.)
    pub fn start(&self) -> Result<(), AudioError> {
        let mut control = lock(&self.control);
        // Depuis le callback, on attendrait son propre thread.
        let ending = self.state.load(Ordering::SeqCst) != CAPTURING;
        if let Some(previous) = control.thread.take_if(|t| ending && t.thread().id() != std::thread::current().id()) {
            // Une panique du thread de capture a deja mis fin au flux.
            let _ = previous.join();
            self.state.store(STOPPED, Ordering::SeqCst);
        }
        if self
            .state
            .compare_exchange(STOPPED, STARTING, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(AudioError::InvalidOperation("Previous recording still in progress".to_owned()));
        }
        let started = self.spawn(&mut control);
        if started.is_err() {
            self.state.store(STOPPED, Ordering::SeqCst);
        }
        started
    }

    fn spawn(&self, control: &mut Control) -> Result<(), AudioError> {
        let record_bytes = self.initialize(control)?;
        lock(&self.sink).prepare(record_bytes);
        let buffer = vec![0; record_bytes];
        let (client, state, sink) = (self.client.clone(), self.state.clone(), self.sink.clone());
        let sample_rate = self.format.sample_rate;
        let bytes_per_frame = self.format.bytes_per_frame();
        let thread = std::thread::Builder::new().name("wasapi-capture".to_owned()).spawn(move || {
            let mut sink = lock(&sink);
            let mut recorder = Recorder {
                client: &*client,
                buffer,
                bytes_per_frame,
            };
            let recorded = recorder.record(sample_rate, &state, &mut *sink);
            // Un depart demande a partir d'ici attend la fin de ce thread.
            state.store(STOPPING, Ordering::SeqCst);
            // Peripherique perdu : l'arret echoue aussi, et n'apprend rien de plus que la premiere erreur.
            let stopped = client.stop();
            sink.stopped(recorded.and(stopped).err());
            drop(sink);
            state.store(STOPPED, Ordering::SeqCst);
        })?;
        control.thread = Some(thread);
        Ok(())
    }

    /// Demande l'arret, sans l'attendre.
    pub fn stop(&self) {
        // Une seule des deux transitions a lieu : un arret deja fini reste fini.
        for from in [STARTING, CAPTURING] {
            let _ = self.state.compare_exchange(from, STOPPING, Ordering::SeqCst, Ordering::SeqCst);
        }
    }
}

impl Drop for WasapiCapture {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = lock(&self.control).thread.take() {
            // Une panique du thread de capture a deja mis fin au flux.
            let _ = thread.join();
        }
    }
}

struct Recorder<'a> {
    client: &'a dyn AudioClient,
    buffer: Vec<u8>,
    bytes_per_frame: usize,
}

impl Recorder<'_> {
    fn record(&mut self, sample_rate: u32, state: &AtomicU8, sink: &mut dyn CaptureSink) -> Result<(), DeviceError> {
        let frames = self.client.buffer_size()?;
        let duration = (10_000_000.0 * frames as f64 / f64::from(sample_rate)) as i64;
        let wait_ms = u32::try_from(duration.saturating_mul(3) / REFTIMES_PER_MS).unwrap_or(u32::MAX);
        self.client.open_capture()?;
        self.client.start()?;
        // Un arret demande juste apres le depart n'est pas efface.
        let _ = state.compare_exchange(STARTING, CAPTURING, Ordering::SeqCst, Ordering::SeqCst);
        while state.load(Ordering::SeqCst) == CAPTURING {
            self.client.wait_event(wait_ms);
            if state.load(Ordering::SeqCst) != CAPTURING {
                break;
            }
            self.read_packets(sink)?;
        }
        Ok(())
    }

    /// Reunit les blocs en attente et les livre d'un coup.
    fn read_packets(&mut self, sink: &mut dyn CaptureSink) -> Result<(), DeviceError> {
        let Recorder {
            client,
            buffer,
            bytes_per_frame,
        } = self;
        let mut filled = 0;
        while client.next_packet_size()? != 0 {
            client.read_packet(&mut |packet| {
                let bytes = packet.frames * *bytes_per_frame;
                // Le pilote peut livrer plus que prevu : ce qui est deja la part d'abord.
                if buffer.len() - filled < bytes && filled > 0 {
                    sink.data(&buffer[..filled]);
                    filled = 0;
                }
                let Some(target) = buffer.get_mut(filled..filled + bytes) else {
                    return Err(DeviceError::new("Bloc de capture plus grand que le tampon du pilote."));
                };
                match packet.data {
                    Some(data) => target.copy_from_slice(&data[..bytes]),
                    None => target.fill(0),
                }
                filled += bytes;
                Ok(())
            })?;
        }
        sink.data(&buffer[..filled]);
        Ok(())
    }
}
