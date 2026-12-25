//! Primitives de dessin : portage de `DrawingContextImpl`.

use skia_safe::{
    Canvas, ClipOp, Color as SkColor, Paint, PaintCap, PaintJoin, PaintStyle, Path, PathEffect, RRect, TileMode, Vector, gradient_shader,
    image_filters,
};

use super::marks::{Key, Mark};
use crate::{
    text::TextLayout,
    value::{
        BoxShadow, Brush, Color, CornerRadius, Matrix, Point, Rect, Thickness,
        enums::{PenLineCap, PenLineJoin},
        skia_rect,
    },
};

/// Taille au-dela de laquelle Avalonia ne dessine plus les ombres.
const MAX_SHADOWED: f64 = 8192.0;

/// Trait d'un contour.
#[derive(Debug, Clone)]
pub struct Pen {
    pub brush: Brush,
    pub thickness: f64,
    /// Valeurs de `PenLineCap` et `PenLineJoin`.
    pub cap: i32,
    pub join: i32,
    pub miter: f64,
    /// Longueurs d'un tiret et de son blanc, et depart dans ce motif, en epaisseurs du trait.
    pub dashes: Option<([f64; 2], f64)>,
}

impl Pen {
    /// Trait par defaut d'Avalonia.
    pub fn new(brush: Brush, thickness: f64) -> Self {
        Self {
            brush,
            thickness,
            cap: PenLineCap::Flat as i32,
            join: PenLineJoin::Miter as i32,
            miter: 10.0,
            dashes: None,
        }
    }

    fn mark(&self, key: Key) -> Key {
        let ([dash, gap], start) = self.dashes.unwrap_or_default();
        key.brush(&self.brush)
            .with((self.cap, self.join))
            .numbers([self.thickness, self.miter, dash, gap, start])
    }

    /// Une epaisseur nulle ne dessine rien ; Skia y verrait un trait d'un pixel.
    fn paint(&self, opacity: f64) -> Option<Paint> {
        if self.thickness == 0.0 {
            return None;
        }
        let mut paint = fill_paint(&self.brush, opacity);
        paint.set_style(PaintStyle::Stroke);
        paint.set_stroke_width(self.thickness as f32);
        paint.set_stroke_cap(match PenLineCap::from_value(self.cap) {
            PenLineCap::Flat => PaintCap::Butt,
            PenLineCap::Round => PaintCap::Round,
            PenLineCap::Square => PaintCap::Square,
        });
        paint.set_stroke_join(match PenLineJoin::from_value(self.join) {
            PenLineJoin::Bevel => PaintJoin::Bevel,
            PenLineJoin::Miter => PaintJoin::Miter,
            PenLineJoin::Round => PaintJoin::Round,
        });
        paint.set_stroke_miter(self.miter as f32);
        if let Some((lengths, start)) = self.dashes {
            let lengths = lengths.map(|length| length as f32 * self.thickness as f32);
            paint.set_path_effect(PathEffect::dash(&lengths, (start * self.thickness) as f32));
        }
        Some(paint)
    }
}

/// Rectangle a coins arrondis, un rayon par coin.
#[derive(Debug, Clone, Copy)]
pub struct RoundedRect {
    pub rect: Rect,
    pub radius: CornerRadius,
}

impl RoundedRect {
    pub fn new(rect: Rect, radius: CornerRadius) -> Self {
        Self { rect, radius }
    }

    fn mark(self, key: Key) -> Key {
        let radius = self.radius;
        key.rect(self.rect)
            .numbers([radius.top_left, radius.top_right, radius.bottom_right, radius.bottom_left])
    }

    /// Agrandi de chaque cote ; les rayons suivent (`RoundedRect.Inflate`).
    fn grown(self, by: f64) -> Self {
        let radius = |radius: f64| if radius > 0.0 { (radius + by).max(0.0) } else { 0.0 };
        let CornerRadius {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        } = self.radius;
        Self {
            rect: self.rect.inflate(Thickness::uniform(by)),
            radius: CornerRadius {
                top_left: radius(top_left),
                top_right: radius(top_right),
                bottom_right: radius(bottom_right),
                bottom_left: radius(bottom_left),
            },
        }
    }

