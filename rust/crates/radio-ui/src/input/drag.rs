//! Le glisser-deposer : portage de `DragDropDevice` et de `InProcessDragSource`.
//!
//! Un glisser commence dans l'application par `Tree::start_drag`, et vient alors de la souris de l'arbre ; ou il arrive d'un autre programme, et la fenetre
//! en donne les etapes par `drag_entered`, `drag_over`, `drag_left` et `dropped`. Les cibles recoivent les memes evenements dans les deux cas.

use std::{path::PathBuf, rc::Rc};

use super::{Buttons, Event, EventKind, Key, Modifiers, PointerButton};
use crate::{
    registry::properties as p,
    tree::{ElementId, Tree},
    value::{Point, Value},
};

/// Ce qu'un depot peut faire, ou fera (`DragDropEffects`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DragEffects(u8);

impl DragEffects {
    pub const NONE: Self = Self(0);
    pub const COPY: Self = Self(1);
    pub const MOVE: Self = Self(2);
    pub const LINK: Self = Self(4);

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    fn and(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// L'effet qu'on garde quand la cible en accepte plusieurs.
    fn preferred(self, modifiers: Modifiers) -> Self {
        if self.0.count_ones() <= 1 {
            self
        } else if self.contains(Self::LINK) && modifiers.contains(Modifiers::ALT) {
            Self::LINK
        } else if self.contains(Self::COPY) && modifiers.contains(Modifiers::CONTROL) {
            Self::COPY
        } else {
            Self::MOVE
        }
    }
}

impl std::ops::BitOr for DragEffects {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Ce qui est glisse (`DataObject`) : une donnee par format, que l'application nomme, ou des fichiers venus du systeme.
#[derive(Debug, Clone, Default)]
pub struct DragData {
    formats: Vec<(Rc<str>, Value)>,
    files: Vec<PathBuf>,
}

impl DragData {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fichiers glisses depuis le systeme.
    pub fn of_files(files: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            formats: Vec::new(),
            files: files.into_iter().collect(),
        }
    }

    /// Ajoute une donnee sous un format, ou la remplace.
    #[must_use]
    pub fn with(mut self, format: &str, value: Value) -> Self {
        self.formats.retain(|(known, _)| **known != *format);
        self.formats.push((format.into(), value));
        self
    }

    pub fn contains(&self, format: &str) -> bool {
        self.get(format).is_some()
    }

    pub fn get(&self, format: &str) -> Option<&Value> {
        self.formats.iter().find(|(known, _)| **known == *format).map(|(_, value)| value)
    }

    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }
}

type Finished = Box<dyn FnOnce(&mut Tree, DragEffects)>;

/// Un glisser commence dans l'application.
struct Dragging {
    allowed: DragEffects,
    /// Boutons tenus au premier mouvement : en changer abandonne.
    buttons: Option<Buttons>,
    /// Fenetre survolee, et la souris dedans.
    place: Option<(ElementId, Point)>,
    /// Ce que ferait un depot ici : la fenetre en tire son curseur.
    effect: DragEffects,
    finished: Finished,
}

#[derive(Default)]
pub(crate) struct Drag {
    data: Option<Rc<DragData>>,
    own: Option<Dragging>,
    target: Option<ElementId>,
}

impl Tree {
    /// Commence a glisser quelque chose, depuis un evenement de la souris (`DragDrop.DoDragDrop`). `finished` recoit l'effet du depot, `NONE` s'il est abandonne.
    /// Un glisser deja en cours continue, et celui-ci est abandonne aussitot.
    pub fn start_drag(&mut self, data: DragData, allowed: DragEffects, finished: impl FnOnce(&mut Self, DragEffects) + 'static) {
        self.capture(None);
        if self.is_dragging() {
            finished(self, DragEffects::NONE);
            return;
        }
        self.input.drag = Drag {
            data: Some(Rc::new(data)),
            own: Some(Dragging {
                allowed,
                buttons: None,
                place: None,
                effect: DragEffects::NONE,
                finished: Box::new(finished),
            }),
            target: None,
        };
    }

    /// Vrai pendant un glisser commence dans l'application.
    pub fn is_dragging(&self) -> bool {
        self.input.drag.own.is_some()
    }

