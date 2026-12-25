//! Valeur d'une propriete, avec les priorites d'Avalonia : valeur locale, declencheur de style, gabarit, style, heritage, defaut.

use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};

use super::{Binding, ElementId, Tree};
use crate::{
    controls,
    reactive::{self, Computation, NodeId, Owner, Role, State},
    registry::{PropertyId, properties as p, types as t},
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

/// Regles qui peuvent s'appliquer a un element, de la plus forte a la plus faible.
#[derive(Debug, Default)]
pub(super) struct Frames {
    frames: Vec<Rc<Frame>>,
    /// Faux pendant qu'on les cherche : reconnaitre un selecteur peut demander une valeur de l'element lui-meme.
    complete: bool,
    has_transitions: bool,
}

#[derive(Debug)]
struct Frame {
    rule: Rc<Rule>,
    /// Depend de l'etat (classe, pseudo-classe) : priorite de declencheur.
    trigger: bool,
    /// Etat au dernier calcul, et le calcul lui-meme.
    active: Cell<Option<bool>>,
    is_final: Cell<bool>,
    node: OnceCell<Computation>,
}

/// Rang d'une source de regles dans une meme priorite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Origin {
    Theme,
    TemplatedParentTheme,
    Style,
}

/// Valeurs deja calculees d'un element, par numero de propriete croissant.
#[derive(Debug, Default)]
pub(super) struct ValueCache(Vec<CachedValue>);

#[derive(Debug)]
struct CachedValue {
    property: PropertyId,
    node: Computation,
    /// Dernier resultat. Il est a refaire a chaque lecture s'il vient d'un cycle coupe.
    value: Option<Value>,
    is_final: bool,
}

impl ValueCache {
    /// Vrai si une valeur a deja ete lue.
    pub(super) fn is_used(&self) -> bool {
        !self.0.is_empty()
    }

    fn find(&self, property: PropertyId) -> Result<usize, usize> {
        self.0.binary_search_by_key(&property, |cached| cached.property)
    }

    fn node(&self, property: PropertyId) -> Option<NodeId> {
        self.find(property).ok().map(|index| self.0[index].node.id())
    }

    fn value(&self, property: PropertyId) -> Option<Value> {
        let cached = &self.0[self.find(property).ok()?];
        cached.value.clone().filter(|_| cached.is_final)
    }

    /// Calcul d'une valeur, cree a la premiere demande.
    fn start(&mut self, property: PropertyId, owner: Owner) -> NodeId {
        let index = self.find(property).unwrap_or_else(|index| {
            let cached = CachedValue {
                property,
                node: Computation::new(owner),
                value: None,
                is_final: false,
            };
            self.0.insert(index, cached);
            index
        });
        self.0[index].is_final = false;
        self.0[index].node.id()
    }

    /// Garde un resultat, et rend vrai si quelqu'un a pu lire un resultat different.
    fn finish(&mut self, property: PropertyId, value: &Value, is_final: bool) -> bool {
        let Ok(index) = self.find(property) else { return false };
        let cached = &mut self.0[index];
        cached.is_final = is_final;
        if cached.value.as_ref() == Some(value) {
            return false;
        }
        cached.value.replace(value.clone()).is_some()
    }
}

impl Tree {
    /// Valeur effective d'une propriete.
    pub fn value(&self, id: ElementId, property: PropertyId) -> Value {
        let element = self.element(id);
        let node = element.cache.borrow().node(property);
        if let Some(node) = node {
            self.refresh(node);
            let value = element.cache.borrow().value(property);
            if let Some(value) = value
                && reactive::state(node) == State::Fresh
            {
                reactive::track(node);
                return value;
            }
        }
        self.recompute(id, property)
    }

    fn recompute(&self, id: ElementId, property: PropertyId) -> Value {
        let key = (id, property);
        if self.evaluating.borrow().contains(&key) {
            self.cycle.set(true);
            return self.default_value(id, property);
        }
        if self.evaluating.borrow().is_empty() {
            self.cycle.set(false);
        }
        let owner = self.owner(id, Role::Value(property));
        let node = self.element(id).cache.borrow_mut().start(property, owner);
        self.evaluating.borrow_mut().push(key);
        reactive::begin(node);
        let value = self.compute(id, property);
        reactive::end();
        self.evaluating.borrow_mut().pop();
        // Une valeur obtenue en coupant un cycle ne vaut que pour ce calcul-la.
        let is_final = !self.cycle.get() || self.evaluating.borrow().is_empty();
        if self.element(id).cache.borrow_mut().finish(property, &value, is_final) {
            reactive::recomputed(node);
        }
        reactive::track(node);
        value
    }

    fn owner(&self, id: ElementId, role: Role) -> Owner {
        Owner {
            tree: self.number,
            element: id,
            role,
        }
    }

