//! Module unique des formats : une seule ecriture par sorte de temps, libelle d'element sans tiret orphelin.

use chrono::{NaiveDate, NaiveDateTime};
use radio_audio::TimeSpan;
use radio_client_presentation::view_models::{
    ItemType, PlayoutMode, labels,
    time_text::{self, MINUS},
};

fn s(seconds: f64) -> TimeSpan {
    TimeSpan::from_millis((seconds * 1000.0).round() as i64)
}

fn at(hour: u32, minute: u32, second: u32) -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 10, 1)
        .unwrap()
        .and_hms_opt(hour, minute, second)
        .unwrap()
}

// ---- heure du jour

#[test]
fn time_of_day_is_24_hours_with_seconds() {
    assert_eq!(time_text::time_of_day(at(13, 21, 0)), "13:21:00");
    assert_eq!(time_text::time_of_day(at(0, 5, 9)), "00:05:09");
    assert_eq!(time_text::time_of_day(at(23, 59, 59)), "23:59:59");
    assert_eq!(time_text::time_since_midnight(TimeSpan::from_secs(13 * 3600 + 21 * 60)), "13:21:00");
    assert_eq!(
        time_text::time_since_midnight(TimeSpan::from_secs(26 * 3600 + 3)),
        "02:00:03",
        "au-dela de 24 h l'heure repart de minuit"
    );
    assert_eq!(time_text::hour_minute(at(16, 0, 0)), "16:00");
}

#[test]
fn day_formats_are_french_whatever_the_machine_language() {
    let thursday = at(13, 21, 7);
    assert_eq!(time_text::day(thursday.date()), "jeu. 01/10");
    assert_eq!(
        time_text::day_and_time(thursday),
        "jeu. 01/10/2026 13:21:07",
        "l'heure de passage n'est jamais separee de sa date"
    );
}

// ---- durees

#[test]
fn duration_has_no_leading_zero_and_goes_to_hours_after_sixty_minutes() {
    for (seconds, expected) in [
        (0.0, "0:00"),
        (7.0, "0:07"),
        (194.0, "3:14"),
        (194.9, "3:14"),
        (599.0, "9:59"),
        (600.0, "10:00"),
        (3599.0, "59:59"),
        (3600.0, "1:00:00"),
        (3770.0, "1:02:50"),
        (36_000.0, "10:00:00"),
    ] {
        assert_eq!(time_text::duration(s(seconds)), expected);
        assert_eq!(time_text::duration_ms((seconds * 1000.0_f64).round() as i64), expected);
    }
}

#[test]
fn duration_never_writes_a_zero_padded_minute() {
    for seconds in (0..7200).step_by(7) {
        let text = time_text::duration(TimeSpan::from_secs(seconds));
        let mut parts = text.split(':');
        let first = parts.next().unwrap();
        assert!(first == "0" || !first.starts_with('0'), "{seconds} s : jamais « 03:14 » ({text})");
        assert!(
            (1..=2).contains(&first.len()) && first.bytes().all(|b| b.is_ascii_digit()),
            "{text}"
        );
        let rest: Vec<_> = parts.collect();
        assert!(
            (1..=2).contains(&rest.len()) && rest.iter().all(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_digit())),
            "{text}"
        );
    }
    assert_eq!(
        time_text::duration(TimeSpan::from_secs(-194)),
        "−3:14",
        "une duree negative porte le vrai signe moins"
    );
    assert_eq!(time_text::approx(TimeSpan::from_secs(190)), "≈ 3:10");
}

#[test]
fn signed_delta_always_carries_its_sign() {
    for (seconds, expected) in [(12, "+0:12"), (-90, "−1:30"), (0, "+0:00"), (-24, "−0:24"), (3725, "+1:02:05")] {
        assert_eq!(time_text::signed(TimeSpan::from_secs(seconds)), expected);
        assert_eq!(time_text::signed_ms(seconds * 1000), expected);
    }
}

#[test]
fn the_minus_sign_is_the_typographic_one() {
    assert_eq!(MINUS, "−");
    let text = time_text::signed(TimeSpan::from_secs(-1));
    assert!(text.starts_with('−') && !text.contains('-'));
}

// ---- reste et compte a rebours

