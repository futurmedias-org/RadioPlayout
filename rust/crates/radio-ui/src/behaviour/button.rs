//! Boutons : portage de `Button`, `RepeatButton`, `ToggleButton`, `RadioButton` et `ToggleSwitch`.

use std::time::Duration;

use crate::{
    controls,
    input::{Event, EventKind, FocusMethod, Key, Modifiers, Phase, PointerButton, TimerId},
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    value::{Point, Value},
};

/// Bouton qui se repete, et bascule tiree a la souris.
#[derive(Debug, Default)]
pub(crate) struct Buttons {
    repeating: Option<(ElementId, TimerId)>,
    dragged: Option<DraggedSwitch>,
    /// Boutons radio, et s'ils etaient choisis au dernier passage.
    radios: Vec<(ElementId, bool)>,
}

/// Une bascule dont on tire le rond.
#[derive(Debug)]
struct DraggedSwitch {
    switch: ElementId,
    start: Point,
    left: f64,
    is_moving: bool,
}

impl Buttons {
    pub fn add_radio(&mut self, id: ElementId) {
        self.radios.push((id, false));
    }
}

impl Tree {
    pub(super) fn button_event(&mut self, id: ElementId, event: &mut Event) {
        match event.kind {
            EventKind::PointerPressed if event.is_down(PointerButton::Left) => {
                event.handled = true;
                if self.is_flyout_open(id) && controls::is_effectively_enabled(self, id) {
                    self.click(id);
                    return;
                }
                self.set_class(id, ":pressed", true);
                if self.enumeration(id, p::CLICK_MODE) == 1 {
                    self.click(id);
                }
                self.start_repeating(id);
            }
            EventKind::PointerReleased if event.button == Some(PointerButton::Left) && self.is_pressed(id) => {
                self.set_class(id, ":pressed", false);
                self.stop_repeating(id);
                event.handled = true;
                let hit = self.hit_test_any(self.window_of(id), event.position);
                if self.enumeration(id, p::CLICK_MODE) == 0 && hit.is_some_and(|hit| self.contains(id, hit)) {
                    self.click(id);
                }
            }
            EventKind::PointerCaptureLost | EventKind::LostFocus => {
                self.set_class(id, ":pressed", false);
                self.stop_repeating(id);
            }
            EventKind::KeyDown if event.key == Key::Enter => {
                self.click(id);
                event.handled = true;
            }
            EventKind::KeyDown if event.key == Key::Space => {
                if self.focused() == Some(id) {
                    if self.enumeration(id, p::CLICK_MODE) == 1 {
                        self.click(id);
                    }
                    self.set_class(id, ":pressed", true);
                    event.handled = true;
                }
                self.start_repeating(id);
            }
            EventKind::KeyDown if event.key == Key::Escape && self.is_flyout_open(id) => {
                self.close_flyout(id);
                event.handled = true;
            }
            EventKind::KeyUp if event.key == Key::Space => {
                if self.focused() == Some(id) {
                    if self.enumeration(id, p::CLICK_MODE) == 0 && self.is_pressed(id) {
                        self.click(id);
                    }
                    self.set_class(id, ":pressed", false);
                    event.handled = true;
                }
                self.stop_repeating(id);
            }
            EventKind::AccessKey => {
                // Une lettre partagee par plusieurs boutons ne fait que donner le focus.
                if event.clicks > 1 {
                    self.focus(id, FocusMethod::Unspecified, Modifiers::NONE);
                } else {
                    self.click(id);
                }
                event.handled = true;
            }
            _ => {}
        }
    }

    pub(crate) fn is_pressed(&self, id: ElementId) -> bool {
        self.element(id).pseudo_classes.iter().any(|class| &**class == ":pressed")
    }

    /// Fait ce que ferait un clic sur un bouton (`Button.OnClick`).
    pub fn click(&mut self, id: ElementId) {
        if self.get(id).is_none() || !controls::is_effectively_enabled(self, id) {
            return;
        }
        if self.caption_clicked(id) {
            return;
        }
        if self.is_a(id, t::TOGGLE_BUTTON) {
            self.toggle(id);
        }
        self.toggle_flyout(id);
        let mut event = Event::new(EventKind::Click, id);
        let handled = self.raise(&mut event);
        if handled || self.get(id).is_none() {
            return;
        }
        self.execute_command(id);
    }

    /// Lance la commande d'un bouton ou d'une entree de menu, si elle est possible.
    pub(super) fn execute_command(&mut self, id: ElementId) {
        match self.value(id, p::COMMAND) {
            Value::Data(command) => {
                let parameter = self.value(id, p::COMMAND_PARAMETER);
                if command.can_execute(&parameter) != Some(false) {
                    command.execute(&parameter);
                }
            }
            Value::Method(owner, method) => self.call_method(owner, method),
            _ => {}
        }
    }

    fn toggle(&mut self, id: ElementId) {
        let checked = self.value(id, p::IS_CHECKED).as_bool();
        let next = if self.is_a(id, t::RADIO_BUTTON) {
            Some(true)
        } else {
            match checked {
                Some(true) if self.bool(id, p::IS_THREE_STATE) => None,
                Some(checked) => Some(!checked),
                None => Some(false),
            }
        };
        self.set_current(id, p::IS_CHECKED, next.map_or(Value::Null, Value::Bool));
    }

    fn start_repeating(&mut self, id: ElementId) {
        if !self.is_a(id, t::REPEAT_BUTTON) {
            return;
        }
        let milliseconds = |property| Duration::from_millis(self.value(id, property).as_int().unwrap_or(0).max(0) as u64);
        let (delay, interval) = (milliseconds(p::REPEAT_DELAY), milliseconds(p::REPEAT_INTERVAL));
        let timer = self.after(delay, move |tree| tree.repeat(id, interval));
        self.replace_repeating(Some((id, timer)));
    }

