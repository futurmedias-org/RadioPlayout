//! Niveau regle dans l'administration ([`SignalRouter::set_processed_gain_db`]), en temps simule avec un faux Stereo Tool de gain 0,5 : il vaut
//! pour tout ce qui part sur les sorties « traité » (complement ADR-0041 du 2026-11-05), le traite comme le brut qui le remplace (demarrage,
//! calibration, panne, bypass), acquis des la premiere trame, ensuite par une rampe courte et monotone ; les sorties « brut » gardent le bus
//! intact.

use std::sync::Arc;

use radio_contracts::{EncoderSignalSource, ProcessingState};
use radio_server_encoders::PcmSource;
use radio_server_encoders::processing::{SignalRouter, SignalRouterOptions, StereoToolEngine, StereoToolEngineOptions};
use radio_server_encoders::testing::{ClockedTestSource, FakeProcessingSettings};

use crate::common::alloc_counter::assert_no_heap_call;
use crate::common::simulated_stereo_tool_chain::{SilentSource, SimulatedStereoToolChain};

const SR: usize = 48000;

fn minus6() -> f32 {
    10f64.powf(-6.0 / 20.0) as f32
}

/// Ce que les sorties « traité » et « brut » ont recu.
#[derive(Default)]
struct Outputs {
    p: Vec<f32>,
    d: Vec<f32>,
}

impl Outputs {
    fn run(&mut self, chain: &mut SimulatedStereoToolChain, seconds: f64) {
        chain.run_with(
            seconds,
            |_| {},
            |processed, dry| {
                self.p.extend_from_slice(processed);
                self.d.extend_from_slice(dry);
            },
        );
    }

    fn frames(&self) -> usize {
        self.p.len() / 2
    }

    /// Rapports « traité » / « brut » (canal gauche) la ou le brut est franc, avec l'index de trame.
    fn ratios_from(&self, frame: usize) -> Vec<(usize, f32)> {
        (frame..self.p.len().min(self.d.len()) / 2)
            .filter(|f| self.d[2 * f].abs() > 0.03)
            .map(|f| (f, self.p[2 * f] / self.d[2 * f]))
            .collect()
    }
}

/// Tous les rapports verifient `ok` (et il y en a).
fn all_ratios(ratios: &[(usize, f32)], why: &str, ok: impl Fn(f32) -> bool) {
    assert!(!ratios.is_empty(), "{why} : rien a comparer");
    if let Some((frame, ratio)) = ratios.iter().find(|(_, r)| !ok(*r)) {
        panic!("{why} : trame {frame}, rapport {ratio}");
    }
}

fn chain() -> SimulatedStereoToolChain {
    let options = StereoToolEngineOptions {
        recheck_every_ms: 0,
        ..Default::default()
    };
    SimulatedStereoToolChain::new(
        ClockedTestSource::sample,
        |_| FakeProcessingSettings::new(2400, 0.5),
        options,
        500,
        10.0,
    )
}

