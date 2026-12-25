//! La souris : portage de `MouseDevice`, `Pointer` et `PointerOverPreProcessor`.

use std::{collections::HashMap, time::Duration};

use super::{Buttons, Event, EventKind, FocusMethod, Modifiers, PointerButton};
use crate::{
    model::Dispatcher,
    registry::properties as p,
    tree::{ElementId, Tree},
    value::{Point, Rect},
};

/// Temps et ecart entre deux clics qui comptent comme un double clic.
const DOUBLE_CLICK_TIME: Duration = Duration::from_millis(500);
const DOUBLE_CLICK_SIZE: f64 = 4.0;

#[derive(Default)]
pub(crate) struct Pointer {
    /// Fenetre ou se trouve la souris, et sa position dedans.
    pub window: Option<ElementId>,
    pub position: Point,
    pub buttons: Buttons,
    pub modifiers: Modifiers,
    /// Element qui recoit tout ce que fait la souris tant qu'un bouton est tenu.
    pub captured: Option<ElementId>,
    /// Element survole de chaque fenetre.
    over: HashMap<ElementId, ElementId>,
    /// Fenetre redessinee sous la souris depuis le dernier survol.
    drawn: Option<ElementId>,
    clicks: u32,
    last_click: Duration,
    click_area: Rect,
    pressed: Option<PointerButton>,
    pub gestures: super::gestures::Gestures,
}

impl Pointer {
    /// Un element disparait : son parent tient la souris a sa place.
    pub(super) fn forget(&mut self, id: ElementId, parent: Option<ElementId>) {
        if self.captured == Some(id) {
            self.captured = parent;
        }
        self.over.remove(&id);
        if self.window == Some(id) {
            self.window = None;
        }
    }
}

impl Tree {
    /// La souris bouge dans une fenetre : la racine de l'arbre, ou une fenetre surgie.
    pub fn pointer_moved(&mut self, window: ElementId, position: Point, modifiers: Modifiers) -> bool {
        self.hover_after_drawing();
        self.place_pointer(window, position, modifiers);
        let over = self.hit_test_any(window, position);
        self.update_tip(window, over);
        if self.is_dragging() {
            self.drag_moved(window, position, modifiers);
            return true;
        }
        self.raise_move(modifiers)
    }

    /// Un bouton est enfonce. Un deuxieme bouton, pendant qu'un premier est tenu, n'est qu'un deplacement, comme dans Avalonia.
    pub fn pointer_pressed(&mut self, window: ElementId, position: Point, button: PointerButton, modifiers: Modifiers) -> bool {
        self.hover_after_drawing();
        let is_first = self.input.pointer.buttons.is_empty();
        self.input.pointer.buttons = self.input.pointer.buttons.with(button, true);
        self.hide_tip();
        self.place_pointer(window, position, modifiers);
        if self.is_dragging() {
            self.drag_pressed();
            return true;
        }
        if !is_first {
            return self.raise_move(modifiers);
        }
        let Some(source) = self.input.pointer.captured.or_else(|| self.hit_test(window, position)) else {
            return false;
        };
        self.capture(Some(source));
        let now = Dispatcher::now();
        let pointer = &mut self.input.pointer;
        if !pointer.click_area.contains(position) || now - pointer.last_click > DOUBLE_CLICK_TIME {
            pointer.clicks = 0;
        }
        pointer.clicks += 1;
        pointer.last_click = now;
        let half = DOUBLE_CLICK_SIZE / 2.0;
        pointer.click_area = Rect::new(position.x - half, position.y - half, DOUBLE_CLICK_SIZE, DOUBLE_CLICK_SIZE);
        pointer.pressed = Some(button);
        let clicks = pointer.clicks;
        let mut event = self.pointer_event(EventKind::PointerPressed, source);
        event.button = Some(button);
        event.clicks = clicks;
        let handled = self.raise(&mut event);
        self.settle();
        handled
    }

    /// Un bouton est lache. Tant qu'un autre est tenu, ce n'est qu'un deplacement.
    pub fn pointer_released(&mut self, window: ElementId, position: Point, button: PointerButton, modifiers: Modifiers) -> bool {
        self.hover_after_drawing();
        let held = self.input.pointer.buttons;
        self.input.pointer.buttons = held.with(button, false);
        self.place_pointer(window, position, modifiers);
        if self.is_dragging() {
            self.drag_released(window, position, button, held, modifiers);
            return true;
        }
        if !self.input.pointer.buttons.is_empty() {
            return self.raise_move(modifiers);
        }
        let source = self.input.pointer.captured.or_else(|| self.enabled_under(window, position));
        let mut handled = false;
        if let Some(source) = source {
            let mut event = self.pointer_event(EventKind::PointerReleased, source);
            event.button = self.input.pointer.pressed.take().or(Some(button));
            handled = self.raise(&mut event);
        }
        self.capture(None);
        self.settle();
        handled
    }

