//! Briques communes aux controles qui se dessinent : ce qu'ils lisent, et les traces de `WaveRender.cs`.

use std::rc::Rc;

use skia_safe::Path;

use super::sampler;
use crate::{
    render::{Painter, Pen, RoundedRect},
    text::{RunStyle, Span, TextLayout, TextOptions, Typeface},
    tree::{ElementId, Tree},
    value::{Brush, Color, CornerRadius, Rect, Value, empty_path, enums::TextWrapping},
};

/// Hauteur de la regle.
pub const RULER_HEIGHT: f64 = 22.0;

/// Demi-largeur de la prise d'un marqueur : 12 px de chaque cote du trait, soit la cible de 24 px du WCAG 2.5.8.
pub const GRAB_HALF_WIDTH: f64 = 12.0;

/// Textes gardes au plus. Une regle, un marqueur ou un vumetre ecrivent toujours les memes.
const MAX_LABELS: usize = 1000;

/// Ce qui distingue un texte deja mis en forme.
#[derive(PartialEq, Eq, Hash)]
pub struct Label {
    text: Rc<str>,
    family: Rc<str>,
    weight: i32,
    color: [u8; 4],
    numbers: [u64; 3],
}

/// Ce qu'un instrument lit de son element.
#[derive(Clone, Copy)]
pub struct Instrument<'a> {
    pub tree: &'a Tree,
    pub id: ElementId,
}

impl Instrument<'_> {
    pub fn value(&self, name: &str) -> Value {
        let property = self.tree.registry().find_property(self.tree.element(self.id).type_id, name);
        property.map_or(Value::Null, |property| self.tree.value(self.id, property))
    }

    /// Nombre d'une propriete, entiere ou non.
    pub fn number(&self, name: &str) -> f64 {
        self.value(name).as_double().unwrap_or(0.0)
    }

    /// Entier d'une propriete qui peut etre absente (`int?`).
    pub fn optional(&self, name: &str) -> Option<i64> {
        self.value(name).as_int()
    }

    pub fn int(&self, name: &str) -> i64 {
        self.optional(name).unwrap_or(0)
    }

    pub fn is(&self, name: &str) -> bool {
        self.value(name) == Value::Bool(true)
    }

    pub fn bytes(&self, name: &str) -> Option<Rc<[u8]>> {
        as_bytes(self.value(name))
    }

    /// Fait une action du ViewModel, si elle est possible.
    pub fn execute(&self, command: &str, parameter: &Value) {
        if let Value::Data(command) = self.value(command) {
            command.execute(parameter);
        }
    }

    pub fn brush(&self, key: &str) -> Brush {
        let brush = self.tree.find_resource(self.id, key).and_then(|value| value.as_brush());
        brush.unwrap_or_else(|| Brush::new(Color::from_argb(0xff80_8080)))
    }

    /// Texte d'une police des jetons de design (`Font.Mono`, `Font.UI`).
    pub fn text(&self, text: &str, font: &str, weight: i32, size: f64, brush: Brush) -> Rc<TextLayout> {
        self.laid_text(text, font, weight, size, brush, f64::INFINITY)
    }

    /// Le meme, renvoye a la ligne entre les mots (`FormattedText.MaxTextWidth`).
    pub fn laid_text(&self, text: &str, font: &str, weight: i32, size: f64, brush: Brush, width: f64) -> Rc<TextLayout> {
        let family = self.tree.find_resource(self.id, font);
        let family = family.as_ref().and_then(Value::as_text).unwrap_or(crate::text::DEFAULT_FAMILY);
        let color = brush.color();
        let key = Label {
            text: text.into(),
            family: family.into(),
            weight,
            color: [color.a, color.r, color.g, color.b],
            numbers: [brush.opacity(), size, width].map(f64::to_bits),
        };
        let labels = &self.tree.behaviours.instruments.labels;
        if let Some(label) = labels.borrow().get(&key) {
            return label.clone();
        }
        let style = RunStyle {
            typeface: Typeface {
                family: family.into(),
                weight,
                italic: false,
            },
            size,
            brush: Some(brush),
            is_underlined: false,
        };
        let span = Span {
            text: text.into(),
            style: style.clone(),
        };
        let mut options = TextOptions::free(style);
        if width.is_finite() {
            options.wrapping = TextWrapping::WrapWithOverflow;
            options.max_width = width;
        }
        let layout = Rc::new(TextLayout::new(self.tree.ui().fonts(), &[span], &options));
        let mut labels = labels.borrow_mut();
        if labels.len() >= MAX_LABELS {
            labels.clear();
        }
        labels.insert(key, layout.clone());
        layout
    }

    /// Etiquette d'un drapeau, d'une piste ou d'un bloc : la police de l'interface.
    pub fn label(&self, text: &str, weight: i32, size: f64, brush: Brush) -> Rc<TextLayout> {
        self.text(text, "Font.UI", weight, size, brush)
    }
}

