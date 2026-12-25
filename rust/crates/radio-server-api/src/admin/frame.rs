//! Porte de `Admin/AdminPageModel.cs` : ce que la mise en page montre autour de chaque page (pont, menu, messages), et les reponses communes.

use std::borrow::Cow;

use axum::http::StatusCode;
use radio_contracts::{AccountAccess, contract_version};
use radio_server_core::administration::StationAdminService;
use radio_server_core::secours::SecoursWatch;

use super::flash::Flash;
use super::station_choice::with_station;
use super::station_signals::StationSignal;
use super::ui::{self, Html};
use super::{AdminAssets, AdminTheme, BASE_PATH};
use crate::error::Result;
use crate::http::url::escape;
use crate::http::{Ctx, Failure, Reply, html_reply, redirect};
use crate::oidc::OidcMenuEntry;

/// Ce qu'une page dit d'elle-meme.
pub(super) struct Head {
    /// Onglet et en-tete.
    pub title: String,
    /// Entree du menu a mettre en avant.
    pub nav: &'static str,
    /// Rafraichissement automatique, en secondes (balise meta, sans JavaScript).
    pub refresh: Option<u32>,
    /// La page ecrit elle-meme son grand titre ; sinon la mise en page le pose, avec le lien de retour et la station.
    pub own_heading: bool,
    /// Lien de retour au-dessus du titre (fiche d'une liste) : adresse, texte.
    pub back: Option<(String, Cow<'static, str>)>,
    /// Page qu'ouvre une touche du pont, quand ce n'est pas celle-ci : une fiche propre a une station revient a sa liste.
    pub switch_path: Option<&'static str>,
    /// Erreur de saisie, montree sans redirection : la saisie est gardee.
    pub error: Option<String>,
}

impl Head {
    pub fn new(title: impl Into<String>, nav: &'static str) -> Self {
        Self {
            title: title.into(),
            nav,
            refresh: None,
            own_heading: false,
            back: None,
            switch_path: None,
            error: None,
        }
    }

    pub fn error(self, error: Option<String>) -> Self {
        Self { error, ..self }
    }

    pub fn back(self, url: impl Into<String>, label: impl Into<Cow<'static, str>>) -> Self {
        Self {
            back: Some((url.into(), label.into())),
            ..self
        }
    }
}

/// Une page sans session (`_Bare`) : theme et formulaires.
pub(super) struct Bare {
    pub theme: Option<&'static str>,
    pub style: String,
    /// Page a rouvrir apres un changement de theme.
    pub rd: String,
    /// Champ cache du jeton, dans chaque formulaire.
    pub token: Html,
    path: String,
}

impl Bare {
    pub async fn new(ctx: &Ctx) -> Result<Self> {
        let token = ctx.admin.antiforgery.token(ctx, ctx.principal.as_ref()).await?;
        Ok(Self {
            token: ui::form_token(&token),
            ..Self::without_form(ctx)
        })
    }

    pub fn without_form(ctx: &Ctx) -> Self {
        Self {
            theme: AdminTheme::of(ctx),
            style: AdminAssets::url("admin.css"),
            rd: AdminTheme::return_path(ctx),
            token: Html::EMPTY,
            path: ctx.parts.uri.path().to_owned(),
        }
    }

    /// L'adresse de la page, quand celle de la requete peut s'ecrire autrement.
    pub fn at(&mut self, path: &str) {
        path.clone_into(&mut self.path);
    }

    pub fn pressed(&self, mode: Option<&str>) -> &'static str {
        if self.theme == mode { "true" } else { "false" }
    }

    /// Adresse d'un gestionnaire de cette page, avec ses parametres.
    pub fn url(&self, handler: &str, values: &[(&str, &str)]) -> String {
        let handler = Some(("handler", handler)).filter(|(_, h)| !h.is_empty());
        let query: Vec<String> = values
            .iter()
            .copied()
            .filter(|(_, value)| !value.is_empty())
            .chain(handler)
            .map(|(name, value)| format!("{name}={}", escape(value)))
            .collect();
        match query.is_empty() {
            true => self.path.clone(),
            false => format!("{}?{}", self.path, query.join("&")),
        }
    }
}

/// Le cadre de l'administration (`_Layout`) autour d'une page.
pub(super) struct Frame {
    pub bare: Bare,
    pub head: Head,
    pub signals: Vec<StationSignal>,
    /// Touche allumee : la station sur laquelle porte la page ; `None` pour une page de tout le serveur.
    station: Option<String>,
    /// Les liens du menu gardent la station choisie dans l'adresse.
    keep_station: bool,
    pub rights: AccountAccess,
    pub user_name: String,
    pub display_name: String,
    pub applications: Vec<OidcMenuEntry>,
    pub server_version: String,
    pub contract: String,
    /// Une page de station revient a elle-meme, meme sans station a montrer.
    of_station: bool,
    pub flash: Option<Flash>,
}

impl std::ops::Deref for Frame {
    type Target = Bare;
    fn deref(&self) -> &Bare {
        &self.bare
    }
}

