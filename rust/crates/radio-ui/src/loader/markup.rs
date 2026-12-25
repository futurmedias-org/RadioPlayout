//! Extensions de balisage vers des sources de valeur : ressources, liaisons, membres statiques.

use std::rc::Rc;

use super::{FileContext, LoadError};
use crate::{
    registry::Registry,
    style::Scope,
    tree::{Binding, BindingMode, BindingSource, Converter, Source},
    value::{Kind, Value},
    xaml::{MarkupExtension, MarkupValue, XamlNode, XamlObject, XamlValue},
};

/// Ce qu'il faut pour lire une extension : le fichier, sa ligne, les types connus et les dictionnaires visibles.
pub struct MarkupReader<'a> {
    pub registry: &'a Registry,
    pub context: &'a FileContext,
    pub scope: &'a Scope,
    pub line: u32,
}

fn text(value: &MarkupValue) -> Option<&str> {
    match value {
        MarkupValue::Text(text) => Some(text),
        MarkupValue::Markup(_) => None,
    }
}

impl MarkupReader<'_> {
    pub fn error(&self, message: impl Into<String>) -> LoadError {
        LoadError::new(self.context, self.line, message)
    }

    /// Valeur d'un attribut, pour une propriete qui attend `kind`.
    pub fn attribute(&self, value: &XamlValue, kind: &Kind) -> Result<Source, LoadError> {
        match value {
            XamlValue::Text(text) => self.text(text, kind),
            XamlValue::Markup(extension) => self.extension(extension, kind),
        }
    }

    fn text(&self, text: &str, kind: &Kind) -> Result<Source, LoadError> {
        kind.parse(text).map(Source::Value).map_err(|e| self.error(e.to_string()))
    }

    pub fn extension(&self, extension: &MarkupExtension, kind: &Kind) -> Result<Source, LoadError> {
        let first = extension.positional.first();
        match extension.name.as_str() {
            "StaticResource" | "DynamicResource" => {
                let key = first
                    .or_else(|| extension.argument("ResourceKey"))
                    .and_then(|key| self.key(key))
                    .ok_or_else(|| self.error("clé de ressource attendue"))?;
                let scope = (extension.name == "StaticResource").then(|| self.scope.clone());
                Ok(Source::Resource { key, scope })
            }
            "Binding" | "CompiledBinding" | "ReflectionBinding" | "TemplateBinding" => {
                Ok(Source::Binding(Rc::new(self.binding(extension)?)))
            }
            "x:Null" => Ok(Source::Value(Value::Null)),
            "x:Type" => {
                let name = first
                    .or_else(|| extension.argument("TypeName"))
                    .and_then(text)
                    .ok_or_else(|| self.error("nom de type attendu"))?;
                self.context
                    .find_type(self.registry, name)
                    .map(|id| Source::Value(Value::Type(id)))
                    .ok_or_else(|| self.error(format!("type « {name} » inconnu")))
            }
            // Le poste de bureau prend la valeur `Desktop` ou `Default`, sinon la premiere.
            "OnFormFactor" | "OnPlatform" => {
                let value = ["Desktop", "Default"]
                    .iter()
                    .find_map(|name| extension.argument(name))
                    .or(first)
                    .ok_or_else(|| self.error("valeur attendue"))?;
                match value {
                    MarkupValue::Text(text) => self.text(text, kind),
                    MarkupValue::Markup(extension) => self.extension(extension, kind),
                }
            }
            "x:Static" => {
                let name = first.and_then(text).ok_or_else(|| self.error("membre attendu"))?;
                if let Some(gesture) = edit_gesture(name) {
                    return Ok(Source::Value(Value::text(gesture)));
                }
                Ok(Source::Binding(Rc::new(Binding {
                    source: member(name),
                    ..Binding::default()
                })))
            }
            // Les textes de raccourcis (`c:Key`) dependent du systeme : la liaison les ecrit (`Ui::shortcut_text`).
            _ => Ok(Source::Binding(Rc::new(Binding {
                source: BindingSource::External,
                path: vec![extension.positional.first().and_then(text).unwrap_or(&extension.name).into()],
                fallback: self.known_static(extension, kind),
                ..Binding::default()
            }))),
        }
    }

    /// Valeur connue sans le code de l'application : le texte d'une touche.
    fn known_static(&self, extension: &MarkupExtension, kind: &Kind) -> Option<Value> {
        let (_, name) = extension.name.split_once(':')?;
        if name != "Key" && name != "Gesture" {
            return None;
        }
        let text = extension.positional.first().and_then(text)?;
        matches!(kind, Kind::Any | Kind::Text).then(|| Value::text(text))
    }

    /// Cle de ressource : un texte, ou un type.
    pub fn key(&self, value: &MarkupValue) -> Option<Rc<str>> {
        match value {
            MarkupValue::Text(text) => Some(text.as_str().into()),
            MarkupValue::Markup(extension) if extension.name == "x:Type" => {
                let name = extension.positional.first().and_then(text)?;
                let name = name.rsplit(':').next()?;
                Some(crate::style::type_key(name))
            }
            MarkupValue::Markup(extension) if extension.name == "x:Static" => extension.positional.first().and_then(text).map(Into::into),
            MarkupValue::Markup(_) => None,
        }
    }

    /// Une liaison ecrite en accolades.
    fn binding(&self, extension: &MarkupExtension) -> Result<Binding, LoadError> {
        let path = extension
            .positional
            .first()
            .or_else(|| extension.argument("Path"))
            .or_else(|| extension.argument("Property"))
            .and_then(text)
            .unwrap_or_default();
        let mut binding = if extension.name == "TemplateBinding" {
            Binding {
                source: BindingSource::TemplatedParent,
                path: vec![path.into()],
                mode: BindingMode::OneWay,
                ..Binding::default()
            }
        } else {
            self.path(path)?
        };
        for (name, value) in &extension.named {
            self.argument(&mut binding, name, value)?;
        }
        Ok(binding)
    }

    fn argument(&self, binding: &mut Binding, name: &str, value: &MarkupValue) -> Result<(), LoadError> {
        let read = |value: &MarkupValue| match value {
            MarkupValue::Text(text) => Some(Value::text(text)),
            MarkupValue::Markup(extension) => match self.extension(extension, &Kind::Any) {
                Ok(Source::Value(value)) => Some(value),
                _ => None,
            },
        };
        match name {
            "ElementName" => {
                let name = text(value).ok_or_else(|| self.error("nom d'élément attendu"))?;
                binding.source = BindingSource::Named(name.into());
            }
            "Source" => {
                if let MarkupValue::Markup(extension) = value
                    && extension.name == "x:Static"
                    && let Some(name) = extension.positional.first().and_then(text)
                {
                    binding.source = member(name);
                }
            }
            "RelativeSource" => {
                if let MarkupValue::Markup(source) = value {
                    binding.source = self.relative_source(source)?;
                }
            }
            "Converter" => {
                binding.converter = match value {
                    MarkupValue::Markup(extension) => extension.positional.first().and_then(text).map(|name| {
                        if extension.name == "x:Static" {
                            Converter::Static(name.rsplit(':').next().unwrap_or(name).into())
                        } else {
                            Converter::Resource(name.into(), self.scope.clone())
                        }
                    }),
                    MarkupValue::Text(_) => None,
                };
            }
            "ConverterParameter" => {
                binding.parameter = match value {
                    MarkupValue::Text(text) => Some(Source::Value(Value::text(text))),
                    MarkupValue::Markup(extension) => Some(self.extension(extension, &Kind::Any)?),
                };
            }
            "FallbackValue" => binding.fallback = read(value),
            "TargetNullValue" => binding.target_null = read(value),
            "Mode" => {
                binding.mode = match text(value) {
                    Some("OneWay" | "OneTime") => BindingMode::OneWay,
                    Some("TwoWay") => BindingMode::TwoWay,
                    Some("OneWayToSource") => BindingMode::OneWayToSource,
                    _ => BindingMode::Default,
                };
            }
            "UpdateSourceTrigger" => binding.is_explicit = text(value) == Some("Explicit"),
            "StringFormat" => binding.string_format = text(value).map(Into::into),
            _ => {}
        }
        Ok(())
    }

    fn relative_source(&self, source: &MarkupExtension) -> Result<BindingSource, LoadError> {
        let mode = source.positional.first().or_else(|| source.argument("Mode")).and_then(text);
        Ok(match mode {
            Some("TemplatedParent") => BindingSource::TemplatedParent,
            Some("Self") => BindingSource::Itself,
            Some("DataContext") => BindingSource::DataContext,
            Some("FindAncestor") | None => {
                let kind = match source.argument("AncestorType") {
                    Some(MarkupValue::Text(name)) => self.context.find_type(self.registry, name),
                    Some(MarkupValue::Markup(extension)) => extension
                        .positional
                        .first()
                        .and_then(text)
                        .and_then(|name| self.context.find_type(self.registry, name)),
                    None => None,
                };
                let level = source
                    .argument("AncestorLevel")
                    .and_then(text)
                    .and_then(|level| level.parse::<usize>().ok())
                    .map_or(0, |level| level.saturating_sub(1));
                BindingSource::Ancestor { kind, level }
            }
            Some(other) => return Err(self.error(format!("source relative « {other} » inconnue"))),
        })
    }

    /// Chemin de liaison : `!Actif`, `#Nom.Valeur`, `$parent[Button].Foreground`, `((vm:Type)DataContext).Titre`.
    pub fn path(&self, path: &str) -> Result<Binding, LoadError> {
        let mut binding = Binding::default();
        let mut rest = path.trim();
        while let Some(after) = rest.strip_prefix('!') {
            binding.negate = !binding.negate;
            rest = after;
        }
        let mut segments = split_path(rest).into_iter().peekable();
        if let Some(first) = segments.peek() {
            let source = if let Some(name) = first.strip_prefix('#') {
                Some(BindingSource::Named(name.into()))
            } else if first == "$self" {
                Some(BindingSource::Itself)
            } else if let Some(ancestor) = first.strip_prefix("$parent") {
                let inside = ancestor.trim_start_matches('[').trim_end_matches(']');
                let mut parts = inside.split([';', ',']).map(str::trim).filter(|p| !p.is_empty());
                let (mut kind, mut level) = (None, 0);
                for part in &mut parts {
                    match part.parse::<usize>() {
                        Ok(number) => level = number,
                        Err(_) => {
                            kind = Some(
                                self.context
                                    .find_type(self.registry, part)
                                    .ok_or_else(|| self.error(format!("type « {part} » inconnu")))?,
                            );
                        }
                    }
                }
                Some(BindingSource::Ancestor { kind, level })
            } else {
                None
            };
            if let Some(source) = source {
                binding.source = source;
                segments.next();
            }
        }
        binding.path = segments.filter(|s| s != ".").map(|s| strip_cast(&s).into()).collect();
        Ok(binding)
    }

    /// `<Binding Path="..."/>` ou `<MultiBinding>` ecrit en element.
    pub fn binding_object(&self, object: &XamlObject) -> Result<Binding, LoadError> {
        let mut extension = MarkupExtension {
            name: object.name.local.clone(),
            positional: Vec::new(),
            named: Vec::new(),
        };
        for attribute in &object.attributes {
            let value = match &attribute.value {
                XamlValue::Text(text) => MarkupValue::Text(text.clone()),
                XamlValue::Markup(markup) => MarkupValue::Markup(markup.clone()),
            };
            extension.named.push((attribute.name.local.clone(), value));
        }
        let mut binding = self.binding(&extension)?;
        if object.name.local == "MultiBinding" {
            binding.source = BindingSource::Multiple;
            let nested = object.properties.iter().flat_map(|p| &p.content);
            for node in object.content.iter().chain(nested) {
                if let XamlNode::Object(part) = node {
                    binding.parts.push(Rc::new(self.binding_object(part)?));
                }
            }
        }
        Ok(binding)
    }
}