    fn repeat(&mut self, id: ElementId, interval: Duration) {
        if self.get(id).is_none() {
            return;
        }
        let timer = self.after(interval, move |tree| tree.repeat(id, interval));
        self.replace_repeating(Some((id, timer)));
        self.click(id);
    }

    fn stop_repeating(&mut self, id: ElementId) {
        if self.behaviours.buttons.repeating.is_some_and(|(repeating, _)| repeating == id) {
            self.replace_repeating(None);
        }
    }

    fn replace_repeating(&mut self, repeating: Option<(ElementId, TimerId)>) {
        if let Some((_, timer)) = std::mem::replace(&mut self.behaviours.buttons.repeating, repeating) {
            self.cancel(timer);
        }
    }

    /// Un bouton radio choisi, par l'operateur ou par le ViewModel, relache les autres de son groupe (`RadioButtonGroupManager`).
    pub(crate) fn follow_radios(&mut self) -> bool {
        let mut changed = false;
        for index in 0..self.behaviours.buttons.radios.len() {
            let (id, was_checked) = self.behaviours.buttons.radios[index];
            if self.get(id).is_none() {
                continue;
            }
            let is_checked = self.value(id, p::IS_CHECKED).as_bool() == Some(true);
            self.behaviours.buttons.radios[index].1 = is_checked;
            if is_checked && !was_checked && self.is_attached(id) {
                changed |= self.release_group(id);
            } else if is_checked && !was_checked {
                self.behaviours.buttons.radios[index].1 = false;
            }
        }
        let mut radios = std::mem::take(&mut self.behaviours.buttons.radios);
        radios.retain(|(id, _)| self.get(*id).is_some());
        self.behaviours.buttons.radios = radios;
        changed
    }

    fn release_group(&mut self, id: ElementId) -> bool {
        let group = |tree: &Self, id: ElementId| tree.value(id, p::GROUP_NAME).as_text().unwrap_or_default().to_owned();
        let own = group(self, id);
        let window = self.window_of(id);
        let others: Vec<ElementId> = (self.behaviours.buttons.radios.iter())
            .map(|(other, _)| *other)
            .filter(|other| *other != id && self.get(*other).is_some() && group(self, *other) == own)
            .filter(|other| {
                if own.is_empty() {
                    self.element(*other).logical_parent == self.element(id).logical_parent
                } else {
                    self.window_of(*other) == window
                }
            })
            .collect();
        let mut changed = false;
        for other in others {
            if self.value(other, p::IS_CHECKED).as_bool() == Some(true) {
                self.set_current(other, p::IS_CHECKED, Value::Bool(false));
                changed = true;
            }
        }
        changed
    }

    /// `ToggleSwitch` : le rond se tire a la souris.
    pub(super) fn knobs_event(&mut self, knobs: ElementId, event: &mut Event) {
        let Some(switch) = self
            .element(knobs)
            .templated_parent
            .filter(|switch| self.is_a(*switch, t::TOGGLE_SWITCH))
        else {
            return;
        };
        let Some(area) = self.template_part(switch, "PART_SwitchKnob") else {
            return;
        };
        let position = event.position_in(self, area);
        let width = self.bounds(area).width;
        match event.kind {
            EventKind::PointerPressed => {
                self.behaviours.buttons.dragged = Some(DraggedSwitch {
                    switch,
                    start: position,
                    left: self.double(knobs, p::CANVAS_LEFT),
                    is_moving: false,
                });
            }
            EventKind::PointerMoved => {
                let Some(dragged) = self.behaviours.buttons.dragged.as_mut().filter(|dragged| dragged.switch == switch) else {
                    return;
                };
                let moved = position.x - dragged.start.x;
                if !dragged.is_moving && moved.abs() <= 3.0 {
                    return;
                }
                dragged.is_moving = true;
                let left = (dragged.left + moved).clamp(0.0, width);
                self.set_class(switch, ":dragging", true);
                self.set_value(knobs, p::CANVAS_LEFT, Source::Value(Value::Double(left)));
            }
            EventKind::PointerReleased => {
                let Some(dragged) = self.behaviours.buttons.dragged.take().filter(|dragged| dragged.is_moving) else {
                    return;
                };
                event.handled = true;
                let is_on = self.double(knobs, p::CANVAS_LEFT) >= width / 2.0;
                self.clear_value(knobs, p::CANVAS_LEFT);
                self.set_class(dragged.switch, ":dragging", false);
                self.set_class(dragged.switch, ":pressed", false);
                self.set_current(dragged.switch, p::IS_CHECKED, Value::Bool(is_on));
            }
            _ => {}
        }
    }

    /// Boutons `IsDefault` et `IsCancel` d'une fenetre : Entree et Echap que personne n'a pris.
    pub(super) fn press_default(&mut self, window: ElementId, event: &mut Event) {
        let property = match event.key {
            Key::Enter => p::IS_DEFAULT,
            Key::Escape => p::IS_CANCEL,
            _ => return,
        };
        if event.phase != Phase::Bubble {
            return;
        }
        let mut pending = vec![window];
        while let Some(id) = pending.pop() {
            if !self.is_visible(id) {
                continue;
            }
            if self.is_a(id, t::BUTTON) && self.bool(id, property) && controls::is_effectively_enabled(self, id) {
                self.click(id);
                event.handled = true;
                return;
            }
            pending.extend(self.element(id).visual_children.iter().rev());
        }
    }
}
