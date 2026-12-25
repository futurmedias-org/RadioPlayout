//! Fenetres surgies : portage de `Popup`, `PopupRoot` et `ManagedPopupPositioner`. Chacune est une racine de plus dans le meme arbre, que la fenetre
//! du systeme montre a part.

use crate::{
    input::{Event, EventKind},
    registry::{PropertyId, TypeId, properties as p, types as t},
    render::Damage,
    tree::{Binding, BindingSource, ElementId, Source, Tree},
    value::{Point, Rect, Size, Value},
};

/// Bords d'une ancre ou d'une direction (`PopupAnchor`, `PopupGravity`).
const TOP: i32 = 1;
const BOTTOM: i32 = 2;
const LEFT: i32 = 4;
const RIGHT: i32 = 8;

/// Ce qu'une fenetre surgie accepte pour tenir a l'ecran (`PopupPositionerConstraintAdjustment`).
const SLIDE_X: i32 = 1;
const SLIDE_Y: i32 = 2;
const FLIP_X: i32 = 4;
const FLIP_Y: i32 = 8;
const RESIZE_X: i32 = 16;
const RESIZE_Y: i32 = 32;

/// Une fenetre surgie ouverte.
#[derive(Debug)]
pub(crate) struct OpenPopup {
    pub popup: ElementId,
    pub root: ElementId,
    /// Element pres duquel elle s'ouvre.
    pub target: ElementId,
    /// Coin sur l'ecran, et taille, en unites de mise en page.
    pub position: Point,
    pub size: Size,
    /// Ce qui l'a placee la : elle n'en bouge que si l'une de ces donnees change, et non pendant que son bouton glisse a l'ecran.
    placed: Option<Asked>,
    /// Souris au moment de l'ouverture, sur l'ecran.
    pointer: Point,
    /// Couche de la fenetre du dessous dont un clic ferme celle-ci.
    dismiss_layer: Option<ElementId>,
    /// Partie a redessiner de cette fenetre.
    pub damage: Damage,
}

/// Donnees d'un placement.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Asked {
    desired: Size,
    target: Rect,
    origin: Point,
    /// Placement, ancre, direction, ajustement.
    modes: [i32; 4],
    offset: Point,
    rect: Option<Rect>,
    screen: Rect,
}

/// Fenetres surgies d'un arbre : celles qui peuvent s'ouvrir, et celles qui le sont, de la plus ancienne a la plus recente.
#[derive(Debug, Default)]
pub(crate) struct Popups {
    known: Vec<ElementId>,
    pub open: Vec<OpenPopup>,
}

impl Popups {
    /// Un `Popup` vient d'etre cree : son `IsOpen` est suivi.
    pub fn add(&mut self, popup: ElementId) {
        self.known.push(popup);
    }
}

impl Tree {
    /// Fenetre principale, puis fenetres surgies ouvertes, de la plus ancienne a la plus recente.
    pub fn windows(&self) -> Vec<ElementId> {
        self.root()
            .into_iter()
            .chain(self.behaviours.popups.open.iter().map(|open| open.root))
            .collect()
    }

    /// Place d'une fenetre surgie sur l'ecran, en unites de mise en page.
    pub fn popup_bounds(&self, window: ElementId) -> Option<Rect> {
        let open = self.behaviours.popups.open.iter().find(|open| open.root == window)?;
        Some(Rect::new(open.position.x, open.position.y, open.size.width, open.size.height))
    }

    /// Fenetres surgies ouvertes.
    pub(crate) fn popup_windows(&self) -> Vec<ElementId> {
        self.behaviours.popups.open.iter().map(|open| open.root).collect()
    }

    /// Vrai pour la fenetre principale et les fenetres surgies.
    pub(crate) fn is_window(&self, id: ElementId) -> bool {
        self.root() == Some(id) || self.is_popup_root(id)
    }

    pub(crate) fn is_popup_root(&self, id: ElementId) -> bool {
        self.behaviours.popups.open.iter().any(|open| open.root == id)
    }

    /// Element pres duquel une fenetre surgie s'est ouverte.
    pub(crate) fn popup_target(&self, window: ElementId) -> Option<ElementId> {
        let open = self.behaviours.popups.open.iter().find(|open| open.root == window)?;
        self.get(open.target).map(|_| open.target)
    }

