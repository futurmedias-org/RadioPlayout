//! Sources PCM des encodeurs (definies dans `StreamEncoder.cs` en C#).

use std::f64::consts::PI;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use radio_audio::{AudioFormat, BusTap, MonotonicClock, stopwatch};

use crate::support::lock;

/// Operation async derriere un trait.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Source PCM d'un encodeur : prise de bus en production, generateur en test. Un seul lecteur a la fois.
pub trait PcmSource: Send + Sync {
    fn format(&self) -> AudioFormat;

    /// Lit jusqu'a `destination.len()` echantillons entrelaces disponibles ; 0 si rien pour l'instant.
    fn read(&self, destination: &mut [f32]) -> usize;

    /// Vrai si la source produit reellement du son en ce moment (sinon l'encodeur genere du silence au rythme reel).
    fn is_live(&self) -> bool;

    /// Source qui peut ne pas encore avoir de son au demarrage de l'encodeur (`IGatedPcmSource` : prise du routeur, ADR-0051). `None` : rien a
    /// attendre. Sinon, l'attente se termine quand la source a du son a rendre, ou quand son delai borne est fini : jamais une attente sans fin.
    fn wait_for_sound(&self) -> Option<BoxFuture<'static, ()>> {
        None
    }
}

/// Prise de bus : live tant que le bus rend des blocs.
pub struct TapPcmSource {
    tap: Arc<BusTap>,
    /// Trames ecrites a la derniere lecture de [`is_live`](PcmSource::is_live), et instant du dernier changement.
    seen: Mutex<(i64, i64)>,
}

impl TapPcmSource {
    pub fn new(tap: Arc<BusTap>) -> Self {
        TapPcmSource {
            tap,
            seen: Mutex::new((0, stopwatch::timestamp())),
        }
    }

    /// La prise elle-meme (blocs perdus quand le lecteur ne suit plus).
    pub fn tap(&self) -> &Arc<BusTap> {
        &self.tap
    }
}

impl PcmSource for TapPcmSource {
    fn format(&self) -> AudioFormat {
        self.tap.format()
    }

    fn read(&self, destination: &mut [f32]) -> usize {
        self.tap.read(destination)
    }

    fn is_live(&self) -> bool {
        let written = self.tap.written_frames();
        let mut seen = lock(&self.seen);
        if written != seen.0 {
            *seen = (written, stopwatch::timestamp());
            return true;
        }
        MonotonicClock::default().ms_since(seen.1) < 500
    }
}

/// Generateur de test : sinus a -12 dBFS, pour verifier une connexion sans moteur audio.
pub struct TonePcmSource {
    format: AudioFormat,
    frequency: f64,
    phase: Mutex<f64>,
}

impl TonePcmSource {
    /// Sinus a 1 kHz.
    pub fn new(format: AudioFormat) -> Self {
        Self::with_frequency(format, 1000.0)
    }

    pub fn with_frequency(format: AudioFormat, frequency_hz: f64) -> Self {
        TonePcmSource {
            format,
            frequency: frequency_hz,
            phase: Mutex::new(0.0),
        }
    }
}

impl PcmSource for TonePcmSource {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read(&self, destination: &mut [f32]) -> usize {
        let mut phase = lock(&self.phase);
        let step = 2.0 * PI * self.frequency / f64::from(self.format.sample_rate);
        for frame in destination.chunks_mut(self.format.channels) {
            frame.fill((0.25 * phase.sin()) as f32);
            *phase += step;
            if *phase > 2.0 * PI {
                *phase -= 2.0 * PI;
            }
        }
        destination.len()
    }

    fn is_live(&self) -> bool {
        true
    }
}
