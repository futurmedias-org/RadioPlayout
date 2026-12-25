//! Porte de `Admin/AdminTheme.cs`.

use radio_contracts::text;

use super::BASE_PATH;
use crate::http::url::escape;
use crate::http::{Cookie, Ctx, SameSite};

/// Theme de l'administration web : la preference du systeme par defaut, ou clair / sombre retenu dans un cookie que le serveur lit, sans script. Rien de
/// sensible : une preference d'affichage, sans lien avec le compte.
pub struct AdminTheme;

impl AdminTheme {
    pub const COOKIE_NAME: &str = "radio_theme";
    const ONE_YEAR_SECONDS: i64 = 365 * 24 * 3600;

    fn known(mode: &str) -> Option<&'static str> {
        ["light", "dark"].into_iter().find(|known| *known == mode)
    }

    /// Theme force par le navigateur ; `None` : preference du systeme. Toute autre valeur de cookie est ignoree.
    pub fn of(ctx: &Ctx) -> Option<&'static str> {
        ctx.cookie(Self::COOKIE_NAME).as_deref().and_then(Self::known)
    }

    /// Attribut de la balise html.
    pub fn html_attribute(ctx: &Ctx) -> String {
        Self::of(ctx).map(|theme| format!(" data-theme=\"{theme}\"")).unwrap_or_default()
    }

    /// Retient le choix un an, ou l'efface pour revenir a la preference du systeme (toute autre valeur).
    pub fn save(ctx: &Ctx, mode: &str) {
        let cookie = Cookie::new(Self::COOKIE_NAME, BASE_PATH, SameSite::Lax);
        match Self::known(mode) {
            Some(theme) => ctx.set_cookie(&cookie, theme, Some(Self::ONE_YEAR_SECONDS)),
            None => ctx.delete_cookie(&cookie),
        }
    }

    /// Page a rouvrir apres le choix : celle ou l'on est, sans gestionnaire de formulaire.
    pub fn return_path(ctx: &Ctx) -> String {
        let query: Vec<String> = ctx
            .query
            .iter()
            .filter(|(name, _)| !text::eq_ignore_case(name, "handler"))
            .map(|(name, value)| format!("{}={}", escape(name), escape(value)))
            .collect();
        match query.is_empty() {
            true => ctx.path.clone(),
            false => format!("{}?{}", ctx.path, query.join("&")),
        }
    }

    /// Retour sur : un chemin de l'administration, jamais un autre site ; le tableau de bord sinon.
    pub fn safe_return(rd: Option<&str>) -> &str {
        let value = rd.unwrap_or_default().trim();
        let inside = value
            .strip_prefix(BASE_PATH)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?']));
        if inside && !value.contains('\\') && !value.contains("..") && !value.chars().any(char::is_control) {
            value
        } else {
            BASE_PATH
        }
    }
}