    /// `RoundedRect.ContainsExclusive` : les bords droit et bas n'en font pas partie.
    fn contains(self, point: Point) -> bool {
        let rect = self.rect;
        if !rect.contains(point) {
            return false;
        }
        let (left, top) = (point.x - rect.x, point.y - rect.y);
        let (right, bottom) = (rect.right() - point.x, rect.bottom() - point.y);
        let CornerRadius {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        } = self.radius;
        // Des rayons trop grands pour le rectangle sont reduits ensemble, comme au dessin.
        let ratio = |length: f64, radii: f64| if radii > length { length / radii } else { 1.0 };
        let across = ratio(rect.width, (top_left + top_right).max(bottom_left + bottom_right));
        let down = ratio(rect.height, (top_left + bottom_left).max(top_right + bottom_right));
        let scale = across.min(down);
        [
            (left, top, top_left),
            (right, top, top_right),
            (right, bottom, bottom_right),
            (left, bottom, bottom_left),
        ]
        .into_iter()
        .map(|(x, y, radius)| (x, y, radius * scale))
        .all(|(x, y, radius)| x >= radius || y >= radius || (radius - x).hypot(radius - y) <= radius)
    }

    fn is_rounded(self) -> bool {
        !self.radius.is_empty()
    }

    fn to_skia(self) -> RRect {
        let corner = |radius: f64| Vector::new(radius as f32, radius as f32);
        let CornerRadius {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        } = self.radius;
        RRect::new_rect_radii(
            skia_rect(self.rect),
            &[corner(top_left), corner(top_right), corner(bottom_right), corner(bottom_left)],
        )
    }
}

/// Alpha d'une couleur : Avalonia tronque, il n'arrondit pas.
fn color(color: Color, opacity: f64) -> SkColor {
    SkColor::from_argb((f64::from(color.a) * opacity) as u8, color.r, color.g, color.b)
}

/// Remplissage uni, lisse, a l'opacite courante.
pub(crate) fn fill_paint(brush: &Brush, opacity: f64) -> Paint {
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_color(color(brush.color(), brush.opacity() * opacity));
    paint
}

/// Trace transforme, en simple precision comme dans Skia.
pub fn transformed(path: &Path, matrix: Matrix) -> Path {
    if matrix == Matrix::IDENTITY {
        path.clone()
    } else {
        path.with_transform(&skia_matrix(matrix))
    }
}

fn skia_matrix(m: Matrix) -> skia_safe::Matrix {
    skia_safe::Matrix::new_all(
        m.m11 as f32,
        m.m21 as f32,
        m.m31 as f32,
        m.m12 as f32,
        m.m22 as f32,
        m.m32 as f32,
        0.0,
        0.0,
        1.0,
    )
}

/// Canevas, transformation et opacite courantes. Sans canevas, il ne fait que relever la place du dessin.
pub struct Painter<'a> {
    canvas: Option<&'a mut Canvas>,
    transform: Matrix,
    pub opacity: f64,
    /// Rectangle qui contient ce qui a ete dessine, en pixels de l'ecran.
    pub extent: Rect,
    /// Point dont on cherche s'il tombe sur un dessin, et la reponse.
    probe: Option<Point>,
    pub is_hit: bool,
    /// Traces releves un a un, et les decoupes en cours.
    pub(super) marks: Vec<Mark>,
    clips: Vec<Option<Rect>>,
}

impl<'a> Painter<'a> {
    pub fn new(canvas: Option<&'a mut Canvas>) -> Self {
        Self {
            canvas,
            transform: Matrix::IDENTITY,
            opacity: 1.0,
            extent: Rect::default(),
            probe: None,
            is_hit: false,
            marks: Vec::new(),
            clips: Vec::new(),
        }
    }

    /// Ne dessine rien : cherche si un point tombe sur un dessin.
    pub fn probing(point: Point) -> Self {
        Self {
            probe: Some(point),
            ..Self::new(None)
        }
    }

    /// Vrai quand le dessin vient de changer et que sa place est relevee, avant d'etre fait.
    pub fn is_measuring(&self) -> bool {
        self.canvas.is_none() && self.probe.is_none()
    }

    /// Compare le point cherche a une forme. Un pinceau transparent compte, l'absence de pinceau non.
    fn probe(&mut self, touches: impl FnOnce(Point) -> bool) {
        if let Some(point) = self.probe
            && !self.is_hit
            && let Some(matrix) = self.transform.inverted()
        {
            self.is_hit = touches(matrix.apply(point));
        }
    }

