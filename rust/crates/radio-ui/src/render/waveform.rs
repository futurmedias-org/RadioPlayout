//! Forme d'onde d'un media (`Waveform.cs`), du deck aux editeurs.

use skia_safe::Path;

use super::{
    instruments::{Instrument, draw_text, faded, fill},
    painter::{Painter, RoundedRect},
    waveform_sampler::{self as sampler, View},
};
use crate::{
    tree::{ElementId, Tree},
    value::{Brush, CornerRadius, Rect, Value, empty_path},
};

/// Hauteur de la regle.
const RULER: f64 = 22.0;

/// La vue d'une onde : quelle partie du media, sur quelle place.
struct Window {
    start: i64,
    length: i64,
    is_zoomed: bool,
    width: f64,
    height: f64,
}

impl Window {
    fn at(&self, ms: i64) -> f64 {
        (ms - self.start) as f64 / self.length as f64 * self.width
    }

    fn inside(&self, ms: i64) -> f64 {
        self.at(ms).clamp(0.0, self.width)
    }

    /// Bande verticale sur toute la hauteur.
    fn band(&self, from: f64, to: f64) -> Rect {
        Rect::new(from, 0.0, to - from, self.height)
    }
}

pub fn waveform(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    let own = Instrument { tree, id };
    if bounds.width <= 0.0 || bounds.height <= 0.0 {
        return;
    }
    let is = |name| own.value(name) == Value::Bool(true);
    let ms = |name| own.value(name).as_int();
    let tone = own.value("Tone");
    let tone = tone.as_text().unwrap_or_default();
    let (cue_in, cue_out) = (ms("CueInMs").unwrap_or(0), ms("CueOutMs").unwrap_or(0));
    let zoom = ms("ViewLengthMs").filter(|length| *length > 0);
    let shows_ruler = is("ShowRuler");
    let view = Window {
        start: if zoom.is_some() {
            ms("ViewStartMs").unwrap_or(0)
        } else {
            cue_in.max(0)
        },
        length: zoom.unwrap_or((cue_out - cue_in).max(1000)),
        is_zoomed: zoom.is_some(),
        width: bounds.width,
        height: (bounds.height - if shows_ruler { RULER } else { 0.0 }).max(4.0),
    };
    let Window { width, height, .. } = view;
    let playhead = ms("PlayheadMs").unwrap_or(0);
    let has_playhead = matches!(tone, "OnAir" | "Paused");

    if is("ShowGrid") {
        grid(&own, painter, &view);
    }
    // Zone de parole, du debut a la fin de l'intro.
    if let Some(intro) = ms("IntroEndMs").filter(|intro| *intro > view.start) {
        fill(painter, &own.brush("Brush.Ready.Soft"), view.band(0.0, view.inside(intro)), 0.0);
    }

    let left = ms("VisibleFromMs").map_or(0.0, |from| view.inside(from));
    clipped(painter, view.band(left, width), |painter| {
        let axis = Rect::new(0.0, (height / 2.0).round_ties_even(), width, 1.0);
        if let Some((envelope, body)) = shapes(&own, &view, bounds.height) {
            let split = if has_playhead { view.inside(playhead) } else { 0.0 };
            let remaining = own.brush(match tone {
                "OnAir" => "Brush.Wave.Remaining",
                "Editor" | "Next" => "Brush.Text.Secondary",
                "Ready" => "Brush.Wave.Ready",
                "Paused" => "Brush.Warning",
                "Voice" => "Brush.Cue",
                _ => "Brush.Wave.Idle",
            });
            let mut part = |from: f64, to: f64, brush: &Brush, opacity: f64| {
                clipped(painter, view.band(from, to), |painter| {
                    faded(painter, opacity, |painter| painter.geometry(Some(brush), None, &envelope));
                    painter.geometry(Some(brush), None, &body);
                });
            };
            if split > 0.0 {
                part(0.0, split, &own.brush("Brush.Wave.Played"), 0.55);
            }
            part(split, width, &remaining, 0.45);
            if view.is_zoomed {
                fill(painter, &own.brush("Brush.Hairline.Strong"), axis, 0.0);
            }
        } else {
            // Jamais analyse : un axe, et la raison si l'ecran en donne une.
            fill(painter, &own.brush("Brush.Hairline.Strong"), axis, 0.0);
            missing(&own, painter, &view);
        }
        if is("DimOutsideCue") {
            let scrim = own.brush("Brush.Scrim");
            fill(painter, &scrim, view.band(0.0, view.inside(cue_in)), 0.0);
            if cue_out > 0 {
                fill(painter, &scrim, view.band(view.inside(cue_out), width), 0.0);
            }
        }
    });

    if shows_ruler {
        ruler(&own, painter, &view);
    }
    for (name, key, label) in [
        ("IntroEndMs", "Brush.Marker.Intro", "INTRO"),
        ("OutroStartMs", "Brush.Marker.Outro", "OUTRO"),
        ("SegueMs", "Brush.Marker.Segue", "ENCH."),
    ] {
        let Some(ms) = ms(name).filter(|ms| (view.start..=view.start + view.length).contains(ms)) else {
            continue;
        };
        let brush = own.brush(key);
        let x = view.at(ms).clamp(0.0, (width - 1.0).max(0.0)).round_ties_even();
        fill(painter, &brush, view.band(x, x + 1.0), 0.0);
        if is("ShowMarkerLabels") {
            let text = own.text(label, "Font.Mono", 600, 9.0, brush);
            let place = if x + 3.0 + text.width > width {
                x - 3.0 - text.width
            } else {
                x + 3.0
            };
            draw_text(painter, &text, place, 1.0);
        }
    }
    if has_playhead && is("ShowPlayhead") {
        let head = own.brush("Brush.Playhead");
        let x = view.at(playhead).clamp(0.0, (width - 2.0).max(0.0)).round_ties_even();
        fill(painter, &head, view.band(x - 0.5, x + 1.5), 0.0);
        let triangle = polygon([(x - 4.0, 0.0), (x + 5.0, 0.0), (x + 0.5, 5.0)]);
        painter.geometry(Some(&head), None, &triangle);
    }
}

