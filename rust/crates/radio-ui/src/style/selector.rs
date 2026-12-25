//! Selecteurs de style : lecture, et comparaison avec un element. Le portage suit `Selector.Match` d'Avalonia, y compris la difference entre
//! « toujours vrai » et « vrai pour l'instant » : c'est elle qui donne a un style la priorite d'un declencheur.

use std::rc::Rc;

use crate::{
    registry::{PropertyId, TypeId},
    tree::{ElementId, Tree},
    value::Value,
};

/// Resultat d'une comparaison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    Never,
    /// Depend d'une classe, d'une pseudo-classe, d'une propriete ou du rang ; vrai ou faux en ce moment.
    Sometimes(bool),
    Always,
}

impl Match {
    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Never, _) | (_, Self::Never) => Self::Never,
            (Self::Sometimes(a), Self::Sometimes(b)) => Self::Sometimes(a && b),
            (Self::Sometimes(a), Self::Always) | (Self::Always, Self::Sometimes(a)) => Self::Sometimes(a),
            (Self::Always, Self::Always) => Self::Always,
        }
    }

    fn or(matches: impl Iterator<Item = Self>) -> Self {
        let mut result = Self::Never;
        for m in matches {
            match m {
                Self::Never => {}
                Self::Always => return Self::Always,
                Self::Sometimes(active) => {
                    result = Self::Sometimes(active || result == Self::Sometimes(true));
                }
            }
        }
        result
    }
}

/// Une liste d'alternatives : `Button.primary, Button.ghost > c|Icon`.
#[derive(Debug, Clone, PartialEq)]
pub struct Selector {
    alternatives: Vec<Chain>,
}

/// Des conditions reliees de gauche a droite : `ListBoxItem:selected /template/ ContentPresenter`.
#[derive(Debug, Clone, PartialEq)]
struct Chain {
    /// La derniere porte sur l'element lui-meme ; chacune est precedee du lien qui la rattache a la suivante.
    steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
struct Step {
    conditions: Vec<Condition>,
    /// Lien avec l'etape precedente.
    link: Option<Link>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    Child,
    Descendant,
    Template,
}

#[derive(Debug, Clone, PartialEq)]
enum Condition {
    Name {
        /// Type vise, et s'il doit etre exact.
        kind: Option<(TypeId, bool)>,
        name: Option<Rc<str>>,
        /// Classes ; les pseudo-classes gardent leurs deux points.
        classes: Vec<Rc<str>>,
    },
    Property(PropertyId, Value),
    Not(Box<Selector>),
    NthChild {
        step: i64,
        offset: i64,
        from_end: bool,
    },
    Nesting(Rc<Nesting>),
}

/// Ce que designe `^` : le selecteur du style parent, ou le type vise par le theme.
#[derive(Debug, Clone, PartialEq)]
pub enum Nesting {
    Style(Selector),
    Theme(TypeId),
}

/// Noms de types et de proprietes, tels que les connait le fichier lu.
pub trait Names {
    fn find_type(&self, prefix: &str, name: &str) -> Option<TypeId>;
    /// Propriete `Nom` du type vise, ou `Proprietaire.Nom`, avec sa valeur lue depuis le texte.
    fn property(&self, target: Option<TypeId>, name: &str, value: &str) -> Option<(PropertyId, Value)>;
}

impl Selector {
    /// Lit un selecteur. `nesting` est ce que designe `^`.
    pub fn parse(text: &str, names: &dyn Names, nesting: Option<&Rc<Nesting>>) -> Result<Self, String> {
        let mut parser = Parser {
            text,
            rest: text.trim(),
            names,
            nesting,
        };
        let selector = parser.list()?;
        if parser.rest.is_empty() {
            Ok(selector)
        } else {
            Err(parser.error("fin attendue"))
        }
    }

