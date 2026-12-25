//! Le code des vues : ce que les fichiers `.axaml.cs` du poste C# ajoutent aux `.axaml`.

pub mod airchecks;
pub mod antenne;
pub mod connect;
pub mod editors;
pub mod help;
pub mod library;
pub mod programming;
pub mod settings;
pub mod shell;

use std::{cell::RefCell, rc::Rc};

use radio_client_presentation::abstractions::{Keep, LocalEvent};
use radio_ui::{
    input::{FocusMethod, Modifiers},
    model::{Bindable, watch},
    registry::{TypeId, properties as p, types as t},
    tree::{Binding, ElementId, Source, Tree},
    ui::Ui,
    value::{Color, Value},
};

/// Lignes de la mediatheque pretes pour l'antenne, dans un glisser : leurs numeros, separes par des virgules.
pub const MEDIA_ROWS: &str = "application/x-radio-media-rows";
/// Lignes de la mediatheque a ranger seulement.
pub const MOVE_ROWS: &str = "application/x-radio-media-move-rows";

/// Donne aux vues leur code. A faire une fois, avant d'en ouvrir une.
pub fn install(ui: &Ui) {
    shell::install(ui);
    connect::install(ui);
    antenne::install(ui);
    library::install(ui);
    programming::install(ui);
    editors::install(ui);
    airchecks::install(ui);
    settings::install(ui);
    help::install(ui);
}

/// Un ViewModel, s'il est de ce type.
pub fn data<T: Bindable>(value: &Value) -> Option<Rc<T>> {
    value.as_data()?.downcast()
}

/// ViewModel d'un element, s'il est de ce type.
pub fn model<T: Bindable>(tree: &Tree, id: ElementId) -> Option<Rc<T>> {
    data(&tree.value(id, p::DATA_CONTEXT))
}

/// Relie une vue a son ViewModel, chaque fois qu'il change (`OnDataContextChanged`). Ce que `connect` donne a garder est lache avec lui.
pub fn bound<T: Bindable>(tree: &mut Tree, view: ElementId, connect: impl Fn(&mut Tree, ElementId, &Rc<T>, &Keep) + 'static) {
    let keep = Keep::default();
    tree.on_change(view, p::DATA_CONTEXT, move |tree, view| {
        keep.clear();
        if let Some(model) = model::<T>(tree, view) {
            connect(tree, view, &model, &keep);
        }
    });
}

/// Un evenement du ViewModel d'une vue : `run` est appele au tour suivant.
pub fn on_event<T: Clone + 'static>(
    tree: &mut Tree,
    view: ElementId,
    keep: &Keep,
    event: &LocalEvent<T>,
    run: impl Fn(&mut Tree, ElementId, T) + 'static,
) {
    let raised: Rc<RefCell<Vec<T>>> = Rc::default();
    let queue = raised.clone();
    let ask = tree.asked(view, move |tree, view| {
        for value in raised.take() {
            run(tree, view, value);
        }
    });
    keep.add(event.subscribe(move |value| {
        queue.borrow_mut().push(value.clone());
        ask();
    }));
}

/// Des valeurs du ViewModel d'une vue ont change : `run` est appele au tour suivant.
pub fn on_values<T: PartialEq + 'static>(
    tree: &mut Tree,
    view: ElementId,
    keep: &Keep,
    read: impl Fn() -> T + 'static,
    run: impl Fn(&mut Tree, ElementId) + 'static,
) {
    let ask = tree.asked(view, run);
    keep.add(watch(read, move |_| ask()));
}

/// Suit une valeur du ViewModel d'une vue : `run` est appele au tour qui suit chaque changement. Une seule par element, dont elle prend le `Tag`.
pub fn follow(tree: &mut Tree, id: ElementId, path: &str, run: impl Fn(&mut Tree, ElementId, &Value) + 'static) {
    let binding = Binding {
        path: path.split('.').map(Rc::from).collect(),
        fallback: Some(Value::Null),
        ..Binding::default()
    };
    tree.set_value(id, p::TAG, Source::Binding(Rc::new(binding)));
    tree.on_change(id, p::TAG, move |tree, id| {
        let value = tree.value(id, p::TAG);
        run(tree, id, &value);
    });
}

/// Donne le clavier a un element nomme d'une vue, au tour suivant : la vue est alors en place.
pub fn focus_later(tree: &mut Tree, view: ElementId, name: &'static str, method: FocusMethod) {
    tree.post(move |tree| {
        if let Some(id) = tree.find_name(view, name) {
            tree.focus(id, method, Modifiers::NONE);
        }
    });
}

