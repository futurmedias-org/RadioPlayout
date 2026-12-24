use radio_audio::{FadeCurve, FadeShapes};

const CURVES: [FadeCurve; 3] = [FadeCurve::Linear, FadeCurve::Logarithmic, FadeCurve::SCurve];

#[test]
fn fade_out_starts_at_unity_ends_at_zero_and_is_monotonic() {
    for curve in CURVES {
        assert_eq!(FadeShapes::fade_out(curve, 0.0), 1.0);
        assert_eq!(FadeShapes::fade_out(curve, 1.0), 0.0);
        let mut previous = 1f32;
        for i in 1..=1000 {
            let t = i as f32 / 1000.0;
            let g = FadeShapes::fade_out(curve, t);
            assert!(g <= previous + 1e-6, "la courbe {curve:?} doit etre decroissante (t={t})");
            assert!((0.0..=1.0).contains(&g));
            previous = g;
        }
    }
}

#[test]
fn fade_in_is_mirror_of_fade_out() {
    for curve in CURVES {
        for i in 0..=100 {
            let t = i as f32 / 100.0;
            assert_close!(FadeShapes::fade_in(curve, t), FadeShapes::fade_out(curve, 1.0 - t), 1e-6);
        }
    }
}

#[test]
fn linear_is_identity_complement() {
    assert_close!(FadeShapes::fade_out(FadeCurve::Linear, 0.25), 0.75, 1e-6);
}

#[test]
fn s_curve_is_symmetric_around_half() {
    let at = |t| FadeShapes::fade_out(FadeCurve::SCurve, t);
    assert_close!(at(0.5), 0.5, 1e-6);
    assert_close!(at(0.2) + at(0.8), 1.0, 1e-6);
}

#[test]
fn logarithmic_drops_faster_in_db_than_linear_at_start() {
    // A mi-parcours, la courbe log est deja a environ -30 dB, la lineaire a -6 dB.
    let half = |curve| FadeShapes::linear_to_db(FadeShapes::fade_out(curve, 0.5));
    assert!(half(FadeCurve::Logarithmic) < -25.0);
    assert_close!(half(FadeCurve::Linear), -6.02, 0.05);
}

#[test]
fn db_conversion_roundtrips() {
    assert_eq!(FadeShapes::db_to_linear(0.0), 1.0);
    assert_close!(FadeShapes::db_to_linear(-6.0206), 0.5, 1e-4);
    assert_close!(FadeShapes::linear_to_db(FadeShapes::db_to_linear(-23.0)), -23.0, 1e-3);
}
