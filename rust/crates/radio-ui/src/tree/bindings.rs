//! Liaisons : ce qu'elles lisent d'un ViewModel ou d'un element, et ce qu'elles y ecrivent (`BindingExpression`).

use std::{fmt, rc::Rc};

use super::{ElementId, Source, Tree};
use crate::{
    controls, converters,
    model::Data,
    reactive,
    registry::{PropertyId, TypeId, properties as p},
    style::Scope,
    value::{Kind, Value},
};

/// Une liaison vers un ViewModel ou un autre element.
#[derive(Debug, Clone, Default)]
pub struct Binding {
    pub source: BindingSource,
    pub path: Vec<Rc<str>>,
    /// `!Chemin`.
    pub negate: bool,
    pub converter: Option<Converter>,
    /// Valeur, ou membre statique du programme.
    pub parameter: Option<Source>,
    /// Remplace un chemin qui n'aboutit pas (`FallbackValue`).
    pub fallback: Option<Value>,
    /// Remplace une valeur nulle (`TargetNullValue`).
    pub target_null: Option<Value>,
    pub mode: BindingMode,
    /// N'ecrit la source que sur demande (`UpdateSourceTrigger=Explicit`, voir `Tree::update_source`).
    pub is_explicit: bool,
    pub string_format: Option<Rc<str>>,
    /// Liaisons d'un `MultiBinding`.
    pub parts: Vec<Rc<Binding>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BindingMode {
    /// Celui de la propriete : dans les deux sens pour `TextBox.Text` ou `IsChecked`, de la source vers l'element pour les autres.
    #[default]
    Default,
    OneWay,
    TwoWay,
    OneWayToSource,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum BindingSource {
    /// Le ViewModel de l'element.
    #[default]
    DataContext,
    /// `TemplateBinding`, ou `RelativeSource TemplatedParent`.
    TemplatedParent,
    Itself,
    /// `$parent[Type;niveau]`.
    Ancestor {
        kind: Option<TypeId>,
        level: usize,
    },
    /// `#nom` ou `ElementName`.
    Named(Rc<str>),
    /// Un element connu du code.
    Element(ElementId),
    /// Plusieurs liaisons reunies par un convertisseur.
    Multiple,
    /// Membre statique du programme (`x:Static`), donne par `Ui::set_member`.
    Member(Rc<str>),
    /// Extension propre a l'application (`c:Key`), que rien ne donne.
    External,
}

/// Convertisseur d'une liaison.
#[derive(Debug, Clone)]
pub enum Converter {
    /// Membre statique : `StringConverters.IsNotNullOrEmpty`.
    Static(Rc<str>),
    /// Convertisseur declare en ressource, avec ses reglages.
    Resource(Rc<str>, Scope),
}

/// Valeur posee par l'operateur (`SetCurrentValue`) : elle tient tant que la source en dessous ne change pas.
#[derive(Debug)]
pub(super) struct Current {
    pub property: PropertyId,
    pub value: Value,
    /// Ce que donnait la source a ce moment-la.
    pub base: Value,
}

/// Une liaison dont le chemin cite un membre que son objet n'a pas : une faute de frappe, ou un membre oublie dans `bindable!`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BindingFailure {
    /// Element et propriete qui portent la liaison : `TextBlock.Text`.
    pub target: String,
    /// Type de l'objet, et membre qui y manque.
    pub owner: String,
    pub member: String,
    /// Vrai si le membre se lit mais refuse la valeur de l'operateur.
    pub is_write: bool,
}

impl fmt::Display for BindingFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            target,
            owner,
            member,
            is_write,
        } = self;
        let fault = if *is_write {
            "refuse la valeur ecrite dans"
        } else {
            "n'a pas de membre"
        };
        write!(f, "{target} : {owner} {fault} {member}")
    }
}

/// Bout d'un chemin, la ou s'ecrit une liaison.
enum Target {
    Data(Data, Rc<str>),
    Element(ElementId, PropertyId),
}

