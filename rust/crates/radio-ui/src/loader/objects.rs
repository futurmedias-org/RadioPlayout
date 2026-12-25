//! Valeurs ecrites en element : ressources, contenu des accesseurs et des elements de propriete.

use std::rc::Rc;

use super::{FileContext, LoadError, markup::MarkupReader, shared, styles};
use crate::{
    style::{Scope, Template},
    tree::Source,
    ui::Ui,
    value::{Brush, Color, Easing, Geometry, GridDefinition, GridLength, Kind, Matrix, Point, Rect, Transition, Value, number, separated},
    xaml::{XamlName, XamlNode, XamlObject, XamlProperty, XamlValue},
};

/// Texte d'un objet simple : `<x:Double x:Key="...">12</x:Double>`.
pub fn text_of(content: &[XamlNode]) -> Option<&str> {
    match content {
        [] => Some(""),
        [XamlNode::Text(text)] => Some(text),
        _ => None,
    }
}

/// Type de donnee d'un gabarit : `x:DataType="vm:DeckViewModel"` ou `DataType="{x:Type vm:DeckViewModel}"`.
fn data_type(object: &XamlObject) -> Option<Rc<str>> {
    let local = |name: &str| Rc::from(name.rsplit(':').next().unwrap_or(name));
    let own = object.attribute("DataType").and_then(|value| match value {
        XamlValue::Text(name) => Some(local(name)),
        XamlValue::Markup(markup) => match markup.positional.first() {
            Some(crate::xaml::MarkupValue::Text(name)) => Some(local(name)),
            _ => None,
        },
    });
    own.or_else(|| object.directive("DataType").map(local))
}

/// Construit la valeur d'un objet. Un type qui n'est pas une valeur (menu, geste, format) est garde tel quel, pour les etages suivants.
pub fn build_value(ui: &Ui, object: &Rc<XamlObject>, context: &Rc<FileContext>, scope: &Scope) -> Result<Source, LoadError> {
    let reader = MarkupReader {
        registry: ui.registry(),
        context,
        scope,
        line: object.line,
    };
    let from_text = |kind: Kind| {
        let text = text_of(&object.content).ok_or_else(|| reader.error("texte attendu"))?;
        kind.parse(text).map(Source::Value).map_err(|e| reader.error(e.to_string()))
    };
    match object.name.local.as_str() {
        "Double" | "Single" => from_text(Kind::Double),
        "Int32" | "Int64" => from_text(Kind::Int),
        "Boolean" => from_text(Kind::Bool),
        "String" | "FontFamily" => from_text(Kind::Text),
        "Color" => from_text(Kind::Color),
        "Thickness" => from_text(Kind::Thickness),
        "CornerRadius" => from_text(Kind::CornerRadius),
        "BoxShadows" => from_text(Kind::BoxShadows),
        "GridLength" => from_text(Kind::GridLength),
        "TimeSpan" => from_text(Kind::Time),
        "StreamGeometry" | "PathGeometry" if object.properties.is_empty() => from_text(Kind::Geometry),
        "EllipseGeometry" | "RectangleGeometry" | "LineGeometry" => geometry(object, &reader).map(Source::Value),
        "TransformOperations" => from_text(Kind::Transform),
        "SolidColorBrush" => brush(object, &reader).map(Source::Value),
        "RotateTransform" | "ScaleTransform" | "TranslateTransform" => transform(object, &reader).map(Source::Value),
        "StaticResource" | "DynamicResource" => {
            let key = match object.attribute("ResourceKey") {
                Some(XamlValue::Text(key)) => key.as_str().into(),
                Some(XamlValue::Markup(markup)) => reader
                    .key(&crate::xaml::MarkupValue::Markup(markup.clone()))
                    .ok_or_else(|| reader.error("clé de ressource attendue"))?,
                None => return Err(reader.error("« ResourceKey » attendu")),
            };
            let scope = (object.name.local == "StaticResource").then(|| scope.clone());
            Ok(Source::Resource { key, scope })
        }
        "Binding" | "MultiBinding" => reader.binding_object(object).map(|b| Source::Binding(Rc::new(b))),
        "ControlTheme" => styles::load_theme(ui, object, context, scope).map(|theme| Source::Value(Value::Theme(Rc::new(theme)))),
        "ControlTemplate" | "DataTemplate" | "ItemsPanelTemplate" | "Template" | "FocusAdornerTemplate" => {
            Ok(Source::Value(Value::Template(Rc::new(Template {
                content: object.objects().find(|o| !super::is_ignored(&o.name)).map(shared),
                data_type: data_type(object),
                context: context.clone(),
                scope: scope.clone(),
            }))))
        }
        // Ce qui ne s'ouvre qu'a la demande se construit alors, pour chaque controle qui le porte.
        "ContextMenu" | "MenuFlyout" | "Flyout" | "ToolTip" => {
            Ok(Source::Value(Value::Template(Rc::new(on_demand(object, context, scope)))))
        }
        "Transitions" => transitions(ui, object, &reader).map(|all| Source::Value(Value::Transitions(all.into()))),
        name => match ui.registry().enumeration(name) {
            Some(table) => from_text(Kind::Enum(table)),
            None => Ok(Source::Value(Value::Object(object.clone()))),
        },
    }
}

