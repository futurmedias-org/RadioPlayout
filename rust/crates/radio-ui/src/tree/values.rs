//! Valeur d'une propriete, avec les priorites d'Avalonia : valeur locale, declencheur de style, gabarit, style, heritage, defaut.

use std::{cell::Cell, collections::HashMap, rc::Rc};

use super::{ElementId, Tree};
use crate::{
    controls, converters,
    registry::{PropertyId, TypeId, properties as p, types as t},
    style::{ControlTheme, Match, Rule, Scope, type_key},
    value::{Thickness, Value},
};

/// D'ou vient une valeur.
#[derive(Debug, Clone)]
pub enum Source {
    Value(Value),
    /// `StaticResource` ou `DynamicResource`, cherchee d'abord dans les dictionnaires du fichier si elle est statique.
    Resource {
        key: Rc<str>,
        scope: Option<Scope>,
    },
    Binding(Rc<Binding>),
}

/// Une liaison. Celles vers un autre element sont suivies ici ; celles vers un ViewModel attendent l'etage `binding`.
#[derive(Debug, Clone, Default)]
pub struct Binding {
    pub source: BindingSource,
    pub path: Vec<Rc<str>>,
    /// `!Chemin`.
    pub negate: bool,
    pub converter: Option<Converter>,
    pub parameter: Option<Value>,
    pub fallback: Option<Value>,
    pub string_format: Option<Rc<str>>,
    /// Liaisons d'un `MultiBinding`.
    pub parts: Vec<Rc<Binding>>,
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
    /// Plusieurs liaisons reunies par un convertisseur.
    Multiple,
    /// Membre statique du programme (`x:Static`), donne par `Ui::set_member`.
    Member(Rc<str>),
    /// Extension propre a l'application (`c:Key`), connue de l'etage `binding`.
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

/// Regles qui peuvent s'appliquer a un element, de la plus forte a la plus faible.
#[derive(Debug, Default)]
pub(super) struct Frames {
    frames: Vec<Rc<Frame>>,
    /// Faux pendant qu'on les cherche : reconnaitre un selecteur peut demander une valeur de l'element lui-meme.
    complete: bool,
}

#[derive(Debug)]
struct Frame {
    rule: Rc<Rule>,
    /// Depend de l'etat (classe, pseudo-classe) : priorite de declencheur.
    trigger: bool,
    /// Etat au dernier calcul, et version de l'arbre a ce moment.
    active: Cell<(u64, bool)>,
}

/// Rang d'une source de regles dans une meme priorite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    Theme,
    TemplatedParentTheme,
    Style,
}

#[derive(Debug, Default)]
pub(super) struct ValueCache {
    version: u64,
    values: HashMap<PropertyId, Value>,
}

impl ValueCache {
    /// Vrai si une valeur a deja ete lue.
    pub(super) fn is_used(&self) -> bool {
        self.version != 0
    }
}

impl Tree {
    /// Valeur effective d'une propriete.
    pub fn value(&self, id: ElementId, property: PropertyId) -> Value {
        {
            let cache = self.element(id).cache.borrow();
            if cache.version == self.version
                && let Some(value) = cache.values.get(&property)
            {
                return value.clone();
            }
        }
        let key = (id, property);
        if self.evaluating.borrow().contains(&key) {
            self.cycle.set(true);
            return self.default_value(id, property);
        }
        if self.evaluating.borrow().is_empty() {
            self.cycle.set(false);
        }
        self.evaluating.borrow_mut().push(key);
        let value = self.compute(id, property);
        self.evaluating.borrow_mut().pop();
        // Une valeur obtenue en coupant un cycle ne vaut que pour ce calcul-la.
        if !self.cycle.get() || self.evaluating.borrow().is_empty() {
            let mut cache = self.element(id).cache.borrow_mut();
            if cache.version != self.version {
                cache.version = self.version;
                cache.values.clear();
            }
            cache.values.insert(property, value.clone());
        }
        value
    }

    pub fn default_value(&self, id: ElementId, property: PropertyId) -> Value {
        self.registry().default_value(self.element(id).type_id, property).clone()
    }