impl Tree {
    /// Resultat d'une liaison posee sur une propriete. `None` si elle n'aboutit pas et n'a pas de valeur de repli.
    pub fn evaluate_binding(&self, id: ElementId, property: PropertyId, binding: &Binding) -> Option<Value> {
        let found = self.follow(id, property, binding).or_else(|| binding.fallback.clone());
        match found {
            // Un geste cite par une vue (`{c:Key Ctrl+S}`) s'ecrit selon le systeme.
            Some(Value::Text(text)) if binding.source == BindingSource::External => Some(Value::text(&self.ui.shortcut_text(&text))),
            found => found,
        }
    }

    /// `BindingExpression.ConvertAndPublishValue` : convertisseur, valeur nulle, puis mise en forme.
    pub(super) fn follow(&self, id: ElementId, property: PropertyId, binding: &Binding) -> Option<Value> {
        let value = if binding.source == BindingSource::Multiple {
            let values: Vec<Value> = (binding.parts.iter())
                .map(|part| self.evaluate_binding(id, property, part))
                .collect::<Option<_>>()?;
            match binding.converter.as_ref()? {
                Converter::Static(name) => match self.ui.converter(name) {
                    Some(converter) => converter.convert_many(&self.ui, &values)?,
                    None => converters::convert_many(name, &values, &self.parameter(binding))?,
                },
                Converter::Resource(key, scope) => match self.converter(id, key, scope)? {
                    Value::Object(object) => converters::convert_many(&object.name.local, &values, &self.parameter(binding))?,
                    _ => return None,
                },
            }
        } else {
            let mut value = self.read_source(id, property, binding)?;
            if binding.negate {
                value = Value::Bool(!value.as_bool()?);
            }
            self.convert(id, binding, value)?
        };
        if let Some(replacement) = binding.target_null.as_ref().filter(|_| value.is_null()) {
            return Some(replacement.clone());
        }
        let takes_text = matches!(self.registry().property(property).kind, Kind::Text | Kind::Any);
        Some(match binding.string_format.as_ref().filter(|_| takes_text) {
            Some(format) => Value::text(&converters::format(format, &value)),
            None => value,
        })
    }

    fn read_source(&self, id: ElementId, property: PropertyId, binding: &Binding) -> Option<Value> {
        if let BindingSource::Member(name) = &binding.source {
            let path = std::iter::once(name).chain(&binding.path).map(|part| &**part);
            return self.ui.member(&path.collect::<Vec<_>>().join("."));
        }
        self.follow_path((id, property), self.binding_start(id, property, binding)?, &binding.path)
    }

    /// Objet d'ou part le chemin d'une liaison.
    fn binding_start(&self, id: ElementId, property: PropertyId, binding: &Binding) -> Option<Value> {
        if binding.source == BindingSource::DataContext {
            // `DataContext="{Binding Fiche}"` part du ViewModel du parent.
            let owner = if property == p::DATA_CONTEXT {
                self.inheritance_parent(id)?
            } else {
                id
            };
            return Some(self.value(owner, p::DATA_CONTEXT));
        }
        self.binding_source(id, &binding.source).map(Value::Element)
    }

    fn parameter(&self, binding: &Binding) -> Value {
        match &binding.parameter {
            Some(Source::Value(value)) => value.clone(),
            Some(Source::Binding(binding)) => match &binding.source {
                BindingSource::Member(name) => self.ui.member(name).unwrap_or(Value::Null),
                _ => Value::Null,
            },
            _ => Value::Null,
        }
    }

    fn convert(&self, id: ElementId, binding: &Binding, value: Value) -> Option<Value> {
        let Some(converter) = &binding.converter else {
            return Some(value);
        };
        let parameter = self.parameter(binding);
        match converter {
            Converter::Static(name) => match self.ui.converter(name) {
                Some(converter) => converter.convert(&self.ui, &value, &parameter),
                None => converters::convert(name, &value, &parameter),
            },
            Converter::Resource(key, scope) => match self.converter(id, key, scope)? {
                Value::Object(object) => converters::convert_with(&object, &value),
                _ => None,
            },
        }
    }

