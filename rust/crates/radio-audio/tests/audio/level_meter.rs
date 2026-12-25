//! Vumetre de bus : crete et RMS exacts sur un signal connu, silence apres une prise muette.

use std::f64::consts::PI;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use radio_audio::mixing::LevelMeter;
use radio_audio::{BusTap, TimeSpan};

use crate::common::FMT;

const START: Duration = Duration::from_secs(1_790_000_000);

struct Rig {
    tap: Arc<BusTap>,
    now: Arc<Mutex<SystemTime>>,
    meter: LevelMeter,
}

impl Rig {
    fn new() -> Self {
        let tap = Arc::new(BusTap::new("levels", FMT, 48000 * 2 * 4));
        let now = Arc::new(Mutex::new(SystemTime::UNIX_EPOCH + START));
        let clock = now.clone();
        let meter = LevelMeter::with_clock(tap.clone(), TimeSpan::from_millis(50), move || *clock.lock().unwrap());
        Rig { tap, now, meter }
    }

    fn write_sine(&self, amplitude_left: f64, amplitude_right: f64, frames: usize) {
        let block: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let s = (2.0 * PI * 1000.0 * i as f64 / 48000.0).sin();
                [(s * amplitude_left) as f32, (s * amplitude_right) as f32]
            })
            .collect();
        self.tap.write(&block, frames);
    }

    fn wait(&self, ms: u64) {
        *self.now.lock().unwrap() += Duration::from_millis(ms);
        self.meter.tick();
    }
}

#[test]
fn peak_and_rms_match_a_known_sine() {
    let rig = Rig::new();
    rig.write_sine(0.1, 0.5, 4800); // -20 dBFS a gauche, -6 dBFS a droite, 100 ms
    rig.meter.tick();
    let s = rig.meter.snapshot();
    assert_close!(s.peak_left_dbfs, -20, 0.5);
    assert_close!(s.peak_right_dbfs, -6.02, 0.5);
    assert_close!(s.rms_left_dbfs, -23.01, 0.5, "RMS d'une sinusoide = crete - 3,01 dB");
    assert_close!(s.rms_right_dbfs, -9.03, 0.5);
    assert_eq!(s.at, SystemTime::UNIX_EPOCH + START);
}

#[test]
fn a_muted_tap_falls_back_to_silence_after_half_a_second_and_keeps_the_last_reading_before() {
    let rig = Rig::new();
    rig.write_sine(0.25, 0.25, 2400);
    rig.meter.tick();
    rig.wait(200);
    assert_close!(rig.meter.snapshot().peak_left_dbfs, -12.04, 0.5, "pas encore de silence declare");
    rig.wait(400);
    assert_eq!(rig.meter.snapshot().peak_left_dbfs, f64::NEG_INFINITY);
    assert_eq!(rig.meter.snapshot().rms_right_dbfs, f64::NEG_INFINITY);
}

#[test]
fn db_conversion_is_safe_for_zero_and_negative_input() {
    assert_eq!(LevelMeter::db(1.0), 0.0);
    assert_eq!(LevelMeter::db(0.0), f64::NEG_INFINITY);
    assert_eq!(LevelMeter::db(-1.0), f64::NEG_INFINITY);
    assert_close!(LevelMeter::db(0.5), -6.02, 0.01);
}
