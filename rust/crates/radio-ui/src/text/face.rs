//! Polices, mise en forme et dessin du texte, avec les reglages exacts d'Avalonia (`GlyphRunImpl`, `TextShaperImpl`, `GlyphTypefaceImpl`) :
//! avances de HarfBuzz sans arrondi, hinting complet, positions sous le pixel, anticrenelage en niveaux de gris. Un seul de ces reglages change, et
//! tous les textes different de ceux du client C#.

use skia_safe::{Canvas, Data, Font, FontHinting, GlyphId, Paint, Point, TextBlob, TextBlobBuilder, Typeface, font::Edging};

use crate::value::Rect;

#[derive(Debug, thiserror::Error)]
pub enum FontError {
    #[error("police illisible")]
    Unreadable,
}

/// Une police chargee, partagee entre la mise en forme (HarfBuzz) et le dessin (Skia).
pub struct FontFace {
    typeface: Typeface,
    shaping: harfrust::Font,
    metrics: FaceMetrics,
    simulations: Simulations,
}

/// Styles que la famille n'a pas et que le dessin imite (`FontSimulations`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Simulations {
    /// Italique imitee par inclinaison.
    pub oblique: bool,
    /// Gras imite par epaississement du trait.
    pub bold: bool,
}

impl std::fmt::Debug for FontFace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FontFace({}, {:?})", self.typeface.family_name(), self.simulations)
    }
}

/// Hauteurs de la police, en fraction du corps. L'ascendante est negative, comme dans Avalonia (axe vers le bas).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceMetrics {
    pub units_per_em: f64,
    pub ascent: f64,
    pub descent: f64,
    pub line_gap: f64,
}

impl FontFace {
    pub fn new(bytes: Vec<u8>) -> Result<Self, FontError> {
        Self::with_simulations(bytes, Simulations::default())
    }

    /// Charge une police dont le dessin imite certains styles.
    pub fn with_simulations(bytes: Vec<u8>, simulations: Simulations) -> Result<Self, FontError> {
        let typeface = Typeface::from_data(Data::new_copy(&bytes), None).ok_or(FontError::Unreadable)?;
        Self::from_parts(typeface, bytes, simulations)
    }

    /// Police installee sur le poste. Skia n'en donne que les tables : le fichier que HarfBuzz lit en est recompose.
    pub fn from_typeface(typeface: Typeface) -> Result<Self, FontError> {
        const HEADER: usize = 12;
        const RECORD: usize = 16;
        let tags = typeface.table_tags().ok_or(FontError::Unreadable)?;
        let is_true_type = tags.contains(&u32::from_be_bytes(*b"glyf"));
        let count = u16::try_from(tags.len()).map_err(|_| FontError::Unreadable)?;
        let mut bytes = if is_true_type { vec![0, 1, 0, 0] } else { b"OTTO".to_vec() };
        bytes.extend(count.to_be_bytes());
        bytes.resize(HEADER + RECORD * tags.len(), 0);
        for (index, tag) in tags.iter().enumerate() {
            let table = typeface.copy_table_data(*tag).ok_or(FontError::Unreadable)?;
            let place = |value: usize| u32::try_from(value).map_err(|_| FontError::Unreadable);
            let (offset, length) = (place(bytes.len())?, place(table.len())?);
            let record = HEADER + RECORD * index;
            bytes[record..record + 4].copy_from_slice(&tag.to_be_bytes());
            bytes[record + 8..record + 12].copy_from_slice(&offset.to_be_bytes());
            bytes[record + 12..record + 16].copy_from_slice(&length.to_be_bytes());
            bytes.extend(table.as_bytes());
            bytes.resize(bytes.len().next_multiple_of(4), 0);
        }
        Self::from_parts(typeface, bytes, Simulations::default())
    }