    /// Fenetre d'un `Popup` ouvert.
    pub(crate) fn popup_root(&self, popup: ElementId) -> Option<ElementId> {
        self.behaviours
            .popups
            .open
            .iter()
            .find(|open| open.popup == popup)
            .map(|open| open.root)
    }

    /// Ouvre et ferme les fenetres surgies d'apres leur `IsOpen`. Rend vrai si l'une d'elles l'a fait.
    pub(crate) fn follow_popups(&mut self) -> bool {
        let mut known = std::mem::take(&mut self.behaviours.popups.known);
        known.retain(|popup| self.get(*popup).is_some());
        self.behaviours.popups.known.splice(0..0, known.iter().copied());
        let mut changed = false;
        for popup in known {
            if self.get(popup).is_none() {
                continue;
            }
            let is_open = self.popup_root(popup).is_some();
            let is_asked = self.bool(popup, p::IS_OPEN);
            if is_asked && !is_open {
                changed |= self.open_popup(popup);
            } else if !is_asked && is_open {
                self.close_popup(popup);
                changed = true;
            }
        }
        // Une fenetre surgie disparait avec ce qui l'a ouverte.
        let lost: Vec<ElementId> = (self.behaviours.popups.open.iter())
            .filter(|open| self.get(open.popup).is_none() || self.get(open.target).is_none() || !self.is_attached(open.target))
            .map(|open| open.popup)
            .collect();
        for popup in lost {
            self.close_popup(popup);
            changed = true;
        }
        changed
    }

    /// Vrai si l'element est dans une fenetre ouverte.
    pub(crate) fn is_attached(&self, id: ElementId) -> bool {
        self.is_window(self.window_of(id))
    }

    /// Ouvre un `Popup`. Rend faux s'il n'est pres d'aucun element d'une fenetre.
    pub(crate) fn open_popup(&mut self, popup: ElementId) -> bool {
        if self.popup_root(popup).is_some() {
            return false;
        }
        let target = self
            .value(popup, p::POPUP_PLACEMENT_TARGET)
            .as_element()
            .or(self.element(popup).logical_parent);
        let Some(target) = target.filter(|target| self.get(*target).is_some() && self.is_attached(*target)) else {
            return false;
        };
        let child = self.value(popup, p::POPUP_CHILD);
        let root = self.create(t::POPUP_ROOT);
        self.set_logical_parent(root, popup);
        // La fenetre prend les bornes du `Popup` qui l'ouvre.
        let bounds: [(PropertyId, &str); 6] = [
            (p::WIDTH, "Width"),
            (p::MIN_WIDTH, "MinWidth"),
            (p::MAX_WIDTH, "MaxWidth"),
            (p::HEIGHT, "Height"),
            (p::MIN_HEIGHT, "MinHeight"),
            (p::MAX_HEIGHT, "MaxHeight"),
        ];
        for (property, name) in bounds {
            let binding = Binding {
                source: BindingSource::Ancestor {
                    kind: Some(t::POPUP),
                    level: 0,
                },
                path: vec![name.into()],
                ..Binding::default()
            };
            self.set_value(root, property, Source::Binding(binding.into()));
        }
        self.set_value(root, p::CONTENT, Source::Value(child));
        // `WindowBase` est cachee tant que `Show` ne l'a pas montree.
        self.set_value(root, p::IS_VISIBLE, Source::Value(Value::Bool(true)));
        let dismiss_layer = self
            .bool(popup, p::POPUP_LIGHT_DISMISS)
            .then(|| self.layer(target, t::LIGHT_DISMISS_OVERLAY_LAYER))
            .flatten();
        if let Some(layer) = dismiss_layer {
            self.set_value(layer, p::IS_VISIBLE, Source::Value(Value::Bool(true)));
        }
        let pointer = self.pointer_on_screen();
        self.behaviours.popups.open.push(OpenPopup {
            popup,
            root,
            target,
            position: Point::default(),
            size: Size::default(),
            placed: None,
            pointer,
            dismiss_layer,
            damage: Damage::default(),
        });
        self.set_current(popup, p::IS_OPEN, Value::Bool(true));
        self.raise(&mut Event::new(EventKind::Opened, popup));
        true
    }