    fn compute(&self, id: ElementId, property: PropertyId) -> Value {
        if let Some(value) = controls::imposed_value(self, id, property) {
            return value;
        }
        if let Some(source) = self.own_source(id, property) {
            return self.evaluate(id, property, &source);
        }
        if self.registry().property(property).inherits
            && let Some(parent) = self.inheritance_parent(id)
        {
            // Le defaut propre a un type (`Bold`, `BigTime`) ne cede qu'a une valeur vraiment donnee par un parent.
            let default = self.default_value(id, property);
            let is_own = default != self.registry().property(property).default;
            if is_own && !self.is_given_above(id, property) {
                return default;
            }
            return self.value(parent, property);
        }
        self.default_value(id, property)
    }

    fn is_given_above(&self, id: ElementId, property: PropertyId) -> bool {
        std::iter::successors(self.inheritance_parent(id), |id| self.inheritance_parent(*id)).any(|id| self.is_set(id, property))
    }

    pub fn inheritance_parent(&self, id: ElementId) -> Option<ElementId> {
        let element = self.element(id);
        element.inheritance_parent.or(element.logical_parent)
    }

    /// Vrai si l'element lui-meme (et non un parent) donne une valeur a la propriete.
    pub fn is_set(&self, id: ElementId, property: PropertyId) -> bool {
        self.own_source(id, property).is_some()
    }

    /// Vrai si la propriete suit une liaison qui n'aboutit pas (ViewModel absent, chemin inconnu), meme si une valeur de repli la remplace.
    pub fn is_unresolved(&self, id: ElementId, property: PropertyId) -> bool {
        matches!(self.own_source(id, property), Some(Source::Binding(binding)) if self.follow(id, &binding).is_none())
    }

    /// Source la plus forte, hors heritage et valeur par defaut.
    fn own_source(&self, id: ElementId, property: PropertyId) -> Option<Source> {
        let element = self.element(id);
        let find = |values: &[(PropertyId, Source)]| values.iter().find(|(p, _)| *p == property).map(|(_, s)| s.clone());
        if let Some(source) = find(&element.local) {
            return Some(source);
        }
        let frames = self.frames(id);
        let from_frames = |trigger: bool| {
            frames
                .frames
                .iter()
                .filter(|frame| frame.trigger == trigger)
                .find_map(|frame| frame.rule.setter(property).filter(|_| self.is_active(id, frame)).cloned())
        };
        from_frames(true)
            .or_else(|| find(&element.template_values))
            .or_else(|| from_frames(false))
    }

    fn is_active(&self, id: ElementId, frame: &Frame) -> bool {
        if !frame.trigger {
            return true;
        }
        let (version, active) = frame.active.get();
        if version == self.version {
            return active;
        }
        let active = match &frame.rule.selector {
            Some(selector) => selector.matches(self, id) != Match::Sometimes(false),
            None => true,
        };
        if !self.cycle.get() {
            frame.active.set((self.version, active));
        }
        active
    }

    /// Regles candidates d'un element : theme, theme du controle dont il est une partie, puis styles de l'application et de ses parents.
    fn frames(&self, id: ElementId) -> Rc<Frames> {
        if let Some(frames) = self.element(id).frames.borrow().as_ref() {
            if !frames.complete {
                self.cycle.set(true);
            }
            return frames.clone();
        }
        *self.element(id).frames.borrow_mut() = Some(Rc::default());
        let mut found: Vec<(Origin, Rc<Frame>)> = Vec::new();
        let add = |found: &mut Vec<_>, origin: Origin, rule: &Rc<Rule>, without_selector: Match| {
            let result = rule.selector.as_ref().map_or(without_selector, |s| s.matches(self, id));
            if result != Match::Never {
                let frame = Frame {
                    rule: rule.clone(),
                    trigger: matches!(result, Match::Sometimes(_)),
                    active: Cell::new((0, false)),
                };
                found.push((origin, Rc::new(frame)));
            }
        };
        for rule in &self.ui.styles().rules {
            add(&mut found, Origin::Style, rule, Match::Never);
        }
        let mut hosts: Vec<ElementId> = vec![id];
        hosts.extend(self.logical_ancestors(id));
        for host in hosts.into_iter().rev() {
            if let Some(sheet) = &self.element(host).styles {
                let without_selector = if host == id { Match::Always } else { Match::Never };
                for rule in &sheet.rules {
                    add(&mut found, Origin::Style, rule, without_selector);
                }
            }
        }
        let parent_theme = self.element(id).templated_parent.and_then(|parent| self.theme(parent));
        for rule in parent_theme.iter().flat_map(|theme| theme.all_rules()) {
            add(&mut found, Origin::TemplatedParentTheme, &rule, Match::Always);
        }
        // Le theme du controle vient en dernier : les styles et le theme du parent peuvent eux-memes le changer.
        *self.element(id).frames.borrow_mut() = Some(Rc::new(Frames::sorted(&found, false)));
        for rule in self.theme(id).iter().flat_map(|theme| theme.all_rules()) {
            add(&mut found, Origin::Theme, &rule, Match::Always);
        }
        let frames = Rc::new(Frames::sorted(&found, true));
        *self.element(id).frames.borrow_mut() = Some(frames.clone());
        self.element(id).cache.take();
        frames
    }

