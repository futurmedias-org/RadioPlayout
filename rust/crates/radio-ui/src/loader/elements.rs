//! Construction de l'arbre : un element par objet du fichier, avec ses attributs, ses elements de propriete et son contenu.

use std::rc::Rc;

use super::{
    FileContext, LoadError, is_ignored,
    markup::MarkupReader,
    objects::{build_content, on_demand, text_of},
    shared,
    styles::{load_resources, load_styles},
};
use crate::{
    input::{Gesture, KeyBinding},
    registry::{PropertyId, TypeId, properties as p, types as t},
    style::{ResourceDictionary, Scope, StyleSheet, Template},
    tree::{ElementId, Source, Tree},
    ui::Ui,
    value::{Kind, Value},
    views,
    xaml::{MarkupValue, XAML_NS, XamlAttribute, XamlName, XamlNode, XamlObject, XamlProperty, XamlValue},
};

/// Proprietes qui portent un menu, une bulle ou une fenetre volante : leur contenu n'est construit qu'a l'ouverture.
const ON_DEMAND: &[PropertyId] = &[p::TOOL_TIP, p::CONTEXT_MENU, p::CONTEXT_FLYOUT, p::BUTTON_FLYOUT];

/// Ce qui entoure un element en construction.
struct Environment {
    context: Rc<FileContext>,
    scope: Scope,
    /// Controle dont le gabarit est en construction.
    templated_parent: Option<ElementId>,
    /// Element qui porte les noms ; l'element construit lui-meme s'il est la racine.
    name_scope: Option<ElementId>,
    /// Les valeurs d'un gabarit de controle cedent devant les declencheurs de style.
    template_priority: bool,
}

/// Construit la vue d'un fichier. Rend sa racine, sans parent.
pub fn load_view(tree: &mut Tree, uri: &str) -> Result<ElementId, LoadError> {
    let (object, context) = tree.ui().file(uri)?;
    let environment = Environment {
        context,
        scope: Scope::default(),
        templated_parent: None,
        name_scope: None,
        template_priority: false,
    };
    environment.element(tree, &object)
}

/// Construit un gabarit : `parent` est le controle qu'il habille, ou `None` pour un gabarit de donnees ou de panneau.
pub fn build_template(tree: &mut Tree, template: &Template, parent: Option<ElementId>) -> Result<Option<ElementId>, LoadError> {
    let Some(content) = &template.content else { return Ok(None) };
    let environment = Environment {
        context: template.context.clone(),
        scope: template.scope.clone(),
        templated_parent: parent,
        name_scope: None,
        template_priority: parent.is_some(),
    };
    environment.element(tree, content).map(Some)
}

/// Construit ce qu'un controle ouvre a la demande : menu, fenetre volante, bulle. Il voit les noms du fichier ou il est ecrit.
pub fn build_for(tree: &mut Tree, template: &Template, host: ElementId) -> Result<Option<ElementId>, LoadError> {
    let Some(content) = &template.content else { return Ok(None) };
    let environment = Environment {
        context: template.context.clone(),
        scope: template.scope.clone(),
        templated_parent: None,
        name_scope: tree.element(host).name_scope,
        template_priority: false,
    };
    environment.element(tree, content).map(Some)
}

impl Environment {
    fn error(&self, line: u32, message: impl Into<String>) -> LoadError {
        LoadError::new(&self.context, line, message)
    }

    fn element(&self, tree: &mut Tree, object: &XamlObject) -> Result<ElementId, LoadError> {
        let ui = tree.ui().clone();
        // La racine d'une vue est du type de sa classe : `x:Class` l'emporte sur le nom de l'element.
        let own_class = object.directive("Class").and_then(|class| class.rsplit_once('.'));
        let type_id = own_class
            .and_then(|(namespace, name)| ui.registry().find_exact_type(namespace, name))
            .or_else(|| ui.registry().find_type(&object.name.namespace, &object.name.local))
            .ok_or_else(|| self.error(object.line, format!("type « {} » inconnu", object.name.local)))?;
        let id = tree.create(type_id);
        let inner = Self {
            context: self.context.clone(),
            scope: self.scope.clone(),
            templated_parent: self.templated_parent,
            name_scope: Some(self.name_scope.unwrap_or(id)),
            template_priority: self.template_priority,
        };
        let element = tree.element_mut(id);
        element.templated_parent = self.templated_parent;
        element.name_scope = inner.name_scope;

        // Une vue de l'application se charge d'abord elle-meme : ce qui est ecrit ici s'y ajoute.
        let info = ui.registry().type_info(type_id);
        let class = format!("{}.{}", info.namespace, info.name);
        if object.directive("Class") != Some(&*class)
            && let Some(uri) = ui.view(&class)
        {
            let (view, context) = ui.file(&uri)?;
            let view_environment = Self {
                context,
                scope: Scope::default(),
                templated_parent: None,
                name_scope: Some(id),
                template_priority: false,
            };
            view_environment.fill(tree, &ui, id, type_id, &view)?;
        }
        inner.fill(tree, &ui, id, type_id, object)?;
        if own_class.is_some() || ui.view(&class).is_some() {
            tree.add_view(id);
            views::opened(tree, id)?;
        }
        Ok(id)
    }

