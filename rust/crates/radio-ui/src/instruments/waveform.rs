//! Forme d'onde d'un media (`Waveform.cs`), du deck aux editeurs.

use std::rc::Rc;

use skia_safe::Path;

use super::{
    draw::{self, Instrument, RULER_HEIGHT, clipped, draw_text, faded, fill, polygon, round},
    sampler::{self, View},
};
use crate::{
    registry::types as t,
    render::Painter,
    tree::{ElementId, Tree},
    value::{Brush, Rect, empty_path},
};

/// Ce qu'une onde montre. Celle d'un deck le lit de ses proprietes ; celles d'un editeur, de l'editeur qui les a creees.
#[derive(Debug, Clone)]
pub struct Wave {
    pub peaks: Option<Rc<[u8]>>,
    /// Tranches deja ecrites d'une prise en cours, dont le tampon est plus grand ; zero : toutes.
    pub written: i64,
    pub ms_per_peak: i64,
    pub cue_in: i64,
    pub cue_out: i64,
    pub playhead: i64,
    pub intro_end: Option<i64>,
    pub outro_start: Option<i64>,
    pub segue: Option<i64>,
    pub tone: Rc<str>,
    pub shows_playhead: bool,
    pub shows_labels: bool,
    pub view_start: i64,
    /// Longueur montree ; zero : du debut a la fin du media.
    pub view_length: i64,
    /// Le pic du fichier occupe toute la hauteur ; faux, l'amplitude reelle.
    pub is_normalized: bool,
    pub shows_ruler: bool,
    pub shows_grid: bool,
    /// Ce qui est hors du debut et de la fin est eteint.
    pub dims_outside: bool,
    /// Rien n'est dessine avant cet instant.
    pub visible_from: Option<i64>,
    /// Phrase ecrite quand il n'y a pas d'onde.
    pub empty_text: Rc<str>,
    pub opacity: f64,
}

impl Wave {
    /// Onde d'un editeur : ni tete de lecture ni nom de marqueur, que la couche du dessus dessine.
    pub fn of_editor(tone: &str) -> Self {
        Self {
            peaks: None,
            written: 0,
            ms_per_peak: 20,
            cue_in: 0,
            cue_out: 0,
            playhead: 0,
            intro_end: None,
            outro_start: None,
            segue: None,
            tone: tone.into(),
            shows_playhead: false,
            shows_labels: false,
            view_start: 0,
            view_length: 0,
            is_normalized: true,
            shows_ruler: false,
            shows_grid: true,
            dims_outside: false,
            visible_from: None,
            empty_text: "".into(),
            opacity: 1.0,
        }
    }

    fn of_properties(own: &Instrument<'_>) -> Self {
        let text = |name: &str| own.value(name).as_text().unwrap_or_default().into();
        Self {
            peaks: own.bytes("Peaks"),
            written: own.int("PeakCount"),
            ms_per_peak: own.int("MsPerColumn"),
            cue_in: own.int("CueInMs"),
            cue_out: own.int("CueOutMs"),
            playhead: own.int("PlayheadMs"),
            intro_end: own.optional("IntroEndMs"),
            outro_start: own.optional("OutroStartMs"),
            segue: own.optional("SegueMs"),
            tone: text("Tone"),
            shows_playhead: own.is("ShowPlayhead"),
            shows_labels: own.is("ShowMarkerLabels"),
            view_start: own.int("ViewStartMs"),
            view_length: own.int("ViewLengthMs"),
            is_normalized: own.is("Normalize"),
            shows_ruler: own.is("ShowRuler"),
            shows_grid: own.is("ShowGrid"),
            dims_outside: own.is("DimOutsideCue"),
            visible_from: own.optional("VisibleFromMs"),
            empty_text: text("EmptyText"),
            opacity: 1.0,
        }
    }

