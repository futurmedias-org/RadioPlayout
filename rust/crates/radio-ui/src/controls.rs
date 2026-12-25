//! Ce que le code des controles d'Avalonia ajoute a leur XAML : gabarits, contenus, conteneurs d'elements, valeurs qu'un controle calcule pour
//! une de ses parties.

use std::rc::Rc;

use crate::{
    behaviour,
    loader::{self, LoadError},
    registry::{PropertyId, TypeId, properties as p, types as t},
    style::Template,
    tree::{Binding, BindingSource, ElementId, Source, Tree},
    value::{
        Method, Point, Value,
        enums::{ScrollBarVisibility, TextWrapping},
    },
};

/// Contenu place par un presentateur : sert a ne le refaire que s'il change.
#[derive(Debug, Clone)]
pub(crate) struct Presented {
    content: Value,
    template: Value,
    /// Gabarit de donnees employe : le meme garde ses elements quand la donnee change.
    used: Option<Rc<Template>>,
    /// L'enfant a ete cree par le presentateur et disparait avec lui ; sinon c'est un element de l'application, seulement place ici.
    pub(crate) generated: bool,
    /// `TextBlock` cree pour un contenu qui n'est qu'un texte.
    text: Option<ElementId>,
    /// Conteneurs d'une liste, dans l'ordre de ses elements.
    containers: Vec<(Value, ElementId)>,
}

/// Vrai si ni l'element ni aucun de ses parents visuels n'est desactive.
pub fn is_effectively_enabled(tree: &Tree, id: ElementId) -> bool {
    std::iter::once(id)
        .chain(tree.visual_ancestors(id))
        .all(|id| tree.bool(id, p::IS_ENABLED) && !lacks_command(tree, id))
}

/// Un bouton est desactive si sa commande n'a pas pu etre lue (`Button.UpdateDataValidation`) ou n'est pas possible.
pub(crate) fn lacks_command(tree: &Tree, id: ElementId) -> bool {
    if !tree.is_a(id, t::BUTTON) && !tree.is_a(id, t::MENU_ITEM) {
        return false;
    }
    match tree.value(id, p::COMMAND) {
        Value::Data(command) => command.can_execute(&tree.value(id, p::COMMAND_PARAMETER)) == Some(false),
        _ => tree.is_unresolved(id, p::COMMAND),
    }
}

/// Elements d'un `ItemsControl` : ceux de sa source s'il en a une, sinon ceux du fichier.
pub fn items(tree: &Tree, id: ElementId) -> Rc<[Value]> {
    match (tree.value(id, p::ITEMS_SOURCE), tree.value(id, p::ITEMS)) {
        (Value::List(items), _) | (_, Value::List(items)) => items,
        _ => Rc::new([]),
    }
}

/// Rang de l'element choisi, d'apres `SelectedIndex`, `SelectedItem` ou l'`IsSelected` d'un conteneur.
pub fn selected_index(tree: &Tree, id: ElementId) -> Option<usize> {
    let items = items(tree, id);
    let index = tree
        .value(id, p::SELECTED_INDEX)
        .as_int()
        .and_then(|index| usize::try_from(index).ok());
    if let Some(index) = index.filter(|index| *index < items.len()) {
        return Some(index);
    }
    let selected = tree.value(id, p::SELECTED_ITEM);
    let position = items.iter().position(|item| match item {
        item if !selected.is_null() && *item == selected => true,
        Value::Element(item) => tree.bool(*item, p::IS_SELECTED),
        _ => false,
    });
    // `SelectionMode.AlwaysSelected` : des onglets ont toujours une page ouverte.
    position.or_else(|| (tree.is_a(id, t::TAB_CONTROL) && !items.is_empty()).then_some(0))
}

/// Vrai si un conteneur est l'element choisi de sa liste.
pub fn is_selected(tree: &Tree, id: ElementId) -> bool {
    let kinds = [t::LIST_BOX_ITEM, t::TAB_ITEM, t::MENU_ITEM];
    if !kinds.iter().any(|kind| tree.is_a(id, *kind)) {
        return false;
    }
    let owner = tree
        .element(id)
        .logical_parent
        .filter(|owner| tree.is_a(*owner, t::SELECTING_ITEMS_CONTROL));
    let Some((owner, position)) = owner.zip(tree.element(id).item_index) else {
        return tree.bool(id, p::IS_SELECTED);
    };
    if is_multiple(tree, owner)
        && let Value::List(selected) = tree.value(owner, p::SELECTED_ITEMS)
    {
        return items(tree, owner).get(position).is_some_and(|item| selected.contains(item));
    }
    selected_index(tree, owner) == Some(position)
}

/// Vrai si une liste accepte plusieurs elements choisis (`SelectionMode.Multiple`).
pub(crate) fn is_multiple(tree: &Tree, owner: ElementId) -> bool {
    tree.is_a(owner, t::LIST_BOX) && tree.enumeration(owner, p::SELECTION_MODE) & 1 != 0
}