    fn converter(&self, id: ElementId, key: &str, scope: &Scope) -> Option<Value> {
        scope.find(key, &*self.ui).or_else(|| self.find_resource(id, key))
    }

    fn binding_source(&self, id: ElementId, source: &BindingSource) -> Option<ElementId> {
        match source {
            BindingSource::DataContext | BindingSource::Multiple | BindingSource::Member(_) | BindingSource::External => None,
            BindingSource::Itself => Some(id),
            BindingSource::TemplatedParent => self.element(id).templated_parent,
            BindingSource::Named(name) => self.find_name(id, name),
            BindingSource::Element(element) => Some(*element).filter(|element| self.get(*element).is_some()),
            BindingSource::Ancestor { kind, level } => {
                // Un element pas encore place dans l'arbre visuel y est rattache par son parent logique.
                let up = |id: ElementId| self.element(id).visual_parent.or(self.element(id).logical_parent);
                std::iter::successors(up(id), |id| up(*id))
                    .filter(|a| kind.is_none_or(|kind| self.is_a(*a, kind)))
                    .nth(*level)
            }
        }
    }

    /// Suit un chemin pour la propriete `target`, et note le membre qui manque.
    fn follow_path(&self, target: (ElementId, PropertyId), start: Value, path: &[Rc<str>]) -> Option<Value> {
        path.iter().try_fold(start, |value, segment| {
            let next = self.step(&value, segment);
            if next.is_none() {
                self.note_missing(target, &value, segment);
            }
            next
        })
    }

    /// Un objet absent ou un rang hors d'une liste ne sont pas des fautes : seul un membre inconnu en est une.
    fn note_missing(&self, target: (ElementId, PropertyId), value: &Value, segment: &str) {
        let name = segment.split('[').next().unwrap_or(segment);
        if value.is_null() || name.is_empty() || (name != segment && self.step(value, name).is_some()) {
            return;
        }
        let owner = match value {
            Value::Data(data) => data.type_name().to_owned(),
            Value::Element(id) => self.registry().type_info(self.element(*id).type_id).name.to_string(),
            other => format!("la valeur \u{ab} {} \u{bb}", other.display()),
        };
        self.note_failure(target, owner, name, false);
    }

    fn note_failure(&self, (id, property): (ElementId, PropertyId), owner: String, member: &str, is_write: bool) {
        let element = &self.registry().type_info(self.element(id).type_id).name;
        self.ui.report_binding(BindingFailure {
            target: format!("{element}.{}", self.registry().property(property).name),
            owner,
            member: member.to_owned(),
            is_write,
        });
    }

    /// Un membre d'une valeur, ou un element d'une liste (`Decks[0]`).
    fn step(&self, value: &Value, segment: &str) -> Option<Value> {
        if let Some((name, index)) = segment.strip_suffix(']').and_then(|segment| segment.split_once('[')) {
            let list = if name.is_empty() { value.clone() } else { self.step(value, name)? };
            let Value::List(items) = list else { return None };
            return items.get(index.trim().parse::<usize>().ok()?).cloned();
        }
        Some(match value {
            Value::Data(data) => data.member(segment)?,
            Value::Element(id) => self.member(*id, segment)?,
            Value::Record(members) => members.get(segment)?.clone(),
            Value::List(items) if matches!(segment, "Count" | "Length") => Value::Int(items.len() as i64),
            Value::Text(text) if segment == "Length" => Value::Int(text.encode_utf16().count() as i64),
            Value::Rect(rect) => Value::Double(match segment {
                "Width" => rect.width,
                "Height" => rect.height,
                "X" | "Left" => rect.x,
                "Y" | "Top" => rect.y,
                _ => return None,
            }),
            Value::Point(point) => Value::Double(match segment {
                // `Extent` et `Viewport` sont des tailles, gardees ici comme des points.
                "X" | "Width" => point.x,
                "Y" | "Height" => point.y,
                _ => return None,
            }),
            _ => return None,
        })
    }