    /// La molette tourne : `delta` compte des crans, positifs vers le haut et la gauche.
    pub fn pointer_wheel(&mut self, window: ElementId, position: Point, delta: Point, modifiers: Modifiers) -> bool {
        self.hover_after_drawing();
        self.place_pointer(window, position, modifiers);
        let source = self.input.pointer.captured.or_else(|| self.enabled_under(window, position));
        let Some(source) = source else { return false };
        let mut event = self.pointer_event(EventKind::PointerWheelChanged, source);
        event.delta = delta;
        let handled = self.raise(&mut event);
        self.settle();
        handled
    }

    /// Le systeme prend la souris : le relachement du bouton tenu n'arrivera pas.
    pub fn release_pointer(&mut self) {
        self.capture(None);
        self.input.pointer.buttons = Buttons::default();
        self.input.pointer.pressed = None;
    }

    /// Element qui donne sa forme au curseur : celui qui tient la souris, ou celui qu'elle survole.
    fn pointed(&self) -> Option<ElementId> {
        let pointer = &self.input.pointer;
        let over = || pointer.window.and_then(|window| pointer.over.get(&window).copied());
        pointer.captured.or_else(over).filter(|id| self.get(*id).is_some())
    }

    /// Nom du curseur a montrer (`StandardCursorType`), vide pour la fleche.
    pub fn cursor(&self) -> String {
        let cursor = self.pointed().map(|id| self.value(id, p::CURSOR));
        cursor.and_then(|cursor| cursor.as_text().map(str::to_owned)).unwrap_or_default()
    }

    /// La souris quitte une fenetre.
    pub fn pointer_left(&mut self, window: ElementId) {
        if self.input.pointer.window == Some(window) {
            self.input.pointer.window = None;
        }
        self.leave_tip(window);
        self.set_over(window, None);
        self.drag_left_window(window);
        self.settle();
    }

    fn raise_move(&mut self, modifiers: Modifiers) -> bool {
        let pointer = &self.input.pointer;
        let (Some(window), position) = (pointer.window, pointer.position) else {
            return false;
        };
        let mut handled = false;
        if let Some(source) = pointer.captured.or_else(|| self.enabled_under(window, position)) {
            let mut event = self.pointer_event(EventKind::PointerMoved, source);
            event.modifiers = modifiers;
            handled = self.raise(&mut event);
        }
        self.settle();
        handled
    }

    /// Met la mise en page a jour, retient ou est la souris, et ce qu'elle survole.
    fn place_pointer(&mut self, window: ElementId, position: Point, modifiers: Modifiers) {
        self.settle();
        if let Some(old) = self
            .input
            .pointer
            .window
            .filter(|old| *old != window && self.input.pointer.buttons.is_empty())
            && self.get(old).is_some()
        {
            self.pointer_left(old);
        }
        let pointer = &mut self.input.pointer;
        pointer.window = Some(window);
        pointer.position = position;
        pointer.modifiers = modifiers;
        self.update_hover();
    }

    fn pointer_event(&self, kind: EventKind, source: ElementId) -> Event {
        let pointer = &self.input.pointer;
        Event {
            window: pointer.window,
            position: pointer.position,
            buttons: pointer.buttons,
            modifiers: pointer.modifiers,
            method: FocusMethod::Pointer,
            ..Event::new(kind, source)
        }
    }

    /// Element sous la souris, ou son premier parent actif s'il est desactive.
    fn enabled_under(&self, window: ElementId, position: Point) -> Option<ElementId> {
        let hit = self.hit_test_any(window, position)?;
        std::iter::once(hit)
            .chain(self.visual_ancestors(hit))
            .find(|id| crate::controls::is_effectively_enabled(self, *id))
    }

    /// Refait le survol apres une mise en page. Rend vrai s'il a change.
    pub(super) fn update_hover(&mut self) -> bool {
        self.hover_with(Self::enabled_under)
    }

    /// Refait le survol quand ce qui est sous la souris a ete redessine (`SceneInvalidated`). Un element desactive laisse alors passer la souris vers
    /// ce qui est derriere lui, au lieu de donner le survol a son parent comme lors d'un deplacement.
    pub(super) fn hover_after_drawing(&mut self) -> bool {
        let Some(window) = self.input.pointer.drawn.take() else {
            return false;
        };
        Some(window) == self.input.pointer.window && self.hover_with(Self::hit_test)
    }

