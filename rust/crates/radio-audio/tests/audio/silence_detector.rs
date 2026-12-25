//! Detection de silence sur une prise, horloge injectee : declenchement, retour, sortie fermee.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use radio_audio::mixing::{SilenceDetector, SilenceDetectorOptions};
use radio_audio::{BusTap, TimeSpan};

use crate::common::FMT;

const START: SystemTime = SystemTime::UNIX_EPOCH;

#[derive(Clone, Copy, Debug)]
enum Seen {
    /// Debut du silence, en secondes depuis le debut du test.
    Start(f64),
    /// Duree du silence en secondes.
    End(f64),
}

struct Rig {
    // Prise ecrite directement (ce que le thread audio fait apres le mix) : on injecte le signal voulu sans player.
    tap: Arc<BusTap>,
    now: Arc<Mutex<SystemTime>>,
    detector: SilenceDetector,
    events: Arc<Mutex<Vec<Seen>>>,
}

impl Rig {
    fn new(threshold_dbfs: f64, trigger_seconds: i64, release_seconds: i64) -> Self {
        let tap = Arc::new(BusTap::new("silence", FMT, 48000 * 2 * 4));
        let now = Arc::new(Mutex::new(START));
        let clock = now.clone();
        let options = SilenceDetectorOptions {
            threshold_dbfs,
            trigger: TimeSpan::from_secs(trigger_seconds),
            release: TimeSpan::from_secs(release_seconds),
            ..Default::default()
        };
        let detector = SilenceDetector::with_clock(tap.clone(), options, move || *clock.lock().unwrap());
        let events = Arc::new(Mutex::new(Vec::new()));
        let seen = events.clone();
        detector.on_silence_started(move |since| {
            seen.lock()
                .unwrap()
                .push(Seen::Start(since.duration_since(START).unwrap().as_secs_f64()));
        });
        let seen = events.clone();
        detector.on_silence_ended(move |_, duration| seen.lock().unwrap().push(Seen::End(duration.total_seconds())));
        Rig {
            tap,
            now,
            detector,
            events,
        }
    }

    fn wait(&self, ms: u64) {
        *self.now.lock().unwrap() += Duration::from_millis(ms);
    }

    /// Simule `ms` de rendu a l'amplitude donnee (0 = silence numerique), avec un `tick` toutes les 100 ms.
    fn render(&self, ms: u64, amplitude: f32) {
        let mut block = [amplitude; 960]; // 20 ms
        block[3] = -amplitude; // crete negative aussi
        for b in 0..ms / 20 {
            self.tap.write(&block, 480);
            self.wait(20);
            if b % 5 == 4 {
                self.detector.tick();
            }
        }
    }

    /// Sortie fermee : le temps passe, rien n'est rendu.
    fn idle(&self, ms: u64) {
        for _ in 0..ms / 100 {
            self.wait(100);
            self.detector.tick();
        }
    }

    fn events(&self) -> Vec<Seen> {
        self.events.lock().unwrap().clone()
    }
}

#[test]
fn silence_is_declared_after_the_trigger_and_ends_after_the_release() {
    let rig = Rig::new(-50.0, 10, 1);
    rig.render(5000, 0.3);
    assert!(!rig.detector.is_silent());
    assert_close!(rig.detector.level_dbfs(), -10.5, 0.2);
    rig.render(9800, 0.0);
    assert!(!rig.detector.is_silent(), "9,8 s < 10 s de declenchement");
    rig.render(400, 0.0);
    assert!(rig.detector.is_silent());
    assert_eq!(rig.detector.episodes(), 1);
    let [Seen::Start(at)] = rig.events()[..] else {
        panic!("un seul evenement, le debut : {:?}", rig.events())
    };
    assert_close!(at, 5, 0.15, "le silence a commence a 5 s, detecte au tick suivant (100 ms)");
    rig.render(800, 0.3);
    assert!(rig.detector.is_silent(), "0,8 s de son < 1 s de relachement");
    rig.render(400, 0.3);
    assert!(!rig.detector.is_silent());
    let [_, Seen::End(duration)] = rig.events()[..] else {
        panic!("puis la fin : {:?}", rig.events())
    };
    assert_close!(duration, 11.4, 0.3, "du debut du silence (5 s) a la fin du relachement");
}

#[test]
fn low_level_below_threshold_counts_as_silence_and_a_short_dropout_does_not() {
    let rig = Rig::new(-50.0, 2, 1);
    rig.render(1000, 0.001); // -60 dBFS : sous le seuil
    rig.render(1200, 0.001);
    assert!(rig.detector.is_silent());
    rig.render(1500, 0.01); // -40 dBFS : au-dessus
    assert!(!rig.detector.is_silent());
    rig.render(1000, 0.0); // trou court
    rig.render(1000, 0.1);
    assert!(!rig.detector.is_silent(), "un trou de 1 s ne declenche pas a 2 s");
    assert_eq!(rig.detector.episodes(), 1);
}

#[test]
fn a_closed_output_is_a_silence_after_one_second_without_blocks() {
    let rig = Rig::new(-50.0, 3, 1);
    rig.render(2000, 0.2);
    rig.idle(800);
    assert!(!rig.detector.is_silent(), "pas encore une seconde sans bloc");
    rig.idle(3500);
    assert!(rig.detector.is_silent(), "sortie fermee : plus aucun bloc depuis 4 s");
    assert_eq!(rig.detector.level_dbfs(), f64::NEG_INFINITY);
    rig.render(1200, 0.2);
    assert!(!rig.detector.is_silent());
}

#[test]
fn subscriber_exceptions_never_break_the_detector() {
    let rig = Rig::new(-50.0, 1, 1);
    rig.detector.on_silence_started(|_| panic!("abonne casse"));
    assert!(
        catch_unwind(AssertUnwindSafe(|| rig.render(1500, 0.0))).is_err(),
        "tick direct : la panique remonte au test ; la boucle du detecteur, elle, l'avale"
    );
    assert!(rig.detector.is_silent(), "l'etat a ete mis a jour avant d'appeler les abonnes");
    rig.render(1200, 0.3);
    assert!(!rig.detector.is_silent(), "et le detecteur continue");
}