    /// Met un calcul a jour s'il le faut. Une mesure, un placement ou un dessin est seulement verifie : c'est a l'appelant de le refaire.
    pub(crate) fn refresh(&self, node: NodeId) {
        if reactive::state(node) == State::Check && reactive::start_check(node) {
            for source in reactive::sources(node) {
                self.refresh(source);
                if reactive::state(node) == State::Stale {
                    break;
                }
            }
            reactive::end_check(node);
            reactive::confirm(node);
        }
        if reactive::state(node) != State::Stale {
            return;
        }
        let Some(owner) = reactive::owner(node).filter(|owner| owner.tree == self.number && self.get(owner.element).is_some()) else {
            return;
        };
        reactive::untracked(|| match owner.role {
            Role::Value(property) => {
                self.recompute(owner.element, property);
            }
            Role::Frames => {
                self.frames(owner.element);
            }
            Role::Rule(index) => {
                let frames = self.frames(owner.element);
                if let Some(frame) = frames.frames.get(usize::from(index)) {
                    self.is_active(owner.element, usize::from(index), frame);
                }
            }
            Role::Measure | Role::Arrange | Role::Compose | Role::Paint | Role::Watch => {}
        });
    }

    pub fn default_value(&self, id: ElementId, property: PropertyId) -> Value {
        self.registry().default_value(self.element(id).type_id, property).clone()
    }

    fn compute(&self, id: ElementId, property: PropertyId) -> Value {
        let target = self.target_value(id, property);
        self.slide(id, property, target)
    }

    /// Valeur vers laquelle une transition glisse.
    fn target_value(&self, id: ElementId, property: PropertyId) -> Value {
        let base = self.base_value(id, property);
        let mut current = self.element(id).current.borrow_mut();
        let Some(index) = current.iter().position(|c| c.property == property) else {
            return base;
        };
        if current[index].base == base {
            return current[index].value.clone();
        }
        // La source a change depuis : elle reprend la main.
        current.swap_remove(index);
        base
    }

    /// Valeur que donne la source, sans ce que l'operateur y a mis, hors de tout calcul.
    pub(super) fn base_of(&self, id: ElementId, property: PropertyId) -> Value {
        reactive::untracked(|| self.base_value(id, property))
    }

    /// Valeur sans ce que l'operateur y a mis.
    fn base_value(&self, id: ElementId, property: PropertyId) -> Value {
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
        self.follow_value(id, property);
        self.own_source(id, property).is_some()
    }

    /// Relie le calcul en cours a une valeur dont il ne lit que la source.
    fn follow_value(&self, id: ElementId, property: PropertyId) {
        if !self.evaluating.borrow().contains(&(id, property)) {
            self.value(id, property);
        }
    }

    /// Vrai si la propriete suit une liaison qui n'aboutit pas (ViewModel absent, chemin inconnu), meme si une valeur de repli la remplace.
    pub fn is_unresolved(&self, id: ElementId, property: PropertyId) -> bool {
        self.follow_value(id, property);
        matches!(self.own_source(id, property), Some(Source::Binding(binding)) if self.follow(id, property, &binding).is_none())
    }

    /// Source la plus forte, hors heritage et valeur par defaut.
    pub(super) fn own_source(&self, id: ElementId, property: PropertyId) -> Option<Source> {
        let element = self.element(id);
        let find = |values: &[(PropertyId, Source)]| values.iter().find(|(p, _)| *p == property).map(|(_, s)| s.clone());
        if let Some(source) = find(&element.local) {
            return Some(source);
        }
        let frames = self.frames(id);
        // Les regles d'un element dependent de son theme : les y relier ferait un cercle.
        if property != p::THEME
            && let Some(node) = element.frames_node.get()
        {
            reactive::track(node.id());
        }
        let from_frames = |trigger: bool| {
            let mut candidates = frames.frames.iter().enumerate().filter(|(_, frame)| frame.trigger == trigger);
            candidates.find_map(|(index, frame)| frame.rule.setter(property).filter(|_| self.is_active(id, index, frame)).cloned())
        };
        from_frames(true)
            .or_else(|| find(&element.template_values))
            .or_else(|| from_frames(false))
    }

    /// Source d'une propriete, pour savoir si une liaison la donne.
    pub(crate) fn own_source_of(&self, id: ElementId, property: PropertyId) -> Option<Source> {
        reactive::untracked(|| self.own_source(id, property))
    }

    fn is_active(&self, id: ElementId, index: usize, frame: &Frame) -> bool {
        let Some(selector) = frame.rule.selector.as_ref().filter(|_| frame.trigger) else {
            return true;
        };
        let owner = self.owner(id, Role::Rule(index as u16));
        let node = frame.node.get_or_init(|| Computation::new(owner)).id();
        if reactive::state(node) == State::Check {
            self.refresh(node);
        }
        if let Some(active) = frame.active.get().filter(|_| frame.is_final.get())
            && reactive::state(node) == State::Fresh
        {
            reactive::track(node);
            return active;
        }
        if self.evaluating.borrow().is_empty() {
            self.cycle.set(false);
        }
        reactive::begin(node);
        let active = selector.matches(self, id) != Match::Sometimes(false);
        reactive::end();
        frame.is_final.set(!self.cycle.get());
        if frame.active.replace(Some(active)).is_some_and(|old| old != active) {
            reactive::recomputed(node);
        }
        reactive::track(node);
        active
    }

