//! Mathematiques du rendu de forme d'onde : reduction, courbe lisse, corps, normalisation, graduations, partage joue / restant.

use radio_client_presentation::waveforms::waveform_sampler::{
    BODY_SCALE, BODY_WINDOW, TICK_LABEL_GAP, TICK_STEPS, body, catmull_rom, choose_tick_step, display_scale, file_peak, format_tick,
    played_width, sample,
};

#[track_caller]
fn close(value: f64, expected: f64, precision: f64) {
    assert!((value - expected).abs() <= precision, "{value} au lieu de {expected}");
}

fn max(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::MIN, f64::max)
}

fn min(values: &[f64]) -> f64 {
    values.iter().copied().fold(f64::MAX, f64::min)
}

// ---- reduction (dezoome)

#[test]
fn zoomed_out_each_pixel_takes_the_max_of_the_data_columns_it_covers() {
    // 4 colonnes de 20 ms, 2 pixels de 40 ms
    let s = sample(&[10, 200, 30, 40], 20, 0.0, 80.0, 2, 1.0);
    assert!(!s.interpolated);
    assert_eq!(s.count(), 2);
    close(s.envelope[0], 200.0 / 255.0, 1e-9);
    close(s.envelope[1], 40.0 / 255.0, 1e-9);
}

#[test]
fn zoomed_out_no_peak_is_lost_between_pixels() {
    let mut peaks = vec![0; 1000];
    peaks[377] = 255;
    // 3,33 colonnes par pixel, pas entier
    let s = sample(&peaks, 20, 0.0, 20_000.0, 300, 1.0);
    close(max(&s.envelope), 1.0, 1e-9);
    assert_eq!(
        s.envelope.iter().filter(|v| **v > 0.0).count(),
        1,
        "la crete est dans exactement un pixel"
    );
}

#[test]
fn outside_the_file_the_envelope_is_silent() {
    // De −40 ms a +80 ms, 20 ms par pixel
    let s = sample(&[100, 100], 20, -40.0, 120.0, 6, 1.0);
    assert_eq!(s.envelope, [0.0, 0.0, 100.0 / 255.0, 100.0 / 255.0, 0.0, 0.0]);
}

// ---- courbe lisse (zoome)

#[test]
fn zoomed_in_draws_one_point_per_pixel_along_a_smooth_curve_never_steps() {
    // Marche de 50 a 200 entre les centres 50 ms et 70 ms ; 1 px = 1 ms
    let s = sample(&[50, 50, 50, 200, 200, 200], 20, 0.0, 120.0, 120, 1.0);
    assert!(s.interpolated);
    assert_eq!(s.count(), 120, "un point par pixel, pas un point par colonne de donnees");
    let ramp = &s.envelope[50..70];
    assert!(ramp.is_sorted());
    let mut distinct = ramp.to_vec();
    distinct.dedup();
    assert!(distinct.len() >= 15, "la transition passe par des valeurs intermediaires");
    close(s.envelope[60], 125.0 / 255.0, 0.03);
    close(s.envelope[10], 50.0 / 255.0, 1e-6);
}

#[test]
fn zoomed_in_curve_is_clamped_and_hits_the_data_points() {
    // 10 px par ms
    let s = sample(&[0, 0, 255, 255, 0, 0], 20, 0.0, 120.0, 1200, 1.0);
    assert!(
        s.envelope.iter().all(|v| (0.0..=1.0).contains(v)),
        "la courbe peut depasser, l'affichage jamais"
    );
    close(s.envelope[505], 1.0, 0.01);
    close(s.envelope[105], 0.0, 0.01);
}

#[test]
fn catmull_rom_interpolates_the_end_points_and_is_symmetric() {
    assert_eq!(catmull_rom(0.0, 10.0, 20.0, 30.0, 0.0), 10.0);
    assert_eq!(catmull_rom(0.0, 10.0, 20.0, 30.0, 1.0), 20.0);
    close(catmull_rom(0.0, 10.0, 20.0, 30.0, 0.5), 15.0, 1e-9);
}

// ---- corps

#[test]
fn body_is_a_moving_average_scaled_and_never_above_the_envelope() {
    assert!(body(&[1.0; 20]).iter().all(|v| (v - BODY_SCALE).abs() < 1e-9));

    let impulse = [0.0, 0.0, 1.0, 0.0, 0.0];
    let smooth = body(&impulse);
    close(smooth[2], 1.0 / BODY_WINDOW as f64 * BODY_SCALE, 1e-9);
    assert_eq!(smooth[..2], [0.0, 0.0], "jamais au-dessus de l'enveloppe, meme lissee");
    assert!(smooth.iter().zip(impulse).all(|(smooth, raw)| *smooth <= raw));
}

