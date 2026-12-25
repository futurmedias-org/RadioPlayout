//! Feuilles de styles, dictionnaires de ressources et themes de controle.

use std::rc::Rc;

use super::{
    FileContext, FileNames, LoadError,
    markup::MarkupReader,
    objects::{build_content, property},
    shared,
};
use crate::{
    assets,
    registry::{PropertyId, Registry, TypeId, properties as p},
    style::{ControlTheme, Key, Nesting, ResourceDictionary, Rule, Scope, Selector, StyleSheet, type_key},
    tree::Source,
    ui::Ui,
    value::{Color, Matrix, Value, number},
    xaml::{MarkupValue, XAML_NS, XamlNode, XamlObject, XamlValue},
};

/// Couleur d'accent et nuances qu'Avalonia deduit quand le systeme n'en donne pas (`SystemAccentColors.cs`).
const ACCENT_COLORS: &[(&str, u32)] = &[
    ("SystemAccentColor", 0xff00_78d7),
    ("SystemAccentColorDark1", 0xff00_589e),
    ("SystemAccentColorDark2", 0xff00_4175),
    ("SystemAccentColorDark3", 0xff00_2542),
    ("SystemAccentColorLight1", 0xff26_9fff),
    ("SystemAccentColorLight2", 0xff64_bbff),
    ("SystemAccentColorLight3", 0xffa6_d8ff),
];

/// Cle d'une ressource : `x:Key`, ou le type vise par un theme.
fn key(object: &XamlObject, reader: &MarkupReader<'_>) -> Option<Key> {
    let attribute = object
        .attributes
        .iter()
        .find(|a| a.name.namespace == XAML_NS && a.name.local == "Key")?;
    match &attribute.value {
        XamlValue::Text(text) => Some(text.as_str().into()),
        XamlValue::Markup(markup) => reader.key(&MarkupValue::Markup(markup.clone())),
    }
}

/// Remplit un dictionnaire depuis un `<ResourceDictionary>`, ou depuis le contenu d'un `<X.Resources>`.
pub fn load_dictionary(
    ui: &Ui,
    dictionary: &Rc<ResourceDictionary>,
    object: &XamlObject,
    context: &Rc<FileContext>,
) -> Result<(), LoadError> {
    if let Some(merged) = property(object, "MergedDictionaries") {
        for node in &merged.content {
            if let XamlNode::Object(object) = node {
                dictionary.merge(included_dictionary(ui, object, context)?);
            }
        }
    }
    if let Some(themes) = property(object, "ThemeDictionaries") {
        for node in &themes.content {
            let XamlNode::Object(object) = node else { continue };
            let variant = object
                .directive("Key")
                .ok_or_else(|| LoadError::new(context, object.line, "« x:Key » attendu pour un thème"))?;
            dictionary.set_theme(variant, included_dictionary(ui, object, context)?);
        }
    }
    fill(ui, dictionary, &object.content, context)
}

fn fill(ui: &Ui, dictionary: &Rc<ResourceDictionary>, content: &[XamlNode], context: &Rc<FileContext>) -> Result<(), LoadError> {
    for node in content {
        let XamlNode::Object(object) = node else { continue };
        if super::is_ignored(&object.name) {
            continue;
        }
        let reader = MarkupReader {
            registry: ui.registry(),
            context,
            scope: &Scope::default(),
            line: object.line,
        };
        let key = key(object, &reader).or_else(|| match object.attribute("TargetType") {
            Some(XamlValue::Text(name)) if object.name.local == "ControlTheme" => Some(type_key(name)),
            _ => None,
        });
        match key {
            Some(key) => dictionary.defer(key, shared(object), context.clone()),
            None if object.name.local.ends_with("Include") || object.name.local == "ResourceDictionary" => {
                dictionary.merge(included_dictionary(ui, object, context)?);
            }
            None => return Err(LoadError::new(context, object.line, "« x:Key » attendu")),
        }
    }
    Ok(())
}

/// Dictionnaire ecrit sur place, ou inclus par `<ResourceInclude Source="..."/>`.
fn included_dictionary(ui: &Ui, object: &XamlObject, context: &Rc<FileContext>) -> Result<Rc<ResourceDictionary>, LoadError> {
    let dictionary = Rc::new(ResourceDictionary::default());
    match object.name.local.as_str() {
        "ResourceDictionary" => load_dictionary(ui, &dictionary, object, context)?,
        "ResourceInclude" | "MergeResourceInclude" => {
            let (object, context) = include(ui, object, context)?;
            load_dictionary(ui, &dictionary, &object, &context)?;
        }
        "SystemAccentColors" => {
            for (key, argb) in ACCENT_COLORS {
                dictionary.set(*key, Value::Color(Color::from_argb(*argb)));
            }
        }
        // Palettes choisies par l'application : celle-ci n'en choisit pas.
        "ColorPaletteResourcesCollection" => {}
        name => {
            return Err(LoadError::new(
                context,
                object.line,
                format!("« {name} » n'est pas un dictionnaire de ressources"),
            ));
        }
    }
    Ok(dictionary)
}