/// Propriete qui n'est pas dans le catalogue, ou que le controle calcule : `Bounds`, `ScrollBarMaximum`, `TemplateSettings`.
pub fn computed_property(tree: &Tree, id: ElementId, name: &str) -> Option<Value> {
    let is = |base| tree.is_a(id, base);
    Some(match name {
        "Bounds" => Value::Rect(tree.bounds(id)),
        "IsEffectivelyEnabled" => Value::Bool(is_effectively_enabled(tree, id)),
        "TemplatedParent" => tree.element(id).templated_parent.map_or(Value::Null, Value::Element),
        "ScrollBarMaximum" if is(t::SCROLL_VIEWER) => {
            let (extent, viewport) = tree.scroll_sizes(id);
            Value::Point(Point::new(
                (extent.width - viewport.width).max(0.0),
                (extent.height - viewport.height).max(0.0),
            ))
        }
        "Offset" if is(t::SCROLL_VIEWER) => Value::Point(tree.scroll_offset(id)),
        "Viewport" if is(t::SCROLL_VIEWER) => {
            let (_, viewport) = tree.scroll_sizes(id);
            Value::Point(Point::new(viewport.width, viewport.height))
        }
        "Extent" if is(t::SCROLL_VIEWER) => {
            let (extent, _) = tree.scroll_sizes(id);
            Value::Point(Point::new(extent.width, extent.height))
        }
        "CanCut" if is(t::TEXT_BOX) => Value::Bool(tree.can_edit(id, Method::Cut)),
        "CanPaste" if is(t::TEXT_BOX) => Value::Bool(tree.can_edit(id, Method::Paste)),
        "CanCopy" if is(t::TEXT_BOX) || is(t::SELECTABLE_TEXT_BLOCK) => Value::Bool(tree.can_edit(id, Method::Copy)),
        "SelectedText" if is(t::TEXT_BOX) || is(t::SELECTABLE_TEXT_BLOCK) => Value::text(&tree.selected_text(id)),
        "Owner" if is(t::DATA_VALIDATION_ERRORS) => tree.element(id).templated_parent.map_or(Value::Null, Value::Element),
        "CanHorizontallyScroll" if is(t::SCROLL_VIEWER) => can_scroll(tree, id, p::HORIZONTAL_SCROLL_BAR_VISIBILITY),
        "CanVerticallyScroll" if is(t::SCROLL_VIEWER) => can_scroll(tree, id, p::VERTICAL_SCROLL_BAR_VISIBILITY),
        // Mesures de l'animation d'une barre sans fin connue ; les membres de `TemplateSettings` sont calcules sur la barre elle-meme.
        "TemplateSettings" if is(t::PROGRESS_BAR) => Value::Element(id),
        "ContainerWidth" if is(t::PROGRESS_BAR) => indeterminate_length(tree, id, 0.4),
        "Container2Width" if is(t::PROGRESS_BAR) => indeterminate_length(tree, id, 0.6),
        "Percentage" if is(t::PROGRESS_BAR) => Value::Double(progress(tree, id) * 100.0),
        "HasIcon" if is(t::PILL) => {
            let key = tree.registry().find_property(t::PILL, "IconKey").map(|key| tree.value(id, key));
            Value::Bool(key.is_some_and(|key| key.as_text().is_some_and(|key| !key.is_empty())))
        }
        "SelectedContent" if is(t::TAB_CONTROL) => tab_content(tree, id, p::CONTENT),
        "SelectedContentTemplate" if is(t::TAB_CONTROL) => tab_content(tree, id, p::CONTENT_TEMPLATE),
        "SelectionBoxItem" if is(t::COMBO_BOX) => selection_box_item(tree, id),
        // Sans gabarit a elle, la boite prend celui des elements.
        "SelectionBoxItemTemplate" if is(t::COMBO_BOX) => {
            let own = tree.value(id, p::SELECTION_BOX_ITEM_TEMPLATE);
            if own.is_null() { tree.value(id, p::ITEM_TEMPLATE) } else { own }
        }
        "SelectedItem" if is(t::SELECTING_ITEMS_CONTROL) => {
            let index = selected_index(tree, id);
            index.and_then(|index| items(tree, id).get(index).cloned()).unwrap_or(Value::Null)
        }
        "IsPointerOver" => Value::Bool(tree.has_class(id, ":pointerover")),
        "IsFocused" => Value::Bool(tree.has_class(id, ":focus")),
        "IsKeyboardFocusWithin" => Value::Bool(tree.has_class(id, ":focus-within")),
        "IsPressed" if is(t::BUTTON) => Value::Bool(tree.has_class(id, ":pressed")),
        "ItemCount" if is(t::ITEMS_CONTROL) => Value::Int(items(tree, id).len() as i64),
        "SelectedIndex" if is(t::SELECTING_ITEMS_CONTROL) => Value::Int(selected_index(tree, id).map_or(-1, |index| index as i64)),
        _ => return behaviour::method(tree, id, name),
    })
}