    /// Ferme un `Popup`, et ceux qui s'etaient ouverts depuis lui.
    pub(crate) fn close_popup(&mut self, popup: ElementId) {
        let Some(index) = self.behaviours.popups.open.iter().position(|open| open.popup == popup) else {
            return;
        };
        let nested: Vec<ElementId> = (self.behaviours.popups.open.iter())
            .filter(|open| {
                open.popup != popup
                    && self
                        .get(open.target)
                        .is_some_and(|_| self.window_of(open.target) == self.behaviours.popups.open[index].root)
            })
            .map(|open| open.popup)
            .collect();
        for nested in nested {
            self.close_popup(nested);
        }
        let Some(index) = self.behaviours.popups.open.iter().position(|open| open.popup == popup) else {
            return;
        };
        let open = self.behaviours.popups.open.remove(index);
        if let Some(layer) = open.dismiss_layer.filter(|layer| self.get(*layer).is_some())
            && !self.behaviours.popups.open.iter().any(|other| other.dismiss_layer == Some(layer))
        {
            self.set_value(layer, p::IS_VISIBLE, Source::Value(Value::Bool(false)));
        }
        self.clear_hover(open.root);
        let had_focus = self.is_focus_within(open.root);
        self.remove(open.root);
        // Son contenu existe encore, mais n'est plus a l'ecran : il ne retient plus la souris.
        if self
            .captured()
            .is_some_and(|captured| self.get(captured).is_none() || !self.is_attached(captured))
        {
            self.capture(None);
        }
        if had_focus {
            self.drop_lost_focus();
        }
        if self.get(popup).is_some() {
            self.set_current(popup, p::IS_OPEN, Value::Bool(false));
            self.flyout_closed(popup);
        }
        if self.get(popup).is_some() {
            self.raise(&mut Event::new(EventKind::Closed, popup));
        }
    }

    /// Un clic hors d'une fenetre surgie la ferme. Le clic passe ensuite a ce qui se trouve dessous si elle le demande.
    pub(super) fn dismiss(&mut self, layer: ElementId, event: &mut Event) {
        let popups: Vec<ElementId> = (self.behaviours.popups.open.iter().rev())
            .filter(|open| open.dismiss_layer == Some(layer))
            .map(|open| open.popup)
            .collect();
        for popup in popups {
            if self.get(popup).is_none() || self.popup_root(popup).is_none() {
                continue;
            }
            if self.bool(popup, p::POPUP_PASS_THROUGH)
                && !event.handled
                && let Some(window) = event.window
                && let Some(hit) = self.hit_test_below(window, event.position, layer)
            {
                self.capture(Some(hit));
                let mut passed = Event {
                    source: hit,
                    ..event.clone()
                };
                self.raise(&mut passed);
                event.handled = true;
            }
            self.close_popup(popup);
        }
    }

    /// Ferme tout ce qu'un clic ailleurs fermerait : la fenetre a perdu la main (`Window.Deactivated`).
    pub fn window_deactivated(&mut self) {
        let popups: Vec<ElementId> = (self.behaviours.popups.open.iter().rev())
            .filter(|open| open.dismiss_layer.is_some())
            .map(|open| open.popup)
            .collect();
        for popup in popups {
            self.close_popup(popup);
        }
        self.capture(None);
    }

    /// Couche d'une fenetre (`VisualLayerManager`), creee a la premiere demande.
    pub(crate) fn layer(&mut self, from: ElementId, kind: TypeId) -> Option<ElementId> {
        let manager = self
            .visual_ancestors(from)
            .find(|id| self.is_a(*id, t::VISUAL_LAYER_MANAGER))
            .or_else(|| self.manager_below(from))?;
        let children = &self.element(manager).visual_children;
        if let Some(layer) = children.iter().find(|child| self.element(**child).type_id == kind) {
            return Some(*layer);
        }
        let layer = self.create(kind);
        let depth = if kind == t::ADORNER_LAYER { 100 } else { 98 };
        self.set_value(layer, p::Z_INDEX, Source::Value(Value::Int(i64::from(i32::MAX) - depth)));
        self.set_logical_parent(layer, manager);
        self.add_visual(manager, layer);
        Some(layer)
    }