    fn from_parts(typeface: Typeface, bytes: Vec<u8>, simulations: Simulations) -> Result<Self, FontError> {
        let units_per_em = f64::from(typeface.units_per_em().filter(|u| *u > 0).ok_or(FontError::Unreadable)?);
        let metrics = metrics(&typeface, units_per_em).ok_or(FontError::Unreadable)?;
        let shaping = harfrust::Font::new(bytes, 0).ok_or(FontError::Unreadable)?;
        Ok(Self {
            typeface,
            shaping,
            metrics,
            simulations,
        })
    }

    /// Nom de la famille : le nom typographique (« Inter » pour Inter Medium), sinon le nom ordinaire.
    pub fn family(&self) -> Option<String> {
        let data = table(&self.typeface, b"name")?;
        let u16_at = |at: usize| data.get(at..at + 2).map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])));
        let (count, strings) = (u16_at(2)?, u16_at(4)?);
        let mut found = None;
        for record in (0..count).map(|i| 6 + i * 12) {
            let (platform, name) = (u16_at(record)?, u16_at(record + 6)?);
            // Seuls les noms de la plateforme Windows sont lus : toutes les polices de l'application les ont, en UTF-16.
            if platform != 3 || !(name == 16 || name == 1 && found.is_none()) {
                continue;
            }
            let start = strings + u16_at(record + 10)?;
            let units: Vec<u16> = data
                .get(start..start + u16_at(record + 8)?)?
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_be_bytes(*b))
                .collect();
            found = Some(String::from_utf16_lossy(&units));
            if name == 16 {
                break;
            }
        }
        found
    }

    /// Graisse (400 : normale, 700 : grasse).
    pub fn weight(&self) -> i32 {
        table(&self.typeface, b"OS/2")
            .and_then(|data| data.get(4..6).map(|b| i32::from(u16::from_be_bytes([b[0], b[1]]))))
            .unwrap_or(400)
    }

    /// Glyphe d'un caractere, s'il existe dans la police.
    pub fn glyph(&self, c: char) -> Option<GlyphId> {
        Some(self.typeface.unichar_to_glyph(c as i32)).filter(|g| *g != 0)
    }

    pub fn metrics(&self) -> FaceMetrics {
        self.metrics
    }

    /// Met en forme un texte d'une seule ligne et d'une seule police.
    pub fn shape(&self, text: &str, size: f64, letter_spacing: f64) -> GlyphRun {
        GlyphRun::new(&self.glyphs(text, size, letter_spacing), size)
    }

    /// Glyphes d'un texte, dans l'ordre de lecture. Un saut de ligne final devient un caractere invisible, comme dans `TextShaperImpl`.
    pub fn glyphs(&self, text: &str, size: f64, letter_spacing: f64) -> Vec<Glyph> {
        let mut buffer = harfrust::Buffer::new();
        let body = text
            .strip_suffix("\r\n")
            .or_else(|| text.strip_suffix(super::line_break::is_break_char))
            .unwrap_or(text);
        buffer.push_str(body);
        for _ in text[body.len()..].chars() {
            buffer.push('\u{200c}' as u32, body.len() as u32);
        }
        buffer.guess_segment_properties();
        // La seule erreur possible ici est une police sans table utilisable : le texte reste vide plutot que de faire tomber l'ecran.
        if harfrust::shape(&harfrust::ShaperFont::new(&self.shaping), &mut buffer, Default::default()).is_err() {
            return Vec::new();
        }
        let scale = size / self.metrics.units_per_em;
        let tab = 4.0 * f64::from(self.advance(' ')) * scale;
        buffer
            .glyph_infos()
            .iter()
            .zip(buffer.glyph_positions())
            .map(|(info, position)| {
                let cluster = info.cluster as usize;
                let is_tab = text.as_bytes().get(cluster) == Some(&b'\t');
                Glyph {
                    id: if is_tab {
                        self.glyph(' ').unwrap_or(0)
                    } else {
                        info.glyph_id as GlyphId
                    },
                    cluster,
                    advance: if is_tab {
                        tab
                    } else {
                        f64::from(position.x_advance) * scale + letter_spacing
                    },
                    offset: (f64::from(position.x_offset) * scale, -f64::from(position.y_offset) * scale),
                }
            })
            .collect()
    }

    /// Avance d'un caractere, en unites de la police.
    fn advance(&self, c: char) -> f32 {
        let Some(glyph) = self.glyph(c) else { return 0.0 };
        let mut font = Font::new(self.typeface.clone(), self.metrics.units_per_em as f32);
        font.set_linear_metrics(true);
        let mut widths = [0.0];
        font.get_widths(&[glyph], &mut widths);
        widths[0]
    }

    /// Dessine une suite de glyphes, sa ligne de base commencant en (`x`, `baseline`).
    pub fn draw(&self, canvas: &mut Canvas, run: &GlyphRun, x: f64, baseline: f64, paint: &Paint) {
        if let Some(blob) = self.blob(run) {
            canvas.draw_text_blob(&blob, (x as f32, baseline as f32), paint);
        }
    }

    /// Souligne une suite de glyphes, sauf sous les jambages (`TextDecoration.Draw`).
    pub fn underline(&self, canvas: &mut Canvas, run: &GlyphRun, x: f64, baseline: f64, paint: &Paint) {
        let post = table(&self.typeface, b"post");
        let read = |at: usize| {
            let bytes = post.as_ref()?.get(at..at + 2)?;
            Some(f64::from(i16::from_be_bytes([bytes[0], bytes[1]])) / self.metrics.units_per_em * run.size)
        };
        let (Some(position), Some(thickness)) = (read(8), read(10)) else {
            return;
        };
        let mut paint = paint.clone();
        paint.set_style(skia_safe::PaintStyle::Stroke).set_stroke_width(thickness as f32);
        let limits = [(thickness * 0.5 - position) as f32, (thickness * 1.5 - position) as f32];
        let crossed = self.blob(run).map(|blob| blob.get_intercepts(limits, None)).unwrap_or_default();
        let (mut parts, mut last, mut end) = (Vec::new(), 0.0, 0.0);
        for crossing in crossed.as_chunks::<2>().0 {
            let start = f64::from(crossing[0]) - thickness;
            end = f64::from(crossing[1]) + thickness;
            if start > last && last + run.size / 12.0 < start {
                parts.push((last, start));
            }
            last = end;
        }
        if end < run.width {
            parts.push((end, run.width));
        }
        let y = (baseline - position) as f32;
        for (from, to) in parts {
            canvas.draw_line(((x + from) as f32, y), ((x + to) as f32, y), &paint);
        }
    }

    fn font(&self, size: f64, edging: Edging) -> Font {
        let mut font = Font::new(self.typeface.clone(), size as f32);
        if self.simulations.oblique {
            font.set_skew_x(-0.3);
        }
        font.set_embolden(self.simulations.bold);
        font.set_linear_metrics(true);
        font.set_hinting(FontHinting::Full);
        font.set_subpixel(true);
        font.set_edging(edging);
        font
    }

    /// Rectangle que couvrent des glyphes, la ligne de base commencant a l'origine (`GlyphRunImpl.Bounds`).
    pub fn ink(&self, glyphs: &[Glyph], size: f64) -> Rect {
        let ids: Vec<GlyphId> = glyphs.iter().map(|g| g.id).collect();
        let mut bounds = vec![skia_safe::Rect::default(); ids.len()];
        // Avalonia mesure toujours avec le lissage LCD, meme quand il dessine en gris.
        self.font(size, Edging::SubpixelAntiAlias).get_bounds(&ids, &mut bounds, None);
        let (mut ink, mut x) = (Rect::default(), 0.0);
        for (glyph, bounds) in glyphs.iter().zip(&bounds) {
            ink = ink.union(Rect::new(
                x + f64::from(bounds.left),
                bounds.top.into(),
                bounds.width().into(),
                bounds.height().into(),
            ));
            x += glyph.advance;
        }
        ink
    }

    fn blob(&self, run: &GlyphRun) -> Option<TextBlob> {
        if run.glyphs.is_empty() {
            return None;
        }
        let font = self.font(run.size, Edging::AntiAlias);
        let mut builder = TextBlobBuilder::new();
        let (glyphs, positions) = builder.alloc_run_pos(&font, run.glyphs.len(), None);
        glyphs.copy_from_slice(&run.glyphs);
        positions.copy_from_slice(&run.positions);
        builder.make()
    }
}

