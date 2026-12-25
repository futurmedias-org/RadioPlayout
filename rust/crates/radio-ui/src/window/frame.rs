//! L'image d'une fenetre : son contenu, les fenetres surgies posees dessus, et ce qu'il faut en recopier a l'ecran.

use std::collections::VecDeque;

use skia_safe::{AlphaType, Color, ColorType, IPoint, IRect, ISize, ImageInfo, Surface};

use crate::{
    tree::{ElementId, Tree},
    value::Rect,
};

/// Octets d'un pixel.
const PIXEL: usize = 4;
/// Images dont on garde la trace : le systeme reprend une memoire d'ecran vieille de une a trois images.
const HISTORY: usize = 4;

/// Une fenetre surgie, dessinee a part : son fond peut etre transparent.
struct PopupImage {
    window: ElementId,
    /// Place dans la fenetre, en pixels.
    area: IRect,
    surface: Surface,
}

/// L'image a l'ecran, gardee d'une fois a l'autre : seul ce qui change est redessine.
#[derive(Default)]
pub struct Frame {
    main: Option<Surface>,
    popups: Vec<PopupImage>,
    /// Ce que chaque image a change, la derniere en tete.
    history: VecDeque<Vec<IRect>>,
}

/// Une image dont les pixels sont dans l'ordre de ceux de l'ecran.
fn surface(size: ISize) -> Option<Surface> {
    let info = ImageInfo::new(size, ColorType::BGRA8888, AlphaType::Premul, None);
    Surface::new_raster(&info, None, None)
}

fn pixels(bounds: Rect, scale: f64) -> IRect {
    let (x, y) = ((bounds.x * scale).round() as i32, (bounds.y * scale).round() as i32);
    let (width, height) = ((bounds.width * scale).ceil() as i32, (bounds.height * scale).ceil() as i32);
    IRect::from_xywh(x, y, width.max(1), height.max(1))
}

impl Frame {
    /// Redessine ce qui a change. Rend vrai si l'ecran est a refaire.
    pub fn draw(&mut self, tree: &mut Tree, size: ISize) -> bool {
        let screen = IRect::from_size(size);
        let mut changed = Vec::new();
        if self.main.as_mut().map(|main| main.image_info().dimensions()) != Some(size) {
            self.main = surface(size);
            self.history.clear();
            if let Some(main) = &mut self.main {
                tree.draw(main.canvas().clear(Color::BLACK));
            }
            changed.push(screen);
        } else if let Some(main) = &mut self.main {
            changed = tree.redraw(main.canvas(), Color::BLACK);
        }
        self.draw_popups(tree, &mut changed);
        let mut changed: Vec<IRect> = (changed.into_iter()).map(|area| intersection(area, screen)).collect();
        changed.retain(|area| !area.is_empty());
        if changed.is_empty() {
            return false;
        }
        self.history.push_front(changed);
        self.history.truncate(HISTORY);
        true
    }

    fn draw_popups(&mut self, tree: &mut Tree, changed: &mut Vec<IRect>) {
        let scale = tree.scale();
        let mut old = std::mem::take(&mut self.popups);
        for window in tree.windows().into_iter().skip(1) {
            let Some(bounds) = tree.popup_bounds(window) else { continue };
            let area = pixels(bounds, scale);
            let known = old.iter().position(|popup| popup.window == window).map(|index| old.remove(index));
            // Tout ce qui etait a l'ancienne place est a refaire, sauf si la fenetre n'a pas bouge.
            let before = known.as_ref().map(|popup| popup.area);
            if before != Some(area) {
                changed.extend(before.into_iter().chain([area]));
            }
            if let Some(mut popup) = known.filter(|popup| popup.area.size() == area.size()) {
                let damage = tree.redraw_window(window, popup.surface.canvas(), Color::TRANSPARENT);
                changed.extend(damage.iter().map(|part| part.with_offset(corner_of(area))));
                self.popups.push(PopupImage { area, ..popup });
            } else if let Some(mut surface) = surface(area.size()) {
                tree.draw_window(window, surface.canvas().clear(Color::TRANSPARENT));
                self.popups.push(PopupImage { window, area, surface });
            }
        }
        changed.extend(old.iter().map(|popup| popup.area));
    }

    /// Parties a recopier dans une memoire d'ecran qui montre l'image d'il y a `age` images. 0 : elle ne montre rien de connu.
    pub fn stale(&self, age: u8) -> Vec<IRect> {
        let age = usize::from(age);
        if age == 0 || age > self.history.len() {
            let size = self.main.as_ref().map(|main| IRect::from_wh(main.width(), main.height()));
            return size.into_iter().collect();
        }
        self.history.iter().take(age).flatten().copied().collect()
    }

