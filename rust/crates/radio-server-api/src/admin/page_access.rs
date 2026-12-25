//! Porte de `Admin/PageAccess.cs` : le passage de chaque page et de chaque formulaire par les droits (ADR-0059), avant son gestionnaire.

use axum::http::{Method, StatusCode};
use radio_contracts::{AccountAccess, text};

use super::flash::FlashCookie;
use super::forms::Form;
use super::{AdminAssets, AdminTheme, BASE_PATH, StationChoice};
use crate::http::body::DEFAULT_LIMIT;
use crate::http::url::escape;
use crate::http::{Ctx, Failure, Response, html_reply, redirect};

/// Decision d'acces d'une page. Une page de station verifie ensuite le droit sur sa station.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageDecision {
    /// Un de ces droits, au moins sur une station (`[Need]`).
    Need(&'static [&'static str]),
    /// Tout compte connecte : la page ne parle que de lui (`[SignedInPage]`).
    SignedIn(&'static str),
    /// Sans session : les etapes de la connexion (`[PublicPage]`).
    Public(&'static str),
    /// Une page a plusieurs formulaires, chacun avec ses droits.
    Page(&'static Page),
}

/// Une page : ce qui l'ouvre, et ses gestionnaires, choisis par la methode et `?handler=`.
#[derive(Debug, PartialEq, Eq)]
pub struct Page {
    pub template: &'static str,
    pub decision: PageDecision,
    handlers: &'static [Handler],
    /// Ce que son formulaire peut peser.
    limit: usize,
    /// Porte sur une station (`?station=CODE`), lue avant le gestionnaire.
    pub station: bool,
    /// Page publique qui lit la session quand il y en a une : le jeton d'un formulaire ouvert en session est lie au compte.
    session: bool,
}

/// Un gestionnaire : `OnGet`, `OnPostSave`…
#[derive(Debug, PartialEq, Eq)]
pub struct Handler {
    /// Nom lu par la page : « get », « post », ou celui de `?handler=`, en minuscules.
    pub name: &'static str,
    verb: Verb,
    /// Ses droits, a la place de ceux de la page.
    pub need: Option<&'static [&'static str]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verb {
    Get,
    Post,
}

impl Handler {
    pub const GET: Self = Self {
        name: "get",
        verb: Verb::Get,
        need: None,
    };
    pub const POST: Self = Self {
        name: "post",
        verb: Verb::Post,
        need: None,
    };

    /// `OnPost…`, avec les droits de la page.
    pub const fn post(name: &'static str) -> Self {
        Self {
            name,
            verb: Verb::Post,
            need: None,
        }
    }

    /// `[Need]` sur le gestionnaire.
    pub const fn need(self, permissions: &'static [&'static str]) -> Self {
        Self {
            need: Some(permissions),
            ..self
        }
    }

    pub const fn get(name: &'static str) -> Self {
        Self {
            name,
            verb: Verb::Get,
            need: None,
        }
    }

    pub fn is_post(&self) -> bool {
        self.verb == Verb::Post
    }

    fn is_named(&self) -> bool {
        !matches!(self.name, "get" | "post")
    }
}

impl Page {
    /// Un formulaire ordinaire tient largement dedans.
    pub const FORM_LIMIT: usize = 4 * 1024 * 1024;
    pub const UPLOAD_LIMIT: usize = DEFAULT_LIMIT;
    /// Sans session : quelques champs courts.
    const PUBLIC_LIMIT: usize = 64 * 1024;

    pub const fn new(template: &'static str, decision: PageDecision, handlers: &'static [Handler]) -> Self {
        let limit = match decision {
            PageDecision::Public(_) => Self::PUBLIC_LIMIT,
            _ => Self::FORM_LIMIT,
        };
        Self {
            template,
            decision,
            handlers,
            limit,
            station: false,
            session: false,
        }
    }

    /// Une page de station (`StationPageModel`).
    pub const fn of_station(self) -> Self {
        Self { station: true, ..self }
    }

    pub const fn reading_session(self) -> Self {
        Self { session: true, ..self }
    }

    pub fn handlers(&self) -> &'static [Handler] {
        self.handlers
    }

    pub const fn accepting(self, limit: usize) -> Self {
        Self { limit, ..self }
    }

    /// Le gestionnaire nomme, sinon celui de la methode ; `None` : la page se montre sans rien faire.
    fn select(&self, ctx: &Ctx) -> Option<&'static Handler>
    where
        Self: 'static,
    {
        let verb = match *ctx.method() {
            Method::GET | Method::HEAD => Verb::Get,
            Method::POST => Verb::Post,
            _ => return None,
        };
        let handlers: &'static [Handler] = self.handlers;
        let asked = ctx.query.first("handler").unwrap_or_default();
        let named = handlers
            .iter()
            .find(|h| h.verb == verb && h.is_named() && text::eq_ignore_case(h.name, asked));
        named.or_else(|| handlers.iter().find(|h| h.verb == verb && !h.is_named()))
    }
}

