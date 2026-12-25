//! Traces : lecture du langage de chemins (`M4 13A8 8 0 1 0 20 13Z`) comme `PathMarkupParser` d'Avalonia, vers un chemin Skia.

use std::rc::Rc;

use skia_safe::{Path, PathDirection, PathFillType, path::ArcSize};

use super::{ParseError, Point, Rect};

/// Un trace pret a dessiner.
#[derive(Clone)]
pub struct Geometry(Rc<Path>);

impl std::fmt::Debug for Geometry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Geometry").field(&self.bounds()).finish()
    }
}

impl Geometry {
    pub fn new(path: Path) -> Self {
        Self(Rc::new(path))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Rectangle exact du trace, contour non compris.
    pub fn bounds(&self) -> Rect {
        let bounds = self.0.compute_tight_bounds();
        Rect::new(
            f64::from(bounds.left),
            f64::from(bounds.top),
            f64::from(bounds.width()),
            f64::from(bounds.height()),
        )
    }

    pub fn line(start: Point, end: Point) -> Self {
        let mut path = Path::new();
        path.move_to(f(start)).line_to(f(end));
        Self::new(path)
    }

    pub fn ellipse(rect: Rect) -> Self {
        let mut path = Path::new();
        path.add_oval(skia_rect(rect), None);
        Self::new(path)
    }

    /// Rectangle, a coins arrondis si un rayon est donne (`GeometryBuilder.DrawRoundedCornersRectangle`).
    pub fn rectangle(rect: Rect, radius_x: f64, radius_y: f64) -> Self {
        if radius_x == 0.0 && radius_y == 0.0 {
            let mut path = Path::new();
            path.add_rect(skia_rect(rect), None);
            return Self::new(path);
        }
        // Avalonia donne l'angle des arcs en radians a une fonction qui attend des degres : ils sont tournes de 1,57 degre.
        const ROTATION: f32 = std::f32::consts::FRAC_PI_2;
        let (left, top, right, bottom) = (rect.x, rect.y, rect.right(), rect.bottom());
        let mut path = empty();
        path.move_to(f(Point::new(left + radius_x, top)));
        for (line, arc) in [
            ((right - radius_x, top), (right, top + radius_y)),
            ((right, bottom - radius_y), (right - radius_x, bottom)),
            ((left + radius_x, bottom), (left, bottom - radius_y)),
            ((left, top + radius_y), (left + radius_x, top)),
        ] {
            path.line_to((line.0 as f32, line.1 as f32));
            path.arc_to_rotated(
                (radius_x as f32, radius_y as f32),
                ROTATION,
                ArcSize::Small,
                PathDirection::CW,
                (arc.0 as f32, arc.1 as f32),
            );
        }
        path.close();
        Self::new(path)
    }

    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let mut reader = Reader {
            rest: text,
            path: empty(),
            current: Point::default(),
            control: None,
            start: None,
        };
        reader.read().ok_or_else(|| ParseError::new("tracé", text))?;
        Ok(Self::new(reader.path))
    }
}

/// Trace vide, rempli comme un `StreamGeometry` d'Avalonia.
pub(crate) fn empty() -> Path {
    let mut path = Path::new();
    path.set_fill_type(PathFillType::EvenOdd);
    path
}

/// Rectangle de Skia, arrondi comme `ToSKRect` d'Avalonia.
pub(crate) fn skia_rect(rect: Rect) -> skia_safe::Rect {
    skia_safe::Rect::new(rect.x as f32, rect.y as f32, rect.right() as f32, rect.bottom() as f32)
}

impl PartialEq for Geometry {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

struct Reader<'a> {
    rest: &'a str,
    path: Path,
    current: Point,
    /// Dernier point de controle, pour les courbes lissees. Avalonia ne l'oublie qu'apres un arc ou une fermeture.
    control: Option<Point>,
    /// Debut de la figure ouverte.
    start: Option<Point>,
}

fn f(p: Point) -> (f32, f32) {
    (p.x as f32, p.y as f32)
}

