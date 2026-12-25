//! Grandeurs de la mise en page : points, tailles, rectangles, marges, rayons, et leur lecture depuis un texte XAML.

use super::ParseError;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const INFINITE: Self = Self {
        width: f64::INFINITY,
        height: f64::INFINITY,
    };

    pub const fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }

    /// Retire une marge, sans descendre sous zero.
    pub fn deflate(self, t: Thickness) -> Self {
        Self::new((self.width - t.left - t.right).max(0.0), (self.height - t.top - t.bottom).max(0.0))
    }

    pub fn inflate(self, t: Thickness) -> Self {
        Self::new(self.width + t.left + t.right, self.height + t.top + t.bottom)
    }

    pub fn constrain(self, other: Self) -> Self {
        Self::new(self.width.min(other.width), self.height.min(other.height))
    }

    pub fn max(self, other: Self) -> Self {
        Self::new(self.width.max(other.width), self.height.max(other.height))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { x, y, width, height }
    }

    pub fn from_size(size: Size) -> Self {
        Self::new(0.0, 0.0, size.width, size.height)
    }

    pub fn size(self) -> Size {
        Size::new(self.width, self.height)
    }

    /// Partie commune, vide si les rectangles ne se touchent pas.
    /// Vrai si un point est dedans ; les bords droit et bas n'en font pas partie (`ContainsExclusive`).
    pub fn contains(self, p: Point) -> bool {
        p.x >= self.x && p.x < self.x + self.width && p.y >= self.y && p.y < self.y + self.height
    }

    pub fn intersect(self, other: Self) -> Self {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        let (right, bottom) = (self.right().min(other.right()), self.bottom().min(other.bottom()));
        if right > x && bottom > y {
            Self::new(x, y, right - x, bottom - y)
        } else {
            Self::default()
        }
    }

    pub fn translate(self, x: f64, y: f64) -> Self {
        Self::new(self.x + x, self.y + y, self.width, self.height)
    }

    /// Plus petit rectangle qui contient les deux ; un rectangle vide ne compte pas.
    pub fn union(self, other: Self) -> Self {
        if self.width == 0.0 && self.height == 0.0 {
            return other;
        }
        if other.width == 0.0 && other.height == 0.0 {
            return self;
        }
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self::new(x, y, self.right().max(other.right()) - x, self.bottom().max(other.bottom()) - y)
    }

    pub fn right(self) -> f64 {
        self.x + self.width
    }

    pub fn bottom(self) -> f64 {
        self.y + self.height
    }

    /// Ajoute une marge.
    pub fn inflate(self, t: Thickness) -> Self {
        let size = self.size().inflate(t);
        Self::new(self.x - t.left, self.y - t.top, size.width, size.height)
    }

    /// Retire une marge, sans que la taille descende sous zero.
    pub fn deflate(self, t: Thickness) -> Self {
        let size = self.size().deflate(t);
        Self::new(self.x + t.left, self.y + t.top, size.width, size.height)
    }
}

/// Marge ou epaisseur de bordure.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Thickness {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Thickness {
    pub fn new(left: f64, top: f64, right: f64, bottom: f64) -> Self {
        Self { left, top, right, bottom }
    }

    pub fn uniform(value: f64) -> Self {
        Self::new(value, value, value, value)
    }

    pub fn is_uniform(self) -> bool {
        self.left == self.right && self.top == self.bottom && self.right == self.bottom
    }

    pub fn is_empty(self) -> bool {
        self == Self::default()
    }

    pub fn parse(text: &str) -> Result<Self, ParseError> {
        match *numbers(text, "marge")?.as_slice() {
            [all] => Ok(Self::uniform(all)),
            [x, y] => Ok(Self::new(x, y, x, y)),
            [left, top, right, bottom] => Ok(Self::new(left, top, right, bottom)),
            _ => Err(ParseError::new("marge", text)),
        }
    }
}

impl std::ops::Add for Thickness {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self::new(
            self.left + other.left,
            self.top + other.top,
            self.right + other.right,
            self.bottom + other.bottom,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CornerRadius {
    pub top_left: f64,
    pub top_right: f64,
    pub bottom_right: f64,
    pub bottom_left: f64,
}

impl CornerRadius {
    pub fn new(top_left: f64, top_right: f64, bottom_right: f64, bottom_left: f64) -> Self {
        Self {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        }
    }

    pub fn uniform(value: f64) -> Self {
        Self::new(value, value, value, value)
    }

    pub fn is_empty(self) -> bool {
        self == Self::default()
    }

    pub fn parse(text: &str) -> Result<Self, ParseError> {
        match *numbers(text, "rayon")?.as_slice() {
            [all] => Ok(Self::uniform(all)),
            [top, bottom] => Ok(Self::new(top, top, bottom, bottom)),
            [a, b, c, d] => Ok(Self::new(a, b, c, d)),
            _ => Err(ParseError::new("rayon", text)),
        }
    }
}

/// Point en pixels, ou en fraction de la taille (`50%,50%`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RelativePoint {
    pub point: Point,
    pub relative: bool,
}

impl RelativePoint {
    pub const CENTER: Self = Self {
        point: Point { x: 0.5, y: 0.5 },
        relative: true,
    };

