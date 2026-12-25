//! Partie de l'ecran a redessiner, en pixels entiers.

use skia_safe::IRect;

use crate::value::Rect;

/// Nombre de rectangles au-dela duquel on n'en garde qu'un seul, qui les contient tous.
const MAX_AREAS: usize = 24;

/// Rectangles disjoints : aucun pixel n'est redessine deux fois.
#[derive(Debug, Default)]
pub(crate) struct Damage(Vec<IRect>);

impl Damage {
    /// Ajoute un rectangle, en pixels de l'ecran. Une marge d'un pixel couvre le lissage des bords.
    pub fn add(&mut self, area: Rect) {
        if area.width <= 0.0 && area.height <= 0.0 {
            return;
        }
        self.add_pixels(IRect::new(
            (area.x.floor() - 1.0) as i32,
            (area.y.floor() - 1.0) as i32,
            (area.right().ceil() + 1.0) as i32,
            (area.bottom().ceil() + 1.0) as i32,
        ));
    }

    fn add_pixels(&mut self, mut area: IRect) {
        // Un rectangle agrandi peut en toucher d'autres a son tour.
        while let Some(index) = self.0.iter().position(|other| IRect::intersects(other, &area)) {
            area = union(area, self.0.swap_remove(index));
        }
        self.0.push(area);
        if self.0.len() > MAX_AREAS
            && let Some(all) = self.0.drain(..).reduce(union)
        {
            self.0.push(all);
        }
    }

    /// Prend les rectangles, limites a une image de cette taille.
    pub fn take(&mut self, width: i32, height: i32) -> Vec<IRect> {
        let screen = IRect::from_wh(width, height);
        self.0.drain(..).filter_map(|area| IRect::intersect(&area, &screen)).collect()
    }
}

fn union(a: IRect, b: IRect) -> IRect {
    IRect::new(a.left.min(b.left), a.top.min(b.top), a.right.max(b.right), a.bottom.max(b.bottom))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn areas_that_touch_become_one() {
        let mut damage = Damage::default();
        damage.add(Rect::new(10.0, 10.0, 10.0, 10.0));
        damage.add(Rect::new(100.0, 10.0, 10.0, 10.0));
        damage.add(Rect::new(15.5, 12.0, 10.0, 4.0));
        let areas = damage.take(105, 100);
        assert_eq!(areas, [IRect::new(99, 9, 105, 21), IRect::new(9, 9, 27, 21)]);
        assert!(damage.0.is_empty());
    }

    #[test]
    fn too_many_areas_become_one() {
        let mut damage = Damage::default();
        (0..30).for_each(|index| damage.add(Rect::new(f64::from(index) * 20.0, 0.0, 5.0, 5.0)));
        assert!(damage.0.len() <= MAX_AREAS);
    }
}