    /// Ce que ferait un depot la ou est la souris, pendant un glisser commence dans l'application : le curseur le montre.
    pub fn drag_effect(&self) -> Option<DragEffects> {
        let own = self.input.drag.own.as_ref()?;
        own.place.map(|_| own.effect)
    }

    /// Un glisser venu d'un autre programme entre dans une fenetre. Rend ce que ferait un depot.
    pub fn drag_entered(
        &mut self,
        window: ElementId,
        position: Point,
        data: DragData,
        allowed: DragEffects,
        modifiers: Modifiers,
    ) -> DragEffects {
        self.settle();
        self.input.drag.data = Some(Rc::new(data));
        self.enter(window, position, allowed, modifiers)
    }

    /// Il y bouge.
    pub fn drag_over(&mut self, window: ElementId, position: Point, allowed: DragEffects, modifiers: Modifiers) -> DragEffects {
        self.settle();
        self.over(window, position, allowed, modifiers)
    }

    /// Il en sort, ou est abandonne.
    pub fn drag_left(&mut self, window: ElementId) {
        self.settle();
        self.leave(window, Point::default(), DragEffects::NONE, Modifiers::NONE);
        self.input.drag.data = None;
    }

    /// Il est depose. Rend ce que la cible en a fait.
    pub fn dropped(&mut self, window: ElementId, position: Point, allowed: DragEffects, modifiers: Modifiers) -> DragEffects {
        self.settle();
        let effect = self.drop_on_target(window, position, allowed, modifiers);
        self.input.drag.data = None;
        effect
    }

    /// Element qui recevrait un depot : celui sous la souris, s'il en accepte.
    fn drop_target(&self, window: ElementId, position: Point) -> Option<ElementId> {
        self.hit_test(window, position).filter(|id| self.bool(*id, p::ALLOW_DROP))
    }

    fn raise_drag(
        &mut self,
        kind: EventKind,
        target: Option<ElementId>,
        at: (ElementId, Point),
        effects: DragEffects,
        modifiers: Modifiers,
    ) -> DragEffects {
        let (Some(target), Some(data)) = (target.filter(|id| self.get(*id).is_some()), self.input.drag.data.clone()) else {
            return DragEffects::NONE;
        };
        let mut event = Event {
            window: Some(at.0),
            position: at.1,
            modifiers,
            drag: Some(data),
            effects,
            ..Event::new(kind, target)
        };
        self.raise(&mut event);
        self.settle();
        event.effects
    }

    fn enter(&mut self, window: ElementId, position: Point, effects: DragEffects, modifiers: Modifiers) -> DragEffects {
        let target = self.drop_target(window, position);
        self.input.drag.target = target;
        self.raise_drag(EventKind::DragEnter, target, (window, position), effects, modifiers)
    }

    fn over(&mut self, window: ElementId, position: Point, effects: DragEffects, modifiers: Modifiers) -> DragEffects {
        let target = self.drop_target(window, position);
        let old = self.input.drag.target;
        let at = (window, position);
        if target == old {
            return self.raise_drag(EventKind::DragOver, target, at, effects, modifiers);
        }
        self.raise_drag(EventKind::DragLeave, old, at, effects, modifiers);
        self.input.drag.target = target;
        self.raise_drag(EventKind::DragEnter, target, at, effects, modifiers)
    }

    fn leave(&mut self, window: ElementId, position: Point, effects: DragEffects, modifiers: Modifiers) {
        let old = self.input.drag.target.take();
        self.raise_drag(EventKind::DragLeave, old, (window, position), effects, modifiers);
    }

    fn drop_on_target(&mut self, window: ElementId, position: Point, effects: DragEffects, modifiers: Modifiers) -> DragEffects {
        let target = self.input.drag.target.take();
        self.raise_drag(EventKind::Drop, target, (window, position), effects, modifiers)
    }