fn can_scroll(tree: &Tree, id: ElementId, visibility: PropertyId) -> Value {
    Value::Bool(tree.enumeration(id, visibility) != ScrollBarVisibility::Disabled as i32)
}

/// Longueur d'un segment d'une barre sans fin connue, en part de la barre.
fn indeterminate_length(tree: &Tree, bar: ElementId, part: f64) -> Value {
    if !tree.bool(bar, p::IS_INDETERMINATE) {
        return Value::Double(0.0);
    }
    let holder = tree
        .template_part(bar, "PART_Indicator")
        .and_then(|indicator| tree.element(indicator).visual_parent);
    let room = tree.bounds(holder.unwrap_or(bar));
    let horizontal = tree.enumeration(bar, p::PROGRESS_ORIENTATION) == 0;
    Value::Double(part * if horizontal { room.width } else { room.height })
}

/// Part accomplie d'une barre de progression, de 0 a 1.
fn progress(tree: &Tree, id: ElementId) -> f64 {
    let (minimum, maximum) = (tree.double(id, p::MINIMUM), tree.double(id, p::MAXIMUM));
    if (maximum - minimum).abs() < f64::MIN_POSITIVE {
        return 1.0;
    }
    (tree.double(id, p::RANGE_VALUE).clamp(minimum, maximum.max(minimum)) - minimum) / (maximum - minimum)
}

/// Contenu de l'onglet ouvert, ou son gabarit.
fn tab_content(tree: &Tree, id: ElementId, property: PropertyId) -> Value {
    let item = selected_index(tree, id).and_then(|index| items(tree, id).get(index).cloned());
    let value = match item {
        Some(Value::Element(item)) if tree.is_a(item, t::TAB_ITEM) => tree.value(item, property),
        Some(item) if property == p::CONTENT => item,
        _ => Value::Null,
    };
    if property == p::CONTENT_TEMPLATE && value.is_null() {
        tree.value(id, property)
    } else {
        value
    }
}

/// Ce que montre une liste deroulante fermee : le contenu de l'element choisi.
fn selection_box_item(tree: &Tree, id: ElementId) -> Value {
    let Some(index) = selected_index(tree, id) else {
        return Value::Null;
    };
    match items(tree, id).get(index) {
        Some(Value::Element(item)) if tree.is_a(*item, t::CONTENT_CONTROL) => tree.value(*item, p::CONTENT),
        Some(item) => item.clone(),
        None => Value::Null,
    }
}

