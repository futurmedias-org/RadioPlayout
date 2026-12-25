//! Place du curseur dans un texte mis en lignes : portage de ce que `TextPresenter` demande a `TextLayout`, `TextLineImpl` et `GlyphRun`.
//!
//! Les positions sont en octets, toujours au bord d'un groupe de glyphes.

use super::{
    layout::{Line, Run, TextLayout},
    line_break::is_white_space,
};
use crate::value::{Point, Rect};

/// Une place du curseur (`CharacterHit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CaretHit {
    pub index: usize,
    /// Le curseur tient au caractere qui le precede : au bout d'une ligne coupee, il y reste au lieu de passer au debut de la suivante.
    pub is_trailing: bool,
}

impl CaretHit {
    pub const fn at(index: usize) -> Self {
        Self { index, is_trailing: false }
    }

    const fn after(index: usize) -> Self {
        Self { index, is_trailing: true }
    }
}

/// Un groupe de glyphes : sa place dans le texte et sur la ligne.
struct Cluster {
    start: usize,
    end: usize,
    left: f64,
    width: f64,
}

impl Line {
    /// Groupes de glyphes de la ligne, qui commence au caractere `first`.
    fn clusters(&self, first: usize) -> Vec<Cluster> {
        let mut clusters = Vec::new();
        let (mut position, mut left) = (first, self.start);
        for run in &self.runs {
            if let Run::Text(run) = run {
                let mut index = 0;
                while index < run.glyphs.len() {
                    let (length, next) = run.cluster(index);
                    let width = run.glyphs[index..next].iter().map(|glyph| glyph.advance).sum();
                    let start = position + run.glyphs[index].cluster;
                    clusters.push(Cluster {
                        start,
                        end: start + length,
                        left,
                        width,
                    });
                    left += width;
                    index = next;
                }
            }
            position += run.length();
        }
        clusters
    }

    /// Longueur du saut de ligne ecrit a la fin de la ligne.
    fn newline_length(&self) -> usize {
        let Some(Run::Text(run)) = self.runs.last() else { return 0 };
        let is_break = |c| matches!(c, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}');
        run.text.len() - run.text.trim_end_matches(is_break).len()
    }

    /// Vrai si la ligne finit par un blanc ou un saut de ligne.
    fn ends_with_space(&self) -> bool {
        let last = self
            .runs
            .iter()
            .rev()
            .find_map(|run| if let Run::Text(run) = run { Some(run) } else { None });
        last.is_some_and(|run| run.text.ends_with(is_white_space))
    }

    /// Distance entre le bord du texte et une place de la ligne.
    fn distance(&self, first: usize, index: usize) -> f64 {
        let clusters = self.clusters(first);
        let before = clusters.iter().take_while(|cluster| cluster.start < index);
        before.last().map_or(self.start, |cluster| cluster.left + cluster.width)
    }

    /// Longueur du texte, sans la marque de fin de paragraphe.
    fn text_length(&self) -> usize {
        let marks = self.runs.iter().filter(|run| matches!(run, Run::End)).count();
        self.length - marks
    }
}

impl TextLayout {
    /// Premier caractere et haut de chaque ligne.
    fn places(&self) -> impl Iterator<Item = (usize, f64, &Line)> {
        let (mut first, mut top) = (0, 0.0);
        self.lines.iter().map(move |line| {
            let place = (first, top, line);
            first += line.length;
            top += line.height;
            place
        })
    }

    /// Ligne d'une place du curseur (`GetLineIndexFromCharacterIndex`).
    fn line_of(&self, hit: CaretHit) -> usize {
        let last = |(first, _, line): (usize, f64, &Line)| first + line.length - usize::from(!hit.is_trailing && line.length > 0);
        self.places()
            .position(|place| (place.0..=last(place)).contains(&hit.index))
            .unwrap_or(self.lines.len().saturating_sub(1))
    }

