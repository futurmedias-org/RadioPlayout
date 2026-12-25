//! Poignees et glissieres : portage de `Thumb`, `Track` et `Slider`.

use std::collections::HashMap;

use crate::{
    input::{Event, EventKind, Key, Modifiers, PointerButton, TimerId},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::{Point, Value},
};

/// Ecart sous lequel deux valeurs d'une glissiere sont egales.
const TOLERANCE: f64 = 0.0001;

#[derive(Default)]
pub(crate) struct Ranges {
    /// Poignee tenue, et le point ou elle l'est.
    thumb: Option<(ElementId, Point)>,
    /// Glissiere dont on tire la valeur.
    slider: Option<ElementId>,
    /// Barres de defilement qui vont s'elargir ou se reduire.
    pub expanding: HashMap<ElementId, TimerId>,
    /// `ScrollViewer` decales, dont le contenu peut raccourcir.
    pub scrolled: Vec<ElementId>,
}

impl Ranges {
    pub fn is_dragging(&self) -> bool {
        self.thumb.is_some()
    }
}

impl Tree {
    pub(super) fn thumb_event(&mut self, id: ElementId, event: &mut Event) {
        let held = self
            .behaviours
            .ranges
            .thumb
            .filter(|(thumb, _)| *thumb == id)
            .map(|(_, point)| point);
        let raise = |tree: &mut Self, kind, delta| {
            let mut drag = Event {
                kind,
                source: id,
                delta,
                handled: false,
                ..event.clone()
            };
            tree.raise(&mut drag);
        };
        match event.kind {
            EventKind::PointerPressed => {
                let point = event.position_in(self, id);
                self.behaviours.ranges.thumb = Some((id, point));
                self.set_class(id, ":pressed", true);
                raise(self, EventKind::DragStarted, point);
                event.handled = true;
            }
            EventKind::PointerMoved => {
                if let Some(start) = held {
                    let point = event.position_in(self, id);
                    raise(self, EventKind::DragDelta, Point::new(point.x - start.x, point.y - start.y));
                }
            }
            EventKind::PointerReleased | EventKind::PointerCaptureLost => {
                if held.is_some() {
                    self.behaviours.ranges.thumb = None;
                    raise(self, EventKind::DragCompleted, event.position_in(self, id));
                    event.handled = event.kind == EventKind::PointerReleased;
                }
                self.set_class(id, ":pressed", false);
            }
            _ => {}
        }
    }

    /// Controle dont une glissiere montre la valeur.
    fn track_owner(&self, track: ElementId) -> Option<ElementId> {
        self.element(track)
            .templated_parent
            .filter(|owner| self.is_a(*owner, t::RANGE_BASE))
    }

    /// Valeur que vaut un pixel d'une glissiere (`Track.Density`).
    fn density(&self, track: ElementId) -> f64 {
        let range = (self.double(track, p::MAXIMUM) - self.double(track, p::MINIMUM)).max(0.0);
        let is_horizontal = self.enumeration(track, p::RANGE_ORIENTATION) == 0;
        let size = self.bounds(track).size();
        let thumb = self
            .value(track, p::TRACK_THUMB)
            .as_element()
            .and_then(|thumb| self.element(thumb).layout.slot());
        let thumb = thumb.map_or_else(Default::default, |slot| slot.size());
        let room = if is_horizontal {
            size.width - thumb.width
        } else {
            size.height - thumb.height
        };
        range / room
    }

    /// `Track.ThumbDragged` : la valeur suit la poignee.
    pub(super) fn track_event(&mut self, track: ElementId, event: &mut Event) {
        let Some(owner) = self.track_owner(track) else { return };
        if event.kind != EventKind::DragDelta || self.is_a(owner, t::SLIDER) {
            return;
        }
        let Some(thumb) = self.value(track, p::TRACK_THUMB).as_element() else {
            return;
        };
        let is_horizontal = self.enumeration(track, p::RANGE_ORIENTATION) == 0;
        let direction = if is_horizontal != self.bool(track, p::IS_DIRECTION_REVERSED) {
            1.0
        } else {
            -1.0
        };
        let moved = if is_horizontal { event.delta.x } else { event.delta.y };
        let factor = direction * self.density(track);
        let old = self.double(owner, p::RANGE_VALUE);
        let before = self.bounds(thumb);
        self.set_range(owner, old + moved * factor);
        self.settle();
        event.handled = true;
        // La poignee a pu avancer de moins que la souris, et sa place est arrondie : le point tenu s'en souvient.
        let applied = self.double(owner, p::RANGE_VALUE) - old;
        if applied == 0.0 || self.get(thumb).is_none() {
            return;
        }
        let applied = applied / factor;
        let after = self.element(thumb).layout.slot().unwrap_or(before);
        if let Some((_, point)) = &mut self.behaviours.ranges.thumb {
            if is_horizontal {
                point.x += applied - (after.x - before.x);
            } else {
                point.y += applied - (after.y - before.y);
            }
        }
    }

    /// Une glissiere suit la souris avant que ses parties ne la recoivent.
    pub(super) fn slider_preview(&mut self, id: ElementId, event: &mut Event) {
        if self.is_a(id, t::SLIDER) {
            if event.kind == EventKind::PointerMoved && self.behaviours.ranges.slider == Some(id) {
                if self.bool(id, p::IS_ENABLED) {
                    self.slide_to(id, event);
                } else {
                    self.behaviours.ranges.slider = None;
                }
            }
            return;
        }
        let is_part = matches!(
            self.element(id).name.as_deref(),
            Some("PART_DecreaseButton" | "PART_IncreaseButton")
        );
        let Some(slider) = self
            .element(id)
            .templated_parent
            .filter(|slider| is_part && self.is_a(*slider, t::SLIDER))
        else {
            return;
        };
        match event.kind {
            EventKind::PointerPressed if event.is_down(PointerButton::Left) => {
                self.slide_to(slider, event);
                self.behaviours.ranges.slider = Some(slider);
            }
            EventKind::PointerReleased => self.behaviours.ranges.slider = None,
            _ => {}
        }
    }