    /// Une etape d'un glisser commence ici : l'effet accepte parmi ceux que la source permet.
    fn drag_step(&mut self, step: EventKind, window: ElementId, position: Point, modifiers: Modifiers) -> DragEffects {
        let Some(own) = &mut self.input.drag.own else {
            return DragEffects::NONE;
        };
        own.place = Some((window, position));
        let allowed = own.allowed;
        let effects = match step {
            EventKind::DragEnter => self.enter(window, position, allowed, modifiers),
            EventKind::DragOver => self.over(window, position, allowed, modifiers),
            EventKind::Drop => self.drop_on_target(window, position, allowed, modifiers),
            _ => {
                self.leave(window, position, allowed, modifiers);
                allowed
            }
        };
        let effect = effects.and(allowed).preferred(modifiers);
        if let Some(own) = &mut self.input.drag.own {
            own.effect = effect;
        }
        effect
    }

    fn end_drag(&mut self, effect: DragEffects) {
        let drag = std::mem::take(&mut self.input.drag);
        if let Some(own) = drag.own {
            (own.finished)(self, effect);
        }
        self.settle();
    }

    fn cancel_drag(&mut self, modifiers: Modifiers) {
        if let Some((window, position)) = self.input.drag.own.as_ref().and_then(|own| own.place) {
            self.drag_step(EventKind::DragLeave, window, position, modifiers);
        }
        self.end_drag(DragEffects::NONE);
    }

    /// La souris bouge pendant un glisser commence ici.
    pub(super) fn drag_moved(&mut self, window: ElementId, position: Point, modifiers: Modifiers) {
        let held = self.input.pointer.buttons;
        let Some(own) = &mut self.input.drag.own else { return };
        if *own.buttons.get_or_insert(held) != held {
            return self.cancel_drag(Modifiers::NONE);
        }
        match own.place {
            Some((old, _)) if old == window => {
                self.drag_step(EventKind::DragOver, window, position, modifiers);
            }
            place => {
                if let Some((old, _)) = place.filter(|(old, _)| self.get(*old).is_some()) {
                    // La souris, vue de la fenetre qu'elle quitte.
                    let (from, to) = (self.window_origin(window), self.window_origin(old));
                    let position = Point::new(position.x + from.x - to.x, position.y + from.y - to.y);
                    self.drag_step(EventKind::DragLeave, old, position, modifiers);
                }
                self.drag_step(EventKind::DragEnter, window, position, modifiers);
            }
        }
    }

    /// Un bouton de plus : le glisser est abandonne.
    pub(super) fn drag_pressed(&mut self) {
        self.cancel_drag(Modifiers::NONE);
    }

    /// Le bouton lache est celui qui tenait : c'est un depot. `held` compte encore ce bouton.
    pub(super) fn drag_released(&mut self, window: ElementId, position: Point, button: PointerButton, held: Buttons, modifiers: Modifiers) {
        let Some(own) = &mut self.input.drag.own else { return };
        // Lache sans avoir bouge : Avalonia voit les boutons apres coup, et rien n'a ete survole.
        let initial = *own.buttons.get_or_insert(held.with(button, false));
        if initial.contains(button) {
            let effect = self.drag_step(EventKind::Drop, window, position, modifiers);
            self.end_drag(effect);
        } else {
            self.cancel_drag(Modifiers::NONE);
        }
    }

    /// La souris quitte la fenetre pendant un glisser commence ici.
    pub(super) fn drag_left_window(&mut self, window: ElementId) {
        let Some(own) = &self.input.drag.own else { return };
        let (position, modifiers) = (
            own.place.map_or_else(Point::default, |(_, position)| position),
            self.input.pointer.modifiers,
        );
        self.drag_step(EventKind::DragLeave, window, position, modifiers);
    }

    /// Une touche pendant un glisser : Echap l'abandonne, Ctrl et Alt changent ce que ferait le depot. Rend vrai si personne d'autre ne doit la voir.
    pub(super) fn drag_key(&mut self, key: Key, modifiers: Modifiers, is_down: bool) -> bool {
        let Some(own) = &self.input.drag.own else { return false };
        let place = own.place;
        if is_down && key == Key::Escape {
            self.cancel_drag(modifiers);
            return true;
        }
        if matches!(key, Key::LeftCtrl | Key::RightCtrl | Key::LeftAlt | Key::RightAlt)
            && let Some((window, position)) = place
        {
            self.drag_step(EventKind::DragOver, window, position, modifiers);
        }
        false
    }
}