/// Description d'un element construit plus tard, avec ce qu'il faut pour le lire.
pub fn on_demand(object: &XamlObject, context: &Rc<FileContext>, scope: &Scope) -> Template {
    Template {
        content: Some(shared(object)),
        data_type: None,
        context: context.clone(),
        scope: scope.clone(),
    }
}

/// Valeur d'un element de propriete ou d'un accesseur, donnee par ses enfants.
pub fn build_content(
    ui: &Ui,
    content: &[XamlNode],
    kind: &Kind,
    context: &Rc<FileContext>,
    scope: &Scope,
    line: u32,
) -> Result<Source, LoadError> {
    if let Some(text) = text_of(content) {
        return kind
            .parse(text)
            .map(Source::Value)
            .map_err(|e| LoadError::new(context, line, e.to_string()));
    }
    if *kind == Kind::GridDefinitions {
        return grid_definitions(ui, content, context, scope).map(|list| Source::Value(Value::GridDefinitions(list.into())));
    }
    let mut objects = content.iter().filter_map(|node| match node {
        XamlNode::Object(object) if !super::is_ignored(&object.name) => Some(object),
        _ => None,
    });
    match (objects.next(), objects.next()) {
        (Some(object), None) => {
            let source = build_value(ui, &shared(object), context, scope)?;
            Ok(match source {
                Source::Value(value) => Source::Value(kind.convert(value).unwrap_or(Value::Null)),
                source => source,
            })
        }
        (Some(_), Some(_)) => Ok(Source::Value(Value::Object(Rc::new(XamlObject {
            name: XamlName {
                namespace: String::new(),
                owner: None,
                local: "Collection".to_owned(),
            },
            attributes: Vec::new(),
            properties: Vec::new(),
            content: content.to_vec(),
            line,
        })))),
        (None, _) => Ok(Source::Value(Value::Null)),
    }
}

fn brush(object: &XamlObject, reader: &MarkupReader<'_>) -> Result<Value, LoadError> {
    let error = |e: crate::value::ParseError| reader.error(e.to_string());
    let opacity = match object.attribute("Opacity") {
        Some(XamlValue::Text(text)) => crate::value::number(text).map_err(error)?,
        _ => 1.0,
    };
    let color = match object.attribute("Color") {
        Some(XamlValue::Text(text)) => Color::parse(text).map_err(error)?,
        // La couleur est elle-meme une ressource : `ui` la resout, elle n'est donc jamais vue ici.
        Some(XamlValue::Markup(_)) => return Err(reader.error("couleur non résolue")),
        None => match text_of(&object.content) {
            Some("") | None => Color::TRANSPARENT,
            Some(text) => Color::parse(text).map_err(error)?,
        },
    };
    Ok(Value::Brush(Brush::with_opacity(color, opacity)))
}

fn transform(object: &XamlObject, reader: &MarkupReader<'_>) -> Result<Value, LoadError> {
    let number = |name: &str, default: f64| match object.attribute(name) {
        Some(XamlValue::Text(text)) => crate::value::number(text).map_err(|e| reader.error(e.to_string())),
        _ => Ok(default),
    };
    Ok(Value::Transform(match object.name.local.as_str() {
        "RotateTransform" => Matrix::rotation(number("Angle", 0.0)?.to_radians()),
        "ScaleTransform" => Matrix::scale(number("ScaleX", 1.0)?, number("ScaleY", 1.0)?),
        _ => Matrix::translation(number("X", 0.0)?, number("Y", 0.0)?),
    }))
}

