//! Mise en lignes d'un texte : coupure, troncature, alignement et hauteurs. Portage de `TextLayout`, `TextFormatterImpl`, `TextLineImpl` et
//! `TextEllipsisHelper` d'Avalonia, pour un texte ecrit de gauche a droite.
//!
//! Les longueurs sont en octets et non en unites UTF-16 : elles ne servent qu'a se comparer entre elles.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

use skia_safe::Canvas;
use unicode_segmentation::UnicodeSegmentation;

use super::{
    FontFace, FontLibrary, Glyph, GlyphRun, Typeface,
    line_break::{LineBreaks, is_white_space},
};
use crate::{
    math::{greater_than, is_zero},
    render::fill_paint,
    value::{
        Brush, Rect,
        enums::{TextAlignment, TextTrimming, TextWrapping},
    },
};

/// Mise en forme d'un morceau de texte.
#[derive(Debug, Clone, PartialEq)]
pub struct RunStyle {
    pub typeface: Typeface,
    pub size: f64,
    pub brush: Option<Brush>,
    pub is_underlined: bool,
}

/// Un morceau de texte d'une seule mise en forme.
#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub text: Rc<str>,
    pub style: RunStyle,
}

/// Reglages d'un paragraphe.
#[derive(Debug, Clone, PartialEq)]
pub struct TextOptions {
    /// Mise en forme par defaut : hauteur minimale des lignes et points de suspension.
    pub style: RunStyle,
    pub wrapping: TextWrapping,
    pub trimming: TextTrimming,
    pub alignment: TextAlignment,
    /// Hauteur imposee des lignes, ou NaN.
    pub line_height: f64,
    pub line_spacing: f64,
    pub letter_spacing: f64,
    pub max_width: f64,
    pub max_height: f64,
    /// Nombre maximal de lignes, ou zero.
    pub max_lines: usize,
    /// Le texte est donne seul a `TextLayout`, sans la marque de fin que `TextBlock` ajoute : avec `WrapWithOverflow`, un mot trop long y deborde au lieu
    /// d'etre coupe.
    pub is_bare: bool,
}

impl TextOptions {
    /// Un texte sans contrainte, comme `FormattedText`.
    pub fn free(style: RunStyle) -> Self {
        Self {
            style,
            wrapping: TextWrapping::NoWrap,
            trimming: TextTrimming::None,
            alignment: TextAlignment::Left,
            line_height: f64::NAN,
            line_spacing: 0.0,
            letter_spacing: 0.0,
            max_width: f64::INFINITY,
            max_height: f64::INFINITY,
            max_lines: 0,
            is_bare: true,
        }
    }
}

/// Morceau d'une ligne.
#[derive(Debug, Clone)]
pub(super) enum Run {
    Text(ShapedRun),
    /// Fin du paragraphe, comptee pour un caractere.
    End,
}

#[derive(Debug, Clone)]
pub(super) struct ShapedRun {
    pub text: Rc<str>,
    face: Rc<FontFace>,
    size: f64,
    brush: Option<Brush>,
    is_underlined: bool,
    pub glyphs: Vec<Glyph>,
}

/// Ce qui suit une ligne.
#[derive(Debug, Clone)]
pub(super) enum After {
    /// Un saut de ligne ecrit dans le texte.
    Break,
    EndOfParagraph,
    /// Le reste d'une ligne coupee, deja mis en forme.
    Rest(Vec<Run>),
}

#[derive(Debug)]
pub(super) struct Line {
    pub runs: Vec<Run>,
    pub length: usize,
    after: After,
    pub start: f64,
    width: f64,
    pub width_with_spaces: f64,
    pub height: f64,
    baseline: f64,
}

/// Un texte mis en lignes.
#[derive(Debug)]
pub struct TextLayout {
    pub(super) lines: Vec<Line>,
    pub height: f64,
    /// Largeur de la plus longue ligne, espaces finales exclues.
    pub width: f64,
    pub width_with_spaces: f64,
}

impl Run {
    pub fn length(&self) -> usize {
        match self {
            Self::Text(run) => run.text.len(),
            Self::End => 1,
        }
    }
}

