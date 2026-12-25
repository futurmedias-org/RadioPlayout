//! Message affiche apres une redirection : un rafraichissement ne rejoue jamais un formulaire. Le cookie est celui de `TempData` (ASP.NET Core), lu une fois.

use serde_json::{Map, Value, json};

use super::BASE_PATH;
use crate::data_protection::Protector;
use crate::error::Result;
use crate::http::{Cookie, Ctx, SameSite};
use radio_contracts::text;

pub struct FlashCookie(Protector);

const COOKIE: Cookie = Cookie::new(FlashCookie::COOKIE_NAME, BASE_PATH, SameSite::Strict);

/// Un message et son ton : « ok », « warning », « error ».
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flash {
    pub message: String,
    pub kind: String,
}

impl FlashCookie {
    pub const PURPOSE: &str = "Microsoft.AspNetCore.Mvc.CookieTempDataProviderToken.v1";
    pub const COOKIE_NAME: &str = "radio_flash";
    /// Au-dela, un navigateur refuserait le cookie.
    const MAX_LENGTH: usize = 3800;

    pub(super) fn new(protector: Protector) -> Self {
        Self(protector)
    }

    /// Le message en attente, qui ne se montre qu'une fois.
    pub(super) async fn take(&self, ctx: &Ctx) -> Result<Option<Flash>> {
        let Some(cookie) = ctx.cookie(Self::COOKIE_NAME) else {
            return Ok(None);
        };
        let content = self.0.unprotect(&cookie).await?;
        let values: Option<Map<String, Value>> = content.and_then(|c| serde_json::from_slice(&c).ok());
        let text = |name: &str| Some(values.as_ref()?.get(name)?.as_str()?.to_owned());
        Ok(text("Flash").filter(|m| !m.is_empty()).map(|message| Flash {
            message,
            kind: text("FlashKind").unwrap_or_else(|| "ok".into()),
        }))
    }

    /// Toute page connectee l'a lu, meme refusee ; un message pose ensuite prend sa place.
    pub(super) fn forget(ctx: &Ctx) {
        ctx.delete_cookie(&COOKIE);
    }

    pub(super) async fn put(&self, ctx: &Ctx, message: &str, kind: &str) -> Result<()> {
        let mut shown = message.to_owned();
        loop {
            let content = json!({ "Flash": shown, "FlashKind": kind }).to_string();
            let cookie = self.0.protect(content.as_bytes()).await?;
            if cookie.len() <= Self::MAX_LENGTH {
                ctx.set_cookie(&COOKIE, &cookie, None);
                return Ok(());
            }
            shown = format!("{}…", text::truncate(&shown, text::len(&shown) * 3 / 4));
        }
    }
}
