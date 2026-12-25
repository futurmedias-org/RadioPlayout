//! Ce qui s'ouvre pres d'un controle : menu contextuel, fenetre volante d'un bouton, bulle d'aide (`ContextMenu`, `PopupFlyoutBase`, `ToolTip`).
//! Rien n'est construit avant la premiere ouverture ; ce qui l'a ete est garde avec son controle.

use std::{collections::HashMap, rc::Rc, time::Duration};

use crate::{
    controls,
    input::{Event, EventKind, FocusMethod, Modifiers, TimerId},
    loader,
    model::Dispatcher,
    registry::{PropertyId, properties as p, types as t},
    style::Template,
    tree::{Binding, BindingSource, ElementId, Source, Tree},
    value::Value,
};

/// Temps pendant lequel la bulle d'un controle voisin s'ouvre sans attendre, si celui-ci ne dit rien.
const NEXT_TIP: Duration = Duration::from_millis(100);

/// Une fenetre volante construite.
#[derive(Debug, Clone)]
struct Built {
    template: Option<Rc<Template>>,
    /// Menu, `Flyout` ou bulle, tel que le fichier le decrit.
    element: ElementId,
    /// Ce que montre la fenetre : le menu lui-meme, ou le presentateur d'un `Flyout`.
    child: ElementId,
    popup: ElementId,
}

#[derive(Default)]
pub(crate) struct Flyouts {
    built: HashMap<ElementId, Vec<(PropertyId, Built)>>,
    /// Controle dont la bulle est montree ou va l'etre.
    tip_host: Option<ElementId>,
    timer: Option<TimerId>,
    last_tip_closed: Option<Duration>,
}

/// Choix au moment d'ouvrir.
#[derive(Default)]
struct Placed {
    /// Element pres duquel ouvrir, s'il differe du controle.
    target: Option<ElementId>,
    placement: Option<i32>,
}

impl Tree {
    /// Construit, une seule fois, ce qu'une propriete d'un controle ouvre.
    fn build_flyout(&mut self, host: ElementId, property: PropertyId) -> Option<Built> {
        let value = self.value(host, property);
        let template = match &value {
            Value::Template(template) => Some(template.clone()),
            _ => None,
        };
        let known = self
            .behaviours
            .flyouts
            .built
            .get(&host)
            .and_then(|all| all.iter().find(|(other, _)| *other == property));
        if let Some((_, known)) = known {
            let same = match (&known.template, &template) {
                (Some(old), Some(new)) => Rc::ptr_eq(old, new),
                (None, None) => value.as_element() == Some(known.element) || property == p::TOOL_TIP,
                _ => false,
            };
            if same && self.get(known.child).is_some() {
                return Some(known.clone());
            }
            let known = known.clone();
            self.remove_flyout(&known);
        }
        let element = match (&template, value.as_element()) {
            (Some(template), _) => match loader::build_for(self, template, host) {
                Ok(element) => Some(element?),
                Err(error) => {
                    self.ui().clone().report_error(error);
                    return None;
                }
            },
            (None, element) => element.filter(|element| self.get(*element).is_some()),
        };
        let popup = self.create(t::POPUP);
        self.set_logical_parent(popup, host);
        let (element, child) = if property == p::TOOL_TIP {
            let tip = match element.filter(|element| self.is_a(*element, t::TOOL_TIP)) {
                Some(tip) => tip,
                None => {
                    let tip = self.create(t::TOOL_TIP);
                    let content = match element {
                        Some(element) => {
                            self.add_logical(tip, element);
                            Source::Value(Value::Element(element))
                        }
                        None => bound(host, "ToolTip.Tip"),
                    };
                    self.set_value(tip, p::CONTENT, content);
                    tip
                }
            };
            (tip, tip)
        } else {
            let element = element?;
            let child = if self.is_a(element, t::FLYOUT_BASE) {
                self.set_logical_parent(element, host);
                self.create_presenter(element)
            } else {
                element
            };
            (element, child)
        };
        self.add_logical(popup, child);
        self.set_value(popup, p::POPUP_CHILD, Source::Value(Value::Element(child)));
        self.set_value(popup, p::POPUP_LIGHT_DISMISS, Source::Value(Value::Bool(property != p::TOOL_TIP)));
        let built = Built {
            template,
            element,
            child,
            popup,
        };
        let all = self.behaviours.flyouts.built.entry(host).or_default();
        all.retain(|(other, _)| *other != property);
        all.push((property, built.clone()));
        Some(built)
    }

