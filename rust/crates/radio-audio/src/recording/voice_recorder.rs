use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use super::{
    AudioCaptureCallback, AudioInput, AudioInputBackend, AudioInputSettings, VoiceProcessor, VoiceProcessorSettings, WavSampleFormat,
    WavWriter,
};
use crate::audio_format::AudioFormat;
use crate::buffers::{RingConsumer, RingProducer, SpscRingBuffer, next_power_of_two};
use crate::error::AudioError;
use crate::mixing::DspStage;
use crate::sync::{AtomicF32, RtExclusive, ThreadPriority, join_timeout, lock, spawn};
use crate::time_span::TimeSpan;

/// Resultat d'un enregistrement termine : fichier WAV finalise au chemin final. Les silences sont mesures sur le signal
/// ecrit (apres traitement) au seuil [`VoiceRecorder::SILENCE_THRESHOLD_DBFS`]. Si rien ne depasse le seuil,
/// `leading_silence_ms` = `duration_ms` et `trailing_silence_ms` = 0. `dropped_frames` : frames perdues faute de place dans la file
/// (disque trop lent), 0 en fonctionnement normal.
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceRecordingResult {
    pub file_path: PathBuf,
    pub duration_ms: i32,
    pub leading_silence_ms: i32,
    pub trailing_silence_ms: i32,
    pub peak_dbfs: f64,
    pub format: AudioFormat,
    pub dropped_frames: i64,
}

/// Options de construction d'un [`VoiceRecorder`].
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceRecorderOptions {
    pub processing: VoiceProcessorSettings,
    pub sample_format: WavSampleFormat,
    /// Profondeur de la file entre la capture et le disque.
    pub queue_seconds: f64,
}

impl Default for VoiceRecorderOptions {
    fn default() -> Self {
        VoiceRecorderOptions {
            processing: VoiceProcessorSettings::DEFAULT,
            sample_format: WavSampleFormat::Pcm24,
            queue_seconds: 4.0,
        }
    }
}

const CHUNK_FRAMES: usize = 4096;
const WRITER_JOIN_LIMIT: Duration = Duration::from_secs(10);

/// Enregistreur de voix : entree audio -> [`VoiceProcessor`] -> [`WavWriter`].
/// Trois contextes : le thread de capture du pilote (traitement en place, depot dans un anneau SPSC, jamais d'E/S),
/// un thread d'ecriture par enregistrement (lit l'anneau, mesure, ecrit le disque), et le thread de controle
/// ([`start`](Self::start) / [`stop`](Self::stop) / [`abort`](Self::abort)). L'entree est ouverte et demarree des la construction : les
/// niveaux ([`input_peak_dbfs`](Self::input_peak_dbfs), [`gate_open`](Self::gate_open)) sont vivants avant meme d'enregistrer, pour regler
/// le micro.
/// Meme forme que le contrat d'enregistreur de l'automation (adapte cote client, ce crate ne dependant pas de l'automation).
pub struct VoiceRecorder {
    core: Arc<CaptureCore>,
    input: Arc<dyn AudioInput>,
    sample_format: WavSampleFormat,
    control: Mutex<Control>,
    /// Chemin de l'enregistrement en cours, lisible sans attendre un `stop` en train de vider la file.
    current_file: Mutex<Option<PathBuf>>,
}

/// Partage capture <-> controle : ce que le pilote d'entree tient.
struct CaptureCore {
    format: AudioFormat,
    processor: Arc<VoiceProcessor>,
    capture: RtExclusive<CaptureState>,
    recording: AtomicBool,
    captured_frames: AtomicI64,
    dropped_frames: AtomicI64,
    /// Crete du signal traite depuis le dernier `take_peak` : lue par l'interface a 25 Hz pour l'onde en direct.
    peak_since_read: AtomicF32,
}

/// Etat du thread de capture.
struct CaptureState {
    producer: RingProducer<f32>,
    scratch: Vec<f32>,
}

#[derive(Default)]
struct Control {
    /// Sortie de l'anneau, au repos ; pendant un enregistrement, c'est le thread d'ecriture qui la tient.
    consumer: Option<RingConsumer<f32>>,
    session: Option<Session>,
    /// Thread d'ecriture jamais revenu (disque bloque) : il rendra l'anneau s'il finit un jour.
    stuck: Option<JoinHandle<WriterOutcome>>,
    disposed: bool,
}

struct Session {
    thread: JoinHandle<WriterOutcome>,
    drain_and_exit: Arc<AtomicBool>,
    path: PathBuf,
}