fn clipped(painter: &mut Painter, clip: Rect, draw: impl FnOnce(&mut Painter)) {
    painter.push_smooth_clip(RoundedRect::new(clip, CornerRadius::default()));
    draw(painter);
    painter.pop_clip();
}

fn polygon(points: impl IntoIterator<Item = (f64, f64)>) -> Path {
    let mut path = empty_path();
    for (index, (x, y)) in points.into_iter().enumerate() {
        let point = (x as f32, y as f32);
        if index == 0 {
            path.move_to(point);
        } else {
            path.line_to(point);
        }
    }
    path.close();
    path
}

/// Enveloppe et corps de l'onde, symetriques autour de l'axe ; rien sans pics ou sans place.
fn shapes(own: &Instrument<'_>, view: &Window, full_height: f64) -> Option<(Path, Path)> {
    let Value::Bytes(peaks) = own.value("Peaks") else { return None };
    // Une prise en cours remplit un tampon plus grand qu'elle.
    let written = own.value("PeakCount").as_int().and_then(|count| usize::try_from(count).ok());
    let peaks = written
        .filter(|count| *count > 0)
        .and_then(|count| peaks.get(..count))
        .unwrap_or(&peaks);
    if peaks.is_empty() || view.width < 2.0 || full_height < 2.0 {
        return None;
    }
    let scale = own.tree.scale();
    let normalize = own.value("Normalize") == Value::Bool(true);
    let sampled = View {
        start_ms: view.start as f64,
        length_ms: view.length as f64,
        columns: ((view.width * scale).round_ties_even() as usize).max(1),
    };
    // Sur le deck, le relief du morceau ; dans un editeur ou a l'echelle, l'amplitude reelle, sur laquelle on pose un point.
    let sample = if !view.is_zoomed && normalize {
        sampler::overview
    } else {
        sampler::sample
    };
    let ms_per_peak = own.value("MsPerColumn").as_int().unwrap_or(0);
    let columns = sample(peaks, ms_per_peak, sampled, sampler::display_scale(peaks, normalize));
    let middle = view.height / 2.0;
    let half = middle - if view.is_zoomed { 3.0 } else { 1.0 };
    let column = 1.0 / scale;
    let mirrored = |heights: &[f64]| {
        let side = |sign: f64| move |(x, height): (usize, &f64)| ((x as f64 + 0.5) * column, middle + sign * (height * half));
        polygon(
            heights
                .iter()
                .enumerate()
                .map(side(-1.0))
                .chain(heights.iter().enumerate().rev().map(side(1.0))),
        )
    };
    Some((mirrored(&columns.envelope), mirrored(&columns.body)))
}

