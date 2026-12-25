//! Porte de `StationPageModel` (`Admin/AdminPageModel.cs`) : la station d'une page (`?station=CODE`).

use axum::http::StatusCode;
use radio_contracts::text;
use radio_server_core::administration::{StationAdminService, StationInfo};

use super::page_access::refuse;
use crate::http::url::escape;
use crate::http::{Ctx, Failure, empty};

/// La station demandee ; sans demande, celle tenue ici ou ce compte a le droit de cette page, sinon la premiere ou il l'a.
#[derive(Clone, Debug, Default)]
pub struct StationChoice {
    /// Les stations ou ce compte a l'un des droits de la page, ou un droit quelconque pour une page ouverte a tout compte connecte.
    pub all: Vec<StationInfo>,
    pub current: Option<StationInfo>,
    /// Faux pour une page de tout le serveur.
    pub asked: bool,
}

impl StationChoice {
    /// Une station inconnue donne 404, une station sans ce droit un refus. Appele avant le gestionnaire : aucun formulaire ne passe sans ce controle.
    pub(super) async fn load(ctx: &Ctx) -> Result<Self, Failure> {
        let allowed = |code: &str| {
            if ctx.needed.is_empty() {
                ctx.rights.can_see_station(code)
            } else {
                ctx.needed.iter().any(|p| ctx.rights.can(p, Some(code)))
            }
        };
        let stations = StationAdminService::new(&ctx.context.db).list().await?;
        let current = match ctx.input().text("station") {
            Some(asked) => {
                let Some(station) = stations.iter().find(|s| text::eq_ignore_case(&s.code, asked.trim())) else {
                    return Err(empty(StatusCode::NOT_FOUND).into());
                };
                if !allowed(&station.code) {
                    return Err(refuse(ctx.needed).into());
                }
                Some(station.clone())
            }
            None => {
                let mut mine = stations.iter().filter(|s| allowed(&s.code));
                let first = mine.clone().next();
                mine.find(|s| ctx.context.hosting.get(&s.code).is_some()).or(first).cloned()
            }
        };
        Ok(Self {
            all: stations.into_iter().filter(|s| allowed(&s.code)).collect(),
            current,
            asked: true,
        })
    }

    /// Adresse de cette page pour la station courante, ou revenir apres un formulaire.
    pub fn here(&self, ctx: &Ctx) -> String {
        match &self.current {
            Some(station) => with_station(&ctx.path, &station.code),
            None => ctx.path.clone(),
        }
    }
}

pub fn with_station(path: &str, code: &str) -> String {
    format!("{path}?station={}", escape(code))
}