    /// Presentateur d'un `Flyout` ou d'un `MenuFlyout` (`CreatePresenter`).
    fn create_presenter(&mut self, flyout: ElementId) -> ElementId {
        let (kind, properties): (_, &[(PropertyId, &str)]) = if self.is_a(flyout, t::MENU_FLYOUT) {
            (
                t::MENU_FLYOUT_PRESENTER,
                &[
                    (p::ITEMS_SOURCE, "ItemsSource"),
                    (p::ITEMS, "Items"),
                    (p::ITEM_TEMPLATE, "ItemTemplate"),
                    (p::ITEM_CONTAINER_THEME, "ItemContainerTheme"),
                ],
            )
        } else {
            (
                t::FLYOUT_PRESENTER,
                &[(p::CONTENT, "Content"), (p::CONTENT_TEMPLATE, "ContentTemplate")],
            )
        };
        let presenter = self.create(kind);
        for (property, name) in properties {
            self.set_value(presenter, *property, bound(flyout, name));
        }
        presenter
    }

    fn remove_flyout(&mut self, built: &Built) {
        self.close_popup(built.popup);
        for id in [built.child, built.element, built.popup] {
            self.remove(id);
        }
    }

    /// Un controle quitte l'arbre : ce qu'il avait ouvert part avec lui.
    pub(super) fn forget_flyouts(&mut self, host: ElementId) {
        if self.behaviours.flyouts.tip_host == Some(host) {
            self.stop_tip_timer();
            self.behaviours.flyouts.tip_host = None;
        }
        for (_, built) in self.behaviours.flyouts.built.remove(&host).unwrap_or_default() {
            self.remove_flyout(&built);
        }
    }

    fn built(&self, host: ElementId, property: PropertyId) -> Option<Built> {
        let all = self.behaviours.flyouts.built.get(&host)?;
        all.iter().find(|(other, _)| *other == property).map(|(_, built)| built.clone())
    }

    pub(super) fn is_built_open(&self, host: ElementId, property: PropertyId) -> bool {
        self.built(host, property)
            .is_some_and(|built| self.popup_root(built.popup).is_some())
    }