impl ShapedRun {
    fn width(&self) -> f64 {
        self.glyphs.iter().map(|g| g.advance).sum()
    }

    /// Haut, bas et interligne, en pixels.
    fn metrics(&self) -> (f64, f64, f64) {
        scaled(&self.face, self.size)
    }

    fn baseline(&self) -> f64 {
        let (ascent, _, gap) = self.metrics();
        -ascent + gap * 0.5
    }

    /// Longueur du groupe de glyphes qui commence au glyphe `index`, en octets, et indice du groupe suivant.
    pub fn cluster(&self, index: usize) -> (usize, usize) {
        let start = self.glyphs[index].cluster;
        let next = (index + 1..self.glyphs.len()).find(|i| self.glyphs[*i].cluster != start);
        let end = next.map_or(self.text.len(), |i| self.glyphs[i].cluster);
        (end.saturating_sub(start), next.unwrap_or(self.glyphs.len()))
    }

    /// Largeur et nombre d'octets des blancs qui finissent le morceau.
    fn trailing_white_space(&self) -> (f64, usize) {
        let kept = self.text.trim_end_matches(is_white_space).len();
        let width = self.glyphs.iter().filter(|g| g.cluster >= kept).map(|g| g.advance).sum();
        (width, self.text.len() - kept)
    }

    fn split(&self, at: usize) -> (Self, Self) {
        let part = |range: std::ops::Range<usize>| Self {
            text: self.text[range.clone()].into(),
            face: self.face.clone(),
            size: self.size,
            brush: self.brush.clone(),
            is_underlined: self.is_underlined,
            glyphs: self
                .glyphs
                .iter()
                .filter(|g| range.contains(&g.cluster))
                .map(|g| Glyph {
                    cluster: g.cluster - range.start,
                    ..*g
                })
                .collect(),
        };
        (part(0..at), part(at..self.text.len()))
    }

    /// Nombre d'octets qui tiennent dans une largeur. Le dernier glyphe compte pour un seul caractere, comme dans `TryMeasureCharacters`.
    fn fitting(&self, available: f64) -> usize {
        let (mut length, mut width) = (0, 0.0);
        for (i, glyph) in self.glyphs.iter().enumerate() {
            if width + glyph.advance > available {
                break;
            }
            length += match self.glyphs.get(i + 1) {
                Some(next) => next.cluster - glyph.cluster,
                None => self.text[length..].chars().next().map_or(0, char::len_utf8),
            };
            width += glyph.advance;
        }
        length
    }
}

fn scaled(face: &FontFace, size: f64) -> (f64, f64, f64) {
    let metrics = face.metrics();
    (metrics.ascent * size, metrics.descent * size, metrics.line_gap * size)
}

/// Coupe une suite de morceaux apres `length` octets.
fn split_runs(runs: Vec<Run>, length: usize) -> (Vec<Run>, Vec<Run>) {
    let (mut first, mut second) = (Vec::new(), Vec::new());
    let mut position = 0;
    for run in runs {
        let end = position + run.length();
        if position >= length {
            second.push(run);
        } else if end <= length {
            first.push(run);
        } else {
            match run {
                Run::Text(run) => {
                    let (a, b) = run.split(length - position);
                    first.push(Run::Text(a));
                    second.push(Run::Text(b));
                }
                Run::End => first.push(run),
            }
        }
        position = end;
    }
    (first, second)
}

struct Formatter<'a> {
    fonts: &'a FontLibrary,
    spans: &'a [Span],
    options: &'a TextOptions,
    /// Hauteurs de la police par defaut.
    default_metrics: (f64, f64, f64),
}

impl TextLayout {
    pub fn new(fonts: &FontLibrary, spans: &[Span], options: &TextOptions) -> Self {
        let default_metrics = fonts
            .face(&options.style.typeface)
            .map_or((0.0, 0.0, 0.0), |face| scaled(&face, options.style.size));
        let formatter = Formatter {
            fonts,
            spans,
            options,
            default_metrics,
        };
        let mut layout = Self {
            lines: Vec::new(),
            height: 0.0,
            width: 0.0,
            width_with_spaces: 0.0,
        };
        layout.format(&formatter);
        if options.alignment == TextAlignment::Justify {
            let wraps = options.wrapping != TextWrapping::NoWrap;
            let width = if wraps { layout.width_with_spaces } else { options.max_width };
            if width > 0.0 && width.is_finite() {
                layout.lines.iter_mut().for_each(|line| line.justify(width));
            }
        }
        layout
    }

