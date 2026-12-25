//! Le clavier : portage de `KeyboardDevice`, des raccourcis (`KeyBinding`) et des touches d'acces (`AccessKeyHandler`).

use super::{Event, EventKind, FocusMethod, Gesture, Key, Modifiers};
use crate::{
    controls,
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    value::Value,
};

/// Un raccourci pose sur un element : il vaut tant que le focus est dessus ou dedans.
#[derive(Debug, Clone)]
pub struct KeyBinding {
    pub gesture: Gesture,
    /// Commande et son parametre, donnes par des liaisons.
    pub command: Source,
    pub parameter: Option<Source>,
}

impl Tree {
    /// Une touche est enfoncee, ou se repete. Rend vrai si quelqu'un l'a prise ; sinon le texte qu'elle ecrit suit, par `text_input`.
    pub fn key_down(&mut self, key: Key, modifiers: Modifiers) -> bool {
        self.settle();
        if self.drag_key(key, modifiers, true) {
            return true;
        }
        let Some(source) = self.focused().or(self.root()) else {
            return false;
        };
        let mut event = self.key_event(EventKind::KeyDown, source, key, modifiers);
        event.handled = self.run_key_bindings(source, key, modifiers);
        let handled = self.raise(&mut event);
        self.settle();
        handled
    }

    pub fn key_up(&mut self, key: Key, modifiers: Modifiers) -> bool {
        self.settle();
        self.drag_key(key, modifiers, false);
        let Some(source) = self.focused().or(self.root()) else {
            return false;
        };
        let mut event = self.key_event(EventKind::KeyUp, source, key, modifiers);
        let handled = self.raise(&mut event);
        self.settle();
        handled
    }

    /// Texte tape, ou compose par la methode de saisie du systeme.
    pub fn text_input(&mut self, text: &str) -> bool {
        self.settle();
        let Some(source) = self.focused().or(self.root()) else {
            return false;
        };
        let mut event = Event::new(EventKind::TextInput, source);
        event.text = text.into();
        let handled = self.raise(&mut event);
        self.settle();
        handled
    }

    fn key_event(&self, kind: EventKind, source: ElementId, key: Key, modifiers: Modifiers) -> Event {
        Event {
            key,
            modifiers,
            window: Some(self.window_of(source)),
            ..Event::new(kind, source)
        }
    }

    /// Raccourcis de l'element qui a le focus, puis de ses parents.
    fn run_key_bindings(&mut self, source: ElementId, key: Key, modifiers: Modifiers) -> bool {
        let hosts: Vec<ElementId> = std::iter::once(source).chain(self.visual_ancestors(source)).collect();
        for host in hosts {
            let Some(element) = self.get(host) else { continue };
            for binding in element.key_bindings.clone() {
                if !binding.gesture.matches(key, modifiers) {
                    continue;
                }
                let Value::Data(command) = self.source_value(host, p::COMMAND, &binding.command) else {
                    continue;
                };
                let parameter = binding.parameter.as_ref();
                let parameter = parameter.map_or(Value::Null, |source| self.source_value(host, p::COMMAND_PARAMETER, source));
                if command.can_execute(&parameter) != Some(false) {
                    command.execute(&parameter);
                    return true;
                }
            }
        }
        false
    }

    /// Ce que la fenetre fait d'une touche que personne n'a prise : la tabulation.
    pub(crate) fn navigate(&mut self, event: &mut Event) {
        if event.key != Key::Tab || event.modifiers.intersects(Modifiers::ALT | Modifiers::CONTROL | Modifiers::META) {
            return;
        }
        let backwards = event.modifiers.contains(Modifiers::SHIFT);
        let Some(from) = self.focused().or(self.root()) else { return };
        if let Some(next) = self.next_tab_stop(from, backwards) {
            self.focus(next, FocusMethod::Tab, event.modifiers);
        }
        event.handled = true;
    }

    /// Alt et une lettre : le controle dont l'intitule la souligne.
    pub(crate) fn process_access_key(&mut self, window: ElementId, event: &mut Event) {
        if !event.modifiers.contains(Modifiers::ALT) || event.modifiers.contains(Modifiers::CONTROL) {
            return;
        }
        let Some(letter) = event.key.letter() else { return };
        event.handled = self.press_access_key(window, letter);
    }

    /// Fait ce que la touche d'acces d'un intitule visible demande. Rend faux si aucun ne la porte.
    pub(crate) fn press_access_key(&mut self, window: ElementId, letter: char) -> bool {
        let mut targets: Vec<ElementId> = Vec::new();
        let mut pending = vec![window];
        while let Some(id) = pending.pop() {
            if !self.is_visible(id) {
                continue;
            }
            pending.extend(self.element(id).visual_children.iter().rev());
            if self.is_a(id, t::ACCESS_TEXT)
                && controls::access_key(self, id) == Some(letter)
                && let Some(target) = self.access_target(id)
                && !targets.contains(&target)
            {
                targets.push(target);
            }
        }
        // Plusieurs controles partagent une lettre : elle passe de l'un a l'autre.
        let after = targets
            .iter()
            .position(|id| self.focused() == Some(*id))
            .map_or(0, |index| index + 1);
        let Some(target) = targets.get(after).or(targets.first()).copied() else {
            return false;
        };
        let mut event = Event::new(EventKind::AccessKey, target);
        event.clicks = targets.len() as u32;
        self.raise(&mut event);
        true
    }

    /// Controle qu'actionne un intitule.
    fn access_target(&self, text: ElementId) -> Option<ElementId> {
        let is_target = |id: &ElementId| {
            [t::BUTTON, t::MENU_ITEM, t::TAB_ITEM, t::LABEL, t::EXPANDER]
                .iter()
                .any(|kind| self.is_a(*id, *kind))
        };
        let target = self.visual_ancestors(text).find(is_target)?;
        controls::is_effectively_enabled(self, target).then_some(target)
    }
}
