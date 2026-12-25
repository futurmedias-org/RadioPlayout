//! Menus : portage de `MenuItem` et de `DefaultMenuInteractionHandler`.

use std::time::Duration;

use super::navigation::Move;
use crate::{
    controls,
    input::{Event, EventKind, FocusMethod, Key, Modifiers, PointerButton},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::Value,
};

/// Temps pendant lequel la souris reste sur une entree avant que son sous-menu s'ouvre ou se ferme.
const SHOW_DELAY: Duration = Duration::from_millis(400);

impl Tree {
    /// Entree de menu, ou menu, qui contient une entree.
    fn menu_parent(&self, item: ElementId) -> Option<ElementId> {
        let parent = self.element(item).logical_parent?;
        (self.is_a(parent, t::MENU_ITEM) || self.is_a(parent, t::MENU_BASE)).then_some(parent)
    }

    /// Entree de menu qui contient un element (`GetMenuItemCore`).
    fn menu_item_of(&self, id: ElementId) -> Option<ElementId> {
        std::iter::once(id)
            .chain(self.logical_ancestors(id))
            .find(|id| self.is_a(*id, t::MENU_ITEM))
    }

    fn has_submenu(&self, item: ElementId) -> bool {
        !controls::items(self, item).is_empty()
    }

    fn selected_item(&self, menu: ElementId) -> Option<ElementId> {
        self.container_at(menu, controls::selected_index(self, menu)?)
    }

    fn select_item(&mut self, menu: ElementId, item: Option<ElementId>) {
        let index = item.and_then(|item| self.element(item).item_index).map_or(-1, |index| index as i64);
        self.choose_item(menu, index);
        // `MenuItem.IsSelectedChanged` : l'entree choisie prend le focus.
        if let Some(item) = item.filter(|_| index >= 0) {
            self.focus(item, FocusMethod::Unspecified, Modifiers::NONE);
        }
    }

    /// Note le choix d'un menu. Les fleches repartiront de la, meme une fois le menu referme puis rouvert.
    fn choose_item(&mut self, menu: ElementId, index: i64) {
        if let Ok(anchor) = usize::try_from(index) {
            self.set_anchor(menu, anchor);
        }
        self.set_current(menu, p::SELECTED_INDEX, Value::Int(index));
    }

    fn select_with_ancestors(&mut self, item: ElementId) {
        let mut next = Some(item);
        while let Some(item) = next {
            let Some(parent) = self.menu_parent(item) else { break };
            self.select_item(parent, Some(item));
            next = Some(parent).filter(|parent| self.is_a(*parent, t::MENU_ITEM));
        }
        // Le focus finit sur l'entree survolee, pas sur ses parents.
        self.focus(item, FocusMethod::Unspecified, Modifiers::NONE);
    }

    pub(super) fn menu_item_event(&mut self, id: ElementId, event: &mut Event) {
        match event.kind {
            EventKind::PointerEntered => self.menu_item_entered(id),
            EventKind::PointerExited => self.menu_item_left(id),
            EventKind::GotFocus => {
                // Seule une entree choisit la sous-entree qui recoit le focus : un menu ne marque pas sa premiere entree en s'ouvrant.
                if let Some(parent) = self.menu_parent(id).filter(|parent| self.is_a(*parent, t::MENU_ITEM)) {
                    let index = self.element(id).item_index.map_or(-1, |index| index as i64);
                    self.choose_item(parent, index);
                    event.handled = true;
                }
            }
            EventKind::LostFocus => {
                // `item.SelectedItem = null` : l'entree qui perd le focus n'a plus de sous-entree choisie.
                if !self.bool(id, p::IS_SUB_MENU_OPEN) {
                    self.set_current(id, p::SELECTED_INDEX, Value::Int(-1));
                }
            }
            _ => {}
        }
    }

    fn menu_item_entered(&mut self, id: ElementId) {
        if self.menu_parent(id).is_none() {
            return;
        }
        self.select_with_ancestors(id);
        if self.has_submenu(id) {
            self.after(SHOW_DELAY, move |tree| {
                if tree.get(id).is_some() && tree.is_selected_in_parent(id) {
                    tree.open_submenu(id, false);
                }
            });
            return;
        }
        for sibling in self.open_siblings(id) {
            self.after(SHOW_DELAY, move |tree| {
                if tree.get(sibling).is_some() && !tree.is_selected_in_parent(sibling) {
                    tree.close_submenu(sibling);
                }
            });
        }
    }

