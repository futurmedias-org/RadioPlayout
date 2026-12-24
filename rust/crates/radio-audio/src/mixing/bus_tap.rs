use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

use crate::audio_format::AudioFormat;
use crate::buffers::{RingConsumer, RingMonitor, RingProducer, SpscRingBuffer, next_power_of_two};
use crate::sync::{RtExclusive, lock};

/// Prise de son sur la sortie d'un bus (apres master, DSP et avant mute) : le thread audio ecrit chaque bloc dans un
/// anneau SPSC pre-alloue, un consommateur non RT (encodeur, logger, PFL) le lit a son rythme. Si le consommateur
/// est en retard, le bloc est perdu et compte : jamais d'attente cote RT.
pub struct BusTap {
    name: String,
    format: AudioFormat,
    writer: RtExclusive<RingProducer<f32>>,
    /// Entre lecteurs seulement ; le thread audio n'y touche jamais.
    reader: Mutex<RingConsumer<f32>>,
    level: RingMonitor<f32>,
    dropped: AtomicI64,
    written_frames: AtomicI64,
}

impl BusTap {
    /// Prise detachee, hors d'un bus (celles d'un bus viennent de [`super::MixBus::add_tap`]) : tests, sources de son sans moteur.
    pub fn new(name: impl Into<String>, format: AudioFormat, capacity_samples: usize) -> Self {
        let Ok(ring) = SpscRingBuffer::new(next_power_of_two(capacity_samples)) else {
            unreachable!("capacite arrondie a une puissance de deux")
        };
        let (writer, reader) = ring.split();
        BusTap {
            name: name.into(),
            format,
            level: writer.monitor(),
            writer: RtExclusive::new(writer),
            reader: Mutex::new(reader),
            dropped: AtomicI64::new(0),
            written_frames: AtomicI64::new(0),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn format(&self) -> AudioFormat {
        self.format
    }

    pub fn capacity_frames(&self) -> usize {
        self.level.capacity() / self.format.channels
    }

    pub fn available_frames(&self) -> usize {
        self.level.count() / self.format.channels
    }

    pub fn dropped_blocks(&self) -> i64 {
        self.dropped.load(Ordering::Acquire)
    }

    pub fn written_frames(&self) -> i64 {
        self.written_frames.load(Ordering::Acquire)
    }

    /// Lit jusqu'a `destination.len()` echantillons entrelaces ; retourne le nombre lu (multiple du nombre de canaux).
    pub fn read(&self, destination: &mut [f32]) -> usize {
        let channels = self.format.channels;
        let mut reader = lock(&self.reader);
        let max = destination.len() - destination.len() % channels;
        let available = reader.count();
        let n = max.min(available - available % channels);
        reader.read(&mut destination[..n])
    }

    /// Thread audio uniquement (ou le producteur unique d'une prise detachee).
    pub fn write(&self, block: &[f32], frames: usize) {
        if self.writer.try_enter().is_some_and(|mut writer| writer.try_write(block)) {
            self.written_frames.fetch_add(frames as i64, Ordering::Release);
        } else {
            self.dropped.fetch_add(1, Ordering::Release);
        }
    }
}