    /// Place du curseur la plus proche d'un point (`HitTestPoint`).
    pub fn hit_point(&self, point: Point) -> CaretHit {
        let Some((first, _, line)) = self
            .places()
            .find(|(_, top, line)| top + line.height > point.y)
            .or(self.places().last())
        else {
            return CaretHit::default();
        };
        let clusters = line.clusters(first);
        let end = first + line.text_length();
        if clusters.is_empty() || point.x - line.start <= 0.0 {
            return CaretHit::at(first);
        }
        if point.x - line.start >= line.width_with_spaces {
            // Le curseur s'arrete avant un saut de ligne, pas apres.
            return match line.newline_length() {
                0 => CaretHit::after(end),
                newline => CaretHit::at(end - newline),
            };
        }
        let Some(cluster) = clusters
            .iter()
            .find(|cluster| cluster.left + cluster.width > point.x)
            .or(clusters.last())
        else {
            return CaretHit::at(first);
        };
        let offset = ((point.x - cluster.left) * 1000.0).round_ties_even() / 1000.0;
        if offset > cluster.width / 2.0 {
            CaretHit::after(cluster.end)
        } else {
            CaretHit::at(cluster.start)
        }
    }

    /// Place du curseur a une position du texte (`MoveCaretToTextPosition`).
    pub fn hit_index(&self, index: usize, is_trailing: bool) -> CaretHit {
        let line = self.line_of(CaretHit { index, is_trailing });
        match self.places().nth(line) {
            Some((first, _, _)) if index > first => CaretHit::after(index),
            _ => CaretHit::at(index),
        }
    }

    /// Place suivante. A la fin d'une ligne coupee, le curseur passe au debut de la suivante.
    pub fn next(&self, index: usize, length: usize) -> CaretHit {
        let line = self.line_of(CaretHit::at(index));
        let Some((first, _, line)) = self.places().nth(line) else {
            return CaretHit::at(length);
        };
        match line.clusters(first).iter().find(|cluster| cluster.end > index) {
            Some(cluster) if cluster.end < length => {
                if cluster.end == first + line.length && line.ends_with_space() {
                    CaretHit::at(cluster.end)
                } else {
                    CaretHit::after(cluster.end)
                }
            }
            _ => CaretHit::at(length),
        }
    }

    /// Place precedente.
    pub fn previous(&self, index: usize) -> CaretHit {
        let mut found = 0;
        for (first, _, line) in self.places().take_while(|(first, ..)| *first < index) {
            if let Some(cluster) = line.clusters(first).iter().rev().find(|cluster| cluster.start < index) {
                found = cluster.start;
            }
        }
        CaretHit::at(found)
    }

    /// Debut de la ligne ou se trouve une position, et sa fin avant le saut de ligne.
    pub fn line_bounds(&self, index: usize) -> (usize, usize) {
        let line = self.line_of(CaretHit::at(index));
        self.places().nth(line).map_or((0, 0), |(first, _, line)| {
            (first, first + line.text_length() - line.newline_length())
        })
    }

    /// Trait du curseur : sa position, et la hauteur de sa ligne.
    pub fn caret(&self, hit: CaretHit) -> Rect {
        let line = self.places().nth(self.line_of(hit));
        line.map_or_else(Rect::default, |(first, top, line)| {
            Rect::new(line.distance(first, hit.index), top, 0.0, line.height)
        })
    }

    /// Vrai si le curseur est au bout du texte de sa ligne.
    pub fn is_at_line_end(&self, hit: CaretHit) -> bool {
        let line = self.lines.get(self.line_of(hit));
        line.is_some_and(|line| self.caret(hit).x >= line.width_with_spaces)
    }

    /// Point vise au-dessus ou au-dessous d'une ligne. `None` : il n'y a plus de ligne de ce cote.
    pub fn vertical_target(&self, hit: CaretHit, from: Point, down: bool) -> Option<Point> {
        let line = self.line_of(hit);
        if down {
            (line + 1 < self.lines.len()).then(|| Point::new(from.x, from.y + self.lines[line].height))
        } else {
            let previous = line.checked_sub(1)?;
            Some(Point::new(from.x, from.y - self.lines[previous].height))
        }
    }