    /// Une fenetre a ete redessinee, meme en partie, meme loin de la souris : `CompositingRenderer` annonce toujours la fenetre entiere.
    pub(crate) fn window_drawn(&mut self, window: ElementId) {
        if self.input.pointer.window == Some(window) {
            self.input.pointer.drawn = Some(window);
        }
    }

    fn hover_with(&mut self, find: fn(&Self, ElementId, Point) -> Option<ElementId>) -> bool {
        let pointer = &self.input.pointer;
        let (Some(window), position, captured) = (pointer.window, pointer.position, pointer.captured) else {
            return false;
        };
        if self.get(window).is_none() {
            return false;
        }
        let over = find(self, window, position).filter(|over| captured.is_none_or(|captured| captured == *over));
        self.set_over(window, over)
    }

    /// Une fenetre se ferme : plus rien n'y est survole.
    pub(crate) fn clear_hover(&mut self, window: ElementId) {
        self.set_over(window, None);
        if self.input.pointer.window == Some(window) {
            self.input.pointer.window = None;
        }
    }

    fn set_over(&mut self, window: ElementId, over: Option<ElementId>) -> bool {
        let old = self.input.pointer.over.get(&window).copied();
        if old == over {
            return false;
        }
        let chain = |tree: &Self, id: Option<ElementId>| -> Vec<ElementId> {
            let id = id.filter(|id| tree.get(*id).is_some());
            id.map_or_else(Vec::new, |id| std::iter::once(id).chain(tree.visual_ancestors(id)).collect())
        };
        let entered = chain(self, over);
        // Un element retire de l'arbre laisse derriere lui les parents qu'il survolait : on les retrouve depuis la fenetre.
        let left: Vec<ElementId> = match old {
            Some(old) if self.get(old).is_some() && self.window_of(old) == window => chain(self, Some(old)),
            _ => self.pointed_from(window),
        };
        match over {
            Some(over) => self.input.pointer.over.insert(window, over),
            None => self.input.pointer.over.remove(&window),
        };
        for id in left.iter().filter(|id| !entered.contains(id)) {
            self.notify_over(*id, false);
        }
        for id in entered.iter().filter(|id| !left.contains(id)) {
            self.notify_over(*id, true);
        }
        true
    }

    /// Elements notes comme survoles, du plus profond a la fenetre.
    fn pointed_from(&self, window: ElementId) -> Vec<ElementId> {
        let is_over = |id: &ElementId| self.element(*id).pseudo_classes.iter().any(|class| &**class == ":pointerover");
        let mut found = Vec::new();
        let mut next = Some(window).filter(is_over);
        while let Some(id) = next {
            found.push(id);
            next = self.element(id).visual_children.iter().copied().find(is_over);
        }
        found.reverse();
        found
    }

    fn notify_over(&mut self, id: ElementId, is_over: bool) {
        if self.get(id).is_none() {
            return;
        }
        self.set_class(id, ":pointerover", is_over);
        let kind = if is_over {
            EventKind::PointerEntered
        } else {
            EventKind::PointerExited
        };
        let mut event = self.pointer_event(kind, id);
        self.raise(&mut event);
    }

    /// Vrai si la souris est sur l'element ou l'un de ses enfants.
    pub fn is_pointer_over(&self, id: ElementId) -> bool {
        self.element(id).pseudo_classes.iter().any(|class| &**class == ":pointerover")
    }

    /// Position de la souris sur l'ecran.
    pub(crate) fn pointer_on_screen(&self) -> Point {
        let pointer = &self.input.pointer;
        let window = pointer.window.or(self.root()).filter(|window| self.get(*window).is_some());
        let origin = window.map_or_else(Point::default, |window| self.window_origin(window));
        Point::new(pointer.position.x + origin.x, pointer.position.y + origin.y)
    }

    /// Element qui tient la souris.
    pub fn captured(&self) -> Option<ElementId> {
        self.input.pointer.captured
    }

    /// Donne la souris a un element (`IPointer.Capture`), ou la rend.
    pub fn capture(&mut self, id: Option<ElementId>) {
        let old = self.input.pointer.captured;
        if old == id {
            return;
        }
        self.input.pointer.captured = id;
        let Some(old) = old else { return };
        let kept = id.map_or_else(Vec::new, |id| self.event_route(id));
        for lost in self.event_route(old) {
            if kept.contains(&lost) {
                break;
            }
            if self.get(lost).is_some() {
                let mut event = self.pointer_event(EventKind::PointerCaptureLost, lost);
                self.raise(&mut event);
            }
        }
    }
}
