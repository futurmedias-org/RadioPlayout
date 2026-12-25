//! Rotations multi-semaines et mensuelles : correspondance par date. `Resolver_prefers_month_then_week_cycle_then_default_and_exceptions_still_win`
//! teste `GridResolver` : il se porte avec le serveur.

use chrono::{Days, NaiveDate};
use radio_contracts::grid_rotation::*;

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

#[test]
fn week_cycles_are_continuous_across_the_year_change() {
    // Lundi 29/12/2025 et lundi 05/01/2026 sont deux semaines consecutives : dans un cycle de 2 elles alternent.
    let (last2025, first2026) = (day(2025, 12, 29), day(2026, 1, 5));
    assert_eq!(week_index(first2026), week_index(last2025) + 1);
    assert_ne!(matches("w1of2", last2025), matches("w1of2", first2026));
    assert_ne!(
        matches("w1of2", last2025),
        matches("w2of2", last2025),
        "une seule des deux semaines du cycle"
    );
    // Toute la semaine (lundi -> dimanche) est dans la meme semaine du cycle.
    let monday = day(2026, 9, 21);
    for d in 0..7 {
        assert_eq!(matches("w1of3", monday + Days::new(d)), matches("w1of3", monday));
    }
    assert!(
        !(matches("w1of3", monday) && matches("w1of3", monday + Days::new(7))),
        "deux semaines consecutives ne sont jamais toutes deux la semaine 1 sur 3"
    );
}

#[test]
fn exactly_one_week_of_each_cycle_matches_any_date() {
    let date = day(2026, 9, 21);
    for n in 2..=4 {
        assert_eq!((1..=n).filter(|k| matches(&format!("w{k}of{n}"), date)).count(), 1, "cycle de {n}");
    }
    assert!(matches(DEFAULT, date));
}

#[test]
fn month_first_and_last_mean_the_first_and_last_weekday_of_the_month() {
    assert!(matches(MONTH_FIRST, day(2026, 9, 7)), "1er lundi de septembre 2026");
    assert!(!matches(MONTH_FIRST, day(2026, 9, 14)));
    assert!(matches(MONTH_LAST, day(2026, 9, 28)), "dernier lundi");
    assert!(!matches(MONTH_LAST, day(2026, 9, 21)));
    assert!(matches(MONTH_LAST, day(2026, 2, 22)), "fevrier 2026 a 28 jours : 22..28");
}

#[test]
fn keys_are_validated_labelled_and_ordered_by_specificity() {
    assert_eq!(all().first().unwrap(), DEFAULT);
    assert!(all().iter().any(|k| k == "w2of3"));
    assert_eq!(all().last().unwrap(), MONTH_LAST);
    assert!(is_valid(Some("w4of4")));
    assert!(!is_valid(Some("w5of4")));
    assert!(!is_valid(Some("toto")));
    assert_eq!(label("w2of3"), "Semaine 2 sur 3");
    assert_eq!(label(MONTH_FIRST), "1er du mois");
    assert_eq!([DEFAULT, "w1of2", MONTH_LAST].map(specificity), [0, 1, 2]);
}