/// Raison de l'absence d'onde, sur un aplat au milieu.
fn missing(own: &Instrument<'_>, painter: &mut Painter, view: &Window) {
    let reason = own.value("EmptyText");
    let Some(reason) = reason.as_text().filter(|reason| !reason.is_empty()) else {
        return;
    };
    let text = own.text(reason, "Font.UI", 500, 12.0, own.brush("Brush.Text.Muted"));
    let (left, top) = (view.width / 2.0 - text.width / 2.0, view.height / 2.0 - text.height / 2.0);
    let plate = Rect::new(left - 8.0, top - 3.0, text.width + 16.0, text.height + 6.0);
    fill(painter, &own.brush("Brush.Bg"), plate, 0.0);
    draw_text(painter, &text, left, top);
}

/// Pas majeur et mineur de la grille et de la regle, puis les instants de leurs traits.
fn ticks(own: &Instrument<'_>, view: &Window) -> (i64, impl Iterator<Item = i64> + use<>) {
    let widest = own.text("00:00.0", "Font.Mono", 500, 11.0, own.brush("Brush.Text.Muted")).width;
    let (major, minor) = sampler::tick_step(view.length as f64, view.width, widest);
    let end = view.start + view.length;
    let first = view.start.div_euclid(minor) * minor;
    (
        major,
        (0..).map(move |index| first + index * minor).take_while(move |ms| *ms <= end),
    )
}

fn grid(own: &Instrument<'_>, painter: &mut Painter, view: &Window) {
    let (light, strong) = (own.brush("Brush.Hairline"), own.brush("Brush.Hairline.Strong"));
    let (major, ticks) = ticks(own, view);
    for ms in ticks {
        let x = view.at(ms).round_ties_even();
        if x < 0.0 || x > view.width {
            continue;
        }
        let (brush, opacity) = if ms % major == 0 { (&strong, 1.0) } else { (&light, 0.8) };
        faded(painter, opacity, |painter| fill(painter, brush, view.band(x, x + 1.0), 0.0));
    }
}

/// `WaveRender.DrawRuler`, en temps du fichier.
fn ruler(own: &Instrument<'_>, painter: &mut Painter, view: &Window) {
    if view.width < 4.0 {
        return;
    }
    let (top, width) = (view.height, view.width);
    fill(painter, &own.brush("Brush.Layer2"), Rect::new(0.0, top, width, RULER), 0.0);
    fill(painter, &own.brush("Brush.Hairline"), Rect::new(0.0, top, width, 1.0), 0.0);
    let (muted, strong) = (own.brush("Brush.Text.Muted"), own.brush("Brush.Text.Secondary"));
    let (major, ticks) = ticks(own, view);
    let mut last = f64::NEG_INFINITY;
    for ms in ticks {
        let x = view.at(ms).round_ties_even();
        if x + 0.5 < 0.0 || x + 0.5 > width {
            continue;
        }
        let is_major = ms % major == 0;
        let (brush, length) = if is_major { (&strong, 7.0) } else { (&muted, 4.0) };
        fill(painter, brush, Rect::new(x, top + 1.0, 1.0, length), 0.0);
        if !is_major {
            continue;
        }
        let text = own.text(&sampler::tick_label(ms, major), "Font.Mono", 500, 11.0, strong.clone());
        let left = x + 3.5;
        if left + text.width <= width && left > last + 4.0 {
            draw_text(painter, &text, left, top + 5.0);
            last = left + text.width;
        }
    }
}
