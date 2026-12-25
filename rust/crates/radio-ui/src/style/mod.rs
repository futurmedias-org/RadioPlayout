//! Styles, themes de controle, gabarits et ressources.

mod resources;
mod selector;

use std::rc::Rc;

pub use resources::{Key, ResourceBuilder, ResourceDictionary, Scope, type_key};
pub use selector::{Match, Names, Nesting, Selector};

use crate::{
    loader::FileContext,
    registry::{PropertyId, TypeId},
    tree::Source,
    xaml::XamlObject,
};

/// Un selecteur et ses accesseurs. Les styles imbriques sont mis a plat a la lecture, dans l'ordre du fichier.
#[derive(Debug)]
pub struct Rule {
    /// Vide : le style ne vise que l'element qui le porte.
    pub selector: Option<Selector>,
    pub setters: Vec<(PropertyId, Source)>,
}

impl Rule {
    /// Valeur que cette regle donne a une propriete ; le dernier accesseur l'emporte.
    pub fn setter(&self, property: PropertyId) -> Option<&Source> {
        self.setters.iter().rev().find(|(p, _)| *p == property).map(|(_, s)| s)
    }
}

/// Une feuille de styles et ses ressources, fichiers inclus compris.
#[derive(Debug, Default)]
pub struct StyleSheet {
    pub rules: Vec<Rc<Rule>>,
    pub resources: Rc<ResourceDictionary>,
}

/// Theme d'un controle : ses accesseurs, son gabarit, ses styles.
#[derive(Debug)]
pub struct ControlTheme {
    pub target: TypeId,
    pub based_on: Option<Rc<ControlTheme>>,
    pub rules: Vec<Rc<Rule>>,
}

impl ControlTheme {
    /// Regles du theme, celles du theme dont il herite d'abord.
    pub fn all_rules(&self) -> Vec<Rc<Rule>> {
        let mut rules = self.based_on.as_ref().map(|base| base.all_rules()).unwrap_or_default();
        rules.extend(self.rules.iter().cloned());
        rules
    }
}

/// Gabarit : de controle, de donnees ou de panneau. Son XAML est relu a chaque emploi.
#[derive(Debug)]
pub struct Template {
    pub content: Option<Rc<XamlObject>>,
    /// Vrai si le gabarit dit de quel type de donnee il est (`DataType`).
    pub is_typed: bool,
    pub context: Rc<FileContext>,
    pub scope: Scope,
}