    /// Applique a un element ce que son objet decrit.
    fn fill(&self, tree: &mut Tree, ui: &Rc<Ui>, id: ElementId, type_id: TypeId, object: &XamlObject) -> Result<(), LoadError> {
        let mut environment = Self {
            context: self.context.clone(),
            scope: self.scope.clone(),
            ..*self
        };
        // Les ressources d'abord : tout le reste peut les citer.
        for property in object.properties.iter().filter(|property| property.name.local == "Resources") {
            let dictionary = Rc::new(ResourceDictionary::default());
            load_resources(ui, &dictionary, &property.content, &self.context)?;
            environment.scope = environment.scope.inside(dictionary.clone());
            tree.element_mut(id).resources = Some(dictionary);
        }
        for property in object.properties.iter().filter(|property| property.name.local == "Styles") {
            let mut sheet = StyleSheet::default();
            for node in &property.content {
                if let XamlNode::Object(style) = node {
                    load_styles(ui, &mut sheet, style, &self.context, &environment.scope)?;
                }
            }
            tree.element_mut(id).styles = Some(Rc::new(sheet));
        }
        for attribute in &object.attributes {
            environment.attribute(tree, ui, id, type_id, attribute, object.line)?;
        }
        for property in &object.properties {
            if !matches!(property.name.local.as_str(), "Resources" | "Styles") && !is_ignored(&property.name) {
                environment.property_element(tree, ui, id, type_id, property)?;
            }
        }
        if !object.content.is_empty() {
            environment.content(tree, ui, id, type_id, object)?;
        }
        Ok(())
    }

    fn reader<'a>(&'a self, ui: &'a Ui, line: u32) -> MarkupReader<'a> {
        MarkupReader {
            registry: ui.registry(),
            context: &self.context,
            scope: &self.scope,
            line,
        }
    }

    fn attribute(
        &self,
        tree: &mut Tree,
        ui: &Rc<Ui>,
        id: ElementId,
        type_id: TypeId,
        attribute: &XamlAttribute,
        line: u32,
    ) -> Result<(), LoadError> {
        let name = &attribute.name;
        if name.namespace == XAML_NS {
            if let ("Name", XamlValue::Text(text)) = (name.local.as_str(), &attribute.value) {
                tree.set_name(id, text, self.name_scope.unwrap_or(id));
            }
            return Ok(());
        }
        if is_ignored(name) {
            return Ok(());
        }
        match (name.owner.as_deref(), name.local.as_str(), &attribute.value) {
            (None, "Name", XamlValue::Text(text)) => {
                tree.set_name(id, text, self.name_scope.unwrap_or(id));
                return Ok(());
            }
            (None, "Classes", XamlValue::Text(text)) => {
                for class in text.split_whitespace() {
                    tree.set_class(id, class, true);
                }
                return Ok(());
            }
            (Some("Classes"), class, value) => return self.class(tree, ui, id, class, value, line),
            _ => {}
        }
        let Some(property) = self.find(ui, type_id, name) else {
            if ui.registry().is_event(type_id, &name.local) {
                if let XamlValue::Text(handler) = &attribute.value {
                    let method = match &self.context.class {
                        Some(class) => format!("{class}.{handler}"),
                        None => handler.clone(),
                    };
                    tree.element_mut(id).events.push((name.local.as_str().into(), method.into()));
                }
                return Ok(());
            }
            return Err(self.unknown(ui, type_id, name, line));
        };
        let source = self
            .reader(ui, line)
            .attribute(&attribute.value, &ui.registry().property(property).kind)?;
        self.set(tree, id, property, source);
        Ok(())
    }

    fn unknown(&self, ui: &Ui, type_id: TypeId, name: &XamlName, line: u32) -> LoadError {
        let owner = name.owner.as_deref().unwrap_or(&ui.registry().type_info(type_id).name);
        self.error(line, format!("propriété « {owner}.{} » inconnue", name.local))
    }