/// Donne le clavier a un champ et choisit tout son texte.
pub fn focus_field(tree: &mut Tree, view: ElementId, name: &str) {
    if let Some(field) = tree.find_name(view, name) {
        tree.focus(field, FocusMethod::Unspecified, Modifiers::NONE);
        tree.select_all(field);
    }
}

/// Donne le clavier a la ligne choisie d'une liste, a defaut a la liste (arrivee sur un onglet).
pub fn focus_list(tree: &mut Tree, view: ElementId, name: &str) {
    let Some(list) = tree.find_name(view, name).filter(|list| tree.is_effectively_visible(*list)) else {
        return;
    };
    let selected = tree.value(list, p::SELECTED_ITEM);
    if let Some(line) = container_of(tree, list, &selected) {
        tree.focus(line, FocusMethod::Tab, Modifiers::NONE);
    }
    if !tree.is_focus_within(list) {
        tree.focus(list, FocusMethod::Tab, Modifiers::NONE);
    }
}

/// Ligne construite d'un element (`ContainerFromItem`).
pub fn container_of(tree: &Tree, list: ElementId, item: &Value) -> Option<ElementId> {
    if item.is_null() {
        return None;
    }
    let index = items(tree, list).iter().position(|other| other == item)?;
    tree.container_at(list, index)
}

/// ViewModel de la ligne de liste qui contient un element.
pub fn line<T: Bindable>(tree: &Tree, id: ElementId) -> Option<Rc<T>> {
    model(tree, tree.closest(id, t::LIST_BOX_ITEM)?)
}

/// Met la mise en page a jour tout de suite (`UpdateLayout`).
pub fn update_layout(tree: &mut Tree) {
    if let Some(size) = tree.window_size() {
        tree.layout(size);
    }
}

/// Garde une ligne choisie a l'ecran (`ListBox.ScrollIntoView`).
pub fn show_item(tree: &mut Tree, list: ElementId, item: &Value) {
    if item.is_null() {
        return;
    }
    if let Some(index) = items(tree, list).iter().position(|other| other == item) {
        // Une liste qui n'a pas encore sa place ne defile pas.
        update_layout(tree);
        tree.scroll_to_item(list, index);
    }
}

/// Lignes d'une liste.
pub fn items(tree: &Tree, list: ElementId) -> Rc<[Value]> {
    match tree.value(list, p::ITEMS_SOURCE) {
        Value::List(items) => items,
        _ => Rc::default(),
    }
}

/// Premier element de ce type sous un autre.
pub fn descendant(tree: &Tree, id: ElementId, kind: TypeId) -> Option<ElementId> {
    descendants(tree, id).find(|id| tree.is_a(*id, kind))
}

/// Un element et tout ce qu'il contient, dans l'ordre du dessin.
pub fn descendants(tree: &Tree, id: ElementId) -> impl Iterator<Item = ElementId> + '_ {
    let mut pending = vec![id];
    std::iter::from_fn(move || {
        let id = pending.pop()?;
        pending.extend(tree.get(id)?.visual_children.iter().rev());
        Some(id)
    })
}

/// Vrai si l'un des parents d'un element, lui compris, dans la ligne qui le porte, est une poignee.
pub(crate) fn is_grip(tree: &Tree, under: ElementId) -> bool {
    std::iter::once(under)
        .chain(tree.visual_ancestors(under))
        .take_while(|id| !tree.is_a(*id, t::LIST_BOX_ITEM))
        .any(|id| tree.is_a(id, t::BORDER) && tree.has_class(id, "grip"))
}

/// Couleur d'un pinceau des ressources, ou celle-ci.
pub(crate) fn brush(tree: &Tree, id: ElementId, key: &str, default: u32) -> Value {
    tree.find_resource(id, key)
        .filter(|value| value.as_brush().is_some())
        .unwrap_or_else(|| Value::Brush(radio_ui::value::Brush::new(Color::from_argb(default))))
}

/// Un `Border` que rien n'atteint, pour marquer un depot.
pub(crate) fn mark(tree: &mut Tree, properties: impl IntoIterator<Item = (radio_ui::registry::PropertyId, Value)>) -> ElementId {
    let mark = tree.create(t::BORDER);
    tree.set_value(mark, p::IS_HIT_TEST_VISIBLE, Source::Value(Value::Bool(false)));
    for (property, value) in properties {
        tree.set_value(mark, property, Source::Value(value));
    }
    mark
}
