//! Jetons de formulaire, au format d'ASP.NET Core (`Microsoft.AspNetCore.Antiforgery`) : un formulaire ouvert sur le serveur C# s'envoie au serveur Rust, et
//! inversement.
//!
//! Le cookie porte un jeton tire au sort ; le formulaire, le meme jeton, lie au compte connecte. Un autre site ne lit ni l'un ni l'autre, et le formulaire d'un
//! compte ne vaut pas pour un autre.

use axum::http::header::{CACHE_CONTROL, PRAGMA};
use sha2::{Digest, Sha256};

use super::BASE_PATH;
use crate::data_protection::{Protector, Reader, write_string};
use crate::error::Result;
use crate::http::{Cookie, Ctx, Fields, SameSite};
use crate::security::{Principal, claim_types};
use crate::support::{Lock, fixed_time_equals, random};

pub struct Antiforgery(Protector);

const COOKIE: Cookie = Cookie::new(Antiforgery::COOKIE_NAME, BASE_PATH, SameSite::Strict);

/// Jeton au sort, commun au cookie et au formulaire.
type Secret = [u8; 16];

/// Jeton pose par cette reponse : tous ses formulaires portent le meme.
#[derive(Default)]
pub(crate) struct IssuedToken(Lock<Option<String>>);

impl Antiforgery {
    pub const PURPOSE: &str = "Microsoft.AspNetCore.Antiforgery.AntiforgeryToken.v1";
    pub const COOKIE_NAME: &str = "radio_af";
    pub const FIELD: &str = "__af";
    const VERSION: u8 = 1;

    pub(super) fn new(protector: Protector) -> Self {
        Self(protector)
    }

    async fn cookie_secret(&self, ctx: &Ctx) -> Result<Option<Secret>> {
        let Some(cookie) = ctx.cookie(Self::COOKIE_NAME) else {
            return Ok(None);
        };
        let token = self.0.unprotect(&cookie).await?;
        Ok(token.and_then(|token| {
            let mut reader = Reader(&token);
            let version = reader.take(1)?;
            let secret = reader.take(16)?.try_into().ok()?;
            (version == [Self::VERSION] && reader.flag()? && reader.0.is_empty()).then_some(secret)
        }))
    }

    /// Ce qui suit le jeton au sort dans un formulaire : a qui il est.
    fn owner(user: Option<&Principal>) -> Vec<u8> {
        let mut out = vec![0];
        match user {
            // L'empreinte du numero de compte, avec le type et l'emetteur que .NET donne a cette revendication.
            Some(user) => {
                let mut claim = Vec::new();
                for text in [
                    claim_types::NAME_IDENTIFIER,
                    user.claim(claim_types::NAME_IDENTIFIER).unwrap_or_default(),
                    "LOCAL AUTHORITY",
                ] {
                    write_string(&mut claim, text);
                }
                out.push(1);
                out.extend_from_slice(&Sha256::digest(claim));
            }
            None => {
                out.push(0);
                write_string(&mut out, "");
            }
        }
        // Aucune donnee en plus.
        write_string(&mut out, "");
        out
    }

    /// Le jeton des formulaires d'une page ; pose le cookie au premier. Une page a formulaire ne se garde jamais.
    pub(super) async fn token(&self, ctx: &Ctx, user: Option<&Principal>) -> Result<String> {
        if let Some(token) = &*ctx.issued_token.0.lock() {
            return Ok(token.clone());
        }
        let secret = match self.cookie_secret(ctx).await? {
            Some(secret) => secret,
            None => {
                let secret = random::<16>();
                let cookie = [&[Self::VERSION][..], &secret, &[1]].concat();
                ctx.set_cookie(&COOKIE, &self.0.protect(&cookie).await?, None);
                secret
            }
        };
        let token = [&[Self::VERSION][..], &secret, &Self::owner(user)].concat();
        let token = self.0.protect(&token).await?;
        *ctx.issued_token.0.lock() = Some(token.clone());
        if !ctx.has_header(&CACHE_CONTROL) {
            ctx.set_header(CACHE_CONTROL, "no-cache, no-store");
        }
        ctx.set_header(PRAGMA, "no-cache");
        Ok(token)
    }

    /// Le formulaire vient d'une page de ce serveur, ouverte par ce compte dans ce navigateur.
    pub(super) async fn is_valid(&self, ctx: &Ctx, form: &Fields, user: Option<&Principal>) -> Result<bool> {
        let Some(token) = form.first(Self::FIELD) else { return Ok(false) };
        let (Some(secret), Some(token)) = (self.cookie_secret(ctx).await?, self.0.unprotect(token).await?) else {
            return Ok(false);
        };
        let expected = [&[Self::VERSION][..], &secret, &Self::owner(user)].concat();
        Ok(fixed_time_equals(&token, &expected))
    }
}