    /// Note la place d'un dessin, dont les bords debordent de `margin`, et ce qui le distingue.
    fn cover(&mut self, rect: Rect, margin: f64, key: impl FnOnce(Key) -> Key) {
        if !self.is_measuring() {
            return;
        }
        let area = Rect::new(
            rect.x - margin,
            rect.y - margin,
            rect.width + 2.0 * margin,
            rect.height + 2.0 * margin,
        );
        let area = self.transform.bounds(area);
        self.extent = self.extent.union(area);
        let key = key(Key::default().matrix(self.transform).numbers([self.opacity]));
        self.marks.push(Mark::new(key, area, self.clips.last().copied().flatten()));
    }

    fn cover_path(&mut self, path: &Path, margin: f64, key: impl FnOnce(Key) -> Key) {
        let bounds = path.bounds();
        self.cover(
            Rect::new(bounds.left.into(), bounds.top.into(), bounds.width().into(), bounds.height().into()),
            margin,
            |own| key(own.with(path.generation_id())),
        );
    }

    /// Decoupe en cours pendant le releve. Rend le canevas s'il y en a un.
    fn note_clip(&mut self, clip: Rect) -> Option<&mut Canvas> {
        if self.is_measuring() {
            let clip = self.transform.bounds(clip);
            let around = self.clips.last().copied().flatten();
            self.clips.push(Some(around.map_or(clip, |around| around.intersect(clip))));
        }
        self.canvas.as_deref_mut()
    }

    pub fn transform(&self) -> Matrix {
        self.transform
    }

    pub fn set_transform(&mut self, matrix: Matrix) {
        self.transform = matrix;
        if let Some(canvas) = &mut self.canvas {
            canvas.reset_matrix();
            canvas.concat(&skia_matrix(matrix));
        }
    }

    /// Decoupe par un rectangle : nette s'il est droit, lissee s'il est arrondi.
    pub fn push_clip(&mut self, clip: RoundedRect) {
        let Some(canvas) = self.note_clip(clip.rect) else { return };
        canvas.save();
        if clip.is_rounded() {
            canvas.clip_rrect(clip.to_skia(), ClipOp::Intersect, true);
        } else {
            canvas.clip_rect(skia_rect(clip.rect), ClipOp::Intersect, false);
        }
    }

    /// Decoupe demandee par un controle qui se dessine (`DrawingContext.PushClip`) : toujours lissee.
    pub fn push_smooth_clip(&mut self, clip: RoundedRect) {
        let Some(canvas) = self.note_clip(clip.rect) else { return };
        canvas.save();
        canvas.clip_rrect(clip.to_skia(), ClipOp::Intersect, true);
    }

    pub fn push_geometry_clip(&mut self, clip: &Path) {
        let bounds = clip.bounds();
        let bounds = Rect::new(bounds.left.into(), bounds.top.into(), bounds.width().into(), bounds.height().into());
        let Some(canvas) = self.note_clip(bounds) else { return };
        canvas.save();
        canvas.clip_path(clip, ClipOp::Intersect, true);
    }

    pub fn pop_clip(&mut self) {
        self.clips.pop();
        if let Some(canvas) = &mut self.canvas {
            canvas.restore();
        }
    }

    pub fn geometry(&mut self, brush: Option<&Brush>, pen: Option<&Pen>, path: &Path) {
        self.probe(|point| {
            let point = (point.x as f32, point.y as f32);
            let stroke = || {
                let paint = pen.and_then(|pen| pen.paint(1.0))?;
                paint.get_fill_path(path, None, None)
            };
            brush.is_some() && path.contains(point) || stroke().is_some_and(|stroke| stroke.contains(point))
        });
        // Un fond transparent ne change aucun pixel, mais son arrivee compte comme un dessin : elle change ce que la souris survole.
        if let Some(brush) = brush {
            self.cover_path(path, 0.0, |key| key.brush(brush));
        }
        if let Some(brush) = brush.filter(|brush| is_seen(brush)) {
            let paint = fill_paint(brush, self.opacity);
            if let Some(canvas) = &mut self.canvas {
                canvas.draw_path(path, &paint);
            }
        }
        if let Some((pen, paint)) = pen.and_then(|pen| Some((pen, pen.paint(self.opacity)?))) {
            // Une pointe peut depasser d'autant de demi-epaisseurs que `miter`.
            let is_pointed = pen.join == PenLineJoin::Miter as i32;
            let margin = pen.thickness / 2.0 * if is_pointed { pen.miter.max(1.5) } else { 1.5 };
            self.cover_path(path, margin, |key| pen.mark(key));
            if let Some(canvas) = &mut self.canvas {
                canvas.draw_path(path, &paint);
            }
        }
    }