    pub(super) fn slider_event(&mut self, id: ElementId, event: &mut Event) {
        match event.kind {
            EventKind::DragStarted => self.behaviours.ranges.slider = Some(id),
            EventKind::DragCompleted => self.behaviours.ranges.slider = None,
            EventKind::KeyDown if event.modifiers == Modifiers::NONE => {
                let sign = if self.bool(id, p::IS_DIRECTION_REVERSED) { -1.0 } else { 1.0 };
                let (small, large) = (sign * self.double(id, p::SMALL_CHANGE), sign * self.double(id, p::LARGE_CHANGE));
                match event.key {
                    Key::Down | Key::Left => self.move_to_next_tick(id, -small),
                    Key::Up | Key::Right => self.move_to_next_tick(id, small),
                    Key::PageUp => self.move_to_next_tick(id, large),
                    Key::PageDown => self.move_to_next_tick(id, -large),
                    Key::Home => self.set_range(id, self.double(id, p::MINIMUM)),
                    Key::End => self.set_range(id, self.double(id, p::MAXIMUM)),
                    _ => return,
                }
                event.handled = true;
            }
            _ => {}
        }
    }

    /// `Slider.MoveToPoint`.
    fn slide_to(&mut self, id: ElementId, event: &Event) {
        let Some(track) = self.template_part(id, "PART_Track") else {
            return;
        };
        let is_horizontal = self.enumeration(id, p::RANGE_ORIENTATION) == 0;
        let along = |size: crate::value::Size| if is_horizontal { size.width } else { size.height };
        let thumb = self.value(track, p::TRACK_THUMB).as_element();
        let thumb = thumb.map_or(0.0, |thumb| along(self.bounds(thumb).size()));
        let length = along(self.bounds(track).size()) - thumb;
        let point = event.position_in(self, track);
        let point = if is_horizontal { point.x } else { point.y };
        let part = ((point - thumb * 0.5) / length).clamp(0.0, 1.0);
        let is_inverted = is_horizontal == self.bool(id, p::IS_DIRECTION_REVERSED);
        let part = if is_inverted { 1.0 - part } else { part };
        let minimum = self.double(id, p::MINIMUM);
        let value = part * (self.double(id, p::MAXIMUM) - minimum) + minimum;
        let value = self.snap_to_tick(id, value);
        self.set_range(id, value);
    }

    /// Valeurs marquees d'une glissiere (`Ticks`).
    fn ticks(&self, id: ElementId) -> Vec<f64> {
        match self.value(id, p::TICKS) {
            Value::List(ticks) => ticks.iter().filter_map(Value::as_double).collect(),
            _ => Vec::new(),
        }
    }

    fn snap_to_tick(&self, id: ElementId, value: f64) -> f64 {
        if !self.bool(id, p::IS_SNAP_TO_TICK_ENABLED) {
            return value;
        }
        let (minimum, maximum) = (self.double(id, p::MINIMUM), self.double(id, p::MAXIMUM));
        let frequency = self.double(id, p::SLIDER_TICK_FREQUENCY);
        let ticks = self.ticks(id);
        let (mut previous, mut next) = (minimum, maximum);
        if !ticks.is_empty() {
            for tick in ticks {
                if (tick - value).abs() < f64::EPSILON * 10.0 {
                    return value;
                }
                if tick < value && tick > previous {
                    previous = tick;
                } else if tick > value && tick < next {
                    next = tick;
                }
            }
        } else if frequency > 0.0 {
            previous = minimum + ((value - minimum) / frequency).round_ties_even() * frequency;
            next = maximum.min(previous + frequency);
        }
        if value >= (previous + next) * 0.5 { next } else { previous }
    }

    fn move_to_next_tick(&mut self, id: ElementId, step: f64) {
        if step == 0.0 {
            return;
        }
        let (minimum, maximum) = (self.double(id, p::MINIMUM), self.double(id, p::MAXIMUM));
        let value = self.double(id, p::RANGE_VALUE);
        let mut next = self.snap_to_tick(id, (value + step).min(maximum).max(minimum));
        let is_up = step > 0.0;
        let is_at_end = if is_up {
            (value - maximum).abs() < TOLERANCE
        } else {
            (value - minimum).abs() < TOLERANCE
        };
        if (next - value).abs() < TOLERANCE && !is_at_end {
            let ticks = self.ticks(id);
            let frequency = self.double(id, p::SLIDER_TICK_FREQUENCY);
            if !ticks.is_empty() {
                let beyond = ticks.into_iter().filter(|tick| if is_up { *tick > value } else { *tick < value });
                let nearest = if is_up { beyond.reduce(f64::min) } else { beyond.reduce(f64::max) };
                next = nearest.unwrap_or(next);
            } else if frequency > 0.0 {
                let tick = ((value - minimum) / frequency).round_ties_even() + if is_up { 1.0 } else { -1.0 };
                next = minimum + tick * frequency;
            }
        }
        if (next - value).abs() > TOLERANCE {
            self.set_range(id, next);
        }
    }
}