    /// `TextLayout.CreateTextLines`.
    fn format(&mut self, formatter: &Formatter<'_>) {
        let options = formatter.options;
        if is_zero(options.max_width) || is_zero(options.max_height) {
            self.push(formatter.line(vec![Run::End], After::EndOfParagraph, 1));
            return;
        }
        let trims = options.trimming != TextTrimming::None;
        let mut position = 0;
        loop {
            let rest = match self.lines.last_mut().map(|line| &mut line.after) {
                Some(After::Rest(rest)) => Some(rest.clone()),
                _ => None,
            };
            let mut line = match rest {
                Some(rest) if options.wrapping != TextWrapping::NoWrap => formatter.wrap(rest, After::Break),
                _ => formatter.next_line(position),
            };
            position += line.length;
            if !self.lines.is_empty() && options.max_height.is_finite() && self.height + line.height > options.max_height {
                if trims && let Some(previous) = self.lines.pop() {
                    let collapses = !matches!(previous.after, After::Break);
                    self.lines.push(if collapses {
                        formatter.collapse(previous, options.max_width)
                    } else {
                        previous
                    });
                }
                return;
            }
            if trims && greater_than(line.width, options.max_width) {
                line = formatter.collapse(line, options.max_width);
            }
            let last = matches!(line.after, After::EndOfParagraph);
            self.push(line);
            if options.max_lines > 0 && self.lines.len() >= options.max_lines {
                let is_split = matches!(self.lines.last(), Some(line) if matches!(line.after, After::Rest(_)));
                if is_split
                    && trims
                    && let Some(line) = self.lines.pop()
                {
                    self.lines.push(formatter.collapse(line, self.width_with_spaces));
                }
                return;
            }
            if last {
                return;
            }
        }
    }

    fn push(&mut self, line: Line) {
        self.height += line.height;
        self.width = self.width.max(line.width);
        self.width_with_spaces = self.width_with_spaces.max(line.width_with_spaces);
        self.lines.push(line);
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Largeur de chaque ligne, espaces finales exclues.
    pub fn line_widths(&self) -> impl Iterator<Item = f64> + '_ {
        self.lines.iter().map(|line| line.width)
    }

    /// Largeur dont un `TextPresenter` a besoin : celle de la plus longue ligne, corrigee de ce que ses glyphes laissent libre aux bords.
    pub fn presenter_width(&self) -> f64 {
        let mut longest = 0.0;
        let mut overhang = 0.0;
        for line in &self.lines {
            if longest < line.width_with_spaces {
                longest = line.width_with_spaces;
                let ink = line.ink();
                overhang = ink.x + (longest - ink.right());
            }
        }
        longest + overhang
    }