    fn of(tree: &Tree, id: ElementId) -> Self {
        let own = Instrument { tree, id };
        let Some(parent) = tree.element(id).visual_parent else {
            return Self::of_properties(&own);
        };
        let rank = tree.element(parent).visual_children.iter().position(|child| *child == id);
        let owner = Instrument { tree, id: parent };
        let read: fn(&Instrument<'_>, usize) -> Self = match tree.element(parent).type_id {
            t::WAVEFORM_EDITOR => super::wave_editor::wave,
            t::MIX_TIMELINE => super::mix_timeline::wave,
            t::VOICE_TRACK_TIMELINE => super::voice_track::wave,
            t::VOICE_OVER_TIMELINE => super::voice_over::wave,
            _ => return Self::of_properties(&own),
        };
        read(&owner, rank.unwrap_or(0))
    }
}

/// Trace garde d'une onde : une tete de lecture qui avance ne le refait pas.
pub struct Shapes {
    key: Key,
    pub envelope: Path,
    pub body: Path,
}

#[derive(Debug, Clone, PartialEq)]
struct Key {
    peaks: Rc<[u8]>,
    written: usize,
    ms_per_peak: i64,
    start: f64,
    length: f64,
    is_zoomed: bool,
    size: (f64, f64),
    scale: f64,
    is_normalized: bool,
}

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

pub fn draw(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    let own = Instrument { tree, id };
    if bounds.width <= 0.0 || bounds.height <= 0.0 {
        return;
    }
    let wave = Wave::of(tree, id);
    faded(painter, wave.opacity, |painter| draw_wave(&own, painter, &wave, bounds));
}

fn draw_wave(own: &Instrument<'_>, painter: &mut Painter, wave: &Wave, bounds: Rect) {
    let is_zoomed = wave.view_length > 0;
    let view = Window {
        start: if is_zoomed { wave.view_start } else { wave.cue_in.max(0) },
        length: if is_zoomed {
            wave.view_length
        } else {
            (wave.cue_out - wave.cue_in).max(1000)
        },
        is_zoomed,
        width: bounds.width,
        height: (bounds.height - if wave.shows_ruler { RULER_HEIGHT } else { 0.0 }).max(4.0),
    };
    let Window { width, height, .. } = view;
    let has_playhead = matches!(&*wave.tone, "OnAir" | "Paused");

    if wave.shows_grid {
        grid(own, painter, &view);
    }
    // Zone de parole, du debut a la fin de l'intro.
    if let Some(intro) = wave.intro_end.filter(|intro| *intro > view.start) {
        fill(painter, &own.brush("Brush.Ready.Soft"), view.band(0.0, view.inside(intro)), 0.0);
    }

    let left = wave.visible_from.map_or(0.0, |from| view.inside(from));
    clipped(painter, view.band(left, width), |painter| {
        let axis = Rect::new(0.0, round(height / 2.0), width, 1.0);
        if let Some(shapes) = shapes(own, wave, &view, bounds.height) {
            let split = if has_playhead { view.inside(wave.playhead) } else { 0.0 };
            let remaining = own.brush(match &*wave.tone {
                "OnAir" => "Brush.Wave.Remaining",
                "Editor" | "Next" => "Brush.Text.Secondary",
                "Ready" => "Brush.Wave.Ready",
                "Paused" => "Brush.Warning",
                "Voice" => "Brush.Cue",
                _ => "Brush.Wave.Idle",
            });
            let mut part = |from: f64, to: f64, brush: &Brush, opacity: f64| {
                clipped(painter, view.band(from, to), |painter| {
                    faded(painter, opacity, |painter| painter.geometry(Some(brush), None, &shapes.envelope));
                    painter.geometry(Some(brush), None, &shapes.body);
                });
            };
            if split > 0.0 {
                part(0.0, split, &own.brush("Brush.Wave.Played"), 0.55);
            }
            part(split, width, &remaining, 0.45);
            if is_zoomed {
                fill(painter, &own.brush("Brush.Hairline.Strong"), axis, 0.0);
            }
        } else {
            // Jamais analyse : un axe, et la raison si l'ecran en donne une.
            fill(painter, &own.brush("Brush.Hairline.Strong"), axis, 0.0);
            missing(own, painter, &wave.empty_text, &view);
        }
        if wave.dims_outside {
            let scrim = own.brush("Brush.Scrim");
            fill(painter, &scrim, view.band(0.0, view.inside(wave.cue_in)), 0.0);
            if wave.cue_out > 0 {
                fill(painter, &scrim, view.band(view.inside(wave.cue_out), width), 0.0);
            }
        }
    });

    if wave.shows_ruler {
        let area = Rect::new(0.0, height, width, RULER_HEIGHT);
        draw::ruler(own, painter, area, (view.start, view.length), None, None);
    }
    for (ms, key, label) in [
        (wave.intro_end, "Brush.Marker.Intro", "INTRO"),
        (wave.outro_start, "Brush.Marker.Outro", "OUTRO"),
        (wave.segue, "Brush.Marker.Segue", "ENCH."),
    ] {
        let Some(ms) = ms.filter(|ms| (view.start..=view.start + view.length).contains(ms)) else {
            continue;
        };
        let brush = own.brush(key);
        let x = round(view.at(ms).clamp(0.0, (width - 1.0).max(0.0)));
        fill(painter, &brush, view.band(x, x + 1.0), 0.0);
        if wave.shows_labels {
            let text = own.text(label, "Font.Mono", 600, 9.0, brush);
            let place = if x + 3.0 + text.width > width {
                x - 3.0 - text.width
            } else {
                x + 3.0
            };
            draw_text(painter, &text, place, 1.0);
        }
    }
    if has_playhead && wave.shows_playhead {
        let head = own.brush("Brush.Playhead");
        let x = round(view.at(wave.playhead).clamp(0.0, (width - 2.0).max(0.0)));
        fill(painter, &head, view.band(x - 0.5, x + 1.5), 0.0);
        let triangle = polygon([(x - 4.0, 0.0), (x + 5.0, 0.0), (x + 0.5, 5.0)]);
        painter.geometry(Some(&head), None, &triangle);
    }
}