    pub fn line(&mut self, pen: &Pen, from: Point, to: Point) {
        self.probe(|point| distance_to_segment(point, from, to) <= pen.thickness / 2.0);
        if let Some(paint) = pen.paint(self.opacity) {
            let point = |p: Point| (p.x as f32, p.y as f32);
            let area = Rect::new(from.x.min(to.x), from.y.min(to.y), (from.x - to.x).abs(), (from.y - to.y).abs());
            self.cover(area, pen.thickness, |key| pen.mark(key).numbers([from.x, from.y, to.x, to.y]));
            if let Some(canvas) = &mut self.canvas {
                canvas.draw_line(point(from), point(to), &paint);
            }
        }
    }

    pub fn ellipse(&mut self, brush: &Brush, rect: Rect) {
        self.probe(|point| {
            let (x, y) = (rect.width / 2.0, rect.height / 2.0);
            let (dx, dy) = (point.x - rect.x - x, point.y - rect.y - y);
            y * y * dx * dx + x * x * dy * dy <= x * x * y * y
        });
        self.cover(rect, 0.0, |key| key.with("ellipse").rect(rect).brush(brush));
        let paint = fill_paint(brush, self.opacity);
        if let Some(canvas) = &mut self.canvas {
            canvas.draw_oval(skia_rect(rect), &paint);
        }
    }

    /// Texte, son coin en haut a gauche en (`x`, `y`).
    pub fn text(&mut self, text: &TextLayout, x: f64, y: f64) {
        self.probe(|point| text.covers(point.x - x, point.y - y));
        match &mut self.canvas {
            Some(canvas) => text.draw(canvas, x, y, self.opacity),
            None => self.cover(text.ink().translate(x, y), 0.0, |key| key.numbers([x, y]).with(text.fingerprint())),
        }
    }

    /// Rectangle, avec ses ombres : portees, puis fond, puis interieures, puis contour.
    pub fn rectangle(&mut self, brush: Option<&Brush>, pen: Option<&Pen>, shape: RoundedRect, shadows: &[BoxShadow]) {
        let Rect { width, height, .. } = shape.rect;
        self.probe(|point| {
            let half = pen.map_or(0.0, |pen| pen.thickness / 2.0);
            shape.grown(half).contains(point) && (brush.is_some() || !shape.grown(-half).contains(point))
        });
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let shadows = if width > MAX_SHADOWED || height > MAX_SHADOWED {
            &[]
        } else {
            shadows
        };
        for shadow in shadows.iter().filter(|shadow| !shadow.inset) {
            self.outer_shadow(shape, shadow);
        }
        if let Some(brush) = brush {
            self.cover(shape.rect, 0.0, |key| shape.mark(key).brush(brush));
        }
        if let Some(brush) = brush.filter(|brush| is_seen(brush)) {
            self.shape(shape, &fill_paint(brush, self.opacity));
        }
        for shadow in shadows.iter().filter(|shadow| shadow.inset) {
            self.cover(shape.rect, 0.0, |key| shadow_mark(shape.mark(key), shadow));
            self.inner_shadow(shape, shadow);
        }
        if let Some((pen, paint)) = pen.and_then(|pen| Some((pen, pen.paint(self.opacity)?))) {
            self.cover(shape.rect, pen.thickness / 2.0, |key| pen.mark(shape.mark(key)));
            self.shape(shape, &paint);
        }
    }

    /// Degrade horizontal entre deux abscisses.
    pub fn gradient(&mut self, shape: RoundedRect, (from, to): (f64, f64), stops: &[(SkColor, f32)]) {
        self.cover(shape.rect, 0.0, |key| {
            let key = shape.mark(key).numbers([from, to]);
            stops.iter().fold(key, |key, (color, place)| {
                key.with(([color.a(), color.r(), color.g(), color.b()], place.to_bits()))
            })
        });
        let (colors, places): (Vec<SkColor>, Vec<f32>) = stops.iter().copied().unzip();
        let ends = ((from as f32, 0.0), (to as f32, 0.0));
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_alpha((255.0 * self.opacity) as u8);
        paint.set_shader(gradient_shader::linear(
            ends,
            colors.as_slice(),
            places.as_slice(),
            TileMode::Clamp,
            None,
            None,
        ));
        self.shape(shape, &paint);
    }