/// Valeur que le code d'un controle impose a une propriete, sur lui-meme ou sur une partie de son gabarit.
pub(crate) fn imposed_value(tree: &Tree, id: ElementId, property: PropertyId) -> Option<Value> {
    let element = tree.element(id);
    let part_of = |name: &str, owner: TypeId| {
        (element.name.as_deref() == Some(name))
            .then_some(element.templated_parent)
            .flatten()
            .filter(|parent| tree.is_a(*parent, owner))
    };
    match property {
        p::IS_VISIBLE if element.type_id == t::SCROLL_BAR => {
            let visible = match ScrollBarVisibility::from_value(tree.enumeration(id, p::SCROLL_BAR_VISIBILITY)) {
                ScrollBarVisibility::Visible => true,
                ScrollBarVisibility::Disabled | ScrollBarVisibility::Hidden => false,
                ScrollBarVisibility::Auto => tree.double(id, p::VIEWPORT_SIZE).is_nan() || tree.double(id, p::MAXIMUM) > 0.0,
            };
            Some(Value::Bool(visible))
        }
        // Une barre qui ne se cache pas garde sa forme large ; les autres ne la prennent que sous la souris.
        p::SCROLL_BAR_IS_EXPANDED => {
            let is_viewer = tree.is_a(id, t::SCROLL_VIEWER);
            let hides = if is_viewer {
                p::SCROLL_VIEWER_ALLOW_AUTO_HIDE
            } else {
                p::SCROLL_BAR_ALLOW_AUTO_HIDE
            };
            (!tree.bool(id, hides)).then_some(Value::Bool(true))
        }
        p::HORIZONTAL_SCROLL_BAR_VISIBILITY if tree.is_a(id, t::TEXT_BOX) && !tree.is_set(id, property) => {
            let visibility = if tree.enumeration(id, p::TEXT_WRAPPING) != TextWrapping::NoWrap as i32 {
                ScrollBarVisibility::Disabled
            } else if tree.bool(id, p::ACCEPTS_RETURN) {
                ScrollBarVisibility::Auto
            } else {
                ScrollBarVisibility::Hidden
            };
            Some(Value::Enum(visibility as i32))
        }
        p::NUMBER_TEXT if !tree.is_set(id, property) => {
            behaviour::number_text(&tree.value(id, p::NUMBER_VALUE), &tree.value(id, p::NUMBER_FORMAT))
        }
        // Une fenetre est cachee tant qu'on ne l'ouvre pas ; la racine de l'arbre l'est toujours.
        p::IS_VISIBLE if tree.root() == Some(id) => Some(Value::Bool(true)),
        _ if element.type_id == t::TITLE_BAR || element.type_id == t::CAPTION_BUTTONS => tree.title_bar_value(id, property),
        p::IS_ENABLED => part_of("PART_RestoreButton", t::CAPTION_BUTTONS)
            .or_else(|| part_of("PART_MinimizeButton", t::CAPTION_BUTTONS))
            .and_then(|_| tree.caption_button_enabled(id)),
        p::ICON_DATA if element.type_id == t::ICON => {
            let key = tree.value(id, p::ICON_KEY);
            let key = key.as_text().filter(|key| !key.is_empty())?;
            tree.find_resource(id, key).filter(|value| matches!(value, Value::Geometry(_)))
        }
        // `CalendarDatePicker.SetWaterMarkText` : un champ de date sans texte d'aide montre le format attendu, celui de la langue du poste.
        p::WATERMARK => {
            let picker = part_of("PART_TextBox", t::CALENDAR_DATE_PICKER)?;
            let own = tree.value(picker, property);
            if own.as_text().is_some_and(|text| !text.is_empty()) || tree.bool(picker, p::USE_FLOATING_WATERMARK) {
                return None;
            }
            let custom = tree.value(picker, p::CUSTOM_DATE_FORMAT);
            let format = behaviour::date_pattern(tree.enumeration(picker, p::DATE_FORMAT), custom.as_text().unwrap_or_default());
            Some(Value::text(&format!("<{format}>")))
        }
        // Un onglet suit le cote ou sa liste place les siens.
        p::TAB_ITEM_PLACEMENT => {
            let tabs = element.logical_parent.filter(|tabs| tree.is_a(*tabs, t::TAB_CONTROL))?;
            Some(tree.value(tabs, p::TAB_STRIP_PLACEMENT))
        }
        // `ComboBox.Text`, que lit le champ cache d'une liste deroulante.
        p::TEXT if tree.is_a(id, t::COMBO_BOX) => Some(Value::text(&selection_box_item(tree, id).display())),
        // `MenuGestures` : le geste d'une entree de menu s'ecrit comme partout dans le poste.
        p::TEXT => {
            let item = part_of("PART_InputGestureText", t::MENU_ITEM)?;
            let gesture = tree.value(item, p::INPUT_GESTURE);
            Some(Value::text(&tree.ui().shortcut_text(gesture.as_text().unwrap_or_default())))
        }
        p::SELECTION_BOX_ITEM if tree.is_a(id, t::COMBO_BOX) => Some(selection_box_item(tree, id)),
        p::WIDTH | p::HEIGHT => {
            let bar = part_of("PART_Indicator", t::PROGRESS_BAR)?;
            if tree.bool(bar, p::IS_INDETERMINATE) {
                return None;
            }
            let horizontal = tree.enumeration(bar, p::PROGRESS_ORIENTATION) == 0;
            if horizontal != (property == p::WIDTH) {
                return Some(Value::Double(f64::NAN));
            }
            let room = tree.bounds(element.visual_parent.unwrap_or(bar));
            let margin = tree.thickness(id, p::MARGIN);
            let length = if horizontal {
                room.width - margin.left - margin.right
            } else {
                room.height - margin.top - margin.bottom
            };
            Some(Value::Double((length * progress(tree, bar)).max(0.0)))
        }
        p::CANVAS_LEFT => {
            // Pendant qu'on le tire, le rond suit la souris.
            let switch = part_of("PART_MovingKnobs", t::TOGGLE_SWITCH).filter(|switch| !tree.has_class(*switch, ":dragging"))?;
            let knob = tree.template_part(switch, "PART_SwitchKnob")?;
            let checked = tree.value(switch, p::IS_CHECKED) == Value::Bool(true);
            Some(Value::Double(if checked { tree.bounds(knob).width } else { 0.0 }))
        }
        // La grille ne montre ni en-tetes de lignes ni quadrillage.
        p::IS_VISIBLE => {
            let hidden = [
                ("PART_TopLeftCornerHeader", t::DATA_GRID),
                ("PART_RowHeader", t::DATA_GRID_ROW),
                ("PART_BottomGridLine", t::DATA_GRID_ROW),
                ("PART_RightGridLine", t::DATA_GRID_CELL),
            ];
            let is_hidden = hidden.into_iter().any(|(name, owner)| part_of(name, owner).is_some());
            is_hidden.then_some(Value::Bool(false))
        }
        _ => None,
    }
}

