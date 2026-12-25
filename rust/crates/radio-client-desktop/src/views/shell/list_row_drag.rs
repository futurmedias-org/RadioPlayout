//! Reordonner une liste a la souris : on attrape une ligne, on la glisse, un trait montre ou elle tombera, on lache.
//!
//! La souris n'est prise qu'apres un seuil : un clic reste un clic et le double-clic garde son sens. Rien ne part d'un bouton de la ligne, ni d'un clic avec
//! Ctrl ou Maj (selection). La liste defile pres de son bord ; Échap annule. Aucune regle ici : la vue dit ce qui part, ou, et ce que fait le depot.

use std::{cell::RefCell, rc::Rc};

use radio_ui::{
    input::{Event, EventKind, Key, Modifiers, Phase, PointerButton},
    registry::{properties as p, types as t},
    tree::{ElementId, Source, Tree},
    value::{
        CornerRadius, Point, Thickness, Value,
        enums::{HorizontalAlignment, TextTrimming, VerticalAlignment},
    },
};

use crate::views::{brush, descendant, items, mark};

/// Distance a partir de laquelle un appui devient un glisser.
pub const THRESHOLD: f64 = 6.0;
const EDGE_ZONE: f64 = 28.0;
const EDGE_STEP: f64 = 16.0;

/// Ce que la vue sait de ses lignes. `item` : la ligne glissee ; `target` : la ligne visee ; `after` : elle tombe apres.
pub trait RowRules {
    fn can_drag(&self, tree: &Tree, item: &Value) -> bool;

    fn can_drop(&self, tree: &Tree, item: &Value, target: &Value, after: bool) -> bool;

    fn dropped(&self, tree: &mut Tree, item: &Value, target: &Value, after: bool);

    /// La ligne ne part que d'une poignee que la vue reconnait.
    fn is_grip(&self, _tree: &Tree, _under: ElementId) -> bool {
        true
    }

    /// Pourquoi une ligne ne part pas ; dit par [`RowRules::refused`] quand on essaie de la glisser.
    fn drag_refusal(&self, _tree: &Tree, _item: &Value) -> Option<String> {
        None
    }

    /// Pourquoi un depot est refuse ; ecrit sur la ligne visee, puis dit au lacher.
    fn drop_refusal(&self, _tree: &Tree, _item: &Value, _target: &Value, _after: bool) -> Option<String> {
        None
    }

    fn refused(&self, _tree: &mut Tree, _why: &str) {}

    /// Ou poser le trait d'un depot accepte, si ce n'est pas la ligne visee : le bord d'un groupe (un ecran pub du LOG).
    fn mark_at(&self, _tree: &Tree, _item: &Value, _target: &Value, _after: bool) -> Option<(Value, bool)> {
        None
    }
}

/// Un ornement pose sur une ligne.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    container: ElementId,
    adorner: ElementId,
}

#[derive(Default)]
struct State {
    item: Option<Value>,
    press: Point,
    is_dragging: bool,
    /// Ligne attrapee qui ne peut pas partir, et pourquoi : dit une fois, au-dela du seuil.
    blocked: Option<String>,
    cursor: Option<Value>,
}

struct Target {
    item: Value,
    after: bool,
    /// Ligne et bord ou se pose le trait.
    edge: (ElementId, bool),
}

/// Ce qu'une liste montre sous un glisser : le trait ou il tombera, ou la raison d'un refus, sur la ligne visee.
pub struct DropMarks {
    list: ElementId,
    mark: RefCell<Option<(Shown, bool)>>,
    refusal: RefCell<Option<(Shown, String)>>,
}

pub struct ListRowDrag {
    list: ElementId,
    rules: Box<dyn RowRules>,
    state: RefCell<State>,
    marks: DropMarks,
}