    /// Regles candidates d'un element : theme, theme du controle dont il est une partie, puis styles de l'application et de ses parents.
    fn frames(&self, id: ElementId) -> Rc<Frames> {
        let element = self.element(id);
        let owner = self.owner(id, Role::Frames);
        let node = element.frames_node.get_or_init(|| Computation::new(owner)).id();
        let known = element.frames.borrow().clone();
        if let Some(frames) = &known {
            if !frames.complete {
                self.cycle.set(true);
                return frames.clone();
            }
            if reactive::state(node) == State::Check {
                self.refresh(node);
            }
            if reactive::state(node) == State::Fresh {
                return frames.clone();
            }
        }
        reactive::begin(node);
        let frames = self.find_frames(id);
        reactive::end();
        // A rang et regles egaux, les anciennes gardent leur etat.
        if let Some(known) = known.filter(|known| known.is_same(&frames)) {
            *element.frames.borrow_mut() = Some(known.clone());
            return known;
        }
        *element.frames.borrow_mut() = Some(frames.clone());
        reactive::recomputed(node);
        frames
    }

    /// Vrai si le fichier ou une regle de l'element, active ou non, lui donne des transitions.
    pub(super) fn has_transitions(&self, id: ElementId) -> bool {
        let frames = self.frames(id);
        if let Some(node) = self.element(id).frames_node.get() {
            reactive::track(node.id());
        }
        frames.has_transitions || self.element(id).local.iter().any(|(property, _)| *property == p::TRANSITIONS)
    }

    /// Suit une valeur a transition : elle est refaite des qu'elle change.
    pub(super) fn follow_changes(&self, id: ElementId, property: PropertyId) {
        if let Some(node) = self.element(id).cache.borrow().node(property) {
            reactive::follow(node);
        }
    }

    fn find_frames(&self, id: ElementId) -> Rc<Frames> {
        *self.element(id).frames.borrow_mut() = Some(Rc::default());
        let mut found: Vec<(Origin, Rc<Frame>)> = Vec::new();
        let add = |found: &mut Vec<_>, origin: Origin, rule: &Rc<Rule>, without_selector: Match| {
            let result = rule.selector.as_ref().map_or(without_selector, |s| s.may_match(self, id));
            if result != Match::Never {
                let frame = Frame {
                    rule: rule.clone(),
                    trigger: matches!(result, Match::Sometimes(_)),
                    active: Cell::new(None),
                    is_final: Cell::new(false),
                    node: OnceCell::new(),
                };
                found.push((origin, Rc::new(frame)));
            }
        };
        for rule in self.ui.styles().rules.iter().chain(&self.ui.motion_styles().rules) {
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
        Rc::new(Frames::sorted(&found, true))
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
                if element.resources.is_some() {
                    element.signals.resources.track();
                }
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
            Source::Binding(binding) => self.evaluate_binding(id, property, binding),
        };
        found
            .and_then(|value| self.registry().property(property).kind.convert(value))
            .unwrap_or_else(|| self.default_value(id, property))
    }

    /// Valeur d'une source qui n'est pas celle d'une propriete posee : la commande d'un raccourci.
    pub(crate) fn source_value(&self, id: ElementId, property: PropertyId, source: &Source) -> Value {
        reactive::untracked(|| self.evaluate(id, property, source))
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
        self.element_mut(id)
            .current
            .get_mut()
            .retain(|current| current.property != property);
        self.source_changed(id, property);
    }

    pub fn clear_value(&mut self, id: ElementId, property: PropertyId) {
        self.element_mut(id).local.retain(|(p, _)| *p != property);
        self.source_changed(id, property);
    }

    pub(super) fn source_changed(&self, id: ElementId, property: PropertyId) {
        let node = self.element(id).cache.borrow().node(property);
        if let Some(node) = node {
            reactive::invalidate(node);
        }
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
        self.source_changed(id, property);
    }
}

fn set(values: &mut Vec<(PropertyId, Source)>, property: PropertyId, source: Source) {
    match values.iter_mut().find(|(p, _)| *p == property) {
        Some((_, old)) => *old = source,
        None => values.push((property, source)),
    }
}

impl Frames {
    fn is_same(&self, other: &Self) -> bool {
        self.frames.len() == other.frames.len()
            && std::iter::zip(&self.frames, &other.frames).all(|(a, b)| a.trigger == b.trigger && Rc::ptr_eq(&a.rule, &b.rule))
    }

    /// Range des regles donnees de la plus faible a la plus forte : a rang egal, la derniere l'emporte.
    fn sorted(frames: &[(Origin, Rc<Frame>)], complete: bool) -> Self {
        let mut sorted: Vec<_> = frames.iter().rev().collect();
        sorted.sort_by_key(|(origin, _)| std::cmp::Reverse(*origin));
        Self {
            has_transitions: frames.iter().any(|(_, frame)| frame.rule.setter(p::TRANSITIONS).is_some()),
            frames: sorted.into_iter().map(|(_, frame)| frame.clone()).collect(),
            complete,
        }
    }
}