    pub fn to_pixels(self, size: Size) -> Point {
        if self.relative {
            Point::new(self.point.x * size.width, self.point.y * size.height)
        } else {
            self.point
        }
    }

    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let error = || ParseError::new("point", text);
        let named = match text.trim() {
            "Center" => Some((0.5, 0.5)),
            "TopLeft" => Some((0.0, 0.0)),
            "BottomRight" => Some((1.0, 1.0)),
            _ => None,
        };
        if let Some((x, y)) = named {
            return Ok(Self {
                point: Point::new(x, y),
                relative: true,
            });
        }
        let parts: Vec<&str> = separated(text).collect();
        let [x, y] = parts[..] else { return Err(error()) };
        let relative = x.ends_with('%');
        if relative != y.ends_with('%') {
            return Err(error());
        }
        let scale = if relative { 0.01 } else { 1.0 };
        let read = |part: &str| part.trim_end_matches('%').parse::<f64>().map(|v| v * scale).map_err(|_| error());
        Ok(Self {
            point: Point::new(read(x)?, read(y)?),
            relative,
        })
    }
}

/// Unite d'une ligne ou d'une colonne de grille.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridUnit {
    Auto,
    Pixel,
    Star,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridLength {
    pub value: f64,
    pub unit: GridUnit,
}

impl GridLength {
    pub const STAR: Self = Self {
        value: 1.0,
        unit: GridUnit::Star,
    };

    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let error = || ParseError::new("longueur de grille", text);
        let text = text.trim();
        if text.eq_ignore_ascii_case("auto") {
            return Ok(Self {
                value: 1.0,
                unit: GridUnit::Auto,
            });
        }
        if let Some(factor) = text.strip_suffix('*') {
            let value = if factor.is_empty() {
                1.0
            } else {
                factor.trim().parse().map_err(|_| error())?
            };
            return Ok(Self {
                value,
                unit: GridUnit::Star,
            });
        }
        Ok(Self {
            value: text.parse().map_err(|_| error())?,
            unit: GridUnit::Pixel,
        })
    }
}

/// Ligne ou colonne de grille, avec ses bornes.
#[derive(Debug, Clone, PartialEq)]
pub struct GridDefinition {
    pub length: GridLength,
    pub min: f64,
    pub max: f64,
    /// Nom du groupe de lignes ou colonnes de meme taille (`SharedSizeGroup`).
    pub shared_group: Option<std::rc::Rc<str>>,
}

impl GridDefinition {
    pub fn new(length: GridLength) -> Self {
        Self {
            length,
            min: 0.0,
            max: f64::INFINITY,
            shared_group: None,
        }
    }

    /// Lit une liste : `Auto,*,2*,120`.
    pub fn parse_list(text: &str) -> Result<Vec<Self>, ParseError> {
        separated(text).map(|part| GridLength::parse(part).map(Self::new)).collect()
    }
}

/// Decoupe une liste separee par des virgules ou des blancs.
pub fn separated(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| c == ',' || c.is_whitespace()).filter(|part| !part.is_empty())
}

/// Lit une liste de nombres.
pub fn numbers(text: &str, kind: &'static str) -> Result<Vec<f64>, ParseError> {
    separated(text)
        .map(|part| part.parse().map_err(|_| ParseError::new(kind, text)))
        .collect()
}

/// Lit un nombre comme .NET : `NaN`, `Infinity` et `Auto` (taille libre) compris.
pub fn number(text: &str) -> Result<f64, ParseError> {
    match text.trim() {
        "Auto" | "NaN" => Ok(f64::NAN),
        "Infinity" | "∞" => Ok(f64::INFINITY),
        "-Infinity" | "-∞" => Ok(f64::NEG_INFINITY),
        text => text.parse().map_err(|_| ParseError::new("nombre", text)),
    }
}

/// Matrice 2D d'Avalonia (`Matrix`), en double precision.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Matrix {
    pub m11: f64,
    pub m12: f64,
    pub m21: f64,
    pub m22: f64,
    pub m31: f64,
    pub m32: f64,
}

impl Matrix {
    /// Matrice entre celle-ci et une autre, terme a terme.
    pub fn mix(&self, other: &Self, progress: f64) -> Self {
        let mix = |a: f64, b: f64| a + (b - a) * progress;
        Self {
            m11: mix(self.m11, other.m11),
            m12: mix(self.m12, other.m12),
            m21: mix(self.m21, other.m21),
            m22: mix(self.m22, other.m22),
            m31: mix(self.m31, other.m31),
            m32: mix(self.m32, other.m32),
        }
    }

    pub const IDENTITY: Self = Self {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        m31: 0.0,
        m32: 0.0,
    };

