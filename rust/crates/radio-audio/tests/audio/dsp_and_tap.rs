//! Chaine DSP post-master et prise de bus : effet, securite (etage en defaut), contrat RT (zero allocation).

use std::sync::Arc;

use radio_audio::mixing::{GainStage, SoftLimiterStage};
use radio_audio::{AudioEngine, AudioEngineOptions, AudioFormat, DspChain, DspStage, RenderFault};

use crate::alloc_counter::assert_no_heap_call;
use crate::common::{self, FMT, assert_all, near};

/// Plug-in en panne : par une faute annoncee, ou par une panique.
struct BrokenStage {
    panics: bool,
}

impl DspStage for BrokenStage {
    fn name(&self) -> &str {
        "Casse"
    }

    fn prepare(&self, _format: AudioFormat) {}

    fn process(&self, _interleaved: &mut [f32], _frames: usize) -> Result<(), RenderFault> {
        assert!(!self.panics, "plug-in en panne");
        Err(RenderFault::Failed("plug-in en panne"))
    }
}

fn engine() -> AudioEngine {
    common::engine(AudioEngineOptions {
        player_ring_seconds: 1,
        ..Default::default()
    })
}

fn stage(stage: impl DspStage + 'static) -> Arc<dyn DspStage> {
    Arc::new(stage)
}

#[test]
fn gain_stage_scales_and_limiter_never_exceeds_its_ceiling() {
    let gain = GainStage::new(6.0206);
    let mut buf = [0.25f32; 8];
    gain.prepare(FMT);
    gain.process(&mut buf, 4).unwrap();
    assert_all(&buf, "+6 dB", near(0.5, 1e-4));

    let limiter = SoftLimiterStage::new(-6.0, 50.0);
    limiter.prepare(FMT);
    // 50 ms de carre a 0 dBFS
    let mut loud: Vec<f32> = (0..4800).map(|i| if (i / 2 / 48) % 2 == 0 { 1.0 } else { -1.0 }).collect();
    limiter.process(&mut loud, 2400).unwrap();
    let ceiling = 10f64.powf(-6.0 / 20.0) as f32;
    assert_all(&loud, "sous le plafond", |v| v.abs() <= ceiling + 1e-6);
    assert_close!(limiter.gain_reduction_db(), 6, 0.5);

    // Signal faible : intact, le gain remonte a 1 apres le relachement.
    let mut quiet = vec![0.1f32; 48000];
    limiter.process(&mut quiet, 24000).unwrap();
    assert_close!(quiet[47999], 0.1, 1e-3);
    assert!(limiter.gain_reduction_db() < 0.1);
}

#[test]
fn faulty_stage_bypasses_the_chain_and_the_bus_keeps_rendering() {
    for panics in [false, true] {
        let engine = engine();
        let bus = engine.create_bus("test").unwrap();
        let chain = Arc::new(DspChain::new([stage(GainStage::new(-6.0)), stage(BrokenStage { panics })]));
        bus.set_dsp(Some(chain.clone()));
        let mut buf = vec![0f32; 960];
        bus.render(&mut buf, 480);
        assert!(chain.is_faulted());
        assert_eq!(bus.stats().dsp_faults(), 1);
        bus.render(&mut buf, 480);
        assert_eq!(bus.stats().dsp_faults(), 1, "la chaine en defaut est contournee, pas re-executee");
        assert_eq!(bus.stats().callbacks(), 2);
        chain.reset_fault();
        assert!(!chain.is_faulted());
    }
}

#[test]
fn tap_receives_the_bus_output_and_counts_drops_without_blocking() {
    let engine = engine();
    let bus = engine.create_bus("test").unwrap();
    let tap = bus.add_tap("enc", 0.1).unwrap(); // 4 800 frames
    assert_eq!(bus.taps().len(), 1);
    let mut block = vec![0f32; 960];
    // Sans player le bus rend du silence : la prise le recoit quand meme (flux vivant en veille).
    for _ in 0..5 {
        bus.render(&mut block, 480);
    }
    assert_eq!(tap.available_frames(), 2400);
    assert_eq!(tap.written_frames(), 2400);
    assert_eq!(tap.read(&mut [0f32; 1000]), 1000);
    assert_eq!(tap.available_frames(), 1900);
    // Consommateur a l'arret : la prise sature, les blocs sont perdus et comptes, le rendu ne bloque jamais.
    for _ in 0..20 {
        bus.render(&mut block, 480);
    }
    assert!(tap.dropped_blocks() > 0);
    assert!(tap.available_frames() <= tap.capacity_frames());
    assert_eq!(bus.stats().callbacks(), 25);
}

#[test]
fn render_with_dsp_and_tap_does_not_allocate() {
    let engine = engine();
    let bus = engine.create_bus("test").unwrap();
    bus.set_dsp(Some(Arc::new(DspChain::new([
        stage(GainStage::new(-3.0)),
        stage(SoftLimiterStage::default()),
    ]))));
    let tap = bus.add_tap("enc", 2.0).unwrap();
    let mut block = vec![0f32; 960];
    let mut sink = vec![0f32; 960];
    // Le verrou du lecteur (cote consommateur, jamais le thread audio) se cree a sa premiere prise sous macOS, avec une allocation.
    tap.read(&mut sink);
    assert_no_heap_call("le chemin de rendu avec DSP et prise n'alloue pas", || {
        for _ in 0..500 {
            bus.render(&mut block, 480);
            tap.read(&mut sink);
        }
    });
}