/// Ce que le thread d'ecriture rend en finissant.
struct WriterOutcome {
    consumer: RingConsumer<f32>,
    writer: WavWriter,
    error: Option<AudioError>,
    measure: SignalMeasure,
}

impl AudioCaptureCallback for CaptureCore {
    fn capture(&self, interleaved: &[f32], frames: usize) {
        // Se declare en capture avant de lire `recording` : voir `shutdown_writer`.
        let Some(mut state) = self.capture.try_enter() else { return };
        let CaptureState { producer, scratch } = &mut *state;
        let channels = self.format.channels;
        let samples = interleaved.len().min(frames * channels);
        for source in interleaved[..samples].chunks(CHUNK_FRAMES * channels) {
            let chunk = &mut scratch[..source.len()];
            chunk.copy_from_slice(source);
            let n = source.len() / channels;
            let _ = self.processor.process(chunk, n); // seule panne possible : occupe ; le son passe alors sans traitement
            self.accumulate_peak(chunk);
            if self.recording.load(Ordering::SeqCst) {
                let counter = if producer.try_write(chunk) {
                    &self.captured_frames
                } else {
                    &self.dropped_frames
                };
                counter.fetch_add(n as i64, Ordering::AcqRel);
            }
        }
    }
}

impl CaptureCore {
    /// Max des |echantillons| du bloc traite, fusionne sans verrou ni allocation.
    fn accumulate_peak(&self, chunk: &[f32]) {
        let mut max = 0f32;
        for v in chunk {
            let a = v.abs();
            if a > max {
                max = a;
            }
        }
        self.peak_since_read.accumulate_max(max);
    }
}

impl VoiceRecorder {
    pub const SILENCE_THRESHOLD_DBFS: f64 = -50.0;

    /// Ouvre et demarre l'entree. Peripherique absent : erreur ici, explicite.
    pub fn new(backend: &dyn AudioInputBackend, settings: &AudioInputSettings, options: VoiceRecorderOptions) -> Result<Self, AudioError> {
        let format = settings.format;
        let processor = Arc::new(VoiceProcessor::new(options.processing));
        processor.prepare(format);
        let queue_frames = (options.queue_seconds * f64::from(format.sample_rate)).max(1.0) as usize;
        let ring = SpscRingBuffer::new(next_power_of_two(queue_frames * format.channels))?;
        let (producer, consumer) = ring.split();
        let core = Arc::new(CaptureCore {
            format,
            processor,
            capture: RtExclusive::new(CaptureState {
                producer,
                scratch: vec![0.0; CHUNK_FRAMES * format.channels],
            }),
            recording: AtomicBool::new(false),
            captured_frames: AtomicI64::new(0),
            dropped_frames: AtomicI64::new(0),
            peak_since_read: AtomicF32::new(0.0),
        });
        let input = backend.open_input(settings, core.clone())?;
        if let Err(e) = input.start() {
            input.dispose(); // demarrage refuse : on ne laisse pas une entree ouverte derriere l'erreur
            return Err(e);
        }
        Ok(VoiceRecorder {
            core,
            input,
            sample_format: options.sample_format,
            control: Mutex::new(Control {
                consumer: Some(consumer),
                ..Control::default()
            }),
            current_file: Mutex::new(None),
        })
    }

    pub fn format(&self) -> AudioFormat {
        self.core.format
    }

    pub fn processor(&self) -> &Arc<VoiceProcessor> {
        &self.core.processor
    }

    pub fn input(&self) -> &Arc<dyn AudioInput> {
        &self.input
    }

    pub fn is_recording(&self) -> bool {
        self.core.recording.load(Ordering::Acquire)
    }

    /// Duree capturee depuis `start` (frames deposees dans la file).
    pub fn elapsed(&self) -> TimeSpan {
        self.format()
            .duration_from_frames(self.core.captured_frames.load(Ordering::Acquire))
    }

    pub fn input_peak_dbfs(&self) -> f64 {
        self.core.processor.peak_dbfs()
    }

    pub fn gain_reduction_db(&self) -> f64 {
        self.core.processor.gain_reduction_db()
    }

    pub fn gate_open(&self) -> bool {
        self.core.processor.gate_open()
    }

    pub fn dropped_frames(&self) -> i64 {
        self.core.dropped_frames.load(Ordering::Acquire)
    }

    pub fn current_file_path(&self) -> Option<PathBuf> {
        lock(&self.current_file).clone()
    }

