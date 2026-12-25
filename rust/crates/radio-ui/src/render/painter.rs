//! Primitives de dessin : portage de `DrawingContextImpl`.

use skia_safe::{Canvas, ClipOp, Color as SkColor, Paint, PaintCap, PaintJoin, PaintStyle, Path, RRect, Vector, image_filters};

use crate::value::{
    BoxShadow, Brush, Color, CornerRadius, Matrix, Point, Rect,
    enums::{PenLineCap, PenLineJoin},
    skia_rect,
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
        }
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

/// Canevas, transformation et opacite courantes.
pub struct Painter<'a> {
    canvas: &'a mut Canvas,
    transform: Matrix,
    pub opacity: f64,
}

impl<'a> Painter<'a> {
    pub fn new(canvas: &'a mut Canvas) -> Self {
        Self {
            canvas,
            transform: Matrix::IDENTITY,
            opacity: 1.0,
        }
    }

    pub fn canvas(&mut self) -> &mut Canvas {
        self.canvas
    }

    pub fn transform(&self) -> Matrix {
        self.transform
    }

    pub fn set_transform(&mut self, matrix: Matrix) {
        self.transform = matrix;
        self.canvas.reset_matrix();
        self.canvas.concat(&skia_matrix(matrix));
    }

    /// Decoupe par un rectangle : nette s'il est droit, lissee s'il est arrondi.
    pub fn push_clip(&mut self, clip: RoundedRect) {
        self.canvas.save();
        if clip.is_rounded() {
            self.canvas.clip_rrect(clip.to_skia(), ClipOp::Intersect, true);
        } else {
            self.canvas.clip_rect(skia_rect(clip.rect), ClipOp::Intersect, false);
        }
    }

    /// Decoupe demandee par un controle qui se dessine (`DrawingContext.PushClip`) : toujours lissee.
    pub fn push_smooth_clip(&mut self, clip: RoundedRect) {
        self.canvas.save();
        self.canvas.clip_rrect(clip.to_skia(), ClipOp::Intersect, true);
    }

    pub fn push_geometry_clip(&mut self, clip: &Path) {
        self.canvas.save();
        self.canvas.clip_path(clip, ClipOp::Intersect, true);
    }

    pub fn pop_clip(&mut self) {
        self.canvas.restore();
    }

    pub fn geometry(&mut self, brush: Option<&Brush>, pen: Option<&Pen>, path: &Path) {
        if let Some(brush) = brush {
            self.canvas.draw_path(path, &fill_paint(brush, self.opacity));
        }
        if let Some(paint) = pen.and_then(|pen| pen.paint(self.opacity)) {
            self.canvas.draw_path(path, &paint);
        }
    }

    pub fn line(&mut self, pen: &Pen, from: Point, to: Point) {
        if let Some(paint) = pen.paint(self.opacity) {
            let point = |p: Point| (p.x as f32, p.y as f32);
            self.canvas.draw_line(point(from), point(to), &paint);
        }
    }

    pub fn ellipse(&mut self, brush: &Brush, rect: Rect) {
        self.canvas.draw_oval(skia_rect(rect), &fill_paint(brush, self.opacity));
    }

    /// Rectangle, avec ses ombres : portees, puis fond, puis interieures, puis contour.
    pub fn rectangle(&mut self, brush: Option<&Brush>, pen: Option<&Pen>, shape: RoundedRect, shadows: &[BoxShadow]) {
        let Rect { width, height, .. } = shape.rect;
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
            self.shape(shape, &fill_paint(brush, self.opacity));
        }
        for shadow in shadows.iter().filter(|shadow| shadow.inset) {
            self.inner_shadow(shape, shadow);
        }
        if let Some(paint) = pen.and_then(|pen| pen.paint(self.opacity)) {
            self.shape(shape, &paint);
        }
    }

    fn shape(&mut self, shape: RoundedRect, paint: &Paint) {
        if shape.is_rounded() {
            self.canvas.draw_rrect(shape.to_skia(), paint);
        } else {
            self.canvas.draw_rect(skia_rect(shape.rect), paint);
        }
    }

    fn shadow_paint(&self, shadow: &BoxShadow) -> Paint {
        let sigma = if shadow.blur <= 0.0 {
            0.0
        } else {
            0.288_675_f32 * shadow.blur as f32 + 0.5
        };
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_color(color(shadow.color, self.opacity));
        paint.set_image_filter(image_filters::blur((sigma, sigma), None, None, None));
        paint
    }

    /// Applique le decalage d'une ombre. Avalonia le pose apres la transformation de l'element, donc en pixels de l'ecran, quelle que soit son echelle.
    fn shift(&mut self, shadow: &BoxShadow) {
        let moved = self.transform.then(Matrix::translation(shadow.offset_x, shadow.offset_y));
        self.canvas.reset_matrix();
        self.canvas.concat(&skia_matrix(moved));
    }

    fn outer_shadow(&mut self, shape: RoundedRect, shadow: &BoxShadow) {
        let paint = self.shadow_paint(shadow);
        let spread = shadow.spread as f32;
        self.canvas.save();
        if shape.is_rounded() {
            let outline = shape.to_skia();
            self.canvas.clip_rrect(outline, ClipOp::Difference, true);
            self.shift(shadow);
            let cast = if spread == 0.0 {
                outline
            } else {
                outline.with_outset((spread, spread))
            };
            self.canvas.draw_rrect(cast, &paint);
        } else {
            let outline = skia_rect(shape.rect);
            self.canvas.clip_rect(outline, ClipOp::Difference, false);
            self.shift(shadow);
            self.canvas.draw_rect(outline.with_outset((spread, spread)), &paint);
        }
        self.canvas.restore();
    }

    fn inner_shadow(&mut self, shape: RoundedRect, shadow: &BoxShadow) {
        let paint = self.shadow_paint(shadow);
        let (blur, spread) = (shadow.blur as f32, shadow.spread as f32);
        let outline = shape.to_skia();
        // Zone qui projette l'ombre : assez grande pour que ses bords ne se voient jamais.
        let mut outer = skia_rect(shape.rect).with_outset((blur, blur));
        if spread < 0.0 {
            outer = outer.with_outset((-spread, -spread));
        }
        let shifted = outer.with_offset((-(shadow.offset_x as f32), -(shadow.offset_y as f32)));
        outer.join(shifted);
        self.canvas.save();
        self.canvas.clip_rrect(outline, ClipOp::Intersect, true);
        self.shift(shadow);
        let hole = if spread == 0.0 {
            outline
        } else {
            outline.with_inset((spread, spread))
        };
        self.canvas.draw_drrect(RRect::new_rect(outer), hole, &paint);
        self.canvas.restore();
    }
}