    /// Nombre qui change des que le dessin du texte change.
    pub fn fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        for line in &self.lines {
            [line.start, line.baseline, line.height].map(f64::to_bits).hash(&mut hasher);
            for run in &line.runs {
                let Run::Text(run) = run else { continue };
                let color = run.brush.as_ref().map(|brush| {
                    let color = brush.color();
                    ([color.a, color.r, color.g, color.b], brush.opacity().to_bits())
                });
                (Rc::as_ptr(&run.face), run.size.to_bits(), color, run.is_underlined).hash(&mut hasher);
                for glyph in &run.glyphs {
                    (
                        glyph.id,
                        glyph.advance.to_bits(),
                        glyph.offset.0.to_bits(),
                        glyph.offset.1.to_bits(),
                    )
                        .hash(&mut hasher);
                }
            }
        }
        hasher.finish()
    }

    /// Rectangle que couvrent les glyphes, relatif au coin en haut a gauche du texte.
    pub fn ink(&self) -> Rect {
        let mut top = 0.0;
        self.lines.iter().fold(Rect::default(), |ink, line| {
            let line_ink = line.ink().translate(line.start, top + line.baseline);
            top += line.height;
            ink.union(line_ink)
        })
    }

    /// Vrai si un point tombe dans le rectangle que couvrent les glyphes d'un morceau de texte (`RenderDataGlyphRunNode.HitTest`).
    pub fn covers(&self, x: f64, y: f64) -> bool {
        let mut top = 0.0;
        for line in &self.lines {
            let mut left = line.start;
            for run in &line.runs {
                let Run::Text(run) = run else { continue };
                let ink = run.face.ink(&run.glyphs, run.size).translate(left, top + line.baseline);
                if (ink.x..ink.right()).contains(&x) && (ink.y..ink.bottom()).contains(&y) {
                    return run.brush.is_some();
                }
                left += run.width();
            }
            top += line.height;
        }
        false
    }

    /// Dessine le texte, son coin en haut a gauche en (`x`, `y`). `opacity` est celle du dessin en cours.
    pub fn draw(&self, canvas: &mut Canvas, x: f64, y: f64, opacity: f64) {
        let mut top = y;
        for line in &self.lines {
            let mut left = x + line.start;
            for run in &line.runs {
                let Run::Text(run) = run else { continue };
                if let Some(paint) = run.brush.as_ref().map(|brush| fill_paint(brush, opacity)) {
                    let baseline = run.baseline();
                    canvas.save();
                    canvas.translate((left as f32, (top + line.baseline - baseline) as f32));
                    let glyphs = GlyphRun::new(&run.glyphs, run.size);
                    run.face.draw(canvas, &glyphs, 0.0, baseline, &paint);
                    if run.is_underlined {
                        run.face.underline(canvas, &glyphs, 0.0, baseline, &paint);
                    }
                    canvas.restore();
                }
                left += run.width();
            }
            top += line.height;
        }
    }
}

impl Line {
    /// Repartit la place libre entre les mots (`InterWordJustification`). Avalonia l'ajoute entiere au premier morceau de la ligne : une coupure
    /// situee dans un morceau suivant elargit le dernier glyphe du premier.
    fn justify(&mut self, width: f64) {
        let mut breaks = Vec::new();
        let mut position = 0;
        for run in &self.runs {
            let Run::Text(run) = run else { continue };
            breaks.extend(
                LineBreaks::new(&run.text)
                    .filter(|b| !b.required && b.wrap != run.text.len())
                    .map(|b| position + b.measure),
            );
            position += run.text.len();
        }
        let spacing = (width - self.width_with_spaces).max(0.0) / breaks.len() as f64;
        let Some(first) = self
            .runs
            .iter_mut()
            .find_map(|run| if let Run::Text(run) = run { Some(run) } else { None })
        else {
            return;
        };
        for position in breaks {
            if let Some(glyph) = first.glyphs.iter_mut().rev().find(|glyph| glyph.cluster <= position) {
                glyph.advance += spacing;
            }
        }
    }

    /// Rectangle que couvrent les glyphes, relatif au debut de la ligne.
    fn ink(&self) -> Rect {
        let mut ink = Rect::default();
        let mut x = 0.0;
        for run in &self.runs {
            let Run::Text(run) = run else { continue };
            let mut bounds = run.face.ink(&run.glyphs, run.size);
            bounds.x += x;
            ink = ink.union(bounds);
            x += run.width();
        }
        ink
    }
}