impl Frame {
    /// Une lecture de la base au plus pour l'etat des stations, le reste en memoire.
    pub async fn new(ctx: &Ctx, head: Head) -> std::result::Result<Self, Failure> {
        let user = ctx.user()?;
        let (user_name, display_name) = (user.user_name().to_owned(), user.display_name().to_owned());
        let choice = &ctx.station;
        let signals = station_signals(ctx).await?;
        Ok(Self {
            bare: Bare::new(ctx).await?,
            head,
            signals,
            station: choice.current.as_ref().map(|s| s.code.clone()),
            keep_station: choice.current.is_some() && ctx.query.first("station").is_some(),
            rights: ctx.rights.clone(),
            user_name,
            display_name,
            applications: ctx.oidc.as_ref().map(|o| o.menu_for(&ctx.rights)).unwrap_or_default(),
            server_version: ctx.context.server_version.clone(),
            contract: contract_version::full(),
            of_station: choice.asked,
            flash: ctx.admin.flash.take(ctx).await?,
        })
    }

    /// Ce droit quelque part : entrees du menu, liens.
    pub fn can(&self, permission: &str) -> bool {
        self.rights.can_anywhere(permission)
    }

    /// Ce droit sur cette station.
    pub fn may(&self, permission: &str, station: &str) -> bool {
        self.rights.can(permission, Some(station))
    }

    /// L'un de ces droits quelque part.
    pub fn can_any(&self, permissions: &[&str]) -> bool {
        permissions.iter().any(|p| self.can(p))
    }

    pub fn aria_current(&self, key: &str) -> Html {
        ui::attribute("aria-current", (self.head.nav == key).then_some("page"))
    }

    pub fn is_current(&self, code: &str) -> bool {
        self.station.as_deref() == Some(code)
    }

    /// Etat de la station de la page.
    pub fn current_signal(&self) -> Option<&StationSignal> {
        self.signals.iter().find(|s| self.is_current(&s.station.code))
    }

    /// Lien du menu vers une page par station : garde la station choisie explicitement, pour ne pas revenir a la premiere a chaque ecran.
    pub fn nav_href(&self, path: &str) -> String {
        match &self.station {
            Some(code) if self.keep_station => with_station(path, code),
            _ => path.to_owned(),
        }
    }

    /// Touche du pont : cette page pour une autre station ; depuis une page de tout le serveur, sa fiche au tableau de bord.
    pub fn station_link(&self, code: &str) -> String {
        let path = match self.of_station {
            true => self.head.switch_path.unwrap_or(&self.bare.path),
            false => BASE_PATH,
        };
        with_station(path, code)
    }
}

/// Etat de chaque station de ce compte, pour le pont ; sur une page de station, de celles ou il en a le droit.
async fn station_signals(ctx: &Ctx) -> Result<Vec<StationSignal>> {
    let mut stations = ctx.station.all.clone();
    if stations.is_empty() {
        stations = StationAdminService::new(&ctx.context.db).list().await?;
        stations.retain(|s| ctx.rights.can_see_station(&s.code));
    }
    // Une station desactivee est arretee, son secours aussi : rien a en dire.
    let active: Vec<_> = stations.iter().filter(|s| s.is_enabled).map(|s| (s.id, s.code.clone())).collect();
    let mut secours = secours_watch(ctx).read(&active).await?;
    let hosting = &*ctx.context.hosting;
    Ok(stations
        .into_iter()
        .map(|s| {
            let secours = secours.remove(&radio_contracts::text::upper(&s.code));
            StationSignal::read(s, hosting, secours)
        })
        .collect())
}

/// Sans station couverte, aucune lecture de la base.
pub(super) fn secours_watch(ctx: &Ctx) -> SecoursWatch {
    SecoursWatch::new(&ctx.context.db, ctx.context.secours_coverage.clone(), ctx.context.icecast.clone())
}

/// Une page rendue.
pub(super) fn show(status: StatusCode, page: &impl askama::Template) -> Reply {
    match page.render() {
        Ok(html) => Ok(html_reply(status, html)),
        Err(failure) => {
            tracing::error!("Page de l'administration non rendue : {failure}");
            Ok(crate::http::empty(StatusCode::INTERNAL_SERVER_ERROR))
        }
    }
}

/// Reussite : message, puis retour a `url` ; [`Ctx::path_and_query`] pour la page courante.
pub(super) async fn done(ctx: &Ctx, message: impl AsRef<str>, url: &str) -> Reply {
    ctx.admin.flash.put(ctx, message.as_ref(), "ok").await?;
    Ok(redirect(url))
}

/// Refus : message d'erreur, puis retour a `url`.
pub(super) async fn fail(ctx: &Ctx, message: impl AsRef<str>, url: &str) -> Reply {
    ctx.admin.flash.put(ctx, message.as_ref(), "error").await?;
    Ok(redirect(url))
}

/// Une action reussie, dans le journal.
pub(super) async fn audit(ctx: &Ctx, action: &str, station: Option<i32>, details: &str) {
    note(ctx, action, station, details, true).await;
}

pub(super) async fn refused(ctx: &Ctx, action: &str, station: Option<i32>, details: &str) {
    note(ctx, action, station, details, false).await;
}

pub(super) async fn note(ctx: &Ctx, action: &str, station: Option<i32>, details: &str, success: bool) {
    let user = ctx.principal.as_ref().map(|p| p.user_name()).unwrap_or_default();
    ctx.audit.write(user, action, station, Some(details), ctx.remote(), success).await;
}
