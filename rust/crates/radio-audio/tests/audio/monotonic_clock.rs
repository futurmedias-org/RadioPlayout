//! Conversions d'horloge : la partie « moteur audio » des tests du chien de garde des sorties (`OutputWatchdogTests`).

use radio_audio::{MonotonicClock, TimeSpan};

/// Horloge de Linux : la nanoseconde.
const LINUX_FREQUENCY: i64 = 1_000_000_000;

#[test]
fn tick_conversions_do_not_overflow_after_53_hours_on_a_nanosecond_clock() {
    let uptime = 192_155 * LINUX_FREQUENCY; // 53 h 22 min : la ou l'ancien calcul debordait
    assert!(
        uptime.wrapping_mul(48000) / LINUX_FREQUENCY < 0,
        "l'ancien calcul de la pompe deborde"
    );
    assert_eq!(MonotonicClock::scale(uptime, 48000, LINUX_FREQUENCY), 192_155 * 48000);

    // Dix ans de service, en trames et en millisecondes, au tick pres ; secondes negatives (horloge reculee) rendues negatives.
    const SECONDS: i64 = 10 * 365 * 86_400;
    let ten_years = SECONDS * LINUX_FREQUENCY + 123_456_789;
    assert_eq!(
        MonotonicClock::scale(ten_years, 48000, LINUX_FREQUENCY),
        SECONDS * 48000 + 123_456_789 * 48000 / LINUX_FREQUENCY
    );
    assert_eq!(MonotonicClock::scale(ten_years, 1000, LINUX_FREQUENCY), SECONDS * 1000 + 123);
    assert_eq!(MonotonicClock::scale(-2 * LINUX_FREQUENCY, 48000, LINUX_FREQUENCY), -96_000);
    let clock = MonotonicClock::new(|| 0, LINUX_FREQUENCY);
    assert_eq!(clock.ticks_for(TimeSpan::from_secs(5)), 5 * LINUX_FREQUENCY);
}