    fn shape(&mut self, shape: RoundedRect, paint: &Paint) {
        let Some(canvas) = &mut self.canvas else { return };
        if shape.is_rounded() {
            canvas.draw_rrect(shape.to_skia(), paint);
        } else {
            canvas.draw_rect(skia_rect(shape.rect), paint);
        }
    }

    fn shadow_paint(&self, shadow: &BoxShadow) -> Paint {
        let sigma = sigma(shadow);
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_color(color(shadow.color, self.opacity));
        paint.set_image_filter(image_filters::blur((sigma, sigma), None, None, None));
        paint
    }

    /// Transformation d'une ombre. Avalonia pose son decalage apres la transformation de l'element, donc en pixels de l'ecran, quelle que soit son
    /// echelle.
    fn shifted(&self, shadow: &BoxShadow) -> Matrix {
        self.transform.then(Matrix::translation(shadow.offset_x, shadow.offset_y))
    }

    fn outer_shadow(&mut self, shape: RoundedRect, shadow: &BoxShadow) {
        let paint = self.shadow_paint(shadow);
        let shifted = self.shifted(shadow);
        let spread = shadow.spread as f32;
        let Some(canvas) = &mut self.canvas else {
            // Un flou ne porte pas au-dela de trois ecarts types.
            let around = shadow.spread.max(0.0) + 3.0 * f64::from(sigma(shadow));
            let area = shifted.bounds(shape.rect.inflate(Thickness::uniform(around)));
            if self.is_measuring() {
                self.extent = self.extent.union(area);
                let key = shadow_mark(shape.mark(Key::default().matrix(shifted).numbers([self.opacity])), shadow);
                self.marks.push(Mark::new(key, area, self.clips.last().copied().flatten()));
            }
            return;
        };
        canvas.save();
        if shape.is_rounded() {
            let outline = shape.to_skia();
            canvas.clip_rrect(outline, ClipOp::Difference, true);
            shift(canvas, shifted);
            let cast = if spread == 0.0 {
                outline
            } else {
                outline.with_outset((spread, spread))
            };
            canvas.draw_rrect(cast, &paint);
        } else {
            let outline = skia_rect(shape.rect);
            canvas.clip_rect(outline, ClipOp::Difference, false);
            shift(canvas, shifted);
            canvas.draw_rect(outline.with_outset((spread, spread)), &paint);
        }
        canvas.restore();
    }

    fn inner_shadow(&mut self, shape: RoundedRect, shadow: &BoxShadow) {
        let paint = self.shadow_paint(shadow);
        let shifted = self.shifted(shadow);
        let Some(canvas) = &mut self.canvas else { return };
        let (blur, spread) = (shadow.blur as f32, shadow.spread as f32);
        let outline = shape.to_skia();
        // Zone qui projette l'ombre : assez grande pour que ses bords ne se voient jamais.
        let mut outer = skia_rect(shape.rect).with_outset((blur, blur));
        if spread < 0.0 {
            outer = outer.with_outset((-spread, -spread));
        }
        outer.join(outer.with_offset((-(shadow.offset_x as f32), -(shadow.offset_y as f32))));
        canvas.save();
        canvas.clip_rrect(outline, ClipOp::Intersect, true);
        shift(canvas, shifted);
        let hole = if spread == 0.0 {
            outline
        } else {
            outline.with_inset((spread, spread))
        };
        canvas.draw_drrect(RRect::new_rect(outer), hole, &paint);
        canvas.restore();
    }
}

fn shadow_mark(key: Key, shadow: &BoxShadow) -> Key {
    let BoxShadow { color, .. } = shadow;
    key.with(([color.a, color.r, color.g, color.b], shadow.inset))
        .numbers([shadow.offset_x, shadow.offset_y, shadow.blur, shadow.spread])
}

fn shift(canvas: &mut Canvas, matrix: Matrix) {
    canvas.reset_matrix();
    canvas.concat(&skia_matrix(matrix));
}

fn sigma(shadow: &BoxShadow) -> f32 {
    if shadow.blur <= 0.0 {
        0.0
    } else {
        0.288_675_f32 * shadow.blur as f32 + 0.5
    }
}

fn distance_to_segment(point: Point, from: Point, to: Point) -> f64 {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let length = dx * dx + dy * dy;
    let along = if length > 0.0 {
        (((point.x - from.x) * dx + (point.y - from.y) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (point.x - from.x - along * dx).hypot(point.y - from.y - along * dy)
}

/// Faux pour un pinceau transparent, qui ne change aucun pixel.
fn is_seen(brush: &Brush) -> bool {
    brush.color().a != 0
}