/// Enveloppe et corps de l'onde ; rien sans pics ou sans place. Refaits quand les pics, la vue ou la taille changent.
fn shapes(own: &Instrument<'_>, wave: &Wave, view: &Window, full_height: f64) -> Option<Rc<Shapes>> {
    let peaks = wave.peaks.as_ref()?;
    let written = usize::try_from(wave.written).unwrap_or(0);
    let written = if (1..peaks.len()).contains(&written) {
        written
    } else {
        peaks.len()
    };
    if written == 0 || view.width < 2.0 || full_height < 2.0 {
        return None;
    }
    let key = Key {
        peaks: peaks.clone(),
        written,
        ms_per_peak: wave.ms_per_peak,
        start: view.start as f64,
        length: view.length as f64,
        is_zoomed: view.is_zoomed,
        size: (view.width, view.height),
        scale: own.tree.scale(),
        is_normalized: wave.is_normalized,
    };
    Some(kept(own, key, |key| {
        let columns = round(key.size.0 * key.scale);
        let sampled = View {
            start_ms: key.start,
            length_ms: key.length,
            columns: (columns as usize).max(1),
        };
        // Sur le deck, le relief du morceau ; dans un editeur ou a l'echelle, l'amplitude reelle, sur laquelle on pose un point.
        let sample = if !key.is_zoomed && key.is_normalized {
            sampler::overview
        } else {
            sampler::sample
        };
        let peaks = &key.peaks[..key.written];
        let columns = sample(peaks, key.ms_per_peak, sampled, sampler::display_scale(peaks, key.is_normalized));
        let middle = key.size.1 / 2.0;
        let half = middle - if key.is_zoomed { 3.0 } else { 1.0 };
        let shape = |heights: &[f64]| mirrored(heights, 1.0 / key.scale, middle, half);
        (shape(&columns.envelope), shape(&columns.body))
    }))
}

