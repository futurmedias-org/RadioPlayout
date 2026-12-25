//! Texte : polices, mise en forme et decoupage en lignes identiques a ceux d'Avalonia.

mod caret;
mod face;
mod fonts;
mod layout;
mod line_break;

pub use caret::CaretHit;
pub use face::{FaceMetrics, FontError, FontFace, Glyph, GlyphRun, Simulations};
pub use fonts::{DEFAULT_FAMILY, FontLibrary, Typeface};
pub use layout::{RunStyle, Span, TextLayout, TextOptions};