    pub fn translation(x: f64, y: f64) -> Self {
        Self {
            m31: x,
            m32: y,
            ..Self::IDENTITY
        }
    }

    pub fn scale(x: f64, y: f64) -> Self {
        Self {
            m11: x,
            m22: y,
            ..Self::IDENTITY
        }
    }

    pub fn rotation(radians: f64) -> Self {
        let (sin, cos) = radians.sin_cos();
        Self {
            m11: cos,
            m12: sin,
            m21: -sin,
            m22: cos,
            m31: 0.0,
            m32: 0.0,
        }
    }

    /// Applique `self`, puis `next`.
    pub fn then(self, next: Self) -> Self {
        Self {
            m11: self.m11 * next.m11 + self.m12 * next.m21,
            m12: self.m11 * next.m12 + self.m12 * next.m22,
            m21: self.m21 * next.m11 + self.m22 * next.m21,
            m22: self.m21 * next.m12 + self.m22 * next.m22,
            m31: self.m31 * next.m11 + self.m32 * next.m21 + next.m31,
            m32: self.m31 * next.m12 + self.m32 * next.m22 + next.m32,
        }
    }

    pub fn apply(self, p: Point) -> Point {
        Point::new(
            p.x * self.m11 + p.y * self.m21 + self.m31,
            p.x * self.m12 + p.y * self.m22 + self.m32,
        )
    }

    /// Transformation inverse ; `None` si celle-ci ecrase tout sur une droite.
    pub fn inverted(self) -> Option<Self> {
        let determinant = self.m11 * self.m22 - self.m12 * self.m21;
        if determinant == 0.0 {
            return None;
        }
        Some(Self {
            m11: self.m22 / determinant,
            m12: -self.m12 / determinant,
            m21: -self.m21 / determinant,
            m22: self.m11 / determinant,
            m31: (self.m21 * self.m32 - self.m22 * self.m31) / determinant,
            m32: (self.m12 * self.m31 - self.m11 * self.m32) / determinant,
        })
    }

    /// Rectangle droit qui contient l'image d'un rectangle.
    pub fn bounds(self, r: Rect) -> Rect {
        let corners = [
            self.apply(Point::new(r.x, r.y)),
            self.apply(Point::new(r.right(), r.y)),
            self.apply(Point::new(r.x, r.bottom())),
            self.apply(Point::new(r.right(), r.bottom())),
        ];
        let min = |f: fn(&Point) -> f64| corners.iter().map(f).fold(f64::INFINITY, f64::min);
        let max = |f: fn(&Point) -> f64| corners.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
        let (left, top) = (min(|p| p.x), min(|p| p.y));
        Rect::new(left, top, max(|p| p.x) - left, max(|p| p.y) - top)
    }

    /// Lit une suite d'operations : `rotate(-90deg) scale(0.9)`.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let error = || ParseError::new("transformation", text);
        let mut result = Self::IDENTITY;
        let mut rest = text.trim();
        if rest == "none" {
            return Ok(result);
        }
        while !rest.is_empty() {
            let (name, after) = rest.split_once('(').ok_or_else(error)?;
            let (arguments, after) = after.split_once(')').ok_or_else(error)?;
            rest = after.trim_start();
            let arguments: Vec<&str> = arguments.split(',').map(str::trim).collect();
            let length = |s: &str| s.strip_suffix("px").unwrap_or(s).trim().parse::<f64>().map_err(|_| error());
            let angle = |s: &str| -> Result<f64, ParseError> {
                let units = [
                    ("deg", std::f64::consts::PI / 180.0),
                    ("grad", std::f64::consts::PI / 200.0),
                    ("rad", 1.0),
                    ("turn", std::f64::consts::TAU),
                ];
                let (number, factor) = units
                    .iter()
                    .find_map(|(unit, factor)| s.strip_suffix(unit).map(|n| (n, *factor)))
                    .unwrap_or((s, 1.0));
                number.trim().parse::<f64>().map(|v| v * factor).map_err(|_| error())
            };
            let operation = match (name.trim().to_ascii_lowercase().as_str(), &arguments[..]) {
                ("translate", [x]) => Self::translation(length(x)?, 0.0),
                ("translate", [x, y]) => Self::translation(length(x)?, length(y)?),
                ("translatex", [x]) => Self::translation(length(x)?, 0.0),
                ("translatey", [y]) => Self::translation(0.0, length(y)?),
                ("scale", [all]) => Self::scale(length(all)?, length(all)?),
                ("scale", [x, y]) => Self::scale(length(x)?, length(y)?),
                ("scalex", [x]) => Self::scale(length(x)?, 1.0),
                ("scaley", [y]) => Self::scale(1.0, length(y)?),
                ("rotate", [a]) => Self::rotation(angle(a)?),
                _ => return Err(error()),
            };
            // Avalonia applique les operations de gauche a droite, contrairement a CSS.
            result = result.then(operation);
        }
        Ok(result)
    }
}