    fn menu_item_left(&mut self, id: ElementId) {
        if !self.is_selected_in_parent(id) {
            return;
        }
        if !self.has_submenu(id) {
            if let Some(parent) = self.menu_parent(id) {
                self.select_item(parent, None);
            }
        } else if !self.is_over_submenu(id) {
            self.after(SHOW_DELAY, move |tree| {
                if tree.get(id).is_some() && !tree.is_over_submenu(id) {
                    tree.close_submenu(id);
                }
            });
        }
    }

    fn is_selected_in_parent(&self, id: ElementId) -> bool {
        self.menu_parent(id).and_then(|parent| self.selected_item(parent)) == Some(id)
    }

    /// Vrai si la souris est dans le sous-menu d'une entree.
    fn is_over_submenu(&self, id: ElementId) -> bool {
        let root = self.template_part(id, "PART_Popup").and_then(|popup| self.popup_root(popup));
        root.is_some_and(|root| self.is_pointer_over(root))
    }

    fn menu_items(&self, menu: ElementId) -> Vec<ElementId> {
        let children = &self.element(menu).logical_children;
        children.iter().copied().filter(|child| self.is_a(*child, t::MENU_ITEM)).collect()
    }

    /// Autres entrees du meme menu dont le sous-menu est ouvert.
    fn open_siblings(&self, item: ElementId) -> Vec<ElementId> {
        let mut siblings = self.menu_parent(item).map_or_else(Vec::new, |parent| self.menu_items(parent));
        siblings.retain(|sibling| *sibling != item && self.bool(*sibling, p::IS_SUB_MENU_OPEN));
        siblings
    }

    /// Le menu recoit ce que ses entrees n'ont pas pris.
    pub(super) fn menu_event(&mut self, menu: ElementId, event: &mut Event) {
        let item = self.menu_item_of(event.source);
        match event.kind {
            EventKind::PointerPressed if event.is_down(PointerButton::Left) => {
                if let Some(item) = item.filter(|item| self.has_submenu(*item)) {
                    if !self.bool(item, p::IS_SUB_MENU_OPEN) {
                        self.open_submenu(item, false);
                    }
                    event.handled = true;
                }
            }
            EventKind::PointerReleased if event.button == Some(PointerButton::Left) => {
                if let Some(item) = item.filter(|item| !self.has_submenu(*item)) {
                    self.click_menu_item(item);
                    event.handled = true;
                }
            }
            // Une entree lachee ailleurs que sur elle-meme n'est pas choisie.
            EventKind::PointerMoved if event.is_down(PointerButton::Left) => {
                if let Some(item) = item
                    && event.window == Some(self.window_of(item))
                    && !self.window_bounds(item).contains(event.position)
                {
                    self.capture(None);
                }
            }
            EventKind::AccessKey => {
                let Some(item) = item else { return };
                if event.clicks > 1 {
                    self.focus(item, FocusMethod::Tab, Modifiers::NONE);
                    return;
                }
                if self.has_submenu(item) {
                    self.open_submenu(item, true);
                } else {
                    self.click_menu_item(item);
                }
                event.handled = true;
            }
            EventKind::KeyDown => self.menu_key(menu, item, event),
            _ => {}
        }
    }