#[test]
fn the_reduction_lowers_the_processed_signal_through_a_short_monotonic_ramp_and_a_bypass_keeps_it_on_the_dry() {
    let mut chain = chain();
    let mut o = Outputs::default();

    o.run(&mut chain, 8.0);
    assert_eq!(chain.engine.status().state, ProcessingState::Processed);
    let before = o.frames();
    o.run(&mut chain, 1.0);
    all_ratios(
        &o.ratios_from(before),
        "sans reduction, le traite du faux vaut la moitie du brut",
        |r| (r - 0.5).abs() < 0.005,
    );

    let changed = o.frames();
    chain.router.set_processed_gain_db(-6.0);
    o.run(&mut chain, 1.0);
    let reduced = 0.5 * minus6();
    let ramp = o.ratios_from(changed);
    all_ratios(&ramp, "aucun depassement pendant la rampe", |r| r > reduced - 0.005 && r < 0.505);
    assert!(ramp.windows(2).all(|w| w[1].1 <= w[0].1 + 0.002), "rampe monotone");
    let left = ramp.iter().find(|r| r.1 < 0.49).unwrap().0;
    let arrived = ramp.iter().find(|r| r.1 < reduced + 0.005).unwrap().0;
    assert!(
        (SR * 20 / 1000..=SR * 80 / 1000).contains(&(arrived - left)),
        "rampe de 50 ms environ pour 6 dB (100 ms par ecart de gain lineaire de 1) : {} trames",
        arrived - left
    );
    let settled: Vec<_> = ramp.into_iter().filter(|r| r.0 > arrived + SR / 50).collect();
    all_ratios(&settled, "6 dB de moins sur le traite, le brut reste la reference", |r| {
        (r - reduced).abs() < 0.003
    });
    assert_eq!(chain.router.processed_gain_db(), -6.0);

    // Bypass : le brut part sur les sorties « traité » au meme niveau regle, dans un fondu aligne (entre 0,5 et 1, a 6 dB de moins).
    let bypass_at = o.frames();
    chain.engine.set_bypass(true);
    o.run(&mut chain, 1.5);
    assert_eq!(chain.engine.status().state, ProcessingState::Bypass);
    let fade = o.ratios_from(bypass_at);
    all_ratios(
        &fade,
        "le fondu reste entre le traite reduit et le brut reduit : les deux sont alignes",
        |r| r > reduced - 0.005 && r < minus6() + 0.005,
    );
    assert!(fade.windows(2).all(|w| w[1].1 >= w[0].1 - 0.002), "fondu monotone");
    let bypassed = o.frames();
    o.run(&mut chain, 1.0);
    all_ratios(&o.ratios_from(bypassed), "bypass : le brut garde la reduction", |r| {
        (r - minus6()).abs() < 0.003
    });
}

#[test]
fn the_level_is_acquired_from_the_first_frame_when_the_dry_replaces_the_processed_signal() {
    let mut chain = chain();
    chain.router.set_processed_gain_db(-20.0); // pose avant le premier bloc, comme l'hote
    let mut o = Outputs::default();
    o.run(&mut chain, 2.0);
    assert_eq!(
        chain.engine.status().state,
        ProcessingState::Starting,
        "Stereo Tool calibre : son brut en attendant"
    );

    assert!(o.frames() > SR);
    all_ratios(
        &o.ratios_from(0),
        "-20 dB des la premiere trame : aucune pointe a plein niveau, aucune rampe depuis 1",
        |r| (r - 0.1).abs() < 0.0005,
    );
    for f in (0..o.frames()).step_by(997) {
        assert_ne!(o.d[2 * f], 0.0, "que du vrai son sur la sortie « brut »");
    }
}

#[test]
fn the_dry_outputs_keep_the_bus_untouched_whatever_the_level() {
    let mut chain = chain();
    chain.router.set_processed_gain_db(-20.0);
    let mut o = Outputs::default();
    o.run(&mut chain, 10.0);
    chain.engine.set_bypass(true);
    o.run(&mut chain, 2.0);

    assert!(o.d.len() > 9 * 2 * SR);
    let offset = (0..).find(|n| (o.d[0] - ClockedTestSource::sample(*n)).abs() <= 1e-6).unwrap();
    for (f, frame) in (0..).zip(o.d.as_chunks::<2>().0) {
        let expected = ClockedTestSource::sample(offset + f);
        assert_eq!(
            *frame,
            [expected, 0.8 * expected],
            "sortie « brut », trame {f} : le bus, a l'echantillon"
        );
    }
}

#[test]
fn a_failure_of_stereo_tool_stays_at_the_set_level() {
    let mut chain = chain();
    chain.router.set_processed_gain_db(-6.0);
    let reduced = 0.5 * minus6();
    let mut o = Outputs::default();
    o.run(&mut chain, 8.0);
    assert_eq!(chain.engine.status().state, ProcessingState::Processed);

    let failed_at = o.frames();
    chain.current().unwrap().set_pause_reading(true); // plus rien ne sort de Stereo Tool : garde du routeur, panne, relance
    o.run(&mut chain, 1.0);
    let incidents = chain.incidents();
    assert!(
        incidents.iter().any(|(m, recovered)| !recovered && m.contains("ne répond plus")),
        "{incidents:?}"
    );
    assert_eq!(chain.engine.status().state, ProcessingState::Failsafe);
    let fallen = o.frames();
    o.run(&mut chain, 0.5);

    all_ratios(
        &o.ratios_from(failed_at),
        "jamais plus fort que le brut reduit, meme pendant le fondu du secours",
        |r| r > reduced - 0.005 && r < minus6() + 0.005,
    );
    all_ratios(
        &o.ratios_from(fallen),
        "le secours automatique passe le brut a -6 dB, pas a plein niveau",
        |r| (r - minus6()).abs() < 0.003,
    );
}