    /// Crete lineaire (0..1) du signal traite (ce qui est ecrit dans le fichier) depuis le dernier appel, puis remise a zero.
    /// Un lecteur unique (l'interface, a chaque tic) : la forme d'onde en direct ne rate aucune crete entre deux tics, contrairement
    /// a [`input_peak_dbfs`](Self::input_peak_dbfs) qui est la valeur du dernier bloc capture. Vivante des l'ouverture de l'entree,
    /// enregistrement ou non.
    pub fn take_peak(&self) -> f32 {
        self.core.peak_since_read.swap(0.0)
    }

    // ------------------------------------------------------------------
    // Controle
    // ------------------------------------------------------------------

    pub fn start(&self, file_path: impl AsRef<Path>) -> Result<(), AudioError> {
        let mut control = lock(&self.control);
        if control.disposed {
            return Err(AudioError::Disposed("VoiceRecorder"));
        }
        if control.session.is_some() {
            return Err(AudioError::InvalidOperation("Un enregistrement est déjà en cours.".to_owned()));
        }
        control.recover_stuck_writer();
        if control.consumer.is_none() {
            return Err(AudioError::InvalidOperation(
                "L'écriture de l'enregistrement précédent n'est pas terminée.".to_owned(),
            ));
        }

        // Entree arretee (peripherique tombe) : on la relance AVANT de creer le fichier et le thread d'ecriture,
        // sinon un echec ici laisserait un .tmp ouvert et un thread consommateur orphelin sur l'anneau.
        if !self.input.is_running() {
            self.input.start()?;
        }

        let writer = WavWriter::create(file_path, self.format(), self.sample_format)?; // erreur disque : ici, avant tout demarrage
        let path = writer.path().to_path_buf();
        let Some(mut consumer) = control.consumer.take() else {
            return Ok(());
        };
        consumer.clear(); // producteur inactif (`recording` faux depuis le dernier arret)
        self.core.captured_frames.store(0, Ordering::Release);
        self.core.dropped_frames.store(0, Ordering::Release);

        let drain_and_exit = Arc::new(AtomicBool::new(false));
        let drain = drain_and_exit.clone();
        // Le thread recoit l'anneau et le fichier par une boite : s'il ne demarre pas, on les reprend.
        let handover = Arc::new(Mutex::new(Some((consumer, writer))));
        let taken = handover.clone();
        let started = spawn("VoiceRecorder-Writer", ThreadPriority::AboveNormal, move || {
            let (consumer, writer) = lock(&taken).take().expect("remis par start");
            writer_loop(consumer, writer, &drain)
        });
        match started {
            Ok(thread) => {
                *lock(&self.current_file) = Some(path.clone());
                control.session = Some(Session {
                    thread,
                    drain_and_exit,
                    path,
                });
                self.core.recording.store(true, Ordering::SeqCst);
                Ok(())
            }
            Err(e) => {
                if let Some((consumer, mut writer)) = lock(&handover).take() {
                    writer.abort();
                    control.consumer = Some(consumer);
                }
                Err(AudioError::io("Démarrage du thread d'écriture impossible", e))
            }
        }
    }

    /// Arrete, finalise le fichier et retourne les mesures. Erreur si rien n'est en cours.
    pub fn stop(&self) -> Result<VoiceRecordingResult, AudioError> {
        let mut control = lock(&self.control);
        let Some(session) = control.session.take() else {
            return Err(AudioError::InvalidOperation("Aucun enregistrement en cours.".to_owned()));
        };
        let path = session.path.clone();
        let failed = |source| AudioError::io(format!("Écriture du fichier « {} » impossible", path.display()), source);
        let Some((mut writer, error, measure)) = self.shutdown_writer(&mut control, session) else {
            return Err(failed(io::Error::new(
                io::ErrorKind::TimedOut,
                "le thread d'écriture ne répond plus",
            )));
        };
        if let Some(error) = error {
            writer.abort();
            return Err(failed(match error {
                AudioError::Io { source, .. } => source,
                other => io::Error::other(other),
            }));
        }

        let frames = writer.frames_written();
        writer.close()?;

        let to_ms = |frames: i64| (frames as f64 * 1000.0 / f64::from(self.format().sample_rate)).round_ties_even() as i32;
        let duration_ms = to_ms(frames);
        let (leading_silence_ms, trailing_silence_ms) = match measure.loud {
            None => (duration_ms, 0),
            Some((first, last)) => (to_ms(first), to_ms((frames - last - 1).max(0))),
        };
        Ok(VoiceRecordingResult {
            file_path: writer.path().to_path_buf(),
            duration_ms,
            leading_silence_ms,
            trailing_silence_ms,
            peak_dbfs: if measure.peak <= 0.0 {
                f64::NEG_INFINITY
            } else {
                20.0 * f64::from(measure.peak).log10()
            },
            format: self.format(),
            dropped_frames: self.dropped_frames(),
        })
    }

