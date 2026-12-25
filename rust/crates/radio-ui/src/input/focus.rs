//! Le focus : portage de `FocusManager` et de `KeyboardDevice.SetFocusedElement`, et le cadre qui le montre.

use std::collections::HashMap;

use super::{Event, EventKind, FocusMethod, Modifiers, Phase, PointerButton};
use crate::{
    controls,
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
};

#[derive(Default)]
pub(crate) struct Focus {
    focused: Option<ElementId>,
    /// Dernier element choisi de chaque fenetre et de chaque menu : il reprend le focus quand on le lui rend.
    scopes: HashMap<ElementId, ElementId>,
    /// Fenetre principale ou se trouve le focus.
    root: Option<ElementId>,
    /// Element dont le cadre est montre, et ce cadre.
    pub adorner: Option<(ElementId, ElementId)>,
}

impl Focus {
    pub(super) fn forget(&mut self, id: ElementId) {
        self.scopes.retain(|scope, focused| *scope != id && *focused != id);
        if self.root == Some(id) {
            self.root = None;
        }
        // L'element lui-meme est oublie par `drop_lost_focus`, qui rend le focus a un autre.
    }
}

impl Tree {
    /// Element qui recoit le clavier.
    pub fn focused(&self) -> Option<ElementId> {
        self.input.focus.focused.filter(|id| self.get(*id).is_some())
    }

    /// Vrai si le focus est sur l'element ou dans ses enfants.
    pub fn is_focus_within(&self, id: ElementId) -> bool {
        self.focused().is_some_and(|focused| self.contains(id, focused))
    }

    pub fn can_focus(&self, id: ElementId) -> bool {
        self.bool(id, p::FOCUSABLE) && controls::is_effectively_enabled(self, id) && self.is_effectively_visible(id)
    }

    /// Donne le focus a un element. Rend faux s'il ne peut pas le prendre.
    pub fn focus(&mut self, id: ElementId, method: FocusMethod, modifiers: Modifiers) -> bool {
        if self.get(id).is_none() || !self.can_focus(id) {
            return false;
        }
        if let Some(scope) = self.focus_scope(id) {
            self.input.focus.scopes.insert(scope, id);
            self.input.focus.root = Some(self.main_window(scope));
        }
        self.set_focused(Some(id), method, modifiers);
        true
    }

    /// Retire le focus. La fenetre le rend a l'element qui l'avait avant l'ouverture d'un menu ou d'une fenetre surgie, s'il y en a un.
    pub fn clear_focus(&mut self) {
        let root = self.input.focus.root;
        let restored = root.and_then(|root| self.input.focus.scopes.get(&root).copied());
        if let Some(restored) = restored.filter(|id| Some(*id) != self.input.focus.focused)
            && self.focus(restored, FocusMethod::Unspecified, Modifiers::NONE)
        {
            return;
        }
        self.input.focus.root = None;
        self.set_focused(None, FocusMethod::Unspecified, Modifiers::NONE);
    }

    /// Fenetre, fenetre surgie ou menu qui retient le focus de ses elements.
    fn focus_scope(&self, id: ElementId) -> Option<ElementId> {
        let is_scope = |id: &ElementId| self.is_a(*id, t::TOP_LEVEL) || self.is_a(*id, t::MENU_BASE);
        self.event_route(id).into_iter().find(is_scope)
    }

    /// Fenetre dont depend une fenetre surgie, ou un element.
    pub(crate) fn main_window(&self, id: ElementId) -> ElementId {
        let mut window = self.window_of(id);
        while let Some(target) = self.popup_target(window) {
            window = self.window_of(target);
        }
        window
    }

    fn set_focused(&mut self, id: Option<ElementId>, method: FocusMethod, modifiers: Modifiers) {
        let old = self.input.focus.focused;
        if old == id {
            return;
        }
        let chain = |tree: &Self, id: Option<ElementId>| -> Vec<ElementId> {
            let id = id.filter(|id| tree.get(*id).is_some());
            id.map_or_else(Vec::new, |id| std::iter::once(id).chain(tree.visual_ancestors(id)).collect())
        };
        let (left, entered) = (chain(self, old), chain(self, id));
        for id in left.iter().filter(|id| !entered.contains(id)) {
            self.set_class(*id, ":focus-within", false);
        }
        for id in &entered {
            self.set_class(*id, ":focus-within", true);
        }
        self.input.focus.focused = id;
        if let Some(old) = old.filter(|old| self.get(*old).is_some()) {
            self.set_class(old, ":focus", false);
            self.set_class(old, ":focus-visible", false);
            self.hide_adorner();
            self.raise(&mut Event::new(EventKind::LostFocus, old));
        }
        // Celui qui perd le focus a pu le donner a un autre.
        if let Some(id) = id.filter(|id| self.input.focus.focused == Some(*id) && self.get(*id).is_some()) {
            let is_shown = matches!(method, FocusMethod::Tab | FocusMethod::Directional);
            self.set_class(id, ":focus", true);
            self.set_class(id, ":focus-visible", is_shown);
            if is_shown {
                self.show_adorner(id);
            }
            let mut event = Event {
                method,
                modifiers,
                ..Event::new(EventKind::GotFocus, id)
            };
            self.raise(&mut event);
        }
    }

    /// Un element cache, desactive ou retire perd le focus. Rend vrai s'il l'avait.
    pub(crate) fn drop_lost_focus(&mut self) -> bool {
        let Some(id) = self.input.focus.focused else { return false };
        if self.get(id).is_some() && controls::is_effectively_enabled(self, id) && self.is_effectively_visible(id) {
            return false;
        }
        if self.get(id).is_none() {
            // Les classes de ses anciens parents restent a retirer.
            let windows = self.windows();
            for window in windows {
                self.clear_focus_within(window);
            }
        }
        self.input.focus.scopes.retain(|_, focused| *focused != id);
        self.clear_focus();
        true
    }

    fn clear_focus_within(&mut self, id: ElementId) {
        let is_within = self.element(id).pseudo_classes.iter().any(|class| &**class == ":focus-within");
        if is_within {
            self.set_class(id, ":focus-within", false);
            for child in self.element(id).visual_children.clone() {
                self.clear_focus_within(child);
            }
        }
    }

    /// Un clic donne le focus au premier parent qui peut le prendre.
    pub(crate) fn focus_pressed(&mut self, event: &Event) {
        if event.phase != Phase::Tunnel || !event.is_down(PointerButton::Left) {
            return;
        }
        let source = self.captured().unwrap_or(event.source);
        let target = std::iter::once(source)
            .chain(self.visual_ancestors(source))
            .find(|id| self.can_focus(*id));
        if let Some(target) = target {
            self.focus(target, FocusMethod::Pointer, event.modifiers);
        }
    }

    /// Montre le cadre du focus dans la couche de la fenetre (`Control.OnGotFocus`).
    fn show_adorner(&mut self, id: ElementId) {
        self.hide_adorner();
        let target = controls::focus_target(self, id);
        match controls::show_focus_adorner(self, id, target) {
            Ok(Some(adorner)) => self.input.focus.adorner = Some((id, adorner)),
            Ok(None) => {}
            Err(error) => self.ui().clone().report_error(error),
        }
    }

    fn hide_adorner(&mut self) {
        if let Some((_, adorner)) = self.input.focus.adorner.take() {
            self.remove(adorner);
        }
    }
}