impl Formatter<'_> {
    /// Ligne qui commence a une position du texte (`TextFormatterImpl.FormatLine`).
    fn next_line(&self, position: usize) -> Line {
        let mut runs: Vec<Run> = Vec::new();
        let mut after = After::EndOfParagraph;
        let mut start = 0;
        for span in self.spans {
            let end = start + span.text.len();
            let from = position.max(start);
            start = end;
            if from >= end {
                continue;
            }
            let text = &span.text[from - (end - span.text.len())..];
            let required = LineBreaks::new(text).find(|b| b.required).map(|b| b.wrap);
            self.shape(&text[..required.unwrap_or(text.len())], &span.style, &mut runs);
            if required.is_some() {
                after = After::Break;
                break;
            }
        }
        if matches!(after, After::EndOfParagraph) {
            runs.push(Run::End);
        }
        if self.options.wrapping == TextWrapping::NoWrap {
            let length = runs.iter().map(Run::length).sum();
            return self.line(runs, after, length);
        }
        self.wrap(runs, after)
    }

    /// Met en forme un texte, en changeant de police pour les caracteres absents de la premiere (`TextCharacters.CreateShapeableRun`).
    fn shape(&self, text: &str, style: &RunStyle, runs: &mut Vec<Run>) {
        let Some(own) = self.fonts.face(&style.typeface) else { return };
        let mut previous: Option<Rc<FontFace>> = None;
        let mut rest = text;
        while let Some(first) = rest.chars().next() {
            let other = |face: &Rc<FontFace>| Some((shapeable(rest, face, Some(&own)), face.clone())).filter(|(end, _)| *end > 0);
            let (end, face) = Some((shapeable(rest, &own, None), own.clone()))
                .filter(|(end, _)| *end > 0)
                .or_else(|| other(previous.as_ref()?))
                .or_else(|| other(&self.fonts.fallback(first, &style.typeface)?))
                .unwrap_or_else(|| {
                    // Un caractere qu'aucune police n'a reste dans la police demandee, qui dessine son carre.
                    let known = |c: char| !is_white_space(c) && own.glyph(c).is_some();
                    let end = graphemes(rest).find(|(_, c)| known(*c)).map_or(rest.len(), |(start, _)| start);
                    (end, own.clone())
                });
            runs.push(Run::Text(ShapedRun {
                text: rest[..end].into(),
                glyphs: face.glyphs(&rest[..end], style.size, self.options.letter_spacing),
                face: face.clone(),
                size: style.size,
                brush: style.brush.clone(),
                is_underlined: style.is_underlined,
            }));
            previous = Some(face);
            rest = &rest[end..];
        }
    }

    /// Nombre d'octets qui tiennent dans la largeur (`MeasureLength`).
    fn measure(&self, runs: &[Run]) -> usize {
        let (mut measured, mut width) = (0, 0.0);
        for run in runs {
            let Run::Text(shaped) = run else {
                measured += run.length();
                continue;
            };
            let (mut length, mut index) = (0, 0);
            while index < shaped.glyphs.len() {
                let (bytes, next) = shaped.cluster(index);
                let advance: f64 = shaped.glyphs[index..next].iter().map(|g| g.advance).sum();
                if greater_than(width + advance, self.options.max_width) {
                    if length == 0 && measured == 0 {
                        length = bytes;
                    }
                    return measured + length;
                }
                width += advance;
                length += bytes;
                index = next;
            }
            measured += length;
        }
        measured
    }

    /// Coupe une ligne a la largeur du paragraphe (`PerformTextWrapping`).
    fn wrap(&self, runs: Vec<Run>, after: After) -> Line {
        let mut measured = self.measure(&runs);
        if measured == 0 {
            measured = match runs.first() {
                Some(Run::Text(run)) if !run.glyphs.is_empty() => run.cluster(0).0.max(1),
                Some(run) => run.length(),
                None => 0,
            };
        }
        let overflow = self.options.wrapping == TextWrapping::WrapWithOverflow;
        let is_marked = matches!(runs.last(), Some(Run::End)) && self.options.is_bare;
        let count = runs.len() - usize::from(is_marked);
        let (mut position, mut last_wrap) = (0, 0);
        for (index, run) in runs.iter().enumerate() {
            let Run::Text(shaped) = run else {
                position += run.length();
                continue;
            };
            let mut found = None;
            for candidate in LineBreaks::new(&shaped.text) {
                if candidate.required && position + candidate.measure <= measured {
                    found = Some(position + candidate.wrap);
                    break;
                }
                if position + candidate.measure > measured {
                    found = Some(if last_wrap > 0 {
                        last_wrap
                    } else if !overflow {
                        measured
                    } else {
                        next_wrap(&runs[..count], index, position, candidate.wrap).unwrap_or(measured)
                    });
                    break;
                }
                if candidate.measure != candidate.wrap || candidate.wrap != shaped.text.len() {
                    last_wrap = position + candidate.wrap;
                }
            }
            if let Some(found) = found {
                measured = found;
                break;
            }
            position += run.length();
        }
        let (kept, rest) = split_runs(runs, measured);
        let ends = matches!(kept.last(), Some(Run::End));
        let length = kept.iter().map(Run::length).sum();
        let after = if !rest.is_empty() {
            After::Rest(rest)
        } else if ends {
            After::EndOfParagraph
        } else {
            after
        };
        self.line(kept, after, length)
    }

    /// Reduit une ligne a une largeur, points de suspension compris (`TextEllipsisHelper.Collapse`).
    fn collapse(&self, line: Line, width: f64) -> Line {
        let mut symbol = Vec::new();
        if let Some(face) = self.fonts.face(&self.options.style.typeface) {
            symbol.push(Run::Text(ShapedRun {
                text: "\u{2026}".into(),
                glyphs: face.glyphs("\u{2026}", self.options.style.size, 0.0),
                face,
                size: self.options.style.size,
                brush: self.options.style.brush.clone(),
                is_underlined: false,
            }));
        }
        let symbol_width: f64 = symbol
            .iter()
            .map(|run| if let Run::Text(run) = run { run.width() } else { 0.0 })
            .sum();
        if width < symbol_width {
            return Line {
                runs: Vec::new(),
                start: 0.0,
                width: 0.0,
                width_with_spaces: 0.0,
                height: 0.0,
                baseline: 0.0,
                ..line
            };
        }
        let mut available = width - symbol_width;
        let mut kept = 0;
        for run in &line.runs {
            if let Run::Text(shaped) = run {
                let run_width = shaped.width();
                if run_width > available {
                    let mut fitting = shaped.fitting(available);
                    if fitting > 0 && self.options.trimming == TextTrimming::WordEllipsis && fitting < line.length {
                        fitting = LineBreaks::new(&shaped.text)
                            .map(|b| b.measure)
                            .take_while(|measure| *measure != 0 && *measure < fitting)
                            .last()
                            .unwrap_or(0);
                    }
                    kept += fitting;
                    let (mut runs, _) = split_runs(line.runs, kept);
                    runs.append(&mut symbol);
                    return self.line(runs, line.after, line.length);
                }
                available -= run_width;
            }
            kept += run.length();
        }
        line
    }

    /// Mesures d'une ligne (`TextLineImpl.CreateLineMetrics`).
    fn line(&self, runs: Vec<Run>, after: After, length: usize) -> Line {
        let (mut ascent, mut descent, mut gap) = self.default_metrics;
        let mut width_with_spaces = 0.0;
        for run in &runs {
            if let Run::Text(run) = run {
                let (a, d, g) = run.metrics();
                ascent = ascent.min(a);
                descent = descent.max(d);
                gap = gap.max(g);
                width_with_spaces += run.width();
            }
        }
        let natural = descent - ascent + gap;
        let line_height = self.options.line_height;
        let (height, baseline) = if line_height.is_nan() || is_zero(line_height) {
            (natural, -ascent + gap * 0.5)
        } else if line_height <= natural {
            (line_height, -ascent)
        } else {
            (line_height, -ascent + (line_height - (descent - ascent)) / 2.0)
        };
        // Avalonia retire les blancs de chaque morceau en remontant, tant qu'un morceau finit par un blanc, meme si le suivant n'en etait pas fait.
        let mut width = width_with_spaces;
        for run in runs.iter().rev() {
            if let Run::Text(run) = run {
                let (white, count) = run.trailing_white_space();
                if count == 0 {
                    break;
                }
                width -= white;
            }
        }
        let max_width = self.options.max_width;
        let start = match self.options.alignment {
            _ if max_width == f64::INFINITY => 0.0,
            TextAlignment::Center => ((max_width - width) / 2.0).max(0.0),
            TextAlignment::Right | TextAlignment::End => (max_width - width_with_spaces).max(0.0),
            _ => 0.0,
        };
        Line {
            runs,
            length,
            after,
            start,
            width,
            width_with_spaces,
            height: height + self.options.line_spacing,
            baseline,
        }
    }
}