/// Construit ce qu'un element doit contenir avant d'etre mesure.
pub(crate) fn apply_template(tree: &mut Tree, id: ElementId) {
    let result = if tree.is_a(id, t::TEMPLATED_CONTROL) {
        apply_control_template(tree, id)
    } else if tree.is_a(id, t::CONTENT_PRESENTER) {
        present_content(tree, id)
    } else if tree.is_a(id, t::ITEMS_PRESENTER) {
        present_items(tree, id)
    } else if tree.is_a(id, t::VIEWBOX) {
        wrap_viewbox_child(tree, id);
        Ok(())
    } else {
        Ok(())
    };
    // Un gabarit fautif laisse le controle vide, et l'erreur est a la disposition de l'application.
    if let Err(error) = result {
        tree.ui().clone().report_error(error);
    }
}

fn apply_control_template(tree: &mut Tree, id: ElementId) -> Result<(), LoadError> {
    let template = match tree.value(id, p::TEMPLATE) {
        Value::Template(template) => Some(template),
        _ if tree.is_a(id, t::CONTENT_CONTROL) => tree.ui().content_template(),
        _ => None,
    };
    let applied = &tree.element(id).applied_template;
    let same = match (applied, &template) {
        (Some(old), Some(new)) => Rc::ptr_eq(old, new),
        (None, None) => true,
        _ => false,
    };
    if same {
        return Ok(());
    }
    for child in tree.element(id).visual_children.clone() {
        tree.remove(child);
    }
    tree.element_mut(id).applied_template = template.clone();
    let Some(template) = template else { return Ok(()) };
    if let Some(root) = loader::build_template(tree, &template, Some(id))? {
        tree.set_logical_parent(root, id);
        tree.add_visual(id, root);
        if tree.is_a(id, t::SCROLL_VIEWER) {
            connect_scroll_viewer(tree, id, root);
        } else if tree.is_a(id, t::NUMERIC_UP_DOWN) || tree.is_a(id, t::BUTTON_SPINNER) {
            tree.number_template_changed(id);
        } else if tree.is_a(id, t::CALENDAR_ITEM) || tree.is_a(id, t::CALENDAR_DATE_PICKER) {
            tree.calendar_template_changed(id);
        } else if tree.is_a(id, t::DATA_GRID) {
            tree.grid_template_changed(id);
        }
    }
    Ok(())
}

/// Liaisons que `ScrollContentPresenter` et `ScrollBar` posent eux-memes vers leur `ScrollViewer`.
fn connect_scroll_viewer(tree: &mut Tree, viewer: ElementId, root: ElementId) {
    let bind = |tree: &mut Tree, id: ElementId, property: PropertyId, path: &[&str]| {
        if !tree.is_set(id, property) {
            let binding = Binding {
                source: BindingSource::TemplatedParent,
                path: path.iter().map(|segment| Rc::from(*segment)).collect(),
                ..Binding::default()
            };
            tree.set_template_value(id, property, Source::Binding(Rc::new(binding)));
        }
    };
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        pending.extend(&tree.element(id).visual_children);
        if tree.element(id).templated_parent != Some(viewer) {
            continue;
        }
        if tree.is_a(id, t::SCROLL_CONTENT_PRESENTER) {
            bind(tree, id, p::CAN_HORIZONTALLY_SCROLL, &["CanHorizontallyScroll"]);
            bind(tree, id, p::CAN_VERTICALLY_SCROLL, &["CanVerticallyScroll"]);
            bind(tree, id, p::OFFSET, &["Offset"]);
            bind(tree, id, p::CONTENT, &["Content"]);
        } else if tree.is_a(id, t::SCROLL_BAR) {
            let vertical = tree.enumeration(id, p::RANGE_ORIENTATION) == 1;
            let (axis, visibility) = if vertical {
                ("Y", "VerticalScrollBarVisibility")
            } else {
                ("X", "HorizontalScrollBarVisibility")
            };
            bind(tree, id, p::MAXIMUM, &["ScrollBarMaximum", axis]);
            bind(tree, id, p::RANGE_VALUE, &["Offset", axis]);
            bind(tree, id, p::VIEWPORT_SIZE, &["Viewport", axis]);
            bind(tree, id, p::SCROLL_BAR_VISIBILITY, &[visibility]);
            bind(tree, id, p::SCROLL_BAR_ALLOW_AUTO_HIDE, &["AllowAutoHide"]);
        }
    }
}

/// Un `Viewbox` met son enfant dans un conteneur, qui porte la mise a l'echelle.
fn wrap_viewbox_child(tree: &mut Tree, id: ElementId) {
    let container = match tree.element(id).visual_children.first() {
        Some(child) if tree.is_a(*child, t::VIEWBOX_CONTAINER) => *child,
        _ => {
            let container = tree.create(t::VIEWBOX_CONTAINER);
            tree.set_logical_parent(container, id);
            container
        }
    };
    let Some(child) = tree.value(id, p::CHILD).as_element().filter(|child| tree.get(*child).is_some()) else {
        return;
    };
    if tree.element(child).visual_parent != Some(container) {
        tree.add_visual(container, child);
        tree.add_visual(id, container);
    }
}

