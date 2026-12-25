//! Ce que `System.Text.Json` accepte et refuse à la lecture, relevé sous .NET 8 avec les options du web.

use std::fmt::Debug;

use chrono::{NaiveDate, TimeDelta};
use radio_contracts::json::{self, In, Wire};
use radio_contracts::*;
use uuid::Uuid;

fn read<T: Wire>(text: &str) -> Option<T> {
    json::from_str::<In<T>>(text).ok().map(|v| v.0)
}

#[track_caller]
fn accepts<T: Wire + PartialEq + Debug>(cases: &[(&str, T)]) {
    for (text, expected) in cases {
        assert_eq!(read::<T>(text).as_ref(), Some(expected), "{text}");
    }
}

#[track_caller]
fn refuses<T: Wire + PartialEq + Debug>(cases: &[&str]) {
    for text in cases {
        assert_eq!(read::<T>(text), None, "{text}");
    }
}

#[test]
fn numbers_read_from_strings_but_not_loosely() {
    accepts::<i32>(&[
        ("5", 5),
        (r#""5""#, 5),
        (r#""+5""#, 5),
        (r#""05""#, 5),
        ("-0", 0),
        ("-2147483648", i32::MIN),
    ]);
    refuses::<i32>(&[r#"" 5""#, "5.0", "1e2", r#""""#, "null", "true", "2147483648", r#""5.0""#]);
    accepts::<i64>(&[("9223372036854775807", i64::MAX), (r#""-9223372036854775808""#, i64::MIN)]);
    refuses::<i64>(&["9223372036854775808"]);
    accepts::<f64>(&[
        (r#""5.5""#, 5.5),
        (r#""1e3""#, 1000.0),
        (r#"".5""#, 0.5),
        (r#""5.""#, 5.0),
        (r#""+1.5""#, 1.5),
        (r#""Infinity""#, f64::INFINITY),
    ]);
    assert!(read::<f64>(r#""NaN""#).unwrap().is_nan());
    refuses::<f64>(&[r#"" 5""#, r#""1,5""#, "null", r#""""#]);
    refuses::<bool>(&[r#""true""#, "1", "null"]);
    assert!(
        json::to_string(&json::Out(&f64::NAN)).is_err(),
        "un nombre infini ou indéfini ne s'écrit pas"
    );
}

#[test]
fn dates_read_in_their_extended_form_only() {
    accepts::<DateTime>(&[
        (r#""2026-01-02""#, DateTime::local(2026, 1, 2, 0, 0, 0)),
        (r#""2026-01-02T03:04""#, DateTime::local(2026, 1, 2, 3, 4, 0)),
        (r#""2026-01-02T03:04:05""#, DateTime::local(2026, 1, 2, 3, 4, 5)),
        (r#""2026-01-02T03:04:05Z""#, DateTime::utc(2026, 1, 2, 3, 4, 5)),
        (r#""2026-01-02T03:04:05.5Z""#, DateTime::utc(2026, 1, 2, 3, 4, 5).add_ms(500)),
        // Un décalage donne le même instant ; .NET le garderait en heure de la machine, ici il devient UTC.
        (r#""2026-01-02T03:04:05+02:00""#, DateTime::utc(2026, 1, 2, 1, 4, 5)),
        (r#""2026-01-02T03:04:05+02""#, DateTime::utc(2026, 1, 2, 1, 4, 5)),
    ]);
    let digits = read::<DateTime>(r#""2026-01-02T03:04:05.1234567899999999Z""#).unwrap();
    assert_eq!(
        digits.to_string(),
        "2026-01-02T03:04:05.1234567Z",
        "7 décimales gardées, sans arrondi"
    );
    refuses::<DateTime>(&[
        r#""2026-01-02 03:04:05""#,
        r#""2026-01-02T24:00:00""#,
        r#""2026-01-02T03:04:60""#,
        r#""2026-01-02T03:04:05z""#,
        r#""2026-01-02T03:04:05-0200""#,
        r#""2026-01-02T03""#,
        r#""2026-1-2""#,
        r#""2026-01-02Z""#,
        r#""""#,
        "null",
        "0",
    ]);
    accepts::<NaiveDate>(&[(r#""2026-01-02""#, NaiveDate::from_ymd_opt(2026, 1, 2).unwrap())]);
    refuses::<NaiveDate>(&[r#""2026-01-02T00:00:00""#, r#""2026-02-30""#, r#""02/01/2026""#]);
    accepts::<TimeDelta>(&[
        (r#""01:02:03""#, TimeDelta::seconds(3723)),
        (r#""-1.00:00:00.5000000""#, -TimeDelta::milliseconds(86_400_500)),
    ]);
    refuses::<TimeDelta>(&["5", "null"]);
    let id = Uuid::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef);
    accepts::<Uuid>(&[(r#""01234567-89AB-cdef-0123-456789abcdef""#, id)]);
    refuses::<Uuid>(&[
        r#""0123456789abcdef0123456789abcdef""#,
        r#""{01234567-89ab-cdef-0123-456789abcdef}""#,
    ]);
}

#[test]
fn enums_read_from_numbers_even_unknown_ones() {
    accepts::<ItemKind>(&[("0", ItemKind::Music), ("4242", ItemKind::Unknown(4242))]);
    refuses::<ItemKind>(&[r#""Music""#, r#""0""#, "1.0", "null", "3000000000"]);
}

#[test]
fn names_ignore_case_unknown_ones_are_skipped_and_the_last_duplicate_wins() {
    let read = |text: &str| json::from_str::<CategoryDto>(text);
    let expected = CategoryDto {
        id: 2,
        name: "é".into(),
        ..Default::default()
    };
    assert_eq!(
        read(r#"{"ID":1,"inconnu":{"a":[1,{"b":null}]},"Name":"\u00e9","id":2}"#).unwrap(),
        expected
    );
    assert!(read(r#"{"id":null}"#).is_err(), "null ne se lit pas dans un nombre");
    assert!(read(r#"{"id":1,}"#).is_err());
    assert!(read(r#"{"id":1} x"#).is_err());
}