/// Avec `WrapWithOverflow`, premiere coupure possible apres un mot trop long. `None` : il n'y en a pas, le mot est coupe.
fn next_wrap(runs: &[Run], index: usize, position: usize, wrap: usize) -> Option<usize> {
    if index + 1 >= runs.len() || wrap != runs[index].length() {
        return Some(position + wrap).filter(|end| *end > 0);
    }
    // La boucle d'Avalonia continue sur l'enumerateur du meme morceau, deja epuise ici : elle ne trouve jamais rien.
    None
}

/// Position et premier caractere de chaque groupe de caracteres inseparables.
fn graphemes(text: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    text.grapheme_indices(true)
        .filter_map(|(start, group)| Some((start, group.chars().next()?)))
}

/// Longueur du debut d'un texte qu'une police peut dessiner. Une police de secours s'arrete au premier caractere que la police demandee possede, mais
/// garde les espaces (`TextCharacters.TryGetShapeableLength`). Le changement d'ecriture au milieu d'un texte n'est pas suivi.
fn shapeable(text: &str, face: &FontFace, wanted: Option<&FontFace>) -> usize {
    let is_break = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    let stops =
        |c: char| !is_white_space(c) && wanted.is_some_and(|wanted| wanted.glyph(c).is_some()) || !is_break(c) && face.glyph(c).is_none();
    graphemes(text).find(|(_, c)| stops(*c)).map_or(text.len(), |(start, _)| start)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::assets::FolderAssets;

    pub fn fonts() -> FontLibrary {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../src/Client/Radio.Client.Desktop");
        let assets = FolderAssets::new().with("Radio.Client.Desktop", root);
        FontLibrary::new(Rc::new(assets), "avares://Radio.Client.Desktop/Design/Fonts#Inter")
    }

    fn options() -> TextOptions {
        TextOptions {
            style: RunStyle {
                typeface: Typeface {
                    family: "$Default".into(),
                    weight: 400,
                    italic: false,
                },
                size: 14.0,
                brush: None,
                is_underlined: false,
            },
            wrapping: TextWrapping::Wrap,
            trimming: TextTrimming::None,
            alignment: TextAlignment::Left,
            line_height: f64::NAN,
            line_spacing: 0.0,
            letter_spacing: 0.0,
            max_width: f64::INFINITY,
            max_height: f64::INFINITY,
            max_lines: 0,
            is_bare: false,
        }
    }

    fn lines(text: &str, options: &TextOptions) -> Vec<String> {
        let span = Span {
            text: text.into(),
            style: options.style.clone(),
        };
        TextLayout::new(&fonts(), &[span], options)
            .lines
            .iter()
            .map(|line| {
                line.runs
                    .iter()
                    .filter_map(|run| if let Run::Text(run) = run { Some(&*run.text) } else { None })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_text_wraps_at_words_then_inside_them() {
        let narrow = TextOptions {
            max_width: 60.0,
            ..options()
        };
        assert_eq!(lines("un deux trois quatre", &narrow), ["un deux ", "trois ", "quatre"]);
        assert_eq!(lines("anticonstitutionnel", &narrow).len(), 3);
        assert_eq!(lines("un\ndeux\n", &options()), ["un\n", "deux\n", ""]);
        assert_eq!(lines("", &options()), [""]);
    }

    #[test]
    fn a_text_too_long_is_cut_with_an_ellipsis() {
        let trimmed = TextOptions {
            wrapping: TextWrapping::NoWrap,
            trimming: TextTrimming::CharacterEllipsis,
            max_width: 60.0,
            ..options()
        };
        assert_eq!(lines("un deux trois", &trimmed), ["un deu\u{2026}"]);
        let tiny = TextOptions { max_width: 3.0, ..trimmed };
        assert_eq!(lines("un deux", &tiny), [""]);
    }

    #[test]
    fn an_unknown_character_uses_another_font() {
        let layout = lines("a\u{4e2d}b", &options());
        assert_eq!(layout.concat(), "a\u{4e2d}b");
    }
}