fn as_bytes(value: Value) -> Option<Rc<[u8]>> {
    match value {
        Value::Bytes(bytes) => Some(bytes),
        _ => None,
    }
}

/// Membres d'une donnee qu'un controle lit lui-meme : un ViewModel, ou la ligne d'une liste.
pub struct Members(pub Value);

impl Members {
    pub fn value(&self, name: &str) -> Value {
        let member = match &self.0 {
            Value::Data(data) => data.member(name),
            Value::Record(members) => members.get(name).cloned(),
            _ => None,
        };
        member.unwrap_or_default()
    }

    pub fn optional(&self, name: &str) -> Option<i64> {
        self.value(name).as_int()
    }

    pub fn int(&self, name: &str) -> i64 {
        self.optional(name).unwrap_or(0)
    }

    pub fn number(&self, name: &str) -> Option<f64> {
        self.value(name).as_double()
    }

    pub fn is(&self, name: &str) -> bool {
        self.value(name) == Value::Bool(true)
    }

    pub fn bytes(&self, name: &str) -> Option<Rc<[u8]>> {
        as_bytes(self.value(name))
    }

    pub fn text(&self, name: &str) -> Rc<str> {
        self.value(name).as_text().unwrap_or_default().into()
    }
}

/// Arrondi au pixel, comme `Math.Round`.
pub fn round(x: f64) -> f64 {
    x.round_ties_even()
}

pub fn draw_text(painter: &mut Painter, text: &TextLayout, x: f64, y: f64) {
    painter.text(text, x, y);
}

pub fn fill(painter: &mut Painter, brush: &Brush, rect: Rect, radius: f64) {
    painter.rectangle(Some(brush), None, RoundedRect::new(rect, CornerRadius::uniform(radius)), &[]);
}

pub fn outline(painter: &mut Painter, brush: Brush, thickness: f64, rect: Rect, radius: f64) {
    let pen = Pen::new(brush, thickness);
    painter.rectangle(None, Some(&pen), RoundedRect::new(rect, CornerRadius::uniform(radius)), &[]);
}

/// Dessine sous une opacite, qui s'ajoute a celle en cours.
pub fn faded(painter: &mut Painter, opacity: f64, draw: impl FnOnce(&mut Painter)) {
    let saved = painter.opacity;
    painter.opacity *= opacity;
    draw(painter);
    painter.opacity = saved;
}

pub fn clipped(painter: &mut Painter, clip: Rect, draw: impl FnOnce(&mut Painter)) {
    painter.push_smooth_clip(RoundedRect::new(clip, CornerRadius::default()));
    draw(painter);
    painter.pop_clip();
}

/// Figure fermee.
pub fn polygon(points: impl IntoIterator<Item = (f64, f64)>) -> Path {
    let mut path = polyline(points);
    path.close();
    path
}

pub fn polyline(points: impl IntoIterator<Item = (f64, f64)>) -> Path {
    let mut path = empty_path();
    for (index, (x, y)) in points.into_iter().enumerate() {
        let point = (x as f32, y as f32);
        if index == 0 {
            path.move_to(point);
        } else {
            path.line_to(point);
        }
    }
    path
}

/// Trait vertical, aligne sur la grille des pixels.
pub fn vertical_line(painter: &mut Painter, brush: &Brush, x: f64, top: f64, bottom: f64, thickness: f64) {
    let line = Rect::new(round(x) - thickness / 2.0, top, thickness, (bottom - top).max(0.0));
    fill(painter, brush, line, 0.0);
}