    /// Selecteur d'un theme de controle lui-meme.
    pub fn theme(target: TypeId) -> Self {
        Self {
            alternatives: vec![Chain {
                steps: vec![Step {
                    conditions: vec![Condition::Nesting(Rc::new(Nesting::Theme(target)))],
                    link: None,
                }],
            }],
        }
    }

    /// Type des elements vises, qui donne leur type aux proprietes des accesseurs.
    pub fn target_type(&self) -> Option<TypeId> {
        let step = self.alternatives.first()?.steps.last()?;
        step.conditions.iter().rev().find_map(|condition| match condition {
            Condition::Name { kind, .. } => kind.map(|(id, _)| id),
            Condition::Nesting(nesting) => match &**nesting {
                Nesting::Style(selector) => selector.target_type(),
                Nesting::Theme(id) => Some(*id),
            },
            _ => None,
        })
    }

    pub fn matches(&self, tree: &Tree, element: ElementId) -> Match {
        self.compare(tree, element, true)
    }

    /// Dit seulement si le selecteur peut s'appliquer, sans lire ce qui peut changer (classes, valeurs, rang) : la reponse ne depend que de la place de
    /// l'element dans l'arbre.
    pub fn may_match(&self, tree: &Tree, element: ElementId) -> Match {
        self.compare(tree, element, false)
    }

    fn compare(&self, tree: &Tree, element: ElementId, live: bool) -> Match {
        Match::or(
            self.alternatives
                .iter()
                .map(|chain| chain.compare(tree, element, chain.steps.len(), live)),
        )
    }
}

impl Chain {
    /// Compare les `count` premieres etapes, la derniere d'entre elles portant sur `element`.
    fn compare(&self, tree: &Tree, element: ElementId, count: usize, live: bool) -> Match {
        let Some(step) = count.checked_sub(1).and_then(|i| self.steps.get(i)) else {
            return Match::Always;
        };
        let own = step.compare(tree, element, live);
        let Some(link) = step.link.filter(|_| own != Match::Never) else {
            return own;
        };
        let node = tree.element(element);
        let linked = match link {
            Link::Child => node
                .logical_parent
                .map_or(Match::Never, |parent| self.compare(tree, parent, count - 1, live)),
            Link::Template => node
                .templated_parent
                .map_or(Match::Never, |parent| self.compare(tree, parent, count - 1, live)),
            Link::Descendant => {
                let ancestors = std::iter::successors(node.logical_parent, |id| tree.element(*id).logical_parent);
                Match::or(ancestors.map(|ancestor| self.compare(tree, ancestor, count - 1, live)))
            }
        };
        own.and(linked)
    }
}

impl Step {
    /// Toutes les conditions doivent etre vraies. Comme dans Avalonia, c'est la derniere qui dit si le resultat peut changer.
    fn compare(&self, tree: &Tree, element: ElementId, live: bool) -> Match {
        let mut active = true;
        let mut last = Match::Always;
        for condition in &self.conditions {
            last = condition.compare(tree, element, live);
            match last {
                Match::Never => return Match::Never,
                Match::Sometimes(now) => active &= now,
                Match::Always => {}
            }
        }
        if last == Match::Always {
            Match::Always
        } else {
            Match::Sometimes(active)
        }
    }
}

impl Condition {
    fn compare(&self, tree: &Tree, element: ElementId, live: bool) -> Match {
        let node = tree.element(element);
        let registry = tree.registry();
        match self {
            Self::Name { kind, name, classes } => {
                if let Some((wanted, exact)) = kind {
                    let key = registry.type_info(node.type_id).style_key;
                    if !(if *exact { key == *wanted } else { registry.is_a(key, *wanted) }) {
                        return Match::Never;
                    }
                }
                if name.is_some() && node.name != *name {
                    return Match::Never;
                }
                if classes.is_empty() {
                    return Match::Always;
                }
                Match::Sometimes(!live || classes.iter().all(|class| tree.has_class(element, class)))
            }
            Self::Property(property, value) => Match::Sometimes(!live || tree.value(element, *property) == *value),
            Self::Not(selector) => match selector.compare(tree, element, live) {
                Match::Never => Match::Always,
                Match::Always => Match::Never,
                Match::Sometimes(active) => Match::Sometimes(!active),
            },
            Self::NthChild { step, offset, from_end } => {
                if node.logical_parent.is_none() {
                    return Match::Never;
                }
                if !live {
                    return Match::Sometimes(true);
                }
                let Some((index, count)) = tree.child_position(element) else {
                    return Match::Sometimes(false);
                };
                let rank = if *from_end { count.saturating_sub(index) } else { index + 1 } as i64;
                let distance = rank - offset;
                Match::Sometimes(match step {
                    0 => distance == 0,
                    step => distance % step == 0 && distance / step >= 0,
                })
            }
            Self::Nesting(nesting) => match &**nesting {
                Nesting::Style(selector) => selector.compare(tree, element, live),
                Nesting::Theme(target) => {
                    let key = registry.type_info(node.type_id).style_key;
                    if registry.is_a(key, *target) { Match::Always } else { Match::Never }
                }
            },
        }
    }
}

struct Parser<'a> {
    text: &'a str,
    rest: &'a str,
    names: &'a dyn Names,
    nesting: Option<&'a Rc<Nesting>>,
}

