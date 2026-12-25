//! Incident « sous-alimentation du player » : le decodeur ne suit plus. Le moteur audio du C# n'envoyait jamais l'evenement ; l'incident n'y sortait donc jamais.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use radio_audio::testing::SyntheticDecoderFactory;
use radio_audio::{AudioDecoder, AudioDecoderFactory, AudioError, AudioFormat, TimeSpan};
use radio_automation::*;

use crate::common::{OverlaySimulation, options, sim_t0};

/// Fichiers synthetiques lus sur un disque qui bloque : rien au-dela de `allowed` frames.
struct Stalling {
    allowed: Arc<AtomicI64>,
}

struct StallingDecoder {
    inner: Box<dyn AudioDecoder>,
    allowed: Arc<AtomicI64>,
    position: i64,
}

impl AudioDecoderFactory for Stalling {
    fn supports(&self, _path: &str) -> bool {
        true
    }

    fn open(&self, path: &str, target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        Ok(Box::new(StallingDecoder {
            inner: SyntheticDecoderFactory::new().open(path, target)?,
            allowed: self.allowed.clone(),
            position: 0,
        }))
    }
}

impl AudioDecoder for StallingDecoder {
    fn format(&self) -> AudioFormat {
        self.inner.format()
    }

    fn total_duration(&self) -> Option<TimeSpan> {
        self.inner.total_duration()
    }

    fn seek(&mut self, position: TimeSpan) -> Result<(), AudioError> {
        self.position = self.format().frames_from_duration(position);
        self.inner.seek(position)
    }

    fn read(&mut self, interleaved: &mut [f32], frames: usize) -> Result<usize, AudioError> {
        while self.position >= self.allowed.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let left = self.allowed.load(Ordering::Acquire).saturating_sub(self.position);
        let read = self.inner.read(interleaved, frames.min(left as usize))?;
        self.position += read as i64;
        Ok(read)
    }
}

/// Le disque se debloque a la fin du test, meme en echec : le decodeur ne reste pas en attente.
struct Release(Arc<AtomicI64>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.store(i64::MAX, Ordering::Release);
    }
}

/// Joue ce que le disque a donne, puis une seconde de disque bloque.
fn play_then_stall(sim: &mut OverlaySimulation, allowed: &AtomicI64, seconds: i64) {
    let played = sim.players()[0].position_frames();
    let rate = i64::from(OverlaySimulation::FMT.sample_rate);
    allowed.store(seconds * rate, Ordering::Release);
    sim.wait_for_decoders = true;
    sim.run((seconds * rate - played) as f64 / rate as f64);
    sim.wait_for_decoders = false;
    sim.run(1.0);
}

#[test]
fn an_underrun_is_reported_at_most_once_every_ten_seconds() {
    let allowed = Arc::new(AtomicI64::new(0));
    let _release = Release(allowed.clone());
    let decoders = Arc::new(Stalling { allowed: allowed.clone() });
    let mut sim = OverlaySimulation::decoding(decoders, Arc::default(), sim_t0(), PlayoutMode::Auto, options(3));
    let line = sim.add(OverlaySimulation::item("lent", 60.0, 0.5)).id();
    allowed.store(100, Ordering::Release); // assez pour etre pret
    sim.engine.play_next();
    let reported = |sim: &OverlaySimulation| -> Vec<(String, String, Option<i64>, f64)> {
        let all = sim.engine.incidents().into_iter();
        all.map(|i| (i.kind, i.message, i.entry_id, sim.offset(i.at_utc))).collect()
    };

    play_then_stall(&mut sim, &allowed, 1);
    let first = reported(&sim);
    assert_eq!(first.len(), 1, "une panne, un incident : {first:?}");
    let (kind, message, entry, at) = &first[0];
    assert_eq!(
        (kind.as_str(), message.as_str(), *entry),
        ("audio", "sous-alimentation du player (disque ou réseau lent)", Some(line))
    );
    assert!((0.98..=1.1).contains(at), "{at}");

    play_then_stall(&mut sim, &allowed, 4);
    assert_eq!(reported(&sim).len(), 1, "seconde panne moins de 10 s apres : pas de repetition");

    play_then_stall(&mut sim, &allowed, 13);
    assert_eq!(reported(&sim).len(), 2, "plus de 10 s apres : signalee de nouveau");
    assert_eq!(
        sim.get(line).status,
        EntryStatus::Playing,
        "l'antenne attend le disque, la ligne reste"
    );
}