impl ListRowDrag {
    pub fn attach(tree: &mut Tree, list: ElementId, rules: impl RowRules + 'static) -> Rc<Self> {
        let drag = Rc::new(Self {
            list,
            rules: Box::new(rules),
            state: RefCell::default(),
            marks: DropMarks::new(list),
        });
        type Step = fn(&ListRowDrag, &mut Tree, &mut Event);
        let steps: [(EventKind, bool, Step); 4] = [
            (EventKind::PointerPressed, true, Self::pressed),
            (EventKind::PointerMoved, true, Self::moved),
            (EventKind::PointerReleased, true, Self::released),
            (EventKind::KeyDown, false, Self::key_down),
        ];
        for (kind, even_handled, step) in steps {
            let drag = drag.clone();
            tree.add_handler(list, kind, Phase::Tunnel, even_handled, move |tree, _, event| {
                step(&drag, tree, event)
            });
        }
        let lost = drag.clone();
        tree.on(list, EventKind::PointerCaptureLost, move |tree, _, _| {
            if lost.is_dragging() {
                lost.reset(tree);
            }
        });
        drag
    }

    pub fn is_dragging(&self) -> bool {
        self.state.borrow().is_dragging
    }

    /// Raison ecrite sur la ligne visee.
    pub fn shown_refusal(&self) -> Option<String> {
        self.marks.shown_refusal()
    }

    /// Ligne qui porte le trait, et son bord.
    pub fn shown_mark(&self, tree: &Tree) -> Option<(Value, bool)> {
        self.marks.shown_mark(tree)
    }

    fn pressed(&self, tree: &mut Tree, event: &mut Event) {
        self.reset(tree);
        let selects = Modifiers::CONTROL | Modifiers::SHIFT | Modifiers::META;
        if !event.is_down(PointerButton::Left) || event.modifiers.intersects(selects) {
            return;
        }
        let button = tree.closest(event.source, t::BUTTON);
        if button.is_some_and(|button| button != self.list && tree.contains(self.list, button)) || !self.rules.is_grip(tree, event.source) {
            return;
        }
        let Some(container) = tree.closest(event.source, t::LIST_BOX_ITEM) else {
            return;
        };
        let item = tree.value(container, p::DATA_CONTEXT);
        if item.is_null() {
            return;
        }
        let blocked = if self.rules.can_drag(tree, &item) {
            None
        } else {
            let Some(why) = self.rules.drag_refusal(tree, &item) else { return };
            Some(why)
        };
        let mut state = self.state.borrow_mut();
        state.press = event.position;
        if blocked.is_some() {
            state.blocked = blocked;
        } else {
            state.item = Some(item);
        }
    }

    fn moved(&self, tree: &mut Tree, event: &mut Event) {
        let is_down = event.is_down(PointerButton::Left);
        let is_far = {
            let press = self.state.borrow().press;
            (event.position.x - press.x).abs() >= THRESHOLD || (event.position.y - press.y).abs() >= THRESHOLD
        };
        let blocked = self.state.borrow_mut().blocked.take();
        if let Some(why) = blocked {
            if is_down && !is_far {
                self.state.borrow_mut().blocked = Some(why);
            } else if is_down {
                self.rules.refused(tree, &why);
            }
            return;
        }
        if self.state.borrow().item.is_none() {
            return;
        }
        if !is_down {
            self.reset(tree);
            return;
        }
        if !self.is_dragging() {
            if !is_far {
                return;
            }
            {
                let mut state = self.state.borrow_mut();
                state.is_dragging = true;
                state.cursor = Some(tree.value(self.list, p::CURSOR));
            }
            tree.capture(Some(self.list));
            tree.set_value(self.list, p::CURSOR, Source::Value(Value::text("DragMove")));
        }
        event.handled = true;
        scroll_near_edges(tree, self.list, event.position);
        let target = self.target_at(tree, event.position);
        self.marks.show(tree, target.map(|target| target.edge));
    }

    fn released(&self, tree: &mut Tree, event: &mut Event) {
        let Some(item) = self.state.borrow().item.clone() else { return };
        let is_dragging = self.is_dragging();
        let target = if is_dragging { self.target_at(tree, event.position) } else { None };
        let refusal = self.shown_refusal().filter(|_| target.is_none());
        self.reset(tree);
        if is_dragging {
            event.handled = true;
            tree.capture(None);
        }
        if let Some(target) = target {
            self.rules.dropped(tree, &item, &target.item, target.after);
        } else if let Some(why) = refusal {
            self.rules.refused(tree, &why);
        }
    }

    fn key_down(&self, tree: &mut Tree, event: &mut Event) {
        if self.is_dragging() && event.key == Key::Escape {
            event.handled = true;
            self.reset(tree);
        }
    }