impl<'a> Parser<'a> {
    fn error(&self, message: &str) -> String {
        format!("sélecteur « {} » : {message} devant « {} »", self.text, self.rest)
    }

    fn take(&mut self, prefix: &str) -> bool {
        match self.rest.strip_prefix(prefix) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn identifier(&mut self) -> Result<&'a str, String> {
        let end = self
            .rest
            .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-')))
            .unwrap_or(self.rest.len());
        if end == 0 {
            return Err(self.error("nom attendu"));
        }
        let (name, rest) = self.rest.split_at(end);
        self.rest = rest;
        Ok(name)
    }

    /// `Type` ou `prefixe|Type`.
    fn type_name(&mut self) -> Result<TypeId, String> {
        let first = self.identifier()?;
        let (prefix, name) = if self.take("|") { (first, self.identifier()?) } else { ("", first) };
        self.names
            .find_type(prefix, name)
            .ok_or_else(|| self.error(&format!("type « {name} » inconnu")))
    }

    fn argument<T>(&mut self, read: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        if !self.take("(") {
            return Err(self.error("« ( » attendue"));
        }
        self.rest = self.rest.trim_start();
        let value = read(self)?;
        self.rest = self.rest.trim_start();
        if self.take(")") {
            Ok(value)
        } else {
            Err(self.error("« ) » attendue"))
        }
    }

    fn list(&mut self) -> Result<Selector, String> {
        let mut alternatives = vec![self.chain()?];
        while self.take(",") {
            self.rest = self.rest.trim_start();
            alternatives.push(self.chain()?);
        }
        Ok(Selector { alternatives })
    }

    fn chain(&mut self) -> Result<Chain, String> {
        let mut steps: Vec<Step> = Vec::new();
        let mut link = None;
        loop {
            let target = steps.last().and(None);
            let conditions = self.conditions(target)?;
            steps.push(Step { conditions, link });
            let blank = self.rest.starts_with(char::is_whitespace);
            self.rest = self.rest.trim_start();
            link = Some(if self.take("/template/") {
                Link::Template
            } else if self.take(">") {
                Link::Child
            } else if blank && !self.rest.is_empty() && !self.rest.starts_with([',', ')']) {
                Link::Descendant
            } else {
                return Ok(Chain { steps });
            });
            self.rest = self.rest.trim_start();
        }
    }