    /// `Classes.selected="{Binding EstChoisi}"`.
    fn class(&self, tree: &mut Tree, ui: &Ui, id: ElementId, class: &str, value: &XamlValue, line: u32) -> Result<(), LoadError> {
        match self.reader(ui, line).attribute(value, &Kind::Bool)? {
            Source::Value(value) => tree.set_class(id, class, value == Value::Bool(true)),
            Source::Binding(binding) => {
                tree.element_mut(id).class_bindings.push((class.into(), binding));
            }
            Source::Resource { .. } => return Err(self.error(line, "une classe ne peut pas venir d'une ressource")),
        }
        Ok(())
    }

    fn find(&self, ui: &Ui, type_id: TypeId, name: &XamlName) -> Option<PropertyId> {
        let registry = ui.registry();
        let owner = match &name.owner {
            Some(owner) => registry.find_type(&name.namespace, owner)?,
            None => type_id,
        };
        registry
            .find_property(owner, &name.local)
            .or_else(|| registry.find_property(type_id, &name.local))
    }

    fn set(&self, tree: &mut Tree, id: ElementId, property: PropertyId, source: Source) {
        if self.template_priority {
            tree.set_template_value(id, property, source);
        } else {
            tree.set_value(id, property, source);
        }
    }

    fn property_element(
        &self,
        tree: &mut Tree,
        ui: &Rc<Ui>,
        id: ElementId,
        type_id: TypeId,
        element: &XamlProperty,
    ) -> Result<(), LoadError> {
        match self.find(ui, type_id, &element.name) {
            _ if element.name.local == "DataTemplates" => {
                for node in &element.content {
                    if let XamlNode::Object(object) = node
                        && !is_ignored(&object.name)
                        && let Source::Value(Value::Template(template)) =
                            super::build_value(ui, &shared(object), &self.context, &self.scope)?
                    {
                        tree.element_mut(id).data_templates.push(template);
                    }
                }
                Ok(())
            }
            // Une couche de la fenetre, que son gestionnaire cree lui-meme.
            Some(_) if element.name.local == "ChromeOverlayLayer" => {
                let layer = tree.create(t::CHROME_OVERLAY_LAYER);
                tree.element_mut(layer).templated_parent = self.templated_parent;
                // `VisualLayerManager.ChromeZIndex` : au-dessus du contenu.
                tree.set_value(layer, p::Z_INDEX, Source::Value(Value::Int(i64::from(i32::MAX) - 99)));
                tree.add_child(id, layer);
                for node in &element.content {
                    if let XamlNode::Object(object) = node {
                        let child = self.element(tree, object)?;
                        tree.add_child(layer, child);
                    }
                }
                Ok(())
            }
            _ if element.name.local == "KeyBindings" => {
                for object in element.content.iter().filter_map(XamlNode::as_object) {
                    if object.name.local == "KeyBinding" {
                        let binding = self.key_binding(ui, object)?;
                        tree.element_mut(id).key_bindings.push(binding);
                    }
                }
                Ok(())
            }
            Some(property) => self.assign(tree, ui, id, property, &element.content, element.line),
            // Collections sans propriete enregistree, dont l'application ne se sert pas.
            None => Ok(()),
        }
    }

    /// `<KeyBinding Gesture="Enter" Command="{Binding LoginCommand}"/>`.
    fn key_binding(&self, ui: &Ui, object: &XamlObject) -> Result<KeyBinding, LoadError> {
        let reader = self.reader(ui, object.line);
        let source = |name: &str| object.attribute(name).map(|value| reader.attribute(value, &Kind::Any)).transpose();
        let gesture = match object.attribute("Gesture") {
            Some(XamlValue::Text(text)) => Some(text.as_str()),
            Some(XamlValue::Markup(markup)) => match markup.positional.first() {
                Some(MarkupValue::Text(text)) => Some(text.as_str()),
                _ => None,
            },
            None => None,
        };
        let gesture = gesture.and_then(Gesture::parse);
        Ok(KeyBinding {
            gesture: gesture.ok_or_else(|| self.error(object.line, "raccourci illisible"))?,
            command: source("Command")?.unwrap_or(Source::Value(Value::Null)),
            parameter: source("CommandParameter")?,
        })
    }

    /// Contenu direct d'un element : `<Border>...</Border>`.
    fn content(&self, tree: &mut Tree, ui: &Rc<Ui>, id: ElementId, type_id: TypeId, object: &XamlObject) -> Result<(), LoadError> {
        let registry = ui.registry();
        let name = registry.ancestry(type_id).find_map(|t| registry.type_info(t).content.clone());
        let mut property = name.and_then(|name| registry.find_property(type_id, &name));
        // Un texte seul dans un `TextBlock` est son texte, pas un morceau.
        if property == Some(p::INLINES) && text_of(&object.content).is_some() {
            property = Some(p::TEXT);
        }
        let property = property.ok_or_else(|| self.error(object.line, format!("« {} » n'a pas de contenu", object.name.local)))?;
        self.assign(tree, ui, id, property, &object.content, object.line)
    }

