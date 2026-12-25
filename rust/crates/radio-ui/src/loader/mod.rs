//! Construction des elements, des styles et des ressources depuis leur XAML.

mod elements;
mod markup;
mod objects;
mod styles;

use std::rc::Rc;

use crate::{
    registry::{PropertyId, Registry, TypeId},
    style::{Names, Scope},
    tree::Source,
    value::{Kind, Value},
    xaml::{AVALONIA_NS, MarkupExtension, XamlError, XamlName},
};

pub use elements::{build_for, build_template, load_view};
pub use objects::build_value;
pub use styles::{based_on, load_resources, load_styles};

/// Une erreur dans un fichier de l'interface.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{file}, ligne {line} : {message}")]
pub struct LoadError {
    pub file: String,
    pub line: u32,
    pub message: String,
}

impl LoadError {
    pub fn new(context: &FileContext, line: u32, message: impl Into<String>) -> Self {
        Self {
            file: context.uri.clone(),
            line,
            message: message.into(),
        }
    }

    pub(crate) fn from_xaml(file: &str, error: &XamlError) -> Self {
        Self {
            file: file.to_owned(),
            line: match error {
                XamlError::Xml(error) => error.pos().row,
                XamlError::Markup { line, .. } => *line,
            },
            message: error.to_string(),
        }
    }
}

/// Le fichier d'ou vient un morceau de XAML : son adresse et ses espaces de noms.
#[derive(Debug)]
pub struct FileContext {
    pub uri: String,
    /// Classe de la vue que le fichier decrit, sans son espace de noms : ses methodes sont celles que le fichier nomme.
    pub class: Option<String>,
    pub prefixes: Vec<(String, String)>,
}

impl FileContext {
    fn namespace(&self, prefix: &str) -> &str {
        self.prefixes
            .iter()
            .find(|(p, _)| p == prefix)
            .map_or(AVALONIA_NS, |(_, namespace)| namespace)
    }

    /// Type d'un nom ecrit avec son prefixe : `c:Icon`.
    pub fn find_type(&self, registry: &Registry, name: &str) -> Option<TypeId> {
        let (prefix, name) = name.split_once(':').unwrap_or(("", name));
        registry.find_type(self.namespace(prefix), name)
    }

    /// Propriete `Nom` d'un type, ou `Proprietaire.Nom`.
    pub fn find_property(&self, registry: &Registry, target: Option<TypeId>, name: &str) -> Option<PropertyId> {
        let name = name.trim().trim_start_matches('(').trim_end_matches(')');
        match name.split_once('.') {
            Some((owner, name)) => registry.find_property(self.find_type(registry, owner)?, name),
            None => registry.find_property(target?, name),
        }
    }
}

/// Noms vus depuis un fichier, pour lire ses selecteurs.
struct FileNames<'a> {
    context: &'a FileContext,
    registry: &'a Registry,
}

impl Names for FileNames<'_> {
    fn find_type(&self, prefix: &str, name: &str) -> Option<TypeId> {
        self.registry.find_type(self.context.namespace(prefix), name)
    }

    fn property(&self, target: Option<TypeId>, name: &str, value: &str) -> Option<(PropertyId, Value)> {
        let property = self.context.find_property(self.registry, target, name)?;
        let value = self.registry.property(property).kind.parse(value).ok()?;
        Some((property, value))
    }
}

/// Attributs sans effet a l'execution : aides de l'editeur et declarations de compilation.
fn is_ignored(name: &XamlName) -> bool {
    name.namespace.starts_with("http://schemas.") && name.namespace != crate::xaml::XAML_NS
        || name.owner.as_deref() == Some("Design")
        || name.owner.is_none() && name.local == "Design"
}

/// Ressource que cite une extension.
pub fn resource_source(
    registry: &Registry,
    extension: &MarkupExtension,
    context: &FileContext,
    scope: &Scope,
    line: u32,
) -> Result<Source, LoadError> {
    let reader = markup::MarkupReader {
        registry,
        context,
        scope,
        line,
    };
    reader.extension(extension, &Kind::Any)
}

/// Partage un morceau de XAML relu plusieurs fois.
fn shared<T: Clone>(value: &T) -> Rc<T> {
    Rc::new(value.clone())
}