/// Bande translucide entre deux abscisses, dans les limites d'une piste.
pub fn tint(
    painter: &mut Painter,
    brush: &Brush,
    opacity: f64,
    (from, to): (f64, f64),
    (top, height): (f64, f64),
    (left, right): (f64, f64),
) {
    let (from, to) = (from.clamp(left, right.max(left)), to.clamp(left, right.max(left)));
    if to > from {
        faded(painter, opacity, |painter| {
            fill(painter, brush, Rect::new(from, top, to - from, height), 0.0);
        });
    }
}

/// Prise allumee : la bande ou un marqueur se saisit.
pub fn grab_band(painter: &mut Painter, brush: &Brush, x: f64, top: f64, bottom: f64) {
    let band = Rect::new(x - GRAB_HALF_WIDTH, top, GRAB_HALF_WIDTH * 2.0, (bottom - top).max(0.0));
    faded(painter, 0.16, |painter| fill(painter, brush, band, 0.0));
}

/// Tete de lecture : un trait de 2 px, un triangle en haut.
pub fn playhead(own: &Instrument<'_>, painter: &mut Painter, x: f64, top: f64, bottom: f64) {
    let head = own.brush("Brush.Playhead");
    let x = round(x);
    fill(painter, &head, Rect::new(x - 1.0, top, 2.0, (bottom - top).max(0.0)), 0.0);
    painter.geometry(Some(&head), None, &polygon([(x - 6.0, top), (x + 6.0, top), (x, top + 8.0)]));
}

/// Bulle de temps pres d'une abscisse.
pub fn time_badge(own: &Instrument<'_>, painter: &mut Painter, (x, y): (f64, f64), ms: i64, brush: &Brush, right: f64) {
    let text = own.text(&precise(ms), "Font.Mono", 600, 11.0, own.brush("Brush.Text.Inverse"));
    let width = text.width + 10.0;
    let left = if x + 6.0 + width > right { x - width - 6.0 } else { x + 6.0 };
    fill(painter, brush, Rect::new(left, y, width, text.height + 4.0), 3.0);
    draw_text(painter, &text, left + 5.0, y + 2.0);
}

/// Nom ecrit a cote d'un trait.
#[derive(Clone, Copy)]
pub struct FlagLabel<'a> {
    pub text: &'a str,
    pub is_strong: bool,
    /// Ecrit a gauche du trait quand il y a la place.
    pub is_left: bool,
}

/// `WaveRender.FlagLabel`, entre deux bords.
pub fn flag_label(
    own: &Instrument<'_>,
    painter: &mut Painter,
    (x, y): (f64, f64),
    label: FlagLabel<'_>,
    brush: &Brush,
    (from, to): (f64, f64),
) {
    let weight = if label.is_strong { 700 } else { 600 };
    let text = own.label(label.text, weight, 10.5, own.brush("Brush.Text.Inverse"));
    let width = text.width + 10.0;
    let before = x - width - 2.0;
    let mut left = if label.is_left { before } else { x + 2.0 };
    if left + width > to {
        left = before;
    }
    if left < from {
        left = (x + 2.0).min(to - width);
    }
    fill(painter, brush, Rect::new(left, y, width, text.height + 3.0), 3.0);
    draw_text(painter, &text, left + 5.0, y + 1.5);
}

/// Pas majeur et mineur d'une regle, et les instants de ses traits, comptes depuis `zero`.
pub fn ticks(length: i64, width: f64, label_width: f64, start: i64, zero: i64) -> (i64, impl Iterator<Item = i64> + use<>) {
    let (major, minor) = sampler::tick_step(length as f64, width, label_width);
    let first = (start - zero).div_euclid(minor) * minor;
    let instants = (0..)
        .map(move |index| first + index * minor)
        .take_while(move |ms| zero + *ms <= start + length);
    (major, instants)
}