    /// Rectangles que couvre une partie du texte, un par ligne (`HitTestTextRange`).
    pub fn range(&self, start: usize, end: usize) -> Vec<Rect> {
        let covered = self.places().filter(|(first, _, line)| start < first + line.length && *first < end);
        covered
            .map(|(first, top, line)| {
                let left = line.distance(first, start.max(first));
                let right = line.distance(first, end.min(first + line.text_length()));
                Rect::new(left, top, right - left, line.height)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        text::{DEFAULT_FAMILY, RunStyle, Span, TextOptions, Typeface},
        value::enums::TextWrapping,
    };

    fn layout(text: &str, width: f64) -> TextLayout {
        let style = RunStyle {
            typeface: Typeface {
                family: DEFAULT_FAMILY.into(),
                weight: 400,
                italic: false,
            },
            size: 14.0,
            brush: None,
            is_underlined: false,
        };
        let options = TextOptions {
            wrapping: if width.is_finite() {
                TextWrapping::Wrap
            } else {
                TextWrapping::NoWrap
            },
            max_width: width,
            ..TextOptions::free(style.clone())
        };
        let span = Span { text: text.into(), style };
        TextLayout::new(&crate::text::layout::tests::fonts(), &[span], &options)
    }

    #[test]
    fn the_caret_walks_through_every_character_and_back() {
        let text = "é\u{301}a\r\nb";
        let layout = layout(text, f64::INFINITY);
        let mut forward = vec![0];
        while forward.last() != Some(&text.len()) {
            forward.push(layout.next(*forward.last().unwrap(), text.len()).index);
        }
        // Une lettre et ses accents, un saut de ligne double : un seul pas.
        assert_eq!(forward, [0, 4, 5, 7, 8]);
        let mut backward = vec![text.len()];
        while backward.last() != Some(&0) {
            backward.push(layout.previous(*backward.last().unwrap()).index);
        }
        backward.reverse();
        assert_eq!(backward, forward);
    }

    #[test]
    fn a_wrapped_line_has_two_places_for_one_index() {
        let layout = layout("bonjour le monde", 80.0);
        assert!(layout.line_count() > 1);
        let (_, end) = layout.line_bounds(0);
        let at_end = layout.hit_index(end, true);
        let at_start = layout.hit_index(end, false);
        assert_eq!((layout.caret(at_end).y, at_end.is_trailing), (0.0, true));
        assert!(layout.caret(at_start).y > 0.0 && layout.caret(at_start).x < 1e-9);
    }

    #[test]
    fn a_click_goes_to_the_nearest_edge() {
        let text = "abc\nd";
        let layout = layout(text, f64::INFINITY);
        let b = layout.caret(CaretHit::at(1)).x;
        let c = layout.caret(CaretHit::at(2)).x;
        assert_eq!(layout.hit_point(Point::new(-5.0, 1.0)), CaretHit::at(0));
        assert_eq!(layout.hit_point(Point::new(b + 0.1, 1.0)), CaretHit::at(1));
        assert_eq!(layout.hit_point(Point::new(c - 0.1, 1.0)), CaretHit::after(2));
        // Apres la fin d'une ligne, le curseur reste avant le saut de ligne ; sous le texte, il va a la derniere ligne.
        assert_eq!(layout.hit_point(Point::new(500.0, 1.0)), CaretHit::at(3));
        assert_eq!(layout.hit_point(Point::new(500.0, 500.0)), CaretHit::after(5));
    }

    #[test]
    fn a_range_gives_one_rectangle_per_line() {
        let layout = layout("abc\ndef", f64::INFINITY);
        let rects = layout.range(1, 6);
        assert_eq!(rects.len(), 2);
        assert_eq!(rects[0].x, layout.caret(CaretHit::at(1)).x);
        assert_eq!((rects[1].x, rects[1].y), (0.0, rects[0].height));
    }
}