    /// Donne a une propriete ce qui est ecrit entre ses balises.
    fn assign(
        &self,
        tree: &mut Tree,
        ui: &Rc<Ui>,
        id: ElementId,
        property: PropertyId,
        content: &[XamlNode],
        line: u32,
    ) -> Result<(), LoadError> {
        let info = ui.registry().property(property);
        if ON_DEMAND.contains(&property)
            && let Some(object) = content
                .iter()
                .filter_map(XamlNode::as_object)
                .find(|object| !is_ignored(&object.name))
            && !matches!(
                object.name.local.as_str(),
                "StaticResource" | "DynamicResource" | "Binding" | "MultiBinding" | "String"
            )
        {
            let template = Rc::new(on_demand(object, &self.context, &self.scope));
            self.set(tree, id, property, Source::Value(Value::Template(template)));
            return Ok(());
        }
        let is_element = |object: &XamlObject| {
            ui.registry()
                .find_type(&object.name.namespace, &object.name.local)
                .is_some_and(|found| ui.registry().is_a(found, t::STYLED_ELEMENT) || ui.registry().is_a(found, t::DATA_GRID_COLUMN))
        };
        let holds_elements = match &info.kind {
            Kind::Element | Kind::Elements => true,
            Kind::Any => content.iter().any(|n| matches!(n, XamlNode::Object(o) if is_element(o))),
            _ => false,
        };
        if !holds_elements {
            let source = build_content(ui, content, &info.kind, &self.context, &self.scope, line)?;
            self.set(tree, id, property, source);
            return Ok(());
        }
        let mut values = Vec::new();
        let holds_inlines = property == p::INLINES || property == p::SPAN_INLINES;
        for (index, node) in content.iter().enumerate() {
            match node {
                XamlNode::Object(object) if is_ignored(&object.name) => {}
                XamlNode::Object(object) if is_element(object) => {
                    let child = self.element(tree, object)?;
                    attach(tree, id, property, child);
                    values.push(Value::Element(child));
                }
                XamlNode::Object(object) => {
                    let source = super::build_value(ui, &shared(object), &self.context, &self.scope)?;
                    if let Source::Value(value) = source {
                        values.push(value);
                    }
                }
                XamlNode::Text(_) | XamlNode::Blank if holds_inlines => {
                    // `LineBreak` efface les blancs qui le touchent.
                    let breaks = |node: Option<&XamlNode>| matches!(node, Some(XamlNode::Object(o)) if o.name.local == "LineBreak");
                    let mut text = if let XamlNode::Text(text) = node { text.as_str() } else { " " };
                    if index > 0 && breaks(content.get(index - 1)) {
                        text = text.trim_start();
                    }
                    if breaks(content.get(index + 1)) {
                        text = text.trim_end();
                    }
                    if text.is_empty() {
                        continue;
                    }
                    let run = tree.create(t::RUN);
                    tree.element_mut(run).templated_parent = self.templated_parent;
                    tree.element_mut(run).name_scope = self.name_scope;
                    tree.set_value(run, p::RUN_TEXT, Source::Value(Value::text(text)));
                    attach(tree, id, property, run);
                    values.push(Value::Element(run));
                }
                XamlNode::Text(text) => values.push(Value::text(text)),
                XamlNode::Blank => {}
            }
        }
        let value = if info.kind == Kind::Elements || property == p::GRID_COLUMNS {
            Value::List(values.into())
        } else if values.len() > 1 {
            return Err(self.error(line, format!("« {} » n'accepte qu'un seul élément", info.name)));
        } else {
            values.pop().unwrap_or(Value::Null)
        };
        self.set(tree, id, property, Source::Value(value));
        Ok(())
    }
}

/// Place un element construit pour une propriete : dans les deux arbres pour l'enfant d'un panneau ou d'un decorateur, dans l'arbre logique
/// pour un contenu, que son presentateur placera, et nulle part pour une valeur quelconque.
fn attach(tree: &mut Tree, id: ElementId, property: PropertyId, child: ElementId) {
    match property {
        p::CHILDREN | p::CHILD | p::TRACK_THUMB | p::TRACK_INCREASE_BUTTON | p::TRACK_DECREASE_BUTTON => tree.add_child(id, child),
        p::CONTENT
        | p::HEADER
        | p::POPUP_CHILD
        | p::ITEMS
        | p::FLYOUT_ITEMS
        | p::MENU_ICON
        | p::INLINES
        | p::SPAN_INLINES
        | p::GRID_COLUMNS => tree.add_logical(id, child),
        _ => {}
    }
}