/// Gabarit d'une donnee (`FindDataTemplate`) : celui du controle s'il convient, sinon le premier qui convient parmi ceux de ses parents.
fn find_data_template(tree: &Tree, id: ElementId, content: &Value, own: &Value) -> Option<Rc<Template>> {
    if let Value::Template(template) = own
        && template.matches(content)
    {
        return Some(template.clone());
    }
    let Value::Data(_) = content else { return None };
    std::iter::once(id)
        .chain(tree.logical_ancestors(id))
        .flat_map(|host| &tree.element(host).data_templates)
        .find(|template| template.matches(content))
        .cloned()
}

/// `ContentPresenter.UpdateChild`.
fn present_content(tree: &mut Tree, id: ElementId) -> Result<(), LoadError> {
    let content = tree.value(id, p::CONTENT);
    let template = tree.value(id, p::CONTENT_TEMPLATE);
    let presented = tree.element(id).presented.as_ref();
    if presented.is_some_and(|p| p.content == content && p.template == template) {
        return Ok(());
    }
    let data_template = find_data_template(tree, id, &content, &template);
    // Le meme gabarit montre une autre donnee sans se reconstruire (`IRecyclingDataTemplate`).
    if let Some(presented) = &mut tree.element_mut(id).presented
        && let (Some(old), Some(new)) = (&presented.used, &data_template)
        && Rc::ptr_eq(old, new)
    {
        presented.content = content.clone();
        presented.template = template;
        tree.update_value(id, p::DATA_CONTEXT, content);
        return Ok(());
    }
    let view = content.as_data().and_then(|data| tree.ui().view_of(data.type_name()));
    let is_plain =
        data_template.is_none() && view.is_none() && !content.is_null() && !matches!(content, Value::Element(_) | Value::Template(_));
    // Un texte en remplace un autre sans que son `TextBlock` change (`FuncDataTemplate.Default`).
    if let Some(presented) = &mut tree.element_mut(id).presented
        && let Some(text) = presented.text.filter(|_| is_plain)
    {
        presented.content = content.clone();
        presented.template = template;
        tree.set_value(text, p::TEXT, Source::Value(Value::text(&content.display())));
        tree.update_value(id, p::DATA_CONTEXT, content);
        return Ok(());
    }
    clear_presented(tree, id);
    let element = content.as_element().filter(|element| tree.get(*element).is_some());
    let generated = element.is_none() || data_template.is_some();
    tree.element_mut(id).presented = Some(Presented {
        content: content.clone(),
        template,
        used: data_template.clone(),
        generated,
        text: None,
        containers: Vec::new(),
    });
    if generated && !content.is_null() {
        tree.update_value(id, p::DATA_CONTEXT, content.clone());
    } else {
        tree.clear_value(id, p::DATA_CONTEXT);
    }
    let child = match (element, data_template) {
        // `<Setter Property="Content"><Template>` : le style donne de quoi construire un contenu.
        _ if matches!(content, Value::Template(_)) => match &content {
            Value::Template(template) => build(tree, template)?,
            _ => None,
        },
        (_, Some(template)) => build(tree, &template)?,
        (Some(element), None) => Some(element),
        (None, None) if content.is_null() => None,
        (None, None) => match view {
            Some(uri) => Some(loader::load_view(tree, &uri)?),
            None => {
                let kind = if tree.bool(id, p::RECOGNIZES_ACCESS_KEY) {
                    t::ACCESS_TEXT
                } else {
                    t::TEXT_BLOCK
                };
                let text = tree.create(kind);
                tree.set_value(text, p::TEXT, Source::Value(Value::text(&content.display())));
                if let Some(presented) = &mut tree.element_mut(id).presented {
                    presented.text = Some(text);
                }
                Some(text)
            }
        },
    };
    let Some(child) = child else { return Ok(()) };
    // Le controle qui recoit le contenu en est le parent logique, comme si le presentateur n'existait pas.
    let host = tree.element(id).templated_parent.filter(|host| {
        let name = tree.element(id).name.as_deref();
        tree.is_a(*host, t::CONTENT_CONTROL)
            && (name == Some("PART_ContentPresenter")
                || name == Some("PART_HeaderPresenter") && tree.is_a(*host, t::HEADERED_CONTENT_CONTROL))
    });
    let parent = host.unwrap_or(id);
    if generated || tree.element(child).logical_parent.is_none() {
        tree.add_logical(parent, child);
    }
    tree.set_inheritance_parent(child, id);
    tree.add_visual(id, child);
    Ok(())
}

fn build(tree: &mut Tree, template: &Template) -> Result<Option<ElementId>, LoadError> {
    loader::build_template(tree, template, None)
}

/// Retire l'enfant d'un presentateur : supprime s'il l'avait cree, seulement detache sinon.
fn clear_presented(tree: &mut Tree, id: ElementId) {
    let generated = tree.element_mut(id).presented.take().is_some_and(|p| p.generated);
    for child in tree.element(id).visual_children.clone() {
        if generated {
            tree.remove(child);
        } else {
            tree.detach_visual(child);
        }
    }
}