/// Fichier cite par `Source`.
fn include(ui: &Ui, object: &XamlObject, context: &Rc<FileContext>) -> Result<(Rc<XamlObject>, Rc<FileContext>), LoadError> {
    match object.attribute("Source") {
        Some(XamlValue::Text(source)) => ui.file(&assets::resolve(&context.uri, source)).map_err(|error| LoadError {
            message: format!("{} (demandé ligne {} de {})", error.message, object.line, context.uri),
            ..error
        }),
        _ => Err(LoadError::new(context, object.line, "« Source » attendu")),
    }
}

/// Ajoute a une feuille un `<Styles>`, un `<Style>` ou une inclusion.
pub fn load_styles(
    ui: &Ui,
    sheet: &mut StyleSheet,
    object: &XamlObject,
    context: &Rc<FileContext>,
    scope: &Scope,
) -> Result<(), LoadError> {
    match object.name.local.as_str() {
        "Styles" => {
            let dictionary = Rc::new(ResourceDictionary::default());
            if let Some(resources) = property(object, "Resources") {
                load_resources(ui, &dictionary, &resources.content, context)?;
            }
            let scope = scope.inside(dictionary.clone());
            sheet.resources.merge(dictionary);
            for child in object.objects() {
                load_styles(ui, sheet, child, context, &scope)?;
            }
        }
        "StyleInclude" => {
            let (object, context) = include(ui, object, context)?;
            load_styles(ui, sheet, &object, &context, scope)?;
        }
        "Style" => {
            let dictionary = Rc::new(ResourceDictionary::default());
            if let Some(resources) = property(object, "Resources") {
                load_resources(ui, &dictionary, &resources.content, context)?;
                sheet.resources.merge(dictionary.clone());
            }
            let loader = RuleLoader {
                ui,
                context,
                scope: &scope.inside(dictionary),
            };
            loader.style(object, None, &mut sheet.rules)?;
        }
        "FluentTheme" => {
            let (object, context) = ui.file(crate::ui::FLUENT_THEME)?;
            load_styles(ui, sheet, &object, &context, scope)?;
        }
        _ if super::is_ignored(&object.name) => {}
        name => {
            return Err(LoadError::new(context, object.line, format!("« {name} » n'est pas un style")));
        }
    }
    Ok(())
}

/// Contenu d'un `<X.Resources>` : des ressources, ou un seul `<ResourceDictionary>`.
pub fn load_resources(
    ui: &Ui,
    dictionary: &Rc<ResourceDictionary>,
    content: &[XamlNode],
    context: &Rc<FileContext>,
) -> Result<(), LoadError> {
    if let [XamlNode::Object(object)] = content
        && object.name.local == "ResourceDictionary"
        && object.directive("Key").is_none()
    {
        return load_dictionary(ui, dictionary, object, context);
    }
    fill(ui, dictionary, content, context)
}

/// `<ControlTheme TargetType="Button">`.
pub fn load_theme(ui: &Ui, object: &XamlObject, context: &Rc<FileContext>, scope: &Scope) -> Result<ControlTheme, LoadError> {
    let loader = RuleLoader { ui, context, scope };
    let reader = loader.reader(object.line);
    let name = match object.attribute("TargetType") {
        Some(XamlValue::Text(name)) => Some(name.clone()),
        Some(XamlValue::Markup(markup)) => match markup.positional.first() {
            Some(MarkupValue::Text(name)) => Some(name.clone()),
            _ => None,
        },
        None => None,
    };
    let target = name
        .and_then(|name| context.find_type(ui.registry(), &name))
        .ok_or_else(|| reader.error("type visé inconnu"))?;
    let mut rules = Vec::new();
    loader.rule(object, Some(Selector::theme(target)), Some(target), &mut rules)?;
    loader.children(object, &Rc::new(Nesting::Theme(target)), &mut rules)?;
    Ok(ControlTheme {
        target,
        based_on: None,
        rules,
    })
}