    /// Propriete citee dans un chemin : `Text`, `(Grid.Row)` ou `Proprietaire.Nom`.
    fn find_member(&self, id: ElementId, name: &str) -> Option<PropertyId> {
        let name = name.trim_start_matches('(').trim_end_matches(')');
        match name.split_once('.') {
            Some((owner, name)) => self.registry().find_property(self.registry().find_type("", owner)?, name),
            None => self.registry().find_property(self.element(id).type_id, name),
        }
    }

    fn member(&self, id: ElementId, name: &str) -> Option<Value> {
        controls::computed_property(self, id, name).or_else(|| Some(self.value(id, self.find_member(id, name)?)))
    }

    /// Change une valeur au nom de l'operateur (`SetCurrentValue`) : la liaison reste en place, et recoit la valeur si elle va dans les deux sens.
    pub fn set_current(&mut self, id: ElementId, property: PropertyId, value: Value) {
        let Some(value) = self.registry().property(property).kind.convert(value) else {
            return;
        };
        if self.value(id, property) == value {
            return;
        }
        let base = self.base_of(id, property);
        self.element(id).current.borrow_mut().retain(|current| current.property != property);
        if base != value {
            let current = Current {
                property,
                value: value.clone(),
                base,
            };
            self.element(id).current.borrow_mut().push(current);
        }
        self.source_changed(id, property);
        self.write_source(id, property, &value, false);
    }

    /// Ecrit dans la source d'une liaison `UpdateSourceTrigger=Explicit` la valeur que l'element montre.
    pub fn update_source(&mut self, id: ElementId, property: PropertyId) {
        let value = self.value(id, property);
        self.write_source(id, property, &value, true);
    }

    fn write_source(&mut self, id: ElementId, property: PropertyId, value: &Value, is_asked: bool) {
        let Some(Source::Binding(binding)) = self.own_source(id, property) else {
            return;
        };
        let writes = match binding.mode {
            BindingMode::Default => self.registry().is_two_way(self.element(id).type_id, property),
            BindingMode::OneWay => false,
            BindingMode::TwoWay | BindingMode::OneWayToSource => true,
        };
        if !writes || binding.is_explicit != is_asked {
            return;
        }
        let Some((last, path)) = binding.path.split_last() else { return };
        let start = self
            .binding_start(id, property, &binding)
            .and_then(|start| self.follow_path((id, property), start, path));
        let target = match start {
            Some(Value::Data(data)) => Target::Data(data, last.clone()),
            Some(Value::Element(element)) => match self.find_member(element, last) {
                Some(property) => Target::Element(element, property),
                None => return,
            },
            _ => return,
        };
        let Some(value) = self.convert_back(&binding, value) else { return };
        match target {
            Target::Data(data, name) => {
                // Ce que le ViewModel fait de la valeur ne concerne pas le calcul en cours, s'il y en a un.
                if !reactive::untracked(|| data.assign(&name, &value)) {
                    self.note_failure((id, property), data.type_name().to_owned(), &name, true);
                }
            }
            Target::Element(element, property) => self.set_current(element, property, value),
        }
        // La source a pu garder ou corriger autre chose sans prevenir : ce que l'operateur a mis reste alors affiche, comme dans Avalonia.
        let base = self.base_of(id, property);
        let mut current = self.element(id).current.borrow_mut();
        if let Some(index) = current.iter().position(|current| current.property == property)
            && base == current[index].value
        {
            current.swap_remove(index);
        }
    }

    fn convert_back(&self, binding: &Binding, value: &Value) -> Option<Value> {
        let value = match &binding.converter {
            None => value.clone(),
            Some(Converter::Static(name)) => match self.ui.converter(name) {
                Some(converter) => converter.convert_back(&self.ui, value, &self.parameter(binding))?,
                None if &**name == "BoolConverters.Not" => Value::Bool(!value.as_bool()?),
                None => return None,
            },
            Some(Converter::Resource(..)) => return None,
        };
        if binding.negate {
            return Some(Value::Bool(!value.as_bool()?));
        }
        Some(value)
    }
}
