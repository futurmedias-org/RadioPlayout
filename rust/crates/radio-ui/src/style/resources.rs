//! Dictionnaires de ressources : cles propres, themes, dictionnaires fusionnes, valeurs construites a la premiere demande.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use crate::{
    loader::{FileContext, LoadError},
    value::Value,
    xaml::XamlObject,
};

/// Cle d'une ressource. Un theme de controle a pour cle son type : `{x:Type Button}` devient `type:Button`.
pub type Key = Rc<str>;

/// Cle du theme d'un type.
pub fn type_key(name: &str) -> Key {
    format!("type:{name}").into()
}

/// Une ressource : prete, ou encore a construire depuis son XAML.
#[derive(Debug)]
struct Resource {
    value: RefCell<Option<Value>>,
    source: Option<(Rc<XamlObject>, Rc<FileContext>)>,
    /// Vrai pendant la construction : une ressource qui se cite elle-meme est une erreur, pas une boucle.
    building: Cell<bool>,
}

/// Ce qui sait construire une ressource depuis son XAML.
pub trait ResourceBuilder {
    fn build(&self, object: &Rc<XamlObject>, context: &Rc<FileContext>, scope: &Scope) -> Result<Value, LoadError>;
    /// Signale une ressource fautive : l'ecran continue sans elle, comme dans Avalonia.
    fn report(&self, error: LoadError);
    /// Themes a essayer, du plus precis au plus general.
    fn variants(&self) -> &[&'static str];
}

#[derive(Debug, Default)]
pub struct ResourceDictionary {
    entries: RefCell<HashMap<Key, Rc<Resource>>>,
    themes: RefCell<HashMap<Rc<str>, Rc<ResourceDictionary>>>,
    merged: RefCell<Vec<Rc<ResourceDictionary>>>,
}

/// Dictionnaires visibles depuis un endroit d'un fichier, du plus proche au plus lointain. Une `StaticResource` s'y cherche d'abord.
#[derive(Debug, Clone, Default)]
pub struct Scope(Option<Rc<ScopeNode>>);

#[derive(Debug)]
struct ScopeNode {
    dictionary: Rc<ResourceDictionary>,
    parent: Scope,
}

impl Scope {
    pub fn inside(&self, dictionary: Rc<ResourceDictionary>) -> Self {
        Self(Some(Rc::new(ScopeNode {
            dictionary,
            parent: self.clone(),
        })))
    }

    pub fn find(&self, key: &str, builder: &dyn ResourceBuilder) -> Option<Value> {
        let mut scope = self;
        while let Some(node) = &scope.0 {
            if let Some(value) = node.dictionary.find(key, builder, &node.parent) {
                return Some(value);
            }
            scope = &node.parent;
        }
        None
    }
}

impl ResourceDictionary {
    pub fn set(&self, key: impl Into<Key>, value: Value) {
        let resource = Resource {
            value: RefCell::new(Some(value)),
            source: None,
            building: Cell::new(false),
        };
        self.entries.borrow_mut().insert(key.into(), Rc::new(resource));
    }

    /// Ajoute une ressource construite plus tard.
    pub fn defer(&self, key: impl Into<Key>, object: Rc<XamlObject>, context: Rc<FileContext>) {
        let resource = Resource {
            value: RefCell::new(None),
            source: Some((object, context)),
            building: Cell::new(false),
        };
        self.entries.borrow_mut().insert(key.into(), Rc::new(resource));
    }

    pub fn merge(&self, dictionary: Rc<ResourceDictionary>) {
        self.merged.borrow_mut().push(dictionary);
    }

    pub fn set_theme(&self, variant: &str, dictionary: Rc<ResourceDictionary>) {
        self.themes.borrow_mut().insert(variant.into(), dictionary);
    }

    pub fn is_empty(&self) -> bool {
        self.entries.borrow().is_empty() && self.themes.borrow().is_empty() && self.merged.borrow().is_empty()
    }

    /// Les cles propres du dictionnaire, sans ses themes ni ses dictionnaires fusionnes.
    pub fn keys(&self) -> Vec<Key> {
        self.entries.borrow().keys().cloned().collect()
    }

    /// Cherche une ressource : cles propres, puis theme, puis dictionnaires fusionnes en commencant par le dernier.
    pub fn find(self: &Rc<Self>, key: &str, builder: &dyn ResourceBuilder, parent: &Scope) -> Option<Value> {
        let resource = self.entries.borrow().get(key).cloned();
        if let Some(resource) = resource {
            return resource.value(key, builder, &parent.inside(self.clone()));
        }
        for variant in builder.variants() {
            let theme = self.themes.borrow().get(*variant).cloned();
            if let Some(value) = theme.and_then(|theme| theme.find(key, builder, &parent.inside(self.clone()))) {
                return Some(value);
            }
        }
        let merged = self.merged.borrow().clone();
        merged
            .iter()
            .rev()
            .find_map(|dictionary| dictionary.find(key, builder, &parent.inside(self.clone())))
    }
}

impl Resource {
    fn value(&self, key: &str, builder: &dyn ResourceBuilder, scope: &Scope) -> Option<Value> {
        if let Some(value) = self.value.borrow().as_ref() {
            return Some(value.clone());
        }
        let (object, context) = self.source.as_ref()?;
        if self.building.replace(true) {
            builder.report(LoadError::new(
                context,
                object.line,
                format!("la ressource « {key} » se cite elle-même"),
            ));
            return None;
        }
        let built = builder.build(object, context, scope);
        self.building.set(false);
        match built {
            Ok(value) => {
                *self.value.borrow_mut() = Some(value.clone());
                Some(value)
            }
            Err(error) => {
                builder.report(error);
                *self.value.borrow_mut() = Some(Value::Null);
                Some(Value::Null)
            }
        }
    }
}