/// Cle du theme dont un theme herite.
pub fn based_on(object: &XamlObject, registry: &Registry, context: &FileContext, scope: &Scope) -> Option<Key> {
    let reader = MarkupReader {
        registry,
        context,
        scope,
        line: object.line,
    };
    match object.attribute("BasedOn")? {
        XamlValue::Markup(markup) => reader.key(markup.positional.first()?),
        XamlValue::Text(_) => None,
    }
}

struct RuleLoader<'a> {
    ui: &'a Ui,
    context: &'a Rc<FileContext>,
    scope: &'a Scope,
}

impl RuleLoader<'_> {
    fn reader(&self, line: u32) -> MarkupReader<'_> {
        MarkupReader {
            registry: self.ui.registry(),
            context: self.context,
            scope: self.scope,
            line,
        }
    }

    /// Un style, puis ses styles imbriques.
    fn style(&self, object: &XamlObject, nesting: Option<&Rc<Nesting>>, rules: &mut Vec<Rc<Rule>>) -> Result<(), LoadError> {
        let selector = match object.attribute("Selector") {
            Some(XamlValue::Text(text)) => {
                let names = FileNames {
                    context: self.context,
                    registry: self.ui.registry(),
                };
                let selector = Selector::parse(text, &names, nesting);
                Some(selector.map_err(|message| LoadError::new(self.context, object.line, message))?)
            }
            _ => None,
        };
        let target = selector.as_ref().and_then(Selector::target_type);
        self.rule(object, selector.clone(), target, rules)?;
        match selector {
            Some(selector) => self.children(object, &Rc::new(Nesting::Style(selector)), rules),
            None => Ok(()),
        }
    }

    fn children(&self, object: &XamlObject, nesting: &Rc<Nesting>, rules: &mut Vec<Rc<Rule>>) -> Result<(), LoadError> {
        for child in object.objects().filter(|o| o.name.local == "Style") {
            self.style(child, Some(nesting), rules)?;
        }
        Ok(())
    }

    /// Les accesseurs d'un style. D'une animation, seul l'etat final est garde : l'interface se comporte comme avec les mouvements reduits.
    fn rule(
        &self,
        object: &XamlObject,
        selector: Option<Selector>,
        target: Option<TypeId>,
        rules: &mut Vec<Rc<Rule>>,
    ) -> Result<(), LoadError> {
        let mut setters = Vec::new();
        for setter in object.objects().filter(|o| o.name.local == "Setter") {
            let reader = self.reader(setter.line);
            let Some(XamlValue::Text(name)) = setter.attribute("Property") else {
                return Err(reader.error("« Property » attendu"));
            };
            let property = self
                .context
                .find_property(self.ui.registry(), target, name)
                .ok_or_else(|| reader.error(format!("propriété « {name} » inconnue")))?;
            let kind = &self.ui.registry().property(property).kind;
            let source = match setter.attribute("Value") {
                Some(value) => reader.attribute(value, kind)?,
                None => {
                    let content = self::property(setter, "Value").map_or(&setter.content, |p| &p.content);
                    build_content(self.ui, content, kind, self.context, self.scope, setter.line)?
                }
            };
            setters.push((property, source));
        }
        if let Some(animations) = property(object, "Animations") {
            for node in &animations.content {
                if let XamlNode::Object(animation) = node {
                    setters.extend(self.final_rotation(animation)?);
                }
            }
        }
        if !setters.is_empty() {
            rules.push(Rc::new(Rule { selector, setters }));
        }
        Ok(())
    }

    /// Rotation laissee par une animation qui garde son dernier etat, seule forme utilisee par les themes (chevron d'`Expander`).
    fn final_rotation(&self, animation: &XamlObject) -> Result<Option<(PropertyId, Source)>, LoadError> {
        let text =
            |object: &XamlObject, name: &str, wanted: &str| matches!(object.attribute(name), Some(XamlValue::Text(text)) if text == wanted);
        if !text(animation, "FillMode", "Both") && !text(animation, "FillMode", "Forward") {
            return Ok(None);
        }
        let angle = animation
            .objects()
            .filter(|frame| text(frame, "Cue", "100%"))
            .flat_map(XamlObject::objects)
            .find(|setter| text(setter, "Property", "RotateTransform.Angle"));
        let Some((setter, XamlValue::Text(angle))) = angle.and_then(|setter| Some((setter, setter.attribute("Value")?))) else {
            return Ok(None);
        };
        let angle = number(angle).map_err(|error| self.reader(setter.line).error(error.to_string()))?;
        let rotation = Value::Transform(Matrix::rotation(angle.to_radians()));
        Ok(Some((p::RENDER_TRANSFORM, Source::Value(rotation))))
    }
}