/// Panneau et conteneurs d'un `ItemsPresenter`.
fn present_items(tree: &mut Tree, id: ElementId) -> Result<(), LoadError> {
    let Some(owner) = tree
        .element(id)
        .templated_parent
        .filter(|owner| tree.is_a(*owner, t::ITEMS_CONTROL))
    else {
        return Ok(());
    };
    let template = tree.value(owner, p::ITEMS_PANEL);
    if tree.element(id).presented.as_ref().is_some_and(|p| p.template == template)
        && let Some(panel) = tree.element(id).visual_children.first().copied()
    {
        update_containers(tree, id, owner, panel);
        return Ok(());
    }
    if let Some(panel) = tree.element(id).visual_children.first().copied() {
        for container in tree.element(panel).visual_children.clone() {
            recycle_container(tree, container);
        }
    }
    clear_presented(tree, id);
    tree.element_mut(id).presented = Some(Presented {
        content: Value::Null,
        template: template.clone(),
        used: None,
        generated: true,
        text: None,
        containers: Vec::new(),
    });
    let panel = match &template {
        Value::Template(template) => build(tree, template)?,
        _ => None,
    };
    let panel = panel.unwrap_or_else(|| {
        let is = |list| tree.is_a(owner, list);
        let kind = if is(t::LIST_BOX) || is(t::COMBO_BOX) {
            t::VIRTUALIZING_STACK_PANEL
        } else if is(t::TAB_CONTROL) {
            t::WRAP_PANEL
        } else {
            t::STACK_PANEL
        };
        tree.create(kind)
    });
    tree.element_mut(panel).templated_parent = Some(owner);
    tree.add_child(id, panel);
    // Une pile virtualisee construit elle-meme ses conteneurs, quand elle est mesuree.
    if tree.is_a(panel, t::VIRTUALIZING_STACK_PANEL) {
        tree.add_virtual_stack(panel);
        return Ok(());
    }
    update_containers(tree, id, owner, panel);
    Ok(())
}

/// Accorde les conteneurs a la liste : ceux des elements gardes restent, avec leur etat ; seuls les autres sont construits ou retires.
fn update_containers(tree: &mut Tree, presenter: ElementId, owner: ElementId, panel: ElementId) {
    if tree.is_a(panel, t::VIRTUALIZING_STACK_PANEL) {
        return;
    }
    let items = items(tree, owner);
    let Some(presented) = &mut tree.element_mut(presenter).presented else {
        return;
    };
    if presented.content == Value::List(items.clone()) {
        return;
    }
    presented.content = Value::List(items.clone());
    let old = std::mem::take(&mut presented.containers);
    let mut old: Vec<Option<(Value, ElementId)>> = old.into_iter().map(Some).collect();
    let kept = keep(&items, &mut old);
    for (_, container) in old.into_iter().flatten() {
        recycle_container(tree, container);
    }
    let containers: Vec<(Value, ElementId)> = std::iter::zip(items.iter(), kept)
        .enumerate()
        .map(|(index, (item, kept))| {
            let container = match kept {
                Some(container) => {
                    tree.set_item_index(container, index);
                    container
                }
                None => realize_container(tree, owner, panel, index, item),
            };
            (item.clone(), container)
        })
        .collect();
    let order: Vec<ElementId> = containers.iter().map(|(_, container)| *container).collect();
    tree.sort_visual(panel, &order);
    if let Some(presented) = &mut tree.element_mut(presenter).presented {
        presented.containers = containers;
    }
}

/// Ancien conteneur de chaque element, retire de `old`. Un ajout, un retrait ou un deplacement ne parcourt la liste qu'une fois.
fn keep(items: &[Value], old: &mut [Option<(Value, ElementId)>]) -> Vec<Option<ElementId>> {
    let mut next = 0;
    let mut take = |item: &Value| {
        let is_same = |slot: &Option<(Value, ElementId)>| slot.as_ref().is_some_and(|(value, _)| value == item);
        let after = old.iter().skip(next).position(is_same).map(|index| index + next);
        let index = after.or_else(|| old.iter().take(next).position(is_same))?;
        if Some(index) == after {
            next = index + 1;
        }
        old[index].take().map(|(_, container)| container)
    };
    // Une valeur simple (texte, nombre) n'a pas d'identite : a rang different, son conteneur est refait comme dans Avalonia, sans effet visible.
    items.iter().map(&mut take).collect()
}

/// Vrai si un element de la liste s'y place tel quel, sans conteneur.
fn is_own_container(tree: &Tree, element: ElementId, container_type: Option<TypeId>) -> bool {
    tree.is_a(element, container_type.unwrap_or(t::CONTROL)) || container_type == Some(t::MENU_ITEM) && tree.is_a(element, t::SEPARATOR)
}