#[test]
fn body_scale_and_window_are_in_the_agreed_ranges() {
    const { assert!(BODY_SCALE >= 0.6 && BODY_SCALE <= 0.7) };
    const { assert!(BODY_WINDOW >= 3 && BODY_WINDOW <= 5) };
    const { assert!(BODY_WINDOW % 2 == 1, "fenetre centree") };
}

// ---- normalisation

#[test]
fn normalised_view_fills_the_height_for_a_quiet_file_and_one_to_one_does_not() {
    let quiet: Vec<u8> = (0..500u32).map(|i| (20 + i % 45) as u8).collect();
    let peak = file_peak(&quiet);
    assert_eq!(peak, 64);
    let shown = |normalize| max(&sample(&quiet, 20, 0.0, 10_000.0, 250, display_scale(peak, normalize)).envelope);
    close(shown(true), 1.0, 1e-9);
    close(shown(false), 64.0 / 255.0, 1e-9);
    assert_eq!(display_scale(0, true), 1.0, "fichier silencieux : pas de division par zero");
    assert_eq!(display_scale(255, true), 1.0, "fichier deja a pleine echelle");
}

#[test]
fn display_scale_is_the_same_whatever_the_zoom() {
    let mut peaks = vec![30; 2000];
    peaks[1000] = 120;
    let scale = display_scale(file_peak(&peaks), true);
    let whole = sample(&peaks, 20, 0.0, 40_000.0, 800, scale);
    let zoomed = sample(&peaks, 20, 19_000.0, 2_000.0, 800, scale);
    close(max(&whole.envelope), 1.0, 1e-9);
    close(max(&zoomed.envelope), 1.0, 0.01);
    close(min(&whole.envelope), 30.0 / 120.0, 1e-9);
    close(zoomed.envelope[10], 30.0 / 120.0, 1e-6);
}

// ---- graduations

#[test]
fn tick_step_is_the_finest_that_keeps_labels_apart() {
    for (view, width, major, minor) in [
        (185_000.0, 1400.0, 10_000, 2000),
        (2_000.0, 1400.0, 100, 50),
        (20_000.0, 1400.0, 1000, 200),
        (60_000.0, 700.0, 10_000, 2000),
        (3_600_000.0, 1400.0, 300_000, 60_000),
    ] {
        assert_eq!(choose_tick_step(view, width, 48.0), (major, minor));
    }
}

#[test]
fn tick_labels_never_collide_at_any_zoom_or_width() {
    let label = 48.0;
    for view in [1000.0, 2000.0, 5000.0, 20_000.0, 60_000.0, 185_000.0, 600_000.0, 3_600_000.0] {
        for width in [300.0, 700.0, 1400.0, 2560.0, 3840.0] {
            let (major, minor) = choose_tick_step(view, width, label);
            assert!(
                width * f64::from(major) / view >= label + TICK_LABEL_GAP,
                "{view} ms sur {width} px"
            );
            assert!(TICK_STEPS.contains(&major));
            assert_eq!(major % minor, 0, "les traits fins tombent sur les etiquettes");
            assert!(minor < major);
        }
    }
}

#[test]
fn tick_labels_are_m_ss_with_tenths_under_one_second() {
    for (ms, major, expected) in [
        (65_400, 500, "1:05.4"),
        (65_400, 1000, "1:05"),
        (0, 5000, "0:00"),
        (600_000, 60_000, "10:00"),
        (1_500, 100, "0:01.5"),
    ] {
        assert_eq!(format_tick(ms, major), expected);
    }
}

// ---- joue / restant

#[test]
fn played_width_splits_the_view_at_the_playhead() {
    for (playhead, start, length, width, expected) in [
        (5000, 0, 10_000, 200.0, 100.0),
        (-100, 0, 10_000, 200.0, 0.0),
        (12_000, 0, 10_000, 200.0, 200.0),
        (2_500, 2_000, 2_000, 400.0, 100.0),
        (5000, 0, 0, 200.0, 0.0),
    ] {
        close(played_width(playhead, start, length, width), expected, 1e-9);
    }
}

// ---- bords

#[test]
fn empty_input_yields_silence_without_throwing() {
    assert_eq!(sample(&[], 20, 0.0, 1000.0, 10, 1.0).envelope, [0.0; 10]);
    assert_eq!(sample(&[1], 0, 0.0, 1000.0, 10, 1.0).envelope, [0.0; 10]);
    assert_eq!(sample(&[1], 20, 0.0, 1000.0, 0, 1.0).count(), 0);
    assert_eq!(file_peak(&[]), 0);
}
