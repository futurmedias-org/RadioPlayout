//! Polices, mise en forme et dessin du texte, avec les reglages exacts d'Avalonia (`GlyphRunImpl`, `TextShaperImpl`, `GlyphTypefaceImpl`) :
//! avances de HarfBuzz sans arrondi, hinting complet, positions sous le pixel, anticrenelage en niveaux de gris. Un seul de ces reglages change, et
//! tous les textes different de ceux du client C#.

use skia_safe::{Canvas, Data, Font, FontHinting, FontMgr, GlyphId, Paint, Point, TextBlob, TextBlobBuilder, Typeface, font::Edging};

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
        let typeface = FontMgr::new()
            .new_from_data(Data::new_copy(&bytes), None)
            .ok_or(FontError::Unreadable)?;
        let units_per_em = f64::from(typeface.units_per_em().filter(|u| *u > 0).ok_or(FontError::Unreadable)?);
        let metrics = metrics(&typeface, units_per_em).ok_or(FontError::Unreadable)?;
        let shaping = harfrust::Font::new(bytes, 0).ok_or(FontError::Unreadable)?;
        Ok(Self {
            typeface,
            shaping,
            metrics,
        })
    }

    pub fn metrics(&self) -> FaceMetrics {
        self.metrics
    }

    /// Met en forme un texte d'une seule ligne et d'une seule police.
    pub fn shape(&self, text: &str, size: f64, letter_spacing: f64) -> GlyphRun {
        let mut buffer = harfrust::Buffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        // La seule erreur possible ici est une police sans table utilisable : le texte reste vide plutot que de faire tomber l'ecran.
        let shaped = harfrust::shape(&harfrust::ShaperFont::new(&self.shaping), &mut buffer, Default::default()).is_ok();
        let scale = size / self.metrics.units_per_em;
        let mut run = GlyphRun {
            size,
            glyphs: Vec::new(),
            positions: Vec::new(),
            width: 0.0,
        };
        if shaped {
            for (info, position) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
                run.glyphs.push(info.glyph_id as GlyphId);
                let x = run.width + f64::from(position.x_offset) * scale;
                run.positions
                    .push(Point::new(x as f32, (-f64::from(position.y_offset) * scale) as f32));
                run.width += f64::from(position.x_advance) * scale + letter_spacing;
            }
        }
        run
    }

    /// Dessine une suite de glyphes, sa ligne de base commencant en (`x`, `baseline`).
    pub fn draw(&self, canvas: &Canvas, run: &GlyphRun, x: f64, baseline: f64, paint: &Paint) {
        if let Some(blob) = self.blob(run) {
            canvas.draw_text_blob(&blob, (x as f32, baseline as f32), paint);
        }
    }

    fn blob(&self, run: &GlyphRun) -> Option<TextBlob> {
        if run.glyphs.is_empty() {
            return None;
        }
        let mut font = Font::new(self.typeface.clone(), run.size as f32);
        font.set_hinting(FontHinting::Full);
        font.set_subpixel(true);
        font.set_edging(Edging::AntiAlias);
        let mut builder = TextBlobBuilder::new();
        let (glyphs, positions) = builder.alloc_run_pos(&font, run.glyphs.len(), None);
        glyphs.copy_from_slice(&run.glyphs);
        positions.copy_from_slice(&run.positions);
        builder.make()
    }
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

/// Hauteurs dans l'ordre d'Avalonia (`GlyphTypefaceImpl`) : table OS/2 si elle demande les mesures typographiques, sinon hhea, sinon OS/2.
fn metrics(typeface: &Typeface, units_per_em: f64) -> Option<FaceMetrics> {
    let table = |tag: &[u8; 4]| {
        let tag = u32::from_be_bytes(*tag);
        let size = typeface.get_table_size(tag)?;
        let mut data = vec![0; size];
        (typeface.get_table_data(tag, &mut data) == size).then_some(data)
    };
    let i16_at = |data: &[u8], at: usize| data.get(at..at + 2).map(|b| f64::from(i16::from_be_bytes([b[0], b[1]])));
    let u16_at = |data: &[u8], at: usize| data.get(at..at + 2).map(|b| f64::from(u16::from_be_bytes([b[0], b[1]])));

    let os2 = table(b"OS/2");
    let hhea = table(b"hhea");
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