/// Trace deja fait pour cette onde et cette vue, ou a faire.
fn kept(own: &Instrument<'_>, key: Key, build: impl FnOnce(&Key) -> (Path, Path)) -> Rc<Shapes> {
    let shapes = &own.tree.behaviours.instruments.shapes;
    if let Some(shapes) = shapes.borrow().get(&own.id).filter(|shapes| shapes.key == key) {
        return shapes.clone();
    }
    let (envelope, body) = build(&key);
    let built = Rc::new(Shapes { key, envelope, body });
    shapes.borrow_mut().insert(own.id, built.clone());
    built
}

/// Tout le fichier, dans la vue d'ensemble de l'editeur.
pub fn whole(own: &Instrument<'_>, width: f64, height: f64) -> Option<Rc<Shapes>> {
    let peaks = own.bytes("Peaks").filter(|peaks| !peaks.is_empty())?;
    let ms_per_peak = own.int("MsPerColumn");
    if ms_per_peak <= 0 {
        return None;
    }
    let key = Key {
        written: peaks.len(),
        start: 0.0,
        length: (peaks.len() as f64 * ms_per_peak as f64).max(1.0),
        peaks,
        ms_per_peak,
        is_zoomed: true,
        size: (width, height),
        scale: own.tree.scale(),
        is_normalized: own.is("Normalize"),
    };
    Some(kept(own, key, |key| {
        let columns = (width * key.scale).ceil().max(1.0);
        let sampled = View {
            start_ms: key.start,
            length_ms: key.length,
            columns: columns as usize,
        };
        let scale = sampler::display_scale(&key.peaks, key.is_normalized);
        let columns_of = sampler::sample(&key.peaks, key.ms_per_peak, sampled, scale);
        let middle = height / 2.0;
        (mirrored(&columns_of.envelope, width / columns, middle, middle - 3.0), empty_path())
    }))
}

/// Figure fermee, symetrique autour d'un axe.
fn mirrored(heights: &[f64], column: f64, middle: f64, half: f64) -> Path {
    let side = |sign: f64| move |(x, height): (usize, &f64)| ((x as f64 + 0.5) * column, middle + sign * (height * half));
    let points = heights.iter().enumerate();
    polygon(points.clone().map(side(-1.0)).chain(points.rev().map(side(1.0))))
}

/// Raison de l'absence d'onde, sur un aplat au milieu.
fn missing(own: &Instrument<'_>, painter: &mut Painter, reason: &str, view: &Window) {
    if reason.is_empty() {
        return;
    }
    let text = own.label(reason, 500, 12.0, own.brush("Brush.Text.Muted"));
    let (left, top) = (view.width / 2.0 - text.width / 2.0, view.height / 2.0 - text.height / 2.0);
    let plate = Rect::new(left - 8.0, top - 3.0, text.width + 16.0, text.height + 6.0);
    fill(painter, &own.brush("Brush.Bg"), plate, 0.0);
    draw_text(painter, &text, left, top);
}

fn grid(own: &Instrument<'_>, painter: &mut Painter, view: &Window) {
    let (light, strong) = (own.brush("Brush.Hairline"), own.brush("Brush.Hairline.Strong"));
    let widest = own.text("00:00.0", "Font.Mono", 500, 11.0, light.clone()).width;
    let (major, ticks) = draw::ticks(view.length, view.width, widest, view.start, 0);
    for ms in ticks {
        let x = round(view.at(ms));
        if x < 0.0 || x > view.width {
            continue;
        }
        let (brush, opacity) = if ms % major == 0 { (&strong, 1.0) } else { (&light, 0.8) };
        faded(painter, opacity, |painter| fill(painter, brush, view.band(x, x + 1.0), 0.0));
    }
}