/// Un glyphe mis en forme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glyph {
    pub id: GlyphId,
    /// Premier octet du texte que ce glyphe represente.
    pub cluster: usize,
    pub advance: f64,
    pub offset: (f64, f64),
}

/// Glyphes places, prets a dessiner.
#[derive(Debug, Clone, PartialEq)]
pub struct GlyphRun {
    size: f64,
    glyphs: Vec<GlyphId>,
    positions: Vec<Point>,
    /// Largeur avancee, espacement final compris.
    pub width: f64,
}

impl GlyphRun {
    pub fn new(glyphs: &[Glyph], size: f64) -> Self {
        let mut run = Self {
            size,
            glyphs: Vec::with_capacity(glyphs.len()),
            positions: Vec::with_capacity(glyphs.len()),
            width: 0.0,
        };
        for glyph in glyphs {
            run.glyphs.push(glyph.id);
            run.positions
                .push(Point::new((run.width + glyph.offset.0) as f32, glyph.offset.1 as f32));
            run.width += glyph.advance;
        }
        run
    }
}

fn table(typeface: &Typeface, tag: &[u8; 4]) -> Option<Vec<u8>> {
    let tag = u32::from_be_bytes(*tag);
    let size = typeface.get_table_size(tag)?;
    let mut data = vec![0; size];
    (typeface.get_table_data(tag, &mut data) == size).then_some(data)
}

