//! Table des routes : le choix d'une route se fait comme dans ASP.NET Core, et une route sans decision d'acces ne s'ecrit pas.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use axum::http::Method;
use radio_contracts::text;

use super::context::Ctx;
use super::reply::Reply;
use crate::security::RouteDecision;

pub type Handler = Arc<dyn Fn(Ctx) -> Pin<Box<dyn Future<Output = Reply> + Send>> + Send + Sync>;

/// Une route : methodes, adresse, decision d'acces, gestionnaire.
#[derive(Clone)]
pub struct Route {
    pub methods: Vec<Method>,
    pub template: &'static str,
    pub decision: RouteDecision,
    segments: Vec<Segment>,
    pub(super) handler: Handler,
    pub(super) run_to_end: bool,
}

impl Route {
    /// Le travail va au bout meme si le client raccroche : un essai de mot de passe interrompu compte quand meme, une session ouverte est notee.
    pub fn run_to_end(&mut self) -> &mut Self {
        self.run_to_end = true;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Texte de l'adresse, casse ignoree.
    Literal,
    /// `{id:int}`, `{id:long}`
    Number { long: bool },
    /// `{code}`
    Any,
    /// `{**path}` : tout le reste.
    CatchAll,
}

#[derive(Clone, Debug)]
struct Segment {
    kind: Kind,
    /// Texte, ou nom du parametre.
    text: &'static str,
}

impl Segment {
    fn parse(part: &'static str) -> Self {
        let Some(name) = part.strip_prefix('{').and_then(|p| p.strip_suffix('}')) else {
            return Segment {
                kind: Kind::Literal,
                text: part,
            };
        };
        if let Some(name) = name.strip_prefix("**") {
            return Segment {
                kind: Kind::CatchAll,
                text: name,
            };
        }
        match name.split_once(':') {
            None => Segment {
                kind: Kind::Any,
                text: name,
            },
            Some((name, "int")) => Segment {
                kind: Kind::Number { long: false },
                text: name,
            },
            Some((name, "long")) => Segment {
                kind: Kind::Number { long: true },
                text: name,
            },
            Some((_, constraint)) => panic!("contrainte de route inconnue : {constraint}"),
        }
    }

    /// Plus petit : plus precis, donc prefere.
    fn rank(&self) -> u8 {
        match self.kind {
            Kind::Literal => 1,
            Kind::Number { .. } => 2,
            Kind::Any => 3,
            Kind::CatchAll => 5,
        }
    }

    fn accepts(&self, part: &str) -> bool {
        match self.kind {
            Kind::Literal => text::eq_ignore_case(self.text, part),
            Kind::Number { long: true } => part.parse::<i64>().is_ok(),
            Kind::Number { long: false } => part.parse::<i32>().is_ok(),
            Kind::Any => !part.is_empty(),
            Kind::CatchAll => true,
        }
    }
}

/// Valeurs lues dans l'adresse.
#[derive(Clone, Debug, Default)]
pub struct RouteValues(Vec<(&'static str, String)>);

impl RouteValues {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Ce que donne une adresse.
pub enum Found<'a> {
    Route(&'a Route, RouteValues),
    /// L'adresse existe, pas pour cette methode.
    WrongMethod,
    Nothing,
}

#[derive(Default)]
pub struct Routes(Vec<Route>);

/// Toutes les methodes, pour une route qui ne choisit pas.
pub const ANY: [Method; 9] = [
    Method::GET,
    Method::HEAD,
    Method::POST,
    Method::PUT,
    Method::PATCH,
    Method::DELETE,
    Method::OPTIONS,
    Method::TRACE,
    Method::CONNECT,
];

impl Routes {
    pub fn get<F: Future<Output = Reply> + Send + 'static>(
        &mut self,
        template: &'static str,
        decision: RouteDecision,
        handler: impl Fn(Ctx) -> F + Send + Sync + 'static,
    ) -> &mut Route {
        self.methods(&[Method::GET], template, decision, handler)
    }

    pub fn post<F: Future<Output = Reply> + Send + 'static>(
        &mut self,
        template: &'static str,
        decision: RouteDecision,
        handler: impl Fn(Ctx) -> F + Send + Sync + 'static,
    ) -> &mut Route {
        self.methods(&[Method::POST], template, decision, handler)
    }

    pub fn put<F: Future<Output = Reply> + Send + 'static>(
        &mut self,
        template: &'static str,
        decision: RouteDecision,
        handler: impl Fn(Ctx) -> F + Send + Sync + 'static,
    ) -> &mut Route {
        self.methods(&[Method::PUT], template, decision, handler)
    }

    pub fn delete<F: Future<Output = Reply> + Send + 'static>(
        &mut self,
        template: &'static str,
        decision: RouteDecision,
        handler: impl Fn(Ctx) -> F + Send + Sync + 'static,
    ) -> &mut Route {
        self.methods(&[Method::DELETE], template, decision, handler)
    }