/// Regle graduee (`WaveRender.DrawRuler`) : en temps du fichier, ou depuis une origine.
pub fn ruler(
    own: &Instrument<'_>,
    painter: &mut Painter,
    area: Rect,
    (start, length): (i64, i64),
    zero: Option<i64>,
    caption: Option<&str>,
) {
    if area.width < 4.0 || length <= 0 {
        return;
    }
    let Rect {
        x: left, y: top, width, ..
    } = area;
    let background = own.brush("Brush.Layer2");
    fill(painter, &background, area, 0.0);
    fill(painter, &own.brush("Brush.Hairline"), Rect::new(left, top, width, 1.0), 0.0);
    let (muted, strong) = (own.brush("Brush.Text.Muted"), own.brush("Brush.Text.Secondary"));
    let widest = if zero.is_some() { "−1:30" } else { "00:00.0" };
    let widest = own.text(widest, "Font.Mono", 500, 11.0, muted.clone()).width;
    let origin = zero.unwrap_or(0);
    let (major, ticks) = ticks(length, width, widest, start, origin);
    let mut last = f64::NEG_INFINITY;
    for ms in ticks {
        let x = round(left + (origin + ms - start) as f64 / length as f64 * width) + 0.5;
        if x < left || x > area.right() {
            continue;
        }
        let is_major = ms % major == 0;
        let (brush, height) = if is_major { (&strong, 7.0) } else { (&muted, 4.0) };
        fill(painter, brush, Rect::new(x - 0.5, top + 1.0, 1.0, height), 0.0);
        if !is_major {
            continue;
        }
        let label = zero.map_or_else(|| sampler::tick_label(ms, major), |_| relative(ms));
        let is_origin = ms == 0 && zero.is_some();
        let brush = if is_origin {
            own.brush("Brush.Text.Primary")
        } else {
            strong.clone()
        };
        let text = own.text(&label, "Font.Mono", 500, 11.0, brush);
        let place = x + 3.0;
        if place + text.width <= area.right() && place > last + 4.0 {
            draw_text(painter, &text, place, top + 5.0);
            last = place + text.width;
        }
    }
    if let Some(caption) = caption {
        let text = own.label(caption, 500, 10.0, muted);
        fill(
            painter,
            &background,
            Rect::new(left, top + 1.0, text.width + 10.0, area.height - 1.0),
            0.0,
        );
        draw_text(painter, &text, left + 5.0, top + 5.0);
    }
}

/// Graduation comptee depuis une origine : « 0 », « +5 s », « −1:30 ».
fn relative(ms: i64) -> String {
    if ms == 0 {
        return "0".to_owned();
    }
    let sign = if ms > 0 { '+' } else { '−' };
    let ms = ms.abs();
    if ms >= 60_000 {
        format!("{sign}{}:{:02}", ms / 60_000, ms / 1000 % 60)
    } else if ms % 1000 == 0 {
        format!("{sign}{} s", ms / 1000)
    } else {
        // Un seul chiffre apres la virgule, comme le format « 0.# » : les pas de la regle n'en demandent pas plus.
        let tenths = (ms + 50) / 100;
        let text = format!("{},{}", tenths / 10, tenths % 10);
        format!("{sign}{} s", text.trim_end_matches(",0"))
    }
}

/// Duree ecrite « 15:00 », ou « 1:15:00 » a partir d'une heure.
pub fn duration(ms: f64) -> String {
    let seconds = (ms / 1000.0) as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Temps d'un point de l'onde, au centieme (`CueTime.Format`) : « 3:04.57 ».
pub fn precise(ms: i64) -> String {
    let ms = ms.max(0);
    format!("{}.{:02}", duration(ms as f64), ms % 1000 / 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_show_hours_only_when_needed() {
        assert_eq!(duration(0.0), "0:00");
        assert_eq!(duration(900_000.0), "15:00");
        assert_eq!(duration(4_500_000.0), "1:15:00");
        assert_eq!(precise(184_579), "3:04.57");
        assert_eq!(precise(-5), "0:00.00");
    }

    #[test]
    fn ticks_from_an_origin_are_signed() {
        assert_eq!(relative(0), "0");
        assert_eq!(relative(5000), "+5 s");
        assert_eq!(relative(-90_000), "−1:30");
        assert_eq!(relative(500), "+0,5 s");
    }
}