impl PageDecision {
    pub fn permissions(&self) -> &'static [&'static str] {
        match self {
            Self::Need(permissions) => permissions,
            Self::Page(page) => page.decision.permissions(),
            Self::SignedIn(_) | Self::Public(_) => &[],
        }
    }

    pub fn allows(&self, access: &AccountAccess) -> bool {
        match self {
            Self::Need(permissions) => permissions.iter().any(|p| access.can_anywhere(p)),
            Self::Page(page) => page.decision.allows(access),
            Self::SignedIn(_) | Self::Public(_) => true,
        }
    }

    pub fn is_public(&self) -> bool {
        match self {
            Self::Public(_) => true,
            Self::Page(page) => page.decision.is_public(),
            Self::Need(_) | Self::SignedIn(_) => false,
        }
    }
}

/// Refus : la page qui dit quel droit manque.
pub fn refuse(permissions: &[&str]) -> Response {
    let query = permissions.first().map(|p| format!("?droit={}", escape(p))).unwrap_or_default();
    redirect(&format!("{BASE_PATH}/refus{query}"))
}

/// Jeton absent, faux, d'une autre session ou d'avant une reconnexion : 400, avec une page lisible (rien n'a ete fait, il suffit de recharger le formulaire).
fn expired_form(ctx: &Ctx) -> Response {
    let (theme, style) = (AdminTheme::html_attribute(ctx), AdminAssets::url("admin.css"));
    html_reply(
        StatusCode::BAD_REQUEST,
        format!(
            "<!doctype html><html lang=\"fr\"{theme}><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
             <title>Formulaire expiré</title><link rel=\"stylesheet\" href=\"{style}\"></head><body class=\"bare\"><main class=\"bare-card\">\
             <h1>Formulaire expiré</h1><p>Ce formulaire n'est plus valable (session renouvelée, ouvert dans un autre onglet, ou envoyé depuis une autre page) : \
             rien n'a été modifié.</p><p><a class=\"btn btn-primary\" href=\"/admin\">Revenir à l'administration</a></p></main></body></html>"
        ),
    )
}

/// Lit la session par le cookie, verifie le jeton de tout formulaire, lit les droits en base (`ctx.principal`, `ctx.form`, `ctx.rights`), puis applique la
/// decision du gestionnaire appele (`ctx.handler`). `Err` : la reponse a rendre a sa place.
pub(crate) async fn authorize(ctx: &mut Ctx, decision: &PageDecision) -> Result<(), Failure> {
    // Un jeton de poste n'ouvre jamais une page.
    ctx.principal = None;
    let page = match decision {
        PageDecision::Page(page) => Some(*page),
        _ => None,
    };
    let public = decision.is_public();
    if !public || page.is_some_and(|p| p.session) {
        ctx.principal = ctx.admin.authenticate(ctx).await;
        if !public && ctx.principal.is_none() {
            // Adresse relative : jamais un hote reconstruit depuis la requete, qui peut differer derriere un mandataire.
            return Err(redirect(&format!("{BASE_PATH}/login?rd={}", escape(ctx.path_and_query()))).into());
        }
    }
    if ![Method::GET, Method::HEAD, Method::OPTIONS, Method::TRACE].contains(ctx.method()) {
        let form = Form::read(ctx, page.map_or(Page::FORM_LIMIT, |p| p.limit)).await?;
        let form = match form {
            Some(form) if ctx.admin.antiforgery.is_valid(ctx, &form.fields, ctx.principal.as_ref()).await? => form,
            _ => return Err(expired_form(ctx).into()),
        };
        ctx.form = form;
    }
    let handler = page.and_then(|p| p.select(ctx));
    ctx.handler = handler.map_or("", |h| h.name);
    if let (false, Some(user)) = (public, &ctx.principal) {
        FlashCookie::forget(ctx);
        ctx.rights = ctx.access.fresh(user).await?;
        let needed = match handler.and_then(|h| h.need) {
            Some(permissions) => PageDecision::Need(permissions),
            None => *decision,
        };
        if !needed.allows(&ctx.rights) {
            return Err(refuse(needed.permissions()).into());
        }
        ctx.needed = needed.permissions();
        if page.is_some_and(|p| p.station) {
            ctx.station = StationChoice::load(ctx).await?;
        }
    }
    Ok(())
}
