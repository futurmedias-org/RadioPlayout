//! Clic simple, double clic, clic droit, menu contextuel : ce que la souris veut dire, une fois son evenement passe partout (`Gestures`).

use super::{Event, EventKind, Key, Modifiers, PointerButton};
use crate::{
    tree::{ElementId, Tree},
    value::Point,
};

/// Ecart, de chaque cote, entre l'appui et le relachement d'un clic.
const TAP_SIZE: f64 = 4.0;

#[derive(Default)]
pub(crate) struct Gestures {
    pressed: Option<(ElementId, Point)>,
    is_double: bool,
}

impl Tree {
    /// Un evenement a fini son trajet, pris ou non.
    pub(super) fn route_finished(&mut self, event: &Event) {
        match event.kind {
            EventKind::PointerPressed => self.press_finished(event),
            EventKind::PointerReleased => self.release_finished(event),
            _ => {}
        }
    }

    fn press_finished(&mut self, event: &Event) {
        let source = self.captured().unwrap_or(event.source);
        if self.get(source).is_none() {
            return;
        }
        self.input.pointer.gestures.is_double = false;
        if event.clicks % 2 == 1 {
            let position = event.position_in(self, source);
            self.input.pointer.gestures.pressed = Some((source, position));
        } else if event.is_down(PointerButton::Left)
            && let Some((pressed, _)) = self.input.pointer.gestures.pressed
            && pressed == source
        {
            self.input.pointer.gestures.is_double = true;
            self.raise_gesture(EventKind::DoubleTapped, source, event);
        }
    }

    fn release_finished(&mut self, event: &Event) {
        let source = self.captured().unwrap_or(event.source);
        let Some((pressed, start)) = self.input.pointer.gestures.pressed.filter(|(pressed, _)| *pressed == source) else {
            return;
        };
        if self.get(pressed).is_none() {
            return;
        }
        let end = event.position_in(self, pressed);
        let is_near = |start: f64, end: f64| end >= start - TAP_SIZE && end < start + TAP_SIZE;
        let is_double = std::mem::take(&mut self.input.pointer.gestures.is_double);
        if !is_near(start.x, end.x) || !is_near(start.y, end.y) {
            return;
        }
        match event.button {
            Some(PointerButton::Right) => self.raise_gesture(EventKind::RightTapped, source, event),
            Some(PointerButton::Left) if !is_double => self.raise_gesture(EventKind::Tapped, source, event),
            _ => {}
        }
    }

    fn raise_gesture(&mut self, kind: EventKind, source: ElementId, event: &Event) {
        let mut gesture = Event {
            kind,
            source,
            handled: false,
            ..event.clone()
        };
        self.raise(&mut gesture);
    }

    /// `Control.OnPointerReleased` et `OnKeyUp` : un clic droit, ou la touche de menu, demande un menu contextuel.
    pub(crate) fn request_context(&mut self, id: ElementId, event: &mut Event) {
        if id != event.source || event.handled {
            return;
        }
        let is_asked = match event.kind {
            EventKind::PointerReleased => event.button == Some(PointerButton::Right),
            EventKind::KeyUp => event.key == Key::Apps || event.key == Key::F10 && event.modifiers == Modifiers::SHIFT,
            _ => false,
        };
        if is_asked {
            let mut request = Event {
                kind: EventKind::ContextRequested,
                ..event.clone()
            };
            event.handled = self.raise(&mut request);
        }
    }
}