/// Raccourcis d'edition du systeme, que les menus d'un champ de texte affichent.
fn edit_gesture(name: &str) -> Option<&'static str> {
    let is_mac = cfg!(target_os = "macos");
    Some(match name {
        "TextBox.CutGesture" if is_mac => "Cmd+X",
        "TextBox.CopyGesture" if is_mac => "Cmd+C",
        "TextBox.PasteGesture" if is_mac => "Cmd+V",
        "TextBox.CutGesture" => "Ctrl+X",
        "TextBox.CopyGesture" => "Ctrl+C",
        "TextBox.PasteGesture" => "Ctrl+V",
        _ => return None,
    })
}

/// Membre statique du programme, sans le prefixe de son espace de noms.
fn member(name: &str) -> BindingSource {
    BindingSource::Member(name.rsplit(':').next().unwrap_or(name).into())
}

/// Decoupe un chemin aux points qui ne sont ni entre parentheses ni entre crochets.
fn split_path(path: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut depth = 0usize;
    for c in path.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = depth.saturating_sub(1),
            '.' if depth == 0 => {
                parts.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(part) = parts.last_mut() {
            part.push(c);
        }
    }
    parts.retain(|p| !p.is_empty());
    parts
}

/// `((vm:Type)DataContext)` devient `DataContext`. Une propriete attachee, `(Grid.Row)`, reste telle quelle.
fn strip_cast(segment: &str) -> &str {
    segment
        .strip_prefix("((")
        .and_then(|rest| rest.split_once(')'))
        .map_or(segment, |(_, name)| name.trim_end_matches(')'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_split_and_casts_removed() {
        assert_eq!(
            split_path("$parent[a:B].((vm:C)DataContext).Titre"),
            ["$parent[a:B]", "((vm:C)DataContext)", "Titre"]
        );
        assert_eq!(strip_cast("((vm:C)DataContext)"), "DataContext");
        assert_eq!(strip_cast("(Grid.Row)"), "(Grid.Row)");
    }
}