    /// Pose un ornement sur un element, sans rien deplacer (`AdornerLayer.SetAdorner`). Il se retire par [`Tree::remove`].
    pub fn adorn(&mut self, target: ElementId, adorner: ElementId) -> bool {
        let Some(layer) = self.layer(target, t::ADORNER_LAYER) else {
            return false;
        };
        self.set_value(adorner, p::ADORNED_ELEMENT, Source::Value(Value::Element(target)));
        self.add_child(layer, adorner);
        true
    }

    /// Une fenetre a ses couches sous elle.
    fn manager_below(&self, id: ElementId) -> Option<ElementId> {
        if !self.is_a(id, t::TOP_LEVEL) {
            return None;
        }
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            if self.is_a(id, t::VISUAL_LAYER_MANAGER) {
                return Some(id);
            }
            pending.extend(self.element(id).visual_children.iter().rev());
        }
        None
    }

    /// Place une fenetre surgie mesuree. Rend la taille qu'elle garde a l'ecran.
    pub(crate) fn place_popup(&mut self, root: ElementId, desired: Size) -> Size {
        let Some(index) = self.behaviours.popups.open.iter().position(|open| open.root == root) else {
            return desired;
        };
        let open = &self.behaviours.popups.open[index];
        let popup = open.popup;
        if self.get(popup).is_none() || self.get(open.target).is_none() {
            return desired;
        }
        let window = self.window_of(open.target);
        let origin = self.window_origin(window);
        let asked = Asked {
            desired,
            target: self.bounds(open.target),
            origin,
            modes: [p::POPUP_PLACEMENT, p::POPUP_ANCHOR, p::POPUP_GRAVITY, p::POPUP_ADJUSTMENT].map(|mode| self.enumeration(popup, mode)),
            offset: Point::new(
                self.double(popup, p::POPUP_HORIZONTAL_OFFSET),
                self.double(popup, p::POPUP_VERTICAL_OFFSET),
            ),
            rect: match self.value(popup, p::POPUP_PLACEMENT_RECT) {
                Value::Rect(rect) => Some(rect),
                _ => None,
            },
            screen: self.screen().work_area,
        };
        if open.placed == Some(asked) {
            return open.size;
        }
        let [mode, anchor, gravity, adjustment] = asked.modes;
        let (anchor, gravity) = match mode {
            0 => (TOP | LEFT, BOTTOM | RIGHT),
            1 => (BOTTOM, BOTTOM),
            2 => (RIGHT, RIGHT),
            3 => (LEFT, LEFT),
            4 => (TOP, TOP),
            5 => (0, 0),
            7 => (TOP | LEFT, TOP | RIGHT),
            8 => (TOP | RIGHT, TOP | LEFT),
            9 => (BOTTOM | LEFT, BOTTOM | RIGHT),
            10 => (BOTTOM | RIGHT, BOTTOM | LEFT),
            11 => (TOP | LEFT, BOTTOM | LEFT),
            12 => (BOTTOM | LEFT, TOP | LEFT),
            13 => (TOP | RIGHT, BOTTOM | RIGHT),
            14 => (BOTTOM | RIGHT, TOP | RIGHT),
            _ => (anchor, gravity),
        };
        let around = if mode == 0 {
            Rect::new(open.pointer.x, open.pointer.y, 1.0, 1.0)
        } else {
            let own = Rect::from_size(asked.target.size());
            let part = asked.rect.map_or(own, |rect| rect.intersect(own));
            let place = self.to_window(open.target).bounds(part);
            Rect::new(place.x + origin.x, place.y + origin.y, place.width, place.height)
        };
        let placement = Placement {
            around,
            anchor,
            gravity,
            adjustment,
            offset: asked.offset,
            screen: asked.screen,
        };
        let place = placement.place(desired);
        // Une fenetre du systeme se place au pixel.
        let scale = self.scale();
        let whole = |length: f64| (length * scale).trunc() / scale;
        let position = Point::new(whole(place.x), whole(place.y));
        let open = &mut self.behaviours.popups.open[index];
        open.placed = Some(asked);
        open.position = position;
        open.size = place.size();
        place.size()
    }
}

/// Ou placer une fenetre surgie, en unites d'ecran.
struct Placement {
    around: Rect,
    anchor: i32,
    gravity: i32,
    adjustment: i32,
    offset: Point,
    screen: Rect,
}