/// Figure simple ecrite en element, avec des mesures fixes.
fn geometry(object: &XamlObject, reader: &MarkupReader<'_>) -> Result<Value, LoadError> {
    let numbers = |name: &str| match object.attribute(name) {
        Some(XamlValue::Text(text)) => separated(text)
            .map(number)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| reader.error(e.to_string())),
        _ => Ok(Vec::new()),
    };
    let one = |name| numbers(name).map(|values| values.first().copied().unwrap_or(0.0));
    let point = |name| {
        numbers(name).map(|values| {
            if let [x, y] = values[..] {
                Point::new(x, y)
            } else {
                Point::default()
            }
        })
    };
    let rect = match numbers("Rect")?[..] {
        [x, y, width, height] => Rect::new(x, y, width, height),
        [] => Rect::default(),
        _ => return Err(reader.error("rectangle illisible : quatre nombres attendus")),
    };
    Ok(Value::Geometry(match object.name.local.as_str() {
        "LineGeometry" => Geometry::line(point("StartPoint")?, point("EndPoint")?),
        "RectangleGeometry" => Geometry::rectangle(rect, one("RadiusX")?, one("RadiusY")?),
        _ if rect != Rect::default() => Geometry::ellipse(rect),
        _ => {
            let (center, x, y) = (point("Center")?, one("RadiusX")?, one("RadiusY")?);
            Geometry::ellipse(Rect::new(center.x - x, center.y - y, x * 2.0, y * 2.0))
        }
    }))
}

/// `<Transitions>` et ses transitions. Une duree donnee par une ressource est cherchee tout de suite : elle ne change pas.
fn transitions(ui: &Ui, object: &XamlObject, reader: &MarkupReader<'_>) -> Result<Vec<Transition>, LoadError> {
    let mut all = Vec::new();
    for transition in object.objects() {
        let Some(XamlValue::Text(property)) = transition.attribute("Property") else {
            return Err(reader.error("« Property » attendu"));
        };
        let time = |name: &str| -> Result<f64, LoadError> {
            let Some(value) = transition.attribute(name) else { return Ok(0.0) };
            let found = match reader.attribute(value, &Kind::Time)? {
                Source::Value(value) => Some(value),
                Source::Resource { key, scope } => scope.and_then(|scope| scope.find(&key, ui)).or_else(|| ui.find_resource(&key)),
                Source::Binding(_) => None,
            };
            let seconds = found.as_ref().and_then(Value::as_double);
            seconds.ok_or_else(|| reader.error(format!("« {name} » illisible")))
        };
        all.push(Transition {
            property: property.rsplit('.').next().unwrap_or(property).into(),
            delay: time("Delay")?,
            duration: time("Duration")?,
            easing: match transition.attribute("Easing") {
                Some(XamlValue::Text(name)) if name == "CubicEaseOut" => Easing::CubicEaseOut,
                _ => Easing::Linear,
            },
        });
    }
    Ok(all)
}

/// `<ColumnDefinition Width="*" MinWidth="80"/>`. Une longueur donnee par une ressource est cherchee tout de suite : elle ne change pas.
fn grid_definitions(ui: &Ui, content: &[XamlNode], context: &FileContext, scope: &Scope) -> Result<Vec<GridDefinition>, LoadError> {
    let mut definitions = Vec::new();
    for node in content {
        let XamlNode::Object(object) = node else { continue };
        // Une collection ecrite en toutes lettres : `<ColumnDefinitions><ColumnDefinition/>...`.
        if object.name.local.ends_with("Definitions") {
            definitions.extend(grid_definitions(ui, &object.content, context, scope)?);
            continue;
        }
        let reader = MarkupReader {
            registry: ui.registry(),
            context,
            scope,
            line: object.line,
        };
        let read = |value: &XamlValue, kind: Kind| -> Result<Option<Value>, LoadError> {
            let found = match reader.attribute(value, &kind)? {
                Source::Value(value) => Some(value),
                Source::Resource { key, scope } => scope.and_then(|scope| scope.find(&key, ui)).or_else(|| ui.find_resource(&key)),
                Source::Binding(_) => None,
            };
            Ok(found.and_then(|value| kind.convert(value)))
        };
        let mut definition = GridDefinition::new(GridLength::STAR);
        for attribute in &object.attributes {
            match attribute.name.local.as_str() {
                "Width" | "Height" => {
                    if let Some(Value::GridLength(length)) = read(&attribute.value, Kind::GridLength)? {
                        definition.length = length;
                    }
                }
                name @ ("MinWidth" | "MinHeight" | "MaxWidth" | "MaxHeight") => {
                    if let Some(length) = read(&attribute.value, Kind::Double)?.and_then(|v| v.as_double()) {
                        *(if name.starts_with("Min") {
                            &mut definition.min
                        } else {
                            &mut definition.max
                        }) = length;
                    }
                }
                "SharedSizeGroup" => {
                    if let XamlValue::Text(group) = &attribute.value {
                        definition.shared_group = Some(group.as_str().into());
                    }
                }
                _ => {}
            }
        }
        definitions.push(definition);
    }
    Ok(definitions)
}

/// Element de propriete d'un objet, par son nom.
pub fn property<'a>(object: &'a XamlObject, name: &str) -> Option<&'a XamlProperty> {
    object.properties.iter().find(|p| p.name.local == name)
}