    fn conditions(&mut self, mut target: Option<TypeId>) -> Result<Vec<Condition>, String> {
        let mut conditions: Vec<Condition> = Vec::new();
        if self.take("^") {
            let nesting = self.nesting.ok_or_else(|| self.error("« ^ » hors d'un style imbriqué"))?.clone();
            target = match &*nesting {
                Nesting::Style(selector) => selector.target_type(),
                Nesting::Theme(id) => Some(*id),
            };
            conditions.push(Condition::Nesting(nesting));
        } else if self.rest.starts_with(|c: char| c.is_alphabetic()) {
            let id = self.type_name()?;
            target = Some(id);
            conditions.push(Condition::Name {
                kind: Some((id, true)),
                name: None,
                classes: Vec::new(),
            });
        }
        loop {
            if self.take(".") {
                let class = self.identifier()?;
                add_class(&mut conditions, class.into());
            } else if self.take("#") {
                let id: Rc<str> = self.identifier()?.into();
                if let Some(Condition::Name { name, .. }) = conditions.last_mut() {
                    *name = Some(id);
                } else {
                    conditions.push(Condition::Name {
                        kind: None,
                        name: Some(id),
                        classes: Vec::new(),
                    });
                }
            } else if self.take(":") {
                match self.identifier()? {
                    "is" => {
                        let id = self.argument(Self::type_name)?;
                        target = Some(id);
                        conditions.push(Condition::Name {
                            kind: Some((id, false)),
                            name: None,
                            classes: Vec::new(),
                        });
                    }
                    "not" => {
                        let selector = self.argument(Self::list)?;
                        conditions.push(Condition::Not(Box::new(selector)));
                    }
                    name @ ("nth-child" | "nth-last-child") => {
                        let (step, offset) = self.argument(Self::nth)?;
                        conditions.push(Condition::NthChild {
                            step,
                            offset,
                            from_end: name == "nth-last-child",
                        });
                    }
                    name => add_class(&mut conditions, format!(":{name}").into()),
                }
            } else if self.take("[") {
                let end = self.rest.find(']').ok_or_else(|| self.error("« ] » attendu"))?;
                let (inside, rest) = self.rest.split_at(end);
                let (name, value) = inside.split_once('=').ok_or_else(|| self.error("« = » attendu"))?;
                let name = name.trim().trim_start_matches('(').trim_end_matches(')');
                let (property, value) = self
                    .names
                    .property(target, name, value.trim())
                    .ok_or_else(|| self.error("propriété ou valeur inconnue"))?;
                conditions.push(Condition::Property(property, value));
                self.rest = &rest[1..];
            } else if conditions.is_empty() {
                return Err(self.error("condition attendue"));
            } else {
                return Ok(conditions);
            }
        }
    }

    /// `odd`, `even`, `3`, `2n+1`.
    fn nth(&mut self) -> Result<(i64, i64), String> {
        let end = self.rest.find(')').ok_or_else(|| self.error("« ) » attendue"))?;
        let (inside, rest) = self.rest.split_at(end);
        let error = self.error("rang illisible");
        self.rest = rest;
        let text: String = inside.chars().filter(|c| !c.is_whitespace()).collect();
        let number = |text: &str| text.trim_start_matches('+').parse::<i64>().map_err(|_| error.clone());
        match text.as_str() {
            "odd" => Ok((2, 1)),
            "even" => Ok((2, 0)),
            text => match text.split_once('n') {
                None => Ok((0, number(text)?)),
                Some((step, offset)) => {
                    let step = match step {
                        "" | "+" => 1,
                        "-" => -1,
                        step => number(step)?,
                    };
                    Ok((step, if offset.is_empty() { 0 } else { number(offset)? }))
                }
            },
        }
    }
}

/// Les classes qui suivent un nom ou un type forment avec lui une seule condition.
fn add_class(conditions: &mut Vec<Condition>, class: Rc<str>) {
    if let Some(Condition::Name { classes, .. }) = conditions.last_mut() {
        classes.push(class);
    } else {
        conditions.push(Condition::Name {
            kind: None,
            name: None,
            classes: vec![class],
        });
    }
}