impl Placement {
    fn unconstrained(&self, size: Size, anchor: i32, gravity: i32) -> Rect {
        let along = |start: f64, length: f64, before: i32, after: i32| {
            if anchor & before != 0 {
                start
            } else if anchor & after != 0 {
                start + length
            } else {
                start + length / 2.0
            }
        };
        let pull = |length: f64, before: i32, after: i32| {
            if gravity & before != 0 {
                -length
            } else if gravity & after != 0 {
                0.0
            } else {
                -length / 2.0
            }
        };
        let around = self.around;
        let x = along(around.x, around.width, LEFT, RIGHT) + pull(size.width, LEFT, RIGHT) + self.offset.x;
        let y = along(around.y, around.height, TOP, BOTTOM) + pull(size.height, TOP, BOTTOM) + self.offset.y;
        Rect::new(x, y, size.width, size.height)
    }

    /// `ManagedPopupPositioner.Calculate` : retourner, puis glisser, puis reduire.
    fn place(&self, size: Size) -> Rect {
        let flip = |edges: i32, a: i32, b: i32| if edges & (a | b) == 0 { edges } else { edges ^ (a | b) };
        let allows = |adjustment: i32| self.adjustment & adjustment != 0;
        let screen = self.screen;
        let mut place = self.unconstrained(size, self.anchor, self.gravity);
        let fits_x = |place: Rect| place.x >= screen.x && place.right() <= screen.right();
        let fits_y = |place: Rect| place.y >= screen.y && place.bottom() <= screen.bottom();
        if !fits_x(place) && allows(FLIP_X) {
            let flipped = self.unconstrained(size, flip(self.anchor, LEFT, RIGHT), flip(self.gravity, LEFT, RIGHT));
            if fits_x(flipped) {
                place.x = flipped.x;
            }
        }
        if allows(SLIDE_X) {
            place.x = place.x.max(screen.x);
            if place.right() > screen.right() {
                place.x = screen.right() - place.width;
            }
        }
        if allows(RESIZE_X) {
            let mut resized = place;
            resized.x = resized.x.max(screen.x);
            if resized.right() > screen.right() {
                resized.width = screen.width - resized.x;
            }
            if resized.width > 0.0 && resized.height > 0.0 {
                place = resized;
            }
        }
        if !fits_y(place) && allows(FLIP_Y) {
            let flipped = self.unconstrained(size, flip(self.anchor, TOP, BOTTOM), flip(self.gravity, TOP, BOTTOM));
            if fits_y(flipped) {
                place.y = flipped.y;
            }
        }
        if allows(SLIDE_Y) {
            place.y = place.y.max(screen.y);
            if place.bottom() > screen.bottom() {
                place.y = screen.bottom() - place.height;
            }
        }
        if allows(RESIZE_Y) {
            let mut resized = place;
            resized.y = resized.y.max(screen.y);
            if resized.bottom() > screen.bottom() {
                resized.height = screen.bottom() - resized.y;
            }
            if resized.width > 0.0 && resized.height > 0.0 {
                place = resized;
            }
        }
        place
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placement(around: Rect) -> Placement {
        Placement {
            around,
            anchor: BOTTOM,
            gravity: BOTTOM,
            adjustment: 63,
            offset: Point::default(),
            screen: Rect::new(0.0, 0.0, 800.0, 600.0),
        }
    }

    #[test]
    fn a_popup_flips_slides_then_shrinks_to_stay_on_screen() {
        let size = Size::new(200.0, 100.0);
        let below = placement(Rect::new(300.0, 100.0, 100.0, 30.0)).place(size);
        assert_eq!(below, Rect::new(250.0, 130.0, 200.0, 100.0));
        // Trop bas : elle s'ouvre au-dessus.
        let above = placement(Rect::new(300.0, 560.0, 100.0, 30.0)).place(size);
        assert_eq!(above, Rect::new(250.0, 460.0, 200.0, 100.0));
        // Trop a droite : elle glisse.
        let slid = placement(Rect::new(720.0, 100.0, 60.0, 30.0)).place(size);
        assert_eq!(slid, Rect::new(600.0, 130.0, 200.0, 100.0));
        // Plus haute que l'ecran : elle retrecit.
        let shrunk = placement(Rect::new(300.0, 100.0, 100.0, 30.0)).place(Size::new(200.0, 900.0));
        assert_eq!(shrunk, Rect::new(250.0, 0.0, 200.0, 600.0));
    }
}
