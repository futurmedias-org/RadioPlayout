//! Comparaisons et arrondis d'Avalonia (`MathUtilities`, `LayoutHelper`).

use std::cmp::Ordering;

use crate::value::{Point, Size, Thickness};

/// Tolerance de `double` d'Avalonia.
const EPSILON: f64 = 2.220_446_049_250_313e-16;

/// Egalite a l'erreur de calcul pres.
pub fn are_close(a: f64, b: f64) -> bool {
    if a == b {
        return true;
    }
    let tolerance = (a.abs() + b.abs() + 10.0) * EPSILON;
    let delta = a - b;
    -tolerance < delta && tolerance > delta
}

pub fn greater_than(a: f64, b: f64) -> bool {
    a > b && !are_close(a, b)
}

pub fn is_zero(value: f64) -> bool {
    value.abs() < 10.0 * EPSILON
}

pub fn less_than_or_close(a: f64, b: f64) -> bool {
    a < b || are_close(a, b)
}

/// Arrondi aux pixels de l'ecran, pour une echelle d'affichage donnee (1 : 96 points par pouce).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rounding(pub f64);

impl Rounding {
    /// Au pixel le plus proche, et au pair a mi-chemin, comme `Math.Round` de .NET.
    pub fn round(self, value: f64) -> f64 {
        if !value.is_finite() {
            value
        } else if self.0 == 1.0 {
            value.round_ties_even()
        } else {
            (value * self.0).round_ties_even() / self.0
        }
    }

    /// Au pixel superieur, pour une taille qui doit tout contenir. La coupe a huit decimales efface une erreur de calcul, qui couterait un pixel.
    pub fn up(self, value: f64) -> f64 {
        if !value.is_finite() {
            value
        } else if self.0 == 1.0 {
            value.ceil()
        } else {
            ((value * 1e8).trunc() / 1e8 * self.0).ceil() / self.0
        }
    }

    pub fn thickness(self, t: Thickness) -> Thickness {
        Thickness::new(self.round(t.left), self.round(t.top), self.round(t.right), self.round(t.bottom))
    }

    pub fn point(self, p: Point) -> Point {
        Point::new(self.round(p.x), self.round(p.y))
    }

    pub fn size_up(self, s: Size) -> Size {
        Size::new(self.up(s.width), self.up(s.height))
    }
}

/// Tri d'un petit tableau dans l'ordre exact de `Array.Sort` de .NET, qui n'est pas stable pour trois elements : l'ordre des ex aequo decide des
/// colonnes qui recoivent un pixel de plus.
pub fn sort_like_dotnet<T: Copy>(values: &mut [T], compare: impl Fn(T, T) -> Ordering) {
    if let [_, _, _] = values {
        for (a, b) in [(0, 1), (0, 2), (1, 2)] {
            if compare(values[a], values[b]) == Ordering::Greater {
                values.swap(a, b);
            }
        }
    } else {
        values.sort_by(|a, b| compare(*a, *b));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_follows_the_screen_scale() {
        assert_eq!(Rounding(1.0).round(2.5), 2.0);
        assert_eq!(Rounding(1.5).round(1.0), 4.0 / 3.0);
        assert_eq!(Rounding(1.0).up(3.01), 4.0);
        assert_eq!(Rounding(1.5).up(79.333_333_333_333_34), 119.0 / 1.5);
        assert!(Rounding(1.0).round(f64::INFINITY).is_infinite());
    }

    #[test]
    fn three_equal_values_are_reordered_like_dotnet() {
        let mut values = [(2, 'a'), (2, 'b'), (1, 'c')];
        sort_like_dotnet(&mut values, |a, b| a.0.cmp(&b.0));
        assert_eq!(values.map(|v| v.1), ['c', 'b', 'a']);
    }
}