/// Hauteurs dans l'ordre d'Avalonia (`GlyphTypefaceImpl`) : table OS/2 si elle demande les mesures typographiques, sinon hhea, sinon OS/2.
fn metrics(typeface: &Typeface, units_per_em: f64) -> Option<FaceMetrics> {
    let i16_at = |data: &[u8], at: usize| data.get(at..at + 2).map(|b| f64::from(i16::from_be_bytes([b[0], b[1]])));
    let u16_at = |data: &[u8], at: usize| data.get(at..at + 2).map(|b| f64::from(u16::from_be_bytes([b[0], b[1]])));

    let os2 = table(typeface, b"OS/2");
    let hhea = table(typeface, b"hhea");
    let typo = |data: &[u8]| Some((-i16_at(data, 68)?, -i16_at(data, 70)?, i16_at(data, 72)?));
    let use_typo = os2
        .as_deref()
        .and_then(|d| u16_at(d, 62))
        .is_some_and(|selection| (selection as u16) & (1 << 7) != 0);

    let mut heights = None;
    if use_typo {
        heights = os2.as_deref().and_then(typo);
    }
    if heights.is_none()
        && let Some(data) = hhea.as_deref()
    {
        heights = Some((-i16_at(data, 4)?, -i16_at(data, 6)?, i16_at(data, 8)?));
    }
    if heights.is_none_or(|(ascent, descent, _)| ascent == 0.0 || descent == 0.0)
        && let Some(data) = os2.as_deref()
    {
        let (ascent, descent, gap) = typo(data)?;
        heights = Some(if ascent == 0.0 || descent == 0.0 {
            (-u16_at(data, 74)?, u16_at(data, 76)?, gap)
        } else {
            (ascent, descent, gap)
        });
    }
    let (ascent, descent, line_gap) = heights?;
    Some(FaceMetrics {
        units_per_em,
        ascent: ascent / units_per_em,
        descent: descent / units_per_em,
        line_gap: line_gap / units_per_em,
    })
}