#[test]
fn changing_the_level_during_a_bypass_goes_through_the_ramp_without_a_jump() {
    let mut chain = chain();
    chain.engine.set_bypass(true);
    let mut o = Outputs::default();
    o.run(&mut chain, 3.0);
    all_ratios(&o.ratios_from(0), "aucune reduction reglee : le brut tel quel", |r| {
        (r - 1.0).abs() < 0.001
    });

    let changed = o.frames();
    chain.router.set_processed_gain_db(-6.0);
    o.run(&mut chain, 1.0);
    let ramp = o.ratios_from(changed);
    all_ratios(&ramp, "pas de depassement", |r| r > minus6() - 0.003 && r < 1.001);
    for w in ramp.windows(2) {
        let jump = w[0].1 - w[1].1;
        let limit = (w[1].0 - w[0].0) as f32 * (1.0 / 4800.0) + 0.001;
        assert!(
            (-0.001..=limit).contains(&jump),
            "meme pente que la rampe du traite : 100 ms par ecart de gain de 1 ({jump} a la trame {})",
            w[1].0
        );
    }
    assert!((ramp.last().unwrap().1 - minus6()).abs() <= 0.003);
}

#[test]
fn without_integrated_processing_the_level_still_holds_and_the_state_says_so() {
    let router = Arc::new(SignalRouter::new(Arc::new(SilentSource), SignalRouterOptions::default()));
    router.set_processed_gain_db(-6.0);
    let processed = router.subscribe(EncoderSignalSource::Processed, None);
    let dry = router.subscribe(EncoderSignalSource::Dry, None);
    let engine = StereoToolEngine::new(router.clone(), StereoToolEngineOptions::default());
    engine.configure(None);
    engine.tick();
    assert_eq!(engine.status().state, ProcessingState::Off);
    let detail = engine.status().detail;
    assert!(detail.contains("réduit de 6 dB"), "{detail}");

    let block: Vec<f32> = (0..480 * 2).map(|i| ClockedTestSource::sample(i / 2)).collect();
    router.process_for_tests(&block);
    let (mut p, mut d) = (vec![0.0; block.len()], vec![0.0; block.len()]);
    assert_eq!(processed.read(&mut p), block.len());
    assert_eq!(dry.read(&mut d), block.len());
    assert_eq!(d, block, "la sortie « brut » : le bus");
    for (p, b) in p.iter().zip(&block) {
        assert!((p - minus6() * b).abs() <= 1e-5, "-6 dB des la premiere trame");
    }

    router.set_processed_gain_db(0.0);
    engine.tick();
    let detail = engine.status().detail;
    assert!(detail.contains("tel quel"), "{detail}");
}

#[test]
fn the_router_does_not_allocate_while_it_serves_the_reduced_dry_and_the_untouched_bus() {
    let router = SignalRouter::new(Arc::new(SilentSource), SignalRouterOptions::default());
    let processed = router.subscribe(EncoderSignalSource::Processed, None);
    let dry = router.subscribe(EncoderSignalSource::Dry, None);
    let block: Vec<f32> = (0..480 * 2).map(ClockedTestSource::sample).collect();
    let mut buffer = [0.0; 480 * 2];
    let mut step = || {
        router.process_for_tests(&block);
        processed.read(&mut buffer);
        dry.read(&mut buffer);
    };
    for _ in 0..200 {
        step();
    }

    router.set_processed_gain_db(-12.0); // rampe, puis regime etabli
    assert_no_heap_call("le thread du routeur n'alloue rien par bloc", || {
        for _ in 0..2000 {
            step();
        }
    });
}

#[test]
fn the_router_keeps_the_level_within_minus_sixty_and_zero_decibels() {
    let router = SignalRouter::new(Arc::new(SilentSource), SignalRouterOptions::default());
    assert_eq!(router.processed_gain_db(), 0.0);
    for (set, kept) in [(6.0, 0.0), (-90.0, -60.0), (f64::NAN, 0.0)] {
        router.set_processed_gain_db(set);
        assert_eq!(
            router.processed_gain_db(),
            kept,
            "jamais d'amplification apres le limiteur de Stereo Tool"
        );
    }
}