    pub fn any<F: Future<Output = Reply> + Send + 'static>(
        &mut self,
        template: &'static str,
        decision: RouteDecision,
        handler: impl Fn(Ctx) -> F + Send + Sync + 'static,
    ) -> &mut Route {
        self.methods(&ANY, template, decision, handler)
    }

    pub fn methods<F: Future<Output = Reply> + Send + 'static>(
        &mut self,
        methods: &[Method],
        template: &'static str,
        decision: RouteDecision,
        handler: impl Fn(Ctx) -> F + Send + Sync + 'static,
    ) -> &mut Route {
        assert!(template.starts_with('/'), "adresse de route : {template}");
        self.0.push(Route {
            methods: methods.to_vec(),
            template,
            decision,
            segments: template[1..].split('/').map(Segment::parse).collect(),
            handler: Arc::new(move |ctx| Box::pin(handler(ctx))),
            run_to_end: false,
        });
        self.0.last_mut().expect("ajoutee a l'instant")
    }

    pub fn iter(&self) -> impl Iterator<Item = &Route> {
        self.0.iter()
    }

    /// Route d'une adresse deja decodee.
    pub fn find(&self, method: &Method, path: &str) -> Found<'_> {
        let path = path.strip_prefix('/').unwrap_or(path);
        // Une barre finale est ignoree.
        let path = path.strip_suffix('/').unwrap_or(path);
        let parts: Vec<&str> = path.split('/').collect();
        let mut known = false;
        let mut best: Option<&Route> = None;
        for route in self.0.iter().filter(|r| matches(&r.segments, &parts)) {
            known = true;
            if route.methods.contains(method) && best.is_none_or(|b| ranks(route).lt(ranks(b))) {
                best = Some(route);
            }
        }
        match best {
            Some(route) => Found::Route(route, values(&route.segments, &parts)),
            None if known => Found::WrongMethod,
            None => Found::Nothing,
        }
    }
}

fn ranks(route: &Route) -> impl Iterator<Item = u8> {
    route.segments.iter().map(Segment::rank)
}

fn matches(segments: &[Segment], parts: &[&str]) -> bool {
    let open = segments.last().is_some_and(|s| s.kind == Kind::CatchAll);
    let fits = if open {
        parts.len() + 1 >= segments.len()
    } else {
        parts.len() == segments.len()
    };
    fits && segments.iter().zip(parts).all(|(s, p)| s.accepts(p))
}

fn values(segments: &[Segment], parts: &[&str]) -> RouteValues {
    RouteValues(
        segments
            .iter()
            .enumerate()
            .filter(|(_, s)| s.kind != Kind::Literal)
            .map(|(i, s)| {
                let value = match s.kind {
                    Kind::CatchAll => parts.get(i..).unwrap_or_default().join("/"),
                    _ => parts[i].to_owned(),
                };
                (s.text, value)
            })
            .collect(),
    )
}