    /// Theme d'un controle : sa propriete `Theme`, sinon la ressource de son type.
    pub fn theme(&self, id: ElementId) -> Option<Rc<ControlTheme>> {
        if let Value::Theme(theme) = self.value(id, p::THEME) {
            return Some(theme);
        }
        if !self.is_a(id, t::CONTROL) {
            return None;
        }
        let key = self.registry().type_info(self.element(id).type_id).style_key;
        let name = &self.registry().type_info(key).name;
        match self.find_resource(id, &type_key(name)) {
            Some(Value::Theme(theme)) => Some(theme),
            _ => None,
        }
    }

    pub fn logical_ancestors(&self, id: ElementId) -> impl Iterator<Item = ElementId> + '_ {
        std::iter::successors(self.element(id).logical_parent, |id| self.element(*id).logical_parent)
    }

    /// Ressource vue depuis un element : ses parents, puis l'application.
    pub fn find_resource(&self, id: ElementId, key: &str) -> Option<Value> {
        std::iter::once(id)
            .chain(self.logical_ancestors(id))
            .find_map(|host| {
                let element = self.element(host);
                let find = |dictionary| Scope::default().inside(dictionary).find(key, &*self.ui);
                element
                    .resources
                    .clone()
                    .and_then(find)
                    .or_else(|| element.styles.as_ref().and_then(|sheet| find(sheet.resources.clone())))
            })
            .or_else(|| self.ui.find_resource(key))
    }

    /// Valeur d'une source, adaptee au type de la propriete. Une source sans resultat donne la valeur par defaut, comme dans Avalonia.
    fn evaluate(&self, id: ElementId, property: PropertyId, source: &Source) -> Value {
        let found = match source {
            Source::Value(value) => return value.clone(),
            Source::Resource { key, scope } => scope
                .as_ref()
                .and_then(|scope| scope.find(key, &*self.ui))
                .or_else(|| self.find_resource(id, key))
                .filter(|value| !value.is_null()),
            Source::Binding(binding) => self.evaluate_binding(id, binding),
        };
        found
            .and_then(|value| self.registry().property(property).kind.convert(value))
            .unwrap_or_else(|| self.default_value(id, property))
    }

    /// Resultat d'une liaison vers un element. `None` si elle vise un ViewModel ou un chemin absent.
    pub fn evaluate_binding(&self, id: ElementId, binding: &Binding) -> Option<Value> {
        self.follow(id, binding).or_else(|| binding.fallback.clone())
    }

    fn follow(&self, id: ElementId, binding: &Binding) -> Option<Value> {
        let mut value = match &binding.source {
            BindingSource::Multiple => {
                let values: Vec<Value> = binding
                    .parts
                    .iter()
                    .map(|part| self.evaluate_binding(id, part))
                    .collect::<Option<_>>()?;
                return match binding.converter.as_ref()? {
                    Converter::Static(name) => converters::convert_many(name, &values),
                    Converter::Resource(key, scope) => match self.converter(id, key, scope)? {
                        Value::Object(object) => converters::convert_many(&object.name.local, &values),
                        _ => None,
                    },
                };
            }
            BindingSource::Member(name) => {
                let path = std::iter::once(name).chain(&binding.path).map(|part| &**part);
                self.ui.member(&path.collect::<Vec<_>>().join("."))?
            }
            BindingSource::DataContext => self.follow_path(self.value(id, p::DATA_CONTEXT), &binding.path)?,
            source => self.follow_path(Value::Element(self.binding_source(id, source)?), &binding.path)?,
        };
        if binding.negate {
            value = Value::Bool(!value.as_bool()?);
        }
        if let Some(converter) = &binding.converter {
            value = match converter {
                Converter::Static(name) => converters::convert(name, &value, binding.parameter.as_ref())?,
                Converter::Resource(key, scope) => {
                    let Value::Object(object) = self.converter(id, key, scope)? else {
                        return None;
                    };
                    converters::convert_with(&object, &value)?
                }
            };
        }
        if let Some(format) = &binding.string_format {
            value = Value::text(&converters::format(format, &value));
        }
        Some(value)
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
            BindingSource::Ancestor { kind, level } => {
                // Un element pas encore place dans l'arbre visuel y est rattache par son parent logique.
                let up = |id: ElementId| self.element(id).visual_parent.or(self.element(id).logical_parent);
                std::iter::successors(up(id), |id| up(*id))
                    .filter(|a| kind.is_none_or(|kind| self.is_a(*a, kind)))
                    .nth(*level)
            }
        }
    }

    fn follow_path(&self, start: Value, path: &[Rc<str>]) -> Option<Value> {
        let mut value = start;
        for segment in path {
            value = match &value {
                Value::Element(id) => self.member(*id, segment)?,
                Value::Record(members) => members.get(segment)?.clone(),
                Value::Rect(rect) => Value::Double(match &**segment {
                    "Width" => rect.width,
                    "Height" => rect.height,
                    "X" | "Left" => rect.x,
                    "Y" | "Top" => rect.y,
                    _ => return None,
                }),
                Value::Point(point) => Value::Double(match &**segment {
                    "X" => point.x,
                    "Y" => point.y,
                    _ => return None,
                }),
                _ => return None,
            };
        }
        Some(value)
    }

    fn member(&self, id: ElementId, name: &str) -> Option<Value> {
        if let Some(value) = controls::computed_property(self, id, name) {
            return Some(value);
        }
        // `(Grid.Row)` ou `Proprietaire.Nom`.
        let name = name.trim_start_matches('(').trim_end_matches(')');
        let property = match name.split_once('.') {
            Some((owner, name)) => self.registry().find_property(self.registry().find_type("", owner)?, name)?,
            None => self.registry().find_property(self.element(id).type_id, name)?,
        };
        Some(self.value(id, property))
    }

    pub fn double(&self, id: ElementId, property: PropertyId) -> f64 {
        self.value(id, property).as_double().unwrap_or_default()
    }

    pub fn bool(&self, id: ElementId, property: PropertyId) -> bool {
        self.value(id, property).as_bool().unwrap_or_default()
    }

    pub fn thickness(&self, id: ElementId, property: PropertyId) -> Thickness {
        match self.value(id, property) {
            Value::Thickness(thickness) => thickness,
            _ => Thickness::uniform(0.0),
        }
    }

    pub fn enumeration(&self, id: ElementId, property: PropertyId) -> i32 {
        match self.value(id, property) {
            Value::Enum(value) => value,
            _ => 0,
        }
    }

    /// Pose une valeur locale, la plus forte.
    pub fn set_value(&mut self, id: ElementId, property: PropertyId, source: Source) {
        set(&mut self.element_mut(id).local, property, source);
        self.touch(id);
    }

    pub fn clear_value(&mut self, id: ElementId, property: PropertyId) {
        self.element_mut(id).local.retain(|(p, _)| *p != property);
        self.touch(id);
    }

    /// Pose une valeur calculee par un controle ; rien n'est perime si elle n'a pas change.
    pub(crate) fn update_value(&mut self, id: ElementId, property: PropertyId, value: Value) {
        let current = self.element(id).local.iter().find(|(p, _)| *p == property);
        if !matches!(current, Some((_, Source::Value(old))) if *old == value) {
            self.set_value(id, property, Source::Value(value));
        }
    }

    /// Pose une valeur ecrite dans un gabarit : un declencheur de style l'emporte sur elle.
    pub(crate) fn set_template_value(&mut self, id: ElementId, property: PropertyId, source: Source) {
        set(&mut self.element_mut(id).template_values, property, source);
        self.touch(id);
    }
}

fn set(values: &mut Vec<(PropertyId, Source)>, property: PropertyId, source: Source) {
    match values.iter_mut().find(|(p, _)| *p == property) {
        Some((_, old)) => *old = source,
        None => values.push((property, source)),
    }
}

impl Frames {
    /// Range des regles donnees de la plus faible a la plus forte : a rang egal, la derniere l'emporte.
    fn sorted(frames: &[(Origin, Rc<Frame>)], complete: bool) -> Self {
        let mut sorted: Vec<_> = frames.iter().rev().collect();
        sorted.sort_by_key(|(origin, _)| std::cmp::Reverse(*origin));
        Self {
            frames: sorted.into_iter().map(|(_, frame)| frame.clone()).collect(),
            complete,
        }
    }
}