    /// Ligne visee : sa moitie haute = avant, sa moitie basse = apres ; sous la derniere ligne = apres elle. `None` si le depot est refuse.
    fn target_at(&self, tree: &mut Tree, at: Point) -> Option<Target> {
        let item = self.state.borrow().item.clone()?;
        let (container, after) = line_at(tree, self.list, at)?;
        let target = tree.value(container, p::DATA_CONTEXT);
        if target.is_null() || target == item {
            self.marks.clear_refusal(tree);
            return None;
        }
        if !self.rules.can_drop(tree, &item, &target, after) {
            match self.rules.drop_refusal(tree, &item, &target, after) {
                Some(reason) => self.marks.refuse(tree, container, reason),
                None => self.marks.clear_refusal(tree),
            }
            return None;
        }
        self.marks.clear_refusal(tree);
        // Le bord d'un groupe, si sa ligne est affichee.
        let edge = self.rules.mark_at(tree, &item, &target, after).and_then(|(line, after)| {
            let index = items(tree, self.list).iter().position(|other| *other == line)?;
            Some((tree.container_at(self.list, index)?, after))
        });
        Some(Target {
            item: target,
            after,
            edge: edge.unwrap_or((container, after)),
        })
    }

    fn reset(&self, tree: &mut Tree) {
        self.marks.clear(tree);
        let state = self.state.take();
        if state.is_dragging {
            restore_cursor(tree, self.list, state.cursor);
        }
    }
}

impl DropMarks {
    pub fn new(list: ElementId) -> Self {
        Self {
            list,
            mark: RefCell::default(),
            refusal: RefCell::default(),
        }
    }

    pub fn shown_refusal(&self) -> Option<String> {
        self.refusal.borrow().as_ref().map(|(_, reason)| reason.clone())
    }

    pub fn shown_mark(&self, tree: &Tree) -> Option<(Value, bool)> {
        let mark = self.mark.borrow();
        let (shown, after) = mark.as_ref()?;
        Some((tree.value(shown.container, p::DATA_CONTEXT), *after))
    }

    pub fn clear(&self, tree: &mut Tree) {
        self.clear_mark(tree);
        self.clear_refusal(tree);
    }

    /// Une phrase sur la ligne visee, jamais une couleur seule.
    pub fn refuse(&self, tree: &mut Tree, container: ElementId, reason: String) {
        let is_shown = matches!(&*self.refusal.borrow(), Some((shown, why)) if shown.container == container && *why == reason);
        if is_shown {
            return;
        }
        self.clear_refusal(tree);
        self.clear_mark(tree);
        let label = [
            (p::BACKGROUND, brush(tree, self.list, "Brush.Layer4", 0xFF00_0000)),
            (p::BORDER_BRUSH, brush(tree, self.list, "Brush.Warning", 0xFFFF_A500)),
            (p::BORDER_THICKNESS, Value::Thickness(Thickness::new(1.0, 1.0, 1.0, 1.0))),
            (p::CORNER_RADIUS, Value::CornerRadius(CornerRadius::new(4.0, 4.0, 4.0, 4.0))),
            (p::PADDING, Value::Thickness(Thickness::new(8.0, 2.0, 8.0, 2.0))),
            (p::MARGIN, Value::Thickness(Thickness::new(40.0, 0.0, 8.0, 0.0))),
            (p::HORIZONTAL_ALIGNMENT, Value::Enum(HorizontalAlignment::Right as i32)),
            (p::VERTICAL_ALIGNMENT, Value::Enum(VerticalAlignment::Center as i32)),
        ];
        let words = [
            (p::TEXT, Value::text(&format!("Dépôt refusé : {reason}"))),
            (p::FOREGROUND, brush(tree, self.list, "Brush.Text.Primary", 0xFFFF_FFFF)),
            (p::FONT_SIZE, Value::Double(11.0)),
            (p::TEXT_TRIMMING, Value::Enum(TextTrimming::CharacterEllipsis as i32)),
        ];
        let label = mark(tree, label);
        let text = tree.create(t::TEXT_BLOCK);
        for (property, value) in words {
            tree.set_value(text, property, Source::Value(value));
        }
        tree.add_child(label, text);
        tree.set_value(label, p::CHILD, Source::Value(Value::Element(text)));
        if let Some(shown) = adorn(tree, container, label, "dropno") {
            self.refusal.replace(Some((shown, reason)));
        }
    }

