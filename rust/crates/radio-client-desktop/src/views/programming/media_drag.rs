//! Glisser des lignes de mediatheque depuis une liste : la playlist, le cartoucheur et l'heure du LOG les acceptent.
//!
//! Une ligne choisie parmi plusieurs garde la selection au clic : toutes partent ensemble, et elle ne reste seule choisie qu'au relacher sans glisser. Rien ne
//! part d'un bouton, ni d'un clic avec Ctrl ou Maj (selection).

use std::{cell::RefCell, rc::Rc};

use radio_ui::{
    input::{DragData, DragEffects, Event, EventKind, Modifiers, Phase, PointerButton},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::{Point, Value},
};

use crate::views::{MEDIA_ROWS, shell::list_row_drag::THRESHOLD};

/// Numeros a emporter quand le glisser part de cette ligne, dans l'ordre de la liste ; aucun : rien ne part.
type Ids = dyn Fn(&Tree, &Value) -> Vec<i64>;

#[derive(Default)]
struct Press {
    item: Option<Value>,
    at: Point,
    collapse: Option<Value>,
}

struct Source {
    list: ElementId,
    ids: Box<Ids>,
    press: RefCell<Press>,
}

pub(super) fn attach(tree: &mut Tree, list: ElementId, ids: impl Fn(&Tree, &Value) -> Vec<i64> + 'static) {
    let source = Rc::new(Source {
        list,
        ids: Box::new(ids),
        press: RefCell::default(),
    });
    type Step = fn(&Source, &mut Tree, &mut Event);
    let steps: [(EventKind, Step); 3] = [
        (EventKind::PointerPressed, Source::pressed),
        (EventKind::PointerMoved, Source::moved),
        (EventKind::PointerReleased, Source::released),
    ];
    for (kind, step) in steps {
        let source = source.clone();
        tree.add_handler(list, kind, Phase::Tunnel, true, move |tree, _, event| step(&source, tree, event));
    }
}

impl Source {
    fn pressed(&self, tree: &mut Tree, event: &mut Event) {
        self.press.take();
        let selects = Modifiers::CONTROL | Modifiers::SHIFT | Modifiers::META;
        let button = tree.closest(event.source, t::BUTTON);
        if !event.is_down(PointerButton::Left)
            || event.modifiers.intersects(selects)
            || button.is_some_and(|button| button != self.list && tree.contains(self.list, button))
        {
            return;
        }
        let Some(line) = tree.closest(event.source, t::LIST_BOX_ITEM) else {
            return;
        };
        let item = tree.value(line, p::DATA_CONTEXT);
        if item.is_null() {
            return;
        }
        let selected = tree.selected_items(self.list);
        let is_one_of_many = selected.len() > 1 && selected.contains(&item);
        event.handled |= is_one_of_many;
        self.press.replace(Press {
            collapse: is_one_of_many.then(|| item.clone()),
            item: Some(item),
            at: event.position,
        });
    }

    fn released(&self, tree: &mut Tree, _: &mut Event) {
        if let Some(item) = self.press.take().collapse {
            tree.select_items(self.list, vec![item]);
        }
    }

    fn moved(&self, tree: &mut Tree, event: &mut Event) {
        let is_far = {
            let at = self.press.borrow().at;
            (event.position.x - at.x).abs() >= THRESHOLD || (event.position.y - at.y).abs() >= THRESHOLD
        };
        if !is_far || !event.is_down(PointerButton::Left) {
            return;
        }
        let Some(item) = self.press.take().item else { return };
        let ids: Vec<String> = (self.ids)(tree, &item).iter().map(ToString::to_string).collect();
        if !ids.is_empty() {
            let data = DragData::new().with(MEDIA_ROWS, Value::text(&ids.join(",")));
            tree.start_drag(data, DragEffects::COPY, |_, _| {});
        }
    }
}