/// Construit le conteneur d'un element de liste et l'ajoute au panneau.
pub(crate) fn realize_container(tree: &mut Tree, owner: ElementId, panel: ElementId, index: usize, item: &Value) -> ElementId {
    let container_type = container_type(tree, owner);
    let own = item.as_element().filter(|element| is_own_container(tree, *element, container_type));
    let container = own.unwrap_or_else(|| {
        let container = tree.create(container_type.unwrap_or(t::CONTENT_PRESENTER));
        if container_type != Some(t::MENU_ITEM) {
            tree.set_value(container, p::CONTENT, Source::Value(item.clone()));
            let template = tree.value(owner, p::ITEM_TEMPLATE);
            if !template.is_null() {
                tree.set_value(container, p::CONTENT_TEMPLATE, Source::Value(template));
            }
        }
        if item.as_element().is_none() {
            tree.set_value(container, p::DATA_CONTEXT, Source::Value(item.clone()));
        }
        container
    });
    let theme = tree.value(owner, p::ITEM_CONTAINER_THEME);
    if !theme.is_null() && !tree.is_set(container, p::THEME) {
        tree.set_value(container, p::THEME, Source::Value(theme));
    }
    tree.set_item_index(container, index);
    tree.add_logical(owner, container);
    tree.add_visual(panel, container);
    tree.container_realized(owner, container, index);
    if own.is_none() && container_type == Some(t::MENU_ITEM) {
        // Le theme des entrees peut deja donner leur intitule (`ItemContainerTheme`) : il l'emporte.
        for (property, value) in [
            (p::HEADER, item.clone()),
            (p::ITEMS_HEADER_TEMPLATE, tree.value(owner, p::ITEM_TEMPLATE)),
        ] {
            if !value.is_null() && !tree.is_set(container, property) {
                tree.set_value(container, property, Source::Value(value));
            }
        }
    }
    container
}

/// Retire du panneau le conteneur d'un element sorti de la partie visible. Un conteneur ecrit dans le fichier reste dans l'arbre logique.
pub(crate) fn recycle_container(tree: &mut Tree, container: ElementId) {
    if tree.element(container).name_scope.is_some() {
        tree.detach_visual(container);
    } else {
        tree.remove(container);
    }
}

/// Type des conteneurs d'une liste ; `None` si chaque element s'y place tel quel.
fn container_type(tree: &Tree, owner: ElementId) -> Option<TypeId> {
    [
        (t::LIST_BOX, t::LIST_BOX_ITEM),
        (t::COMBO_BOX, t::COMBO_BOX_ITEM),
        (t::TAB_CONTROL, t::TAB_ITEM),
        (t::MENU_BASE, t::MENU_ITEM),
        (t::MENU_ITEM, t::MENU_ITEM),
    ]
    .into_iter()
    .find(|(list, _)| tree.is_a(owner, *list))
    .map(|(_, container)| container)
}

/// Partie d'un controle que le cadre du focus entoure (`GetTemplateFocusTarget`) : lui-meme, sauf avis contraire de son gabarit.
pub(crate) fn focus_target(tree: &Tree, id: ElementId) -> ElementId {
    let mut pending = tree.element(id).visual_children.clone();
    while let Some(part) = pending.pop() {
        if tree.element(part).templated_parent != Some(id) {
            continue;
        }
        if tree.bool(part, p::IS_TEMPLATE_FOCUS_TARGET) {
            return part;
        }
        pending.extend(&tree.element(part).visual_children);
    }
    id
}

/// Construit le cadre du focus d'un controle autour de `target`, dans la couche de sa fenetre. `None` si le controle n'en veut pas.
pub(crate) fn show_focus_adorner(tree: &mut Tree, id: ElementId, target: ElementId) -> Result<Option<ElementId>, LoadError> {
    let Some(layer) = tree.layer(id, t::ADORNER_LAYER) else {
        return Ok(None);
    };
    let template = if tree.is_set(id, p::FOCUS_ADORNER) {
        tree.value(id, p::FOCUS_ADORNER)
    } else {
        tree.value(layer, p::DEFAULT_FOCUS_ADORNER)
    };
    let Value::Template(template) = template else { return Ok(None) };
    let Some(adorner) = loader::build_template(tree, &template, None)? else {
        return Ok(None);
    };
    tree.set_value(adorner, p::ADORNED_ELEMENT, Source::Value(Value::Element(target)));
    tree.set_value(adorner, p::IS_HIT_TEST_VISIBLE, Source::Value(Value::Bool(false)));
    tree.add_child(layer, adorner);
    Ok(Some(adorner))
}

/// Lettre soulignee d'un intitule, en majuscule : celle qui suit un `_` simple.
pub(crate) fn access_key(tree: &Tree, id: ElementId) -> Option<char> {
    let text = tree.value(id, p::TEXT);
    let mut chars = text.as_text()?.chars();
    while let Some(c) = chars.next() {
        if c == '_' {
            let next = chars.next()?;
            if next != '_' {
                return next.to_uppercase().next();
            }
        }
    }
    None
}