    /// Ouvre ce que porte une propriete d'un controle. Rend faux si c'est impossible, ou deja fait.
    fn show_flyout(&mut self, host: ElementId, property: PropertyId, placed: &Placed) -> bool {
        let Some(built) = self.build_flyout(host, property) else {
            return false;
        };
        if self.popup_root(built.popup).is_some() {
            return false;
        }
        let mut opening = Event::new(EventKind::Opening, built.element);
        // Un gestionnaire peut refuser l'ouverture (`Cancel`).
        if self.raise(&mut opening) || self.get(built.popup).is_none() {
            return false;
        }
        let source = if property == p::TOOL_TIP { host } else { built.element };
        let copied: &[(PropertyId, PropertyId)] = if property == p::TOOL_TIP {
            &[
                (p::POPUP_PLACEMENT, p::TOOL_TIP_PLACEMENT),
                (p::POPUP_HORIZONTAL_OFFSET, p::TOOL_TIP_HORIZONTAL_OFFSET),
                (p::POPUP_VERTICAL_OFFSET, p::TOOL_TIP_VERTICAL_OFFSET),
            ]
        } else {
            &[
                (p::POPUP_PLACEMENT, p::POPUP_PLACEMENT),
                (p::POPUP_HORIZONTAL_OFFSET, p::POPUP_HORIZONTAL_OFFSET),
                (p::POPUP_VERTICAL_OFFSET, p::POPUP_VERTICAL_OFFSET),
                (p::POPUP_ANCHOR, p::POPUP_ANCHOR),
                (p::POPUP_GRAVITY, p::POPUP_GRAVITY),
                (p::POPUP_ADJUSTMENT, p::POPUP_ADJUSTMENT),
            ]
        };
        for (own, theirs) in copied {
            let value = self.value(source, *theirs);
            self.set_value(built.popup, *own, Source::Value(value));
        }
        if let Some(placement) = placed.placement {
            self.set_value(built.popup, p::POPUP_PLACEMENT, Source::Value(Value::Enum(placement)));
        }
        let passes = property == p::CONTEXT_MENU || self.bool(built.element, p::POPUP_PASS_THROUGH);
        self.set_value(built.popup, p::POPUP_PASS_THROUGH, Source::Value(Value::Bool(passes)));
        let target = placed.target.unwrap_or(host);
        self.set_value(built.popup, p::POPUP_PLACEMENT_TARGET, Source::Value(Value::Element(target)));
        if !self.open_popup(built.popup) {
            return false;
        }
        self.raise(&mut Event::new(EventKind::Opened, built.element));
        if property == p::TOOL_TIP {
            // L'aide apparait depuis l'opacite qu'elle a fermee.
            self.value(built.child, p::OPACITY);
            self.set_class(built.child, ":open", true);
        } else {
            // Le contenu doit etre place pour prendre le focus.
            self.settle();
            if !self.focus(built.child, FocusMethod::Unspecified, Modifiers::NONE)
                && self.get(built.child).is_some()
                && let Some(next) = self.next_tab_stop(built.child, false)
            {
                self.focus(next, FocusMethod::Unspecified, Modifiers::NONE);
            }
        }
        true
    }

    /// `ContextRequested` : le menu contextuel du controle, ou sa fenetre volante.
    pub(super) fn open_context(&mut self, id: ElementId, event: &mut Event) {
        let by_pointer = event.button.is_some();
        if !self.value(id, p::CONTEXT_MENU).is_null() {
            let placed = Placed {
                target: Some(event.source),
                placement: (!by_pointer).then_some(1),
            };
            event.handled = self.show_flyout(id, p::CONTEXT_MENU, &placed);
        } else if !self.value(id, p::CONTEXT_FLYOUT).is_null() {
            let placed = Placed {
                target: None,
                placement: by_pointer.then_some(0),
            };
            event.handled = self.show_flyout(id, p::CONTEXT_FLYOUT, &placed);
        }
    }

    /// La touche de menu referme ce qu'elle a ouvert.
    pub(super) fn close_context(&mut self, id: ElementId, event: &mut Event) {
        for property in [p::CONTEXT_MENU, p::CONTEXT_FLYOUT] {
            if let Some(built) = self.built(id, property).filter(|built| self.popup_root(built.popup).is_some()) {
                self.close_popup(built.popup);
                event.handled = true;
            }
        }
    }

    fn button_flyout(&self, id: ElementId) -> bool {
        !self.value(id, p::BUTTON_FLYOUT).is_null()
    }

    pub(super) fn is_flyout_open(&self, id: ElementId) -> bool {
        self.is_built_open(id, p::BUTTON_FLYOUT)
    }

    /// Ouvre la fenetre volante d'un bouton, ou la referme (`Button.ToggleFlyout`).
    pub(super) fn toggle_flyout(&mut self, id: ElementId) {
        if self.is_flyout_open(id) {
            self.close_flyout(id);
        } else if self.button_flyout(id) && self.show_flyout(id, p::BUTTON_FLYOUT, &Placed::default()) {
            self.set_class(id, ":flyout-open", true);
        }
    }

    /// Referme la fenetre volante d'un bouton (`Flyout.Hide`).
    pub fn close_flyout(&mut self, id: ElementId) {
        if let Some(built) = self.built(id, p::BUTTON_FLYOUT) {
            self.close_popup(built.popup);
        }
    }