    /// Abandonne l'enregistrement en cours : aucun fichier n'apparait au chemin final. Sans effet si rien n'est en cours.
    pub fn abort(&self) {
        self.abort_session(&mut lock(&self.control));
    }

    fn abort_session(&self, control: &mut Control) {
        if let Some(session) = control.session.take()
            && let Some((mut writer, _, _)) = self.shutdown_writer(control, session)
        {
            writer.abort();
        }
    }

    /// Coupe le producteur, attend la fin du callback en cours, laisse le thread d'ecriture vider la file et le rejoint.
    /// `None` : il ne revient pas (disque bloque).
    fn shutdown_writer(&self, control: &mut Control, session: Session) -> Option<(WavWriter, Option<AudioError>, SignalMeasure)> {
        // Barriere complete (store-load) : le callback se declare en capture puis lit `recording` ; ici on ecrit
        // `recording` puis on attend la sortie du callback. Le tout en `SeqCst` (voir `RtExclusive`).
        self.core.recording.store(false, Ordering::SeqCst);
        self.core.capture.wait_idle();
        session.drain_and_exit.store(true, Ordering::Release);
        *lock(&self.current_file) = None;
        match join_timeout(session.thread, WRITER_JOIN_LIMIT) {
            Ok(Ok(outcome)) => {
                control.consumer = Some(outcome.consumer);
                Some((outcome.writer, outcome.error, outcome.measure))
            }
            Ok(Err(_)) => None, // panique du thread d'ecriture : l'anneau est perdu avec lui
            Err(thread) => {
                control.stuck = Some(thread);
                None
            }
        }
    }

    /// Abandonne l'enregistrement en cours et ferme l'entree. Sans effet la seconde fois.
    pub fn dispose(&self) {
        let mut control = lock(&self.control);
        if std::mem::replace(&mut control.disposed, true) {
            return;
        }
        self.abort_session(&mut control);
        self.input.stop();
        self.input.dispose();
    }
}

impl Drop for VoiceRecorder {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl Control {
    fn recover_stuck_writer(&mut self) {
        if let Some(thread) = self.stuck.take() {
            match join_timeout(thread, Duration::ZERO) {
                Ok(Ok(mut outcome)) => {
                    outcome.writer.abort();
                    self.consumer = Some(outcome.consumer);
                }
                Ok(Err(_)) => {}
                Err(thread) => self.stuck = Some(thread),
            }
        }
    }
}

// ------------------------------------------------------------------
// Thread d'ecriture
// ------------------------------------------------------------------

fn writer_loop(mut consumer: RingConsumer<f32>, mut writer: WavWriter, drain_and_exit: &AtomicBool) -> WriterOutcome {
    let channels = writer.format().channels;
    let mut scratch = vec![0f32; CHUNK_FRAMES * channels];
    let mut measure = SignalMeasure::new();
    let mut error = None;
    loop {
        let samples = consumer.read(&mut scratch);
        if samples == 0 {
            if drain_and_exit.load(Ordering::Acquire) && consumer.count() == 0 {
                return WriterOutcome {
                    consumer,
                    writer,
                    error,
                    measure,
                };
            }
            std::thread::sleep(Duration::from_millis(2));
            continue;
        }
        let frames = samples / channels;
        let block = &scratch[..frames * channels];
        measure.analyze(block, channels, writer.frames_written());
        if error.is_none() {
            error = writer.write(block, frames).err();
        }
    }
}

/// Crete et premiere / derniere frame au-dessus du seuil de silence du signal ecrit.
struct SignalMeasure {
    silence_lin: f32,
    loud: Option<(i64, i64)>,
    peak: f32,
}

impl SignalMeasure {
    fn new() -> Self {
        SignalMeasure {
            silence_lin: 10f64.powf(VoiceRecorder::SILENCE_THRESHOLD_DBFS / 20.0) as f32,
            loud: None,
            peak: 0.0,
        }
    }

    fn analyze(&mut self, block: &[f32], channels: usize, first_frame_index: i64) {
        for (index, frame) in (first_frame_index..).zip(block.chunks_exact(channels)) {
            let mut frame_peak = 0f32;
            for v in frame {
                let a = v.abs();
                if a > frame_peak {
                    frame_peak = a;
                }
            }
            if frame_peak > self.peak {
                self.peak = frame_peak;
            }
            if frame_peak > self.silence_lin {
                self.loud = Some((self.loud.map_or(index, |(first, _)| first), index));
            }
        }
    }
}