impl Reader<'_> {
    fn read(&mut self) -> Option<()> {
        loop {
            self.rest = self.rest.trim_start();
            let Some(command) = self.rest.chars().next() else { return Some(()) };
            if !command.is_ascii_alphabetic() {
                return None;
            }
            self.rest = &self.rest[1..];
            let relative = command.is_ascii_lowercase();
            let mut first = true;
            while first || self.has_argument() {
                if !first {
                    self.separator();
                }
                // Apres un premier point, `M` trace des lignes.
                let command = match command.to_ascii_uppercase() {
                    'M' if !first => 'L',
                    c => c,
                };
                self.command(command, relative)?;
                first = false;
                if command == 'Z' {
                    break;
                }
            }
        }
    }

    fn command(&mut self, command: char, relative: bool) -> Option<()> {
        match command {
            'F' => {
                let rule = match self.number()? as i32 {
                    0 => PathFillType::EvenOdd,
                    1 => PathFillType::Winding,
                    _ => return None,
                };
                self.path.set_fill_type(rule);
            }
            'M' => {
                self.current = self.point(relative)?;
                self.start = None;
                self.open();
            }
            'L' => {
                let end = self.point(relative)?;
                self.line(end);
            }
            'H' => {
                let x = self.number()?;
                self.line(Point::new(if relative { self.current.x + x } else { x }, self.current.y));
            }
            'V' => {
                let y = self.number()?;
                self.line(Point::new(self.current.x, if relative { self.current.y + y } else { y }));
            }
            'C' => {
                let first = self.next_point(relative)?;
                let second = self.next_point(relative)?;
                let end = self.point(relative)?;
                self.open();
                self.path.cubic_to(f(first), f(second), f(end));
                self.control = Some(second);
                self.current = end;
            }
            'S' => {
                let second = self.next_point(relative)?;
                let end = self.point(relative)?;
                let first = self.mirrored_control();
                self.open();
                self.path.cubic_to(f(first), f(second), f(end));
                self.control = Some(second);
                self.current = end;
            }
            'Q' => {
                let control = self.next_point(relative)?;
                let end = self.point(relative)?;
                self.open();
                self.path.quad_to(f(control), f(end));
                self.control = Some(control);
                self.current = end;
            }
            'T' => {
                let end = self.point(relative)?;
                let control = self.mirrored_control();
                self.open();
                self.path.quad_to(f(control), f(end));
                if self.control.is_some() {
                    self.control = Some(control);
                }
                self.current = end;
            }
            'A' => {
                let radius = (self.next_number()? as f32, self.next_number()? as f32);
                let rotation = self.next_number()? as f32;
                let size = if self.flag()? { ArcSize::Large } else { ArcSize::Small };
                let sweep = if self.flag()? { PathDirection::CW } else { PathDirection::CCW };
                let end = self.point(relative)?;
                self.open();
                self.path.arc_to_rotated(radius, rotation, size, sweep, f(end));
                self.current = end;
                self.control = None;
            }
            'Z' => {
                if let Some(start) = self.start.take() {
                    self.path.close();
                    self.current = start;
                }
                self.control = None;
            }
            _ => return None,
        }
        Some(())
    }

    fn mirrored_control(&self) -> Point {
        match self.control {
            Some(c) => Point::new(2.0 * self.current.x - c.x, 2.0 * self.current.y - c.y),
            None => self.current,
        }
    }

    /// Commence une figure au point courant s'il n'y en a pas d'ouverte.
    fn open(&mut self) {
        if self.start.is_none() {
            self.path.move_to(f(self.current));
            self.start = Some(self.current);
        }
    }

    fn line(&mut self, end: Point) {
        self.open();
        self.path.line_to(f(end));
        self.current = end;
    }

    fn has_argument(&self) -> bool {
        self.rest
            .trim_start()
            .starts_with(|c: char| matches!(c, ',' | '-' | '.') || c.is_ascii_digit())
    }

    fn separator(&mut self) {
        self.rest = self.rest.trim_start();
        self.rest = self.rest.strip_prefix(',').unwrap_or(self.rest);
    }

    fn number(&mut self) -> Option<f64> {
        self.rest = self.rest.trim_start();
        let bytes = self.rest.as_bytes();
        let digits = |mut i: usize| {
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            i
        };
        let mut end = digits(usize::from(bytes.first() == Some(&b'-')));
        if bytes.get(end) == Some(&b'.') {
            end = digits(end + 1);
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) && matches!(bytes.get(end + 1), Some(b'-' | b'+')) {
            end = digits(end + 2);
        }
        let value = self.rest[..end].parse().ok()?;
        self.rest = &self.rest[end..];
        Some(value)
    }

    fn next_number(&mut self) -> Option<f64> {
        let value = self.number()?;
        self.separator();
        Some(value)
    }

    fn flag(&mut self) -> Option<bool> {
        self.rest = self.rest.trim_start();
        let flag = match self.rest.chars().next()? {
            '0' => false,
            '1' => true,
            _ => return None,
        };
        self.rest = &self.rest[1..];
        self.separator();
        Some(flag)
    }

    fn point(&mut self, relative: bool) -> Option<Point> {
        let x = self.next_number()?;
        let y = self.number()?;
        Some(if relative {
            Point::new(self.current.x + x, self.current.y + y)
        } else {
            Point::new(x, y)
        })
    }

    fn next_point(&mut self, relative: bool) -> Option<Point> {
        let point = self.point(relative)?;
        self.separator();
        Some(point)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_read_with_its_arcs_and_compact_numbers() {
        let circle = Geometry::parse("M4 13A8 8 0 1 0 20 13A8 8 0 1 0 4 13Z").unwrap().bounds();
        assert!((circle.x - 4.0).abs() < 0.01 && (circle.width - 16.0).abs() < 0.01 && (circle.y - 5.0).abs() < 0.01);
        assert!(Geometry::parse("M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18").is_ok());
        assert_eq!(Geometry::parse("M1,2 3,4 h1 V8").unwrap().bounds(), Rect::new(1.0, 2.0, 3.0, 6.0));
    }

    #[test]
    fn a_malformed_path_is_an_error() {
        for text in ["M", "M1", "12", "M1 2 X", "M0 0A1 1 0 2 0 1 1", "Mé"] {
            assert!(Geometry::parse(text).is_err(), "{text}");
        }
        assert!(Geometry::parse("").is_ok());
    }
}