    /// Une fenetre surgie vient de se fermer : son bouton ou son menu l'apprend.
    pub(super) fn flyout_closed(&mut self, popup: ElementId) {
        let Some(host) = self.element(popup).logical_parent else { return };
        let Some((property, built)) = (self.behaviours.flyouts.built.get(&host))
            .and_then(|all| all.iter().find(|(_, built)| built.popup == popup))
            .cloned()
        else {
            return;
        };
        if property == p::BUTTON_FLYOUT && self.get(host).is_some() {
            self.set_class(host, ":flyout-open", false);
        }
        if property == p::TOOL_TIP {
            self.behaviours.flyouts.last_tip_closed = Some(Dispatcher::now());
            self.set_class(built.child, ":open", false);
        } else if self.is_a(built.child, t::MENU_BASE) {
            self.menu_closed(built.child);
        }
        if self.get(built.element).is_some() {
            self.raise(&mut Event::new(EventKind::Closed, built.element));
        }
    }

    /// La souris a bouge : la bulle du controle survole s'ouvre apres un temps, celle d'avant se ferme (`ToolTipService.Update`).
    pub(crate) fn update_tip(&mut self, window: ElementId, over: Option<ElementId>) {
        let current = self.behaviours.flyouts.tip_host;
        let shown = current.and_then(|host| self.built(host, p::TOOL_TIP));
        if shown.is_some_and(|built| self.popup_root(built.popup) == Some(window)) {
            return;
        }
        let chain: Vec<ElementId> = over
            .into_iter()
            .flat_map(|over| std::iter::once(over).chain(self.visual_ancestors(over)))
            .collect();
        let has_tip = |id: &ElementId| {
            !self.value(*id, p::TOOL_TIP).is_null()
                && (controls::is_effectively_enabled(self, *id) || self.bool(*id, p::TOOL_TIP_SHOW_ON_DISABLED))
        };
        let host = chain.into_iter().find(has_tip);
        if host == current {
            return;
        }
        let closed = self.hide_tip();
        self.behaviours.flyouts.tip_host = host;
        let Some(host) = host else { return };
        let since = self.behaviours.flyouts.last_tip_closed.map(|closed| Dispatcher::now() - closed);
        if closed || since.is_some_and(|since| since <= NEXT_TIP) {
            self.show_flyout(host, p::TOOL_TIP, &Placed::default());
            return;
        }
        let delay = self.value(host, p::TOOL_TIP_SHOW_DELAY).as_int().unwrap_or(0).max(0) as u64;
        let timer = self.after(Duration::from_millis(delay), move |tree| {
            tree.behaviours.flyouts.timer = None;
            if tree.get(host).is_some() && tree.is_attached(host) {
                tree.show_flyout(host, p::TOOL_TIP, &Placed::default());
            }
        });
        self.behaviours.flyouts.timer = Some(timer);
    }

    /// La souris quitte la fenetre ou se trouve le controle dont la bulle est montree.
    pub(crate) fn leave_tip(&mut self, window: ElementId) {
        let host = self.behaviours.flyouts.tip_host.filter(|host| self.get(*host).is_some());
        if host.is_none_or(|host| self.window_of(host) == window) {
            self.hide_tip();
            self.behaviours.flyouts.tip_host = None;
        }
    }

    fn stop_tip_timer(&mut self) {
        if let Some(timer) = self.behaviours.flyouts.timer.take() {
            self.cancel(timer);
        }
    }

    /// Ferme la bulle, ou renonce a l'ouvrir. Rend vrai si elle etait ouverte.
    pub(crate) fn hide_tip(&mut self) -> bool {
        self.stop_tip_timer();
        let shown = self.behaviours.flyouts.tip_host.and_then(|host| self.built(host, p::TOOL_TIP));
        match shown.filter(|built| self.popup_root(built.popup).is_some()) {
            Some(built) => {
                self.close_popup(built.popup);
                true
            }
            None => false,
        }
    }
}

/// Liaison vers une propriete d'un element connu.
fn bound(element: ElementId, property: &str) -> Source {
    Source::Binding(Rc::new(Binding {
        source: BindingSource::Element(element),
        path: vec![property.into()],
        ..Binding::default()
    }))
}