    fn clear_refusal(&self, tree: &mut Tree) {
        let shown = self.refusal.take();
        if let Some((shown, _)) = shown {
            unadorn(tree, &shown);
        }
    }

    /// Pose le trait au bord d'une ligne, ou l'enleve.
    pub fn show(&self, tree: &mut Tree, edge: Option<(ElementId, bool)>) {
        let is_shown = matches!((&*self.mark.borrow(), edge), (Some((shown, after)), Some(edge)) if (shown.container, *after) == edge);
        if is_shown {
            return;
        }
        self.clear_mark(tree);
        let Some((container, after)) = edge else { return };
        self.clear_refusal(tree);
        let edge = if after { VerticalAlignment::Bottom } else { VerticalAlignment::Top };
        let line = [
            (p::HEIGHT, Value::Double(2.0)),
            (p::BACKGROUND, brush(tree, self.list, "Brush.Cue", 0xFF1E_90FF)),
            (p::VERTICAL_ALIGNMENT, Value::Enum(edge as i32)),
            (p::MARGIN, Value::Thickness(Thickness::new(6.0, 0.0, 6.0, 0.0))),
        ];
        let line = mark(tree, line);
        let class = if after { "dropafter" } else { "dropbefore" };
        if let Some(shown) = adorn(tree, container, line, class) {
            self.mark.replace(Some((shown, after)));
        }
    }

    fn clear_mark(&self, tree: &mut Tree) {
        let shown = self.mark.take();
        if let Some((shown, _)) = shown {
            unadorn(tree, &shown);
        }
    }
}

/// Ligne sous la souris, moitie haute = avant, moitie basse = apres ; sous la derniere ligne = apres elle.
pub(crate) fn line_at(tree: &Tree, list: ElementId, at: Point) -> Option<(ElementId, bool)> {
    let under = tree.hit_test(tree.window_of(list), at).filter(|under| tree.contains(list, *under));
    if let Some(container) = under.and_then(|under| tree.closest(under, t::LIST_BOX_ITEM)) {
        let bounds = tree.window_bounds(container);
        return Some((container, at.y > bounds.y + bounds.height / 2.0));
    }
    let last = tree.container_at(list, items(tree, list).len().checked_sub(1)?)?;
    let bounds = tree.window_bounds(last);
    (at.y >= bounds.y + bounds.height).then_some((last, true))
}

/// Pres du bord d'une liste, un glisser la fait defiler.
pub(crate) fn scroll_near_edges(tree: &mut Tree, list: ElementId, at: Point) {
    let Some(viewer) = descendant(tree, list, t::SCROLL_VIEWER) else {
        return;
    };
    let list = tree.window_bounds(list);
    let (extent, viewport) = tree.scroll_sizes(viewer);
    let mut offset = tree.scroll_offset(viewer);
    let (y, max) = (at.y - list.y, (extent.height - viewport.height).max(0.0));
    if y < EDGE_ZONE && offset.y > 0.0 {
        offset.y = (offset.y - EDGE_STEP).max(0.0);
    } else if y > list.height - EDGE_ZONE && offset.y < max {
        offset.y = (offset.y + EDGE_STEP).min(max);
    } else {
        return;
    }
    tree.set_scroll_offset(viewer, offset);
}

pub(super) fn restore_cursor(tree: &mut Tree, id: ElementId, cursor: Option<Value>) {
    match cursor.filter(|cursor| !cursor.is_null()) {
        Some(cursor) => tree.set_value(id, p::CURSOR, Source::Value(cursor)),
        None => tree.clear_value(id, p::CURSOR),
    }
}

fn adorn(tree: &mut Tree, container: ElementId, adorner: ElementId, class: &'static str) -> Option<Shown> {
    if !tree.adorn(container, adorner) {
        tree.remove(adorner);
        return None;
    }
    tree.set_class(container, class, true);
    Some(Shown { container, adorner })
}

fn unadorn(tree: &mut Tree, shown: &Shown) {
    tree.remove(shown.adorner);
    if tree.get(shown.container).is_some() {
        for class in ["dropbefore", "dropafter", "dropno"] {
            tree.set_class(shown.container, class, false);
        }
    }
}
