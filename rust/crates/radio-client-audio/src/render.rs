//! Pont entre les sorties et [`AudioRenderCallback`]. Chemin temps reel : zero allocation.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use radio_audio::AudioRenderCallback;

use crate::naudio::wasapi_out::WaveProvider;
use crate::naudio::wave_format::{SampleKind, WaveFormat, encode};
use crate::system;

/// Plus grand bloc demande d'un coup au moteur.
pub(crate) const MAX_FRAMES: usize = 16384;

thread_local! {
    static BOOSTED: Cell<bool> = const { Cell::new(false) };
}

pub(crate) struct RenderWaveProvider {
    format: WaveFormat,
    kind: SampleKind,
    channels: usize,
    callback: Arc<dyn AudioRenderCallback>,
    scratch: Box<[f32]>,
    observed_frames: Arc<AtomicUsize>,
}

impl RenderWaveProvider {
    pub fn new(format: WaveFormat, callback: Arc<dyn AudioRenderCallback>) -> Self {
        let channels = usize::from(format.channels);
        RenderWaveProvider {
            kind: SampleKind::of(&format).unwrap_or(SampleKind::Int16),
            channels,
            scratch: vec![0.0; MAX_FRAMES * channels].into_boxed_slice(),
            format,
            callback,
            observed_frames: Arc::default(),
        }
    }

    /// Taille reelle des blocs demandes par le pilote (0 tant qu'aucun callback n'a eu lieu).
    pub fn observed_frames(&self) -> Arc<AtomicUsize> {
        self.observed_frames.clone()
    }

    /// Demande `frames` frames au moteur et les livre par blocs entrelaces, avec la frame ou chacun commence.
    pub fn render(&mut self, frames: usize, deliver: &mut dyn FnMut(usize, &[f32])) {
        // Une fois par thread : chaque depart en cree un neuf. (En C#, une fois par sortie : le second depart perdait la priorite.)
        if !BOOSTED.replace(true) {
            system::boost_audio_thread();
        }
        self.observed_frames.store(frames, Ordering::Release);
        let mut done = 0;
        while done < frames {
            let count = MAX_FRAMES.min(frames - done);
            let block = &mut self.scratch[..count * self.channels];
            if catch_unwind(AssertUnwindSafe(|| self.callback.render(block, count))).is_err() {
                block.fill(0.0); // le bus a deja isole la panne ; ceinture et bretelles : silence, jamais de panique vers le pilote
            }
            deliver(done, block);
            done += count;
        }
    }
}

impl WaveProvider for RenderWaveProvider {
    fn wave_format(&self) -> &WaveFormat {
        &self.format
    }

    fn read(&mut self, buffer: &mut [u8]) {
        let (kind, frame_bytes) = (self.kind, self.channels * self.kind.bytes());
        self.render(buffer.len() / frame_bytes, &mut |start, block| {
            encode(kind, block, &mut buffer[start * frame_bytes..][..block.len() * kind.bytes()]);
        });
    }
}