    fn menu_key(&mut self, menu: ElementId, item: Option<ElementId>, event: &mut Event) {
        let parent = item.and_then(|item| self.menu_parent(item));
        match event.key {
            Key::Left if item.is_some_and(|item| self.bool(item, p::IS_SUB_MENU_OPEN) && self.selected_item(item).is_none()) => {
                if let Some(item) = item {
                    self.close_submenu(item);
                }
            }
            Key::Left if parent.is_some_and(|parent| self.is_a(parent, t::MENU_ITEM) && self.bool(parent, p::IS_SUB_MENU_OPEN)) => {
                if let Some(parent) = parent {
                    self.close_submenu(parent);
                    self.focus(parent, FocusMethod::Unspecified, Modifiers::NONE);
                    event.handled = true;
                }
            }
            Key::Right if item.is_some_and(|item| self.has_submenu(item)) => {
                if let Some(item) = item {
                    self.open_submenu(item, true);
                    event.handled = true;
                }
            }
            Key::Enter => {
                if let Some(item) = item {
                    if self.has_submenu(item) {
                        self.open_submenu(item, true);
                    } else {
                        self.click_menu_item(item);
                    }
                    event.handled = true;
                }
            }
            Key::Escape => {
                match parent.filter(|parent| self.is_a(*parent, t::MENU_ITEM)) {
                    Some(parent) => {
                        self.close_submenu(parent);
                        self.focus(parent, FocusMethod::Unspecified, Modifiers::NONE);
                    }
                    None => self.close_menu(menu),
                }
                event.handled = true;
            }
            key => {
                let Some(direction) = Move::of_key(key) else { return };
                let owner = parent.unwrap_or(menu);
                if self.move_selection(owner, direction, true, false) {
                    event.handled = true;
                }
            }
        }
        // Une touche que l'entree n'a pas prise remonte a celle qui la contient.
        if !event.handled
            && let Some(parent) = parent.filter(|parent| self.is_a(*parent, t::MENU_ITEM))
        {
            self.menu_key(menu, Some(parent), event);
        }
    }

    fn open_submenu(&mut self, item: ElementId, selects_first: bool) {
        if !controls::is_effectively_enabled(self, item) || !self.has_submenu(item) {
            return;
        }
        // Un seul sous-menu ouvert a la fois dans un menu.
        for sibling in self.open_siblings(item) {
            self.close_submenu(sibling);
        }
        self.set_current(item, p::IS_SUB_MENU_OPEN, Value::Bool(true));
        if let Some(parent) = self.menu_parent(item)
            && !self.is_selected_in_parent(item)
        {
            self.select_item(parent, Some(item));
        }
        self.settle();
        if selects_first && self.get(item).is_some() {
            self.move_selection(item, Move::First, true, false);
        }
    }

    fn close_submenu(&mut self, item: ElementId) {
        for child in self.menu_items(item) {
            if self.bool(child, p::IS_SUB_MENU_OPEN) {
                self.close_submenu(child);
            }
        }
        self.set_current(item, p::SELECTED_INDEX, Value::Int(-1));
        self.set_current(item, p::IS_SUB_MENU_OPEN, Value::Bool(false));
        if let Some(popup) = self.template_part(item, "PART_Popup") {
            self.close_popup(popup);
        }
    }

    /// Fait ce que demande une entree, puis ferme le menu.
    fn click_menu_item(&mut self, item: ElementId) {
        let toggle = self.enumeration(item, p::MENU_TOGGLE_TYPE);
        let is_checked = self.bool(item, p::MENU_IS_CHECKED);
        if toggle == 1 || toggle == 2 && !is_checked {
            self.set_current(item, p::MENU_IS_CHECKED, Value::Bool(!is_checked));
        }
        if controls::is_effectively_enabled(self, item) {
            let mut event = Event::new(EventKind::Click, item);
            if !self.raise(&mut event) && self.get(item).is_some() {
                self.execute_command(item);
            }
        }
        if self.get(item).is_some() && !self.bool(item, p::STAYS_OPEN_ON_CLICK) {
            let menu = self.logical_ancestors(item).find(|id| self.is_a(*id, t::MENU_BASE));
            if let Some(menu) = menu {
                self.close_menu(menu);
            }
        }
    }

    fn close_menu(&mut self, menu: ElementId) {
        if let Some(popup) = self.element(menu).logical_parent.filter(|popup| self.is_a(*popup, t::POPUP)) {
            self.close_popup(popup);
        }
    }

    /// Le menu s'est ferme : rien n'y reste ouvert ni choisi.
    pub(super) fn menu_closed(&mut self, menu: ElementId) {
        for item in self.menu_items(menu) {
            if self.bool(item, p::IS_SUB_MENU_OPEN) {
                self.close_submenu(item);
            }
        }
        self.set_current(menu, p::SELECTED_INDEX, Value::Int(-1));
    }
}