    /// Recopie des parties de l'image dans la memoire de l'ecran, large de `width` pixels.
    pub fn copy(&mut self, areas: &[IRect], screen: &mut [u32], width: usize) {
        let Some(main) = &mut self.main else { return };
        let corner = IPoint::default();
        // Une partie apres l'autre : elles peuvent se recouvrir, et une fenetre surgie ne se pose qu'une fois sur ce qu'elle laisse voir.
        for area in areas {
            copy_area(main, *area, screen, width, corner, |to, from| *to = from);
            for popup in &mut self.popups {
                copy_area(&mut popup.surface, *area, screen, width, corner_of(popup.area), |to, from| {
                    *to = over(from, *to);
                });
            }
        }
    }
}

/// Pose la partie demandee d'une image dont le coin est a `corner`.
fn copy_area(surface: &mut Surface, area: IRect, screen: &mut [u32], width: usize, corner: IPoint, put: impl Fn(&mut u32, u32)) {
    let bounds = IRect::from_xywh(corner.x, corner.y, surface.width(), surface.height());
    let area = intersection(area, bounds);
    let source = surface.canvas().access_top_layer_pixels().filter(|_| !area.is_empty());
    let Some(source) = source else { return };
    let (left, right) = (area.left as usize, (area.right as usize).min(width));
    for y in area.top..area.bottom {
        let from = (y - bounds.top) as usize * source.row_bytes + (area.left - bounds.left) as usize * PIXEL;
        let row = y as usize * width;
        let Some(to) = screen.get_mut(row + left..row + right) else { break };
        for (to, from) in to.iter_mut().zip(source.pixels[from..].as_chunks::<PIXEL>().0) {
            put(to, u32::from_le_bytes(*from));
        }
    }
}

fn corner_of(area: IRect) -> IPoint {
    IPoint::new(area.left, area.top)
}

fn intersection(a: IRect, b: IRect) -> IRect {
    IRect::new(a.left.max(b.left), a.top.max(b.top), a.right.min(b.right), a.bottom.min(b.bottom))
}

/// Pose un pixel, deja multiplie par son opacite, sur un pixel opaque, avec l'arrondi de Skia.
fn over(top: u32, below: u32) -> u32 {
    match top >> 24 {
        0 => below,
        255 => top,
        alpha => (0..4).fold(0, |pixel, part| {
            let shift = part * 8;
            let below = (below >> shift & 255) * (256 - alpha);
            pixel | (((top >> shift & 255) + below / 256).min(255)) << shift
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_popup_shows_what_is_below_through_its_corners() {
        assert_eq!(over(0x0000_0000, 0xFF10_2030), 0xFF10_2030);
        assert_eq!(over(0xFF01_0203, 0xFF10_2030), 0xFF01_0203);
        // Noir a moitie transparent.
        assert_eq!(over(0x8000_0000, 0xFFFF_FFFF), 0xFF7F_7F7F);
    }

    #[test]
    fn an_old_screen_gets_everything_it_missed() {
        let (first, second) = (IRect::from_xywh(0, 0, 4, 4), IRect::from_xywh(10, 10, 2, 2));
        let frame = Frame {
            main: surface(ISize::new(20, 20)),
            history: VecDeque::from([vec![second], vec![first]]),
            ..Frame::default()
        };
        assert_eq!(frame.stale(1), [second]);
        assert_eq!(frame.stale(2), [second, first]);
        assert_eq!(frame.stale(0), [IRect::from_wh(20, 20)]);
        assert_eq!(frame.stale(3), [IRect::from_wh(20, 20)]);
    }

    #[test]
    fn only_the_asked_areas_are_copied() {
        let assets = std::rc::Rc::new(crate::assets::FolderAssets::new());
        let ui = crate::ui::Ui::new(assets, "Inter").unwrap_or_else(|error| panic!("{error}"));
        let window = Tree::new(ui.into()).create(crate::registry::types::POPUP_ROOT);
        let mut frame = Frame {
            main: surface(ISize::new(8, 8)),
            ..Frame::default()
        };
        if let Some(main) = &mut frame.main {
            main.canvas().clear(Color::from_rgb(100, 100, 100));
        }
        if let Some(mut popup) = surface(ISize::new(2, 2)) {
            popup.canvas().clear(Color::from_argb(128, 0, 0, 0));
            // A cheval sur le bord droit.
            frame.popups.push(PopupImage {
                window,
                area: IRect::from_xywh(7, 0, 2, 2),
                surface: popup,
            });
        }
        let mut screen = vec![0; 64];
        // Deux parties qui se recouvrent : la fenetre surgie n'y est posee qu'une fois.
        frame.copy(&[IRect::from_xywh(6, 0, 2, 1), IRect::from_xywh(7, 0, 1, 1)], &mut screen, 8);
        assert_eq!(screen[5..9], [0, 0xFF64_6464, 0xFF32_3232, 0]);
    }
}
