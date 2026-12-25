//! Couleurs et pinceaux unis.

use std::{cell::Cell, rc::Rc};

use super::{ParseError, color_names};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Color {
    pub a: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Color {
    pub const TRANSPARENT: Self = Self::from_argb(0x00ff_ffff);

    pub const fn from_argb(argb: u32) -> Self {
        let [a, r, g, b] = argb.to_be_bytes();
        Self { a, r, g, b }
    }

    /// Lit `#rgb`, `#argb`, `#rrggbb`, `#aarrggbb`, `rgb(...)`, `rgba(...)` ou un nom.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        let text = text.trim();
        let error = || ParseError::new("couleur", text);
        if let Some(digits) = text.strip_prefix('#') {
            let value = u32::from_str_radix(digits, 16).map_err(|_| error())?;
            let double = |shift: u32| ((value >> shift) & 0xf) * 0x11;
            return match digits.len() {
                3 => Ok(Self::from_argb(0xff00_0000 | double(8) << 16 | double(4) << 8 | double(0))),
                4 => Ok(Self::from_argb(double(12) << 24 | double(8) << 16 | double(4) << 8 | double(0))),
                6 => Ok(Self::from_argb(0xff00_0000 | value)),
                8 => Ok(Self::from_argb(value)),
                _ => Err(error()),
            };
        }
        if let Some((name, arguments)) = text.split_once('(') {
            if !name.trim().eq_ignore_ascii_case("rgb") && !name.trim().eq_ignore_ascii_case("rgba") {
                return Err(error());
            }
            let arguments: Vec<&str> = arguments.trim_end_matches(')').split(',').map(str::trim).collect();
            let channel = |s: &str| s.parse::<u8>().map_err(|_| error());
            return match arguments[..] {
                [r, g, b] => Ok(Self {
                    a: 255,
                    r: channel(r)?,
                    g: channel(g)?,
                    b: channel(b)?,
                }),
                [r, g, b, a] => Ok(Self {
                    a: (a.parse::<f64>().map_err(|_| error())?.clamp(0.0, 1.0) * 255.0).round() as u8,
                    r: channel(r)?,
                    g: channel(g)?,
                    b: channel(b)?,
                }),
                _ => Err(error()),
            };
        }
        color_names::find(text).map(Self::from_argb).ok_or_else(error)
    }
}

/// Pinceau uni, partage par tous les elements qui l'utilisent : changer sa couleur (theme clair ou sombre, accent) les repeint tous.
#[derive(Debug, Clone)]
pub struct Brush(Rc<BrushData>);

#[derive(Debug)]
struct BrushData {
    color: Cell<Color>,
    opacity: Cell<f64>,
}

impl Brush {
    pub fn new(color: Color) -> Self {
        Self::with_opacity(color, 1.0)
    }

    pub fn with_opacity(color: Color, opacity: f64) -> Self {
        Self(Rc::new(BrushData {
            color: Cell::new(color),
            opacity: Cell::new(opacity),
        }))
    }

    pub fn color(&self) -> Color {
        self.0.color.get()
    }

    pub fn set_color(&self, color: Color) {
        self.0.color.set(color);
    }

    pub fn opacity(&self) -> f64 {
        self.0.opacity.get()
    }

    /// Meme pinceau, et non meme couleur.
    pub fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl PartialEq for Brush {
    fn eq(&self, other: &Self) -> bool {
        self.is_same(other) || self.color() == other.color() && self.opacity() == other.opacity()
    }
}

/// Ombre portee ou interieure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxShadow {
    pub inset: bool,
    pub offset_x: f64,
    pub offset_y: f64,
    pub blur: f64,
    pub spread: f64,
    pub color: Color,
}

impl BoxShadow {
    /// Lit une liste d'ombres separees par des virgules : `0 2 6 0 #59000000`.
    pub fn parse_list(text: &str) -> Result<Vec<Self>, ParseError> {
        let mut shadows = Vec::new();
        let mut depth = 0;
        for part in text.split(|c: char| {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            c == ',' && depth == 0
        }) {
            if part.trim() != "none" {
                shadows.push(Self::parse(part)?);
            }
        }
        Ok(shadows)
    }

    fn parse(text: &str) -> Result<Self, ParseError> {
        let error = || ParseError::new("ombre", text);
        let mut parts: Vec<&str> = text.split_whitespace().collect();
        let inset = parts.first() == Some(&"inset");
        if inset {
            parts.remove(0);
        }
        let color = Color::parse(parts.pop().ok_or_else(error)?)?;
        let numbers: Vec<f64> = parts.iter().map(|p| p.parse()).collect::<Result<_, _>>().map_err(|_| error())?;
        let (offset_x, offset_y, blur, spread) = match numbers[..] {
            [x, y] => (x, y, 0.0, 0.0),
            [x, y, blur] => (x, y, blur, 0.0),
            [x, y, blur, spread] => (x, y, blur, spread),
            _ => return Err(error()),
        };
        Ok(Self {
            inset,
            offset_x,
            offset_y,
            blur,
            spread,
            color,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_read_in_every_form() {
        assert_eq!(Color::parse("#8C000000").unwrap(), Color::from_argb(0x8c00_0000));
        assert_eq!(Color::parse("#fff").unwrap(), Color::from_argb(0xffff_ffff));
        assert_eq!(Color::parse("transparent").unwrap(), Color::TRANSPARENT);
        assert_eq!(Color::parse("rgba(1, 2, 3, 0.5)").unwrap(), Color { a: 128, r: 1, g: 2, b: 3 });
        assert!(Color::parse("#12345").is_err());
        assert!(Color::parse("#été").is_err());
        assert!(Color::parse("mauve foncé").is_err());
    }

    #[test]
    fn shadows_accept_two_to_four_lengths() {
        let shadows = BoxShadow::parse_list("0 2 6 0 #59000000, inset 1 1 rgba(0,0,0,1)").unwrap();
        assert_eq!(shadows.len(), 2);
        assert_eq!((shadows[0].offset_y, shadows[0].blur), (2.0, 6.0));
        assert!(shadows[1].inset);
        assert!(BoxShadow::parse_list("").is_err());
        assert!(BoxShadow::parse_list("none").unwrap().is_empty());
    }
}
