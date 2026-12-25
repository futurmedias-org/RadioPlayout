//! Ce qu'un element dessine, trace par trace : une tete de lecture qui avance ne redessine qu'elle, et pas l'onde dessous.

use std::hash::{DefaultHasher, Hash, Hasher};

use super::damage::Damage;
use crate::value::{Brush, Matrix, Rect};

/// Un trace : ce qui le distingue des autres, et sa place a l'ecran.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Mark {
    key: u64,
    area: Rect,
    /// Decoupe en cours, en pixels de l'ecran.
    clip: Option<Rect>,
}

impl Mark {
    pub fn new(key: Key, area: Rect, clip: Option<Rect>) -> Self {
        Self {
            key: key.0.finish(),
            area,
            clip,
        }
    }

    fn seen(&self) -> Rect {
        self.clip.map_or(self.area, |clip| self.area.intersect(clip))
    }
}

/// Empreinte de tout ce qui change un trace.
#[derive(Default)]
pub(super) struct Key(DefaultHasher);

impl Key {
    pub fn with(mut self, value: impl Hash) -> Self {
        value.hash(&mut self.0);
        self
    }

    pub fn numbers<const COUNT: usize>(self, numbers: [f64; COUNT]) -> Self {
        self.with(numbers.map(f64::to_bits))
    }

    pub fn rect(self, rect: Rect) -> Self {
        self.numbers([rect.x, rect.y, rect.width, rect.height])
    }

    pub fn matrix(self, m: Matrix) -> Self {
        self.numbers([m.m11, m.m12, m.m21, m.m22, m.m31, m.m32])
    }

    pub fn brush(self, brush: &Brush) -> Self {
        let color = brush.color();
        self.with([color.a, color.r, color.g, color.b]).numbers([brush.opacity()])
    }
}

/// Note ce que `new` change par rapport a `old`, dans les limites de `clip`.
pub(super) fn compare(old: &[Mark], new: &[Mark], clip: Rect, damage: &mut Damage) {
    let is_same = |(a, b): &(&Mark, &Mark)| a == b;
    let start = old.iter().zip(new).take_while(is_same).count();
    let (old, new) = (&old[start..], &new[start..]);
    let end = old.iter().rev().zip(new.iter().rev()).take_while(is_same).count();
    let (old, new) = (&old[..old.len() - end], &new[..new.len() - end]);
    let mut add = |area: Rect| damage.add(area.intersect(clip));
    if old.len() != new.len() {
        old.iter().chain(new).for_each(|mark| add(mark.seen()));
        return;
    }
    for (old, new) in old.iter().zip(new).filter(|pair| !is_same(pair)) {
        match (old.clip, new.clip) {
            // Le meme trace derriere une decoupe dont un bord a glisse : seule la bande entre les deux bords change.
            (Some(a), Some(b)) if (old.key, old.area) == (new.key, new.area) && (a.y, a.height) == (b.y, b.height) => {
                let band = |x: f64, y: f64| Rect::new(x.min(y), a.y, (x - y).abs(), a.height).intersect(old.area);
                add(band(a.x, b.x));
                add(band(a.right(), b.right()));
            }
            _ => {
                add(old.seen());
                add(new.seen());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use skia_safe::IRect;

    use super::*;

    fn mark(name: &str, x: f64, clip: Option<Rect>) -> Mark {
        Mark::new(Key::default().with(name), Rect::new(x, 0.0, 100.0, 50.0), clip)
    }

    fn changed(old: &[Mark], new: &[Mark]) -> Vec<IRect> {
        let mut damage = Damage::default();
        compare(old, new, Rect::new(0.0, 0.0, 1000.0, 50.0), &mut damage);
        damage.take(1000, 50)
    }

    #[test]
    fn only_the_mark_that_moved_is_drawn_again() {
        let old = [mark("a", 0.0, None), mark("b", 200.0, None), mark("c", 600.0, None)];
        let mut new = old.clone();
        assert!(changed(&old, &new).is_empty());
        new[1] = mark("d", 210.0, None);
        assert_eq!(changed(&old, &new), [IRect::new(199, 0, 311, 50)]);
    }

    #[test]
    fn a_clip_that_slides_changes_only_the_band_it_crosses() {
        let clip = |right: f64| Some(Rect::new(0.0, 0.0, right, 50.0));
        let areas = changed(&[mark("a", 0.0, clip(40.0))], &[mark("a", 0.0, clip(44.0))]);
        assert_eq!(areas, [IRect::new(39, 0, 45, 50)]);
    }

    #[test]
    fn marks_added_or_removed_change_what_follows_them() {
        let old = [mark("a", 0.0, None), mark("b", 200.0, None)];
        assert_eq!(changed(&old, &old[..1]), [IRect::new(199, 0, 301, 50)]);
    }
}