#[test]
fn remaining_shows_tenths_only_under_ten_seconds() {
    for (seconds, expected) in [
        (206.0, "−3:26"),
        (183.0, "−3:03"),
        (10.0, "−0:10"),
        (9.95, "−9.9"),
        (7.9, "−7.9"),
        (2.9, "−2.9"),
        (0.0, "−0.0"),
        (-3.0, "−0.0"),
        (4000.0, "−1:06:40"),
    ] {
        assert_eq!(time_text::remaining(TimeSpan::from_secs_f64(seconds)), expected);
        assert_eq!(
            time_text::remaining_unsigned(TimeSpan::from_secs_f64(seconds)),
            expected.trim_start_matches('−')
        );
    }
}

#[test]
fn countdown_rounds_up_to_the_second() {
    for (seconds, expected) in [
        (6.2, "0:07"),
        (7.0, "0:07"),
        (0.1, "0:01"),
        (0.0, "0:00"),
        (-1.0, "0:00"),
        (65.5, "1:06"),
    ] {
        assert_eq!(time_text::countdown(TimeSpan::from_secs_f64(seconds)), expected);
    }
}

// ---- precision (cue et mix)

#[test]
fn precise_time_is_reserved_to_cue_and_mix_and_never_zero_pads_minutes() {
    for (ms, decimals, expected) in [
        (181_000, 1, "3:01.0"),
        (500, 1, "0:00.5"),
        (155_120, 3, "2:35.120"),
        (155_129, 2, "2:35.12"),
        (3_723_400, 1, "1:02:03.4"),
        (-2_700, 1, "−0:02.7"),
        (59_999, 1, "0:59.9"),
    ] {
        assert_eq!(time_text::precise_ms(ms, decimals), expected);
    }
}

// ---- unites

#[test]
fn units_are_written_with_the_french_decimal_comma() {
    assert_eq!(
        time_text::seconds_ms(3000, 1),
        "3 s",
        "jamais « 3000 ms » quand on parle en secondes"
    );
    assert_eq!(time_text::seconds_ms(2800, 1), "2,8 s");
    assert_eq!(time_text::seconds_ms(250, 2), "0,25 s");
    assert_eq!(time_text::seconds(TimeSpan::from_secs_f64(12.04), 1), "12 s");
    assert_eq!(time_text::seconds_ms(-1500, 1), "−1,5 s");
    assert_eq!(time_text::milliseconds(120), "120 ms");
    assert_eq!(time_text::milliseconds(1500), "1500 ms", "aucun separateur de milliers invisible");
    assert_eq!(time_text::minutes(TimeSpan::from_secs_f64(34.9 * 60.0)), "34 min");
}

#[test]
fn words_spell_a_duration_for_a_sentence() {
    for (seconds, expected) in [(12, "12 s"), (245, "4 min 05 s"), (3900, "1 h 05 min"), (2_203_440, "612 h 04 min")] {
        assert_eq!(time_text::words(TimeSpan::from_secs(seconds)), expected);
    }
}

// ---- libelle d'element

#[test]
fn item_label_never_has_an_orphan_dash() {
    for (artist, title, expected) in [
        ("Angèle", "Bruxelles je t'aime", "Angèle — Bruxelles je t'aime"),
        ("", "DECRO PUB BIP", "DECRO PUB BIP"),
        ("", "Jingle top horaire", "Jingle top horaire"),
        ("   ", "  Flash  info ", "Flash info"),
        ("Stromae", "", "Stromae"),
        ("", "", "Sans titre"),
    ] {
        let label = time_text::item_label(artist, title);
        assert_eq!(label, expected);
        assert!(!label.starts_with(['–', '—', '-']) && !label.ends_with("— "));
        assert_eq!(time_text::item_quoted(artist, title), format!("« {expected} »"));
    }
}

#[test]
fn formats_do_not_depend_on_the_thread_culture() {
    assert_eq!(time_text::seconds_ms(2800, 1), "2,8 s");
    assert_eq!(time_text::precise_ms(181_000, 1), "3:01.0");
    assert_eq!(time_text::day(at(0, 0, 0).date()), "jeu. 01/10");
}

// ---- delegation des libelles historiques

#[test]
fn legacy_labels_delegate_to_the_single_module() {
    assert_eq!(time_text::duration(TimeSpan::from_secs(185)), "3:05");
    assert_eq!(time_text::signed(TimeSpan::from_secs(-90)), "−1:30");
    assert_eq!(labels::short_clock(TimeSpan::from_secs(-43)), "0:43");
    assert_eq!(labels::countdown(TimeSpan::from_secs(206)), "3:26");
    assert_eq!(labels::countdown(TimeSpan::from_secs_f64(7.9)), "7.9");
    assert_eq!(labels::item_type(ItemType::Bed), "TAPIS");
    assert_eq!(labels::mode(PlayoutMode::Assist), "ASSIST");
}
