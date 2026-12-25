//! Porte de `Admin/AdminAuth.cs` : la session de l'administration web, dans un cookie chiffre au format d'ASP.NET Core.
//!
//! Le serveur C# et celui-ci ouvrent les cookies l'un de l'autre : ni mise a jour ni retour arriere ne deconnecte personne.

use std::sync::Arc;

use axum::http::header::{CACHE_CONTROL, EXPIRES, PRAGMA};
use chrono::{TimeDelta, Utc};
use radio_contracts::time::TICKS_PER_SECOND;
use radio_contracts::{DateTime, text};
use radio_server_data::{RadioDb, UserRow};
use sha2::{Digest, Sha256};

use super::{Antiforgery, BASE_PATH, FlashCookie};
use crate::data_protection::{KeyRing, Protector, Reader, write_string};
use crate::error::Result;
use crate::http::{Cookie, Ctx, SameSite};
use crate::security::{AuthScheme, DbXmlRepository, Principal, UserService, claim_types};
use crate::support::{Clock, hex_upper};

/// Empreinte du mot de passe : le changer ferme toutes les sessions ouvertes du compte.
pub fn stamp(user: &UserRow) -> String {
    let mut stamp = hex_upper(&Sha256::digest(format!("{}|{}", user.id, user.password_hash)));
    stamp.truncate(20);
    stamp
}

/// Session de l'administration web (ADR-0044) : cookie HttpOnly, SameSite=Strict, Secure des que la requete est chiffree, chemin « / » (l'authentification
/// externe de l'ingress Stereo Tool le recoit aussi), expiration glissante. Les droits n'y sont jamais lus (ADR-0059).
pub struct AdminAuth {
    protector: Protector,
    users: Arc<UserService>,
    now: Clock,
    keys: Arc<KeyRing>,
    /// Jetons des formulaires.
    pub antiforgery: Antiforgery,
    /// Messages affiches apres une redirection.
    pub flash: FlashCookie,
}

/// Contenu d'un cookie (`AuthenticationTicket`).
struct Ticket {
    principal: Principal,
    /// Proprietes, dans l'ordre (« .issued », « .expires », « .AllowRefresh »…).
    properties: Vec<(String, String)>,
}

const SESSION: Cookie = Cookie::new(AdminAuth::COOKIE_NAME, "/", SameSite::Strict);
const CHALLENGE: Cookie = Cookie::new(AdminAuth::CHALLENGE_COOKIE, "/admin/login", SameSite::Strict);
const ISSUED: &str = ".issued";
const EXPIRES_AT: &str = ".expires";
const ALLOW_REFRESH: &str = ".AllowRefresh";

impl AdminAuth {
    const SCHEME: &str = "RadioAdmin";
    pub const COOKIE_NAME: &str = "radio_admin";
    pub const STAMP_CLAIM: &str = "stamp";
    pub const AUTH_TIME_CLAIM: &str = "auth_time";
    /// Jeton de deuxieme etape (ADR-0056), le temps de saisir un code : lu par les seules pages de cette etape, il n'ouvre aucune session.
    pub const CHALLENGE_COOKIE: &str = "radio_2fa";
    /// Inactivite au-dela de laquelle la session expire (renouvelee passe la moitie).
    pub const IDLE_TIMEOUT: TimeDelta = TimeDelta::hours(2);
    /// Duree maximale d'une session, meme active.
    pub const MAX_SESSION: TimeDelta = TimeDelta::hours(12);

    pub(crate) fn new(db: &RadioDb, users: Arc<UserService>, now: Clock) -> Self {
        let keys = Arc::new(KeyRing::new(DbXmlRepository::new(db), now.clone()));
        Self {
            protector: Self::protector_of(
                &keys,
                &[
                    "Microsoft.AspNetCore.Authentication.Cookies.CookieAuthenticationMiddleware",
                    Self::SCHEME,
                    "v2",
                ],
            ),
            antiforgery: Antiforgery::new(Self::protector_of(&keys, &[Antiforgery::PURPOSE])),
            flash: FlashCookie::new(Self::protector_of(&keys, &[FlashCookie::PURPOSE])),
            users,
            now,
            keys,
        }
    }

    fn protector_of(keys: &Arc<KeyRing>, purposes: &[&str]) -> Protector {
        Protector::new(keys, &[&["radio-server"], purposes].concat())
    }

    /// Protection d'autres donnees des pages (jetons de formulaire, messages) avec les memes cles, pour un autre usage.
    pub fn protector(&self, purposes: &[&str]) -> Protector {
        Self::protector_of(&self.keys, purposes)
    }

    /// Identite d'un compte. Role et stations : une version plus ancienne, apres un retour arriere, relit ce cookie ; ici ils ne decident de rien.
    pub fn principal(user: &UserRow, auth_time: DateTime) -> Principal {
        Principal::new(
            AuthScheme::RadioAdmin,
            [
                (claim_types::NAME_IDENTIFIER, user.id.to_string()),
                (claim_types::NAME, user.username.clone()),
                (claim_types::DISPLAY, user.display_name.clone()),
                (claim_types::ROLE, user.role.to_string()),
                ("stations", user.allowed_stations.clone()),
                (Self::STAMP_CLAIM, stamp(user)),
                (Self::AUTH_TIME_CLAIM, round_trip(auth_time)),
            ],
        )
    }

    /// Ouvre la session : pose le cookie.
    pub async fn sign_in(&self, ctx: &Ctx, user: &UserRow) -> Result<()> {
        let now = (self.now)();
        let ticket = Ticket {
            principal: Self::principal(user, now),
            properties: vec![
                (ALLOW_REFRESH.into(), "True".into()),
                (ISSUED.into(), http_date(now)),
                (EXPIRES_AT.into(), http_date(now + Self::IDLE_TIMEOUT)),
            ],
        };
        self.write(ctx, &ticket).await
    }

    pub fn sign_out(&self, ctx: &Ctx) {
        ctx.delete_cookie(&SESSION);
        no_cache(ctx);
    }

    async fn write(&self, ctx: &Ctx, ticket: &Ticket) -> Result<()> {
        ctx.set_cookie(&SESSION, &self.protector.protect(&ticket.to_bytes()).await?, None);
        no_cache(ctx);
        Ok(())
    }

    /// Identite du cookie de session, s'il est valide : le compte existe, est actif, son mot de passe n'a pas change et la session n'a pas depasse sa duree ; sinon
    /// elle est fermee. Un nom modifie est repris tout de suite.
    pub async fn authenticate(&self, ctx: &Ctx) -> Option<Principal> {
        let cookie = ctx.cookie(Self::COOKIE_NAME)?;
        let content = match self.protector.unprotect(&cookie).await {
            Ok(content) => content?,
            Err(failure) => {
                tracing::warn!("Session web non lue : {failure}");
                return None;
            }
        };
        let mut ticket = Ticket::parse(&content)?;
        let now = (self.now)();
        let expires = ticket.date(EXPIRES_AT);
        if expires.is_some_and(|at| at < now) {
            return None;
        }
        // Base injoignable : personne n'entre par ici, l'antenne n'en depend pas.
        let user = self.users.get(ticket.principal.user_id()).await.ok().flatten();
        let auth_time = ticket.principal.claim(Self::AUTH_TIME_CLAIM).and_then(DateTime::parse);
        let valid = user.filter(|u| u.is_enabled && ticket.principal.claim(Self::STAMP_CLAIM) == Some(&stamp(u)));
        let (Some(user), Some(auth_time)) = (valid, auth_time.filter(|at| now - *at <= Self::MAX_SESSION)) else {
            self.sign_out(ctx);
            return None;
        };
        let issued = ticket.date(ISSUED);
        let refreshable = !ticket.property(ALLOW_REFRESH).is_some_and(|v| text::eq_ignore_case(v, "false"));
        let mut renew = refreshable && issued.zip(expires).is_some_and(|(issued, expires)| expires - now < now - issued);
        let current = Self::principal(&user, auth_time);
        let differs = [claim_types::ROLE, "stations", claim_types::DISPLAY, claim_types::NAME]
            .iter()
            .any(|name| ticket.principal.claim(name) != current.claim(name));
        if differs {
            ticket.principal = current;
            renew = true;
        }
        if renew && let Some((issued, expires)) = issued.zip(expires) {
            ticket.set(ISSUED, http_date(now));
            ticket.set(EXPIRES_AT, http_date(now + (expires - issued)));
            if let Err(failure) = self.write(ctx, &ticket).await {
                tracing::warn!("Session web non prolongee : {failure}");
            }
        }
        Some(ticket.principal)
    }

    pub fn set_challenge(ctx: &Ctx, token: &str, lifetime: TimeDelta) {
        ctx.set_cookie(&CHALLENGE, token, Some(lifetime.num_seconds()));
    }

    pub fn clear_challenge(ctx: &Ctx) {
        ctx.delete_cookie(&CHALLENGE);
    }
}

fn no_cache(ctx: &Ctx) {
    ctx.set_header(CACHE_CONTROL, "no-cache,no-store");
    ctx.set_header(PRAGMA, "no-cache");
    ctx.set_header(EXPIRES, "Thu, 01 Jan 1970 00:00:00 GMT");
}

/// Format « O » de .NET.
fn round_trip(at: DateTime) -> String {
    format!("{}.{:07}Z", at.naive().format("%Y-%m-%dT%H:%M:%S"), at.ticks() % TICKS_PER_SECOND)
}

/// Format « r » de .NET.
fn http_date(at: DateTime) -> String {
    at.to_utc().format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

/// `TicketSerializer`, version 5, et `PropertiesSerializer`, version 1.
impl Ticket {
    const VERSION: i32 = 5;
    const PROPERTIES_VERSION: i32 = 1;
    /// Tient lieu d'une valeur par defaut.
    const DEFAULT: &str = "\0";
    const STRING: &str = "http://www.w3.org/2001/XMLSchema#string";
    const MAX_ITEMS: i32 = 64;

    fn property(&self, name: &str) -> Option<&str> {
        self.properties.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn date(&self, name: &str) -> Option<DateTime> {
        let date = chrono::DateTime::parse_from_rfc2822(self.property(name)?).ok()?;
        Some(date.with_timezone(&Utc).into())
    }

    fn set(&mut self, name: &str, value: String) {
        match self.properties.iter_mut().find(|(n, _)| n == name) {
            Some(property) => property.1 = value,
            None => self.properties.push((name.to_owned(), value)),
        }
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(1024);
        let int = |out: &mut Vec<u8>, value: i32| out.extend_from_slice(&value.to_le_bytes());
        int(&mut out, Self::VERSION);
        write_string(&mut out, AdminAuth::SCHEME);
        int(&mut out, 1);
        write_string(&mut out, AdminAuth::SCHEME);
        write_string(&mut out, Self::DEFAULT);
        write_string(&mut out, Self::DEFAULT);
        int(&mut out, self.principal.claims.len() as i32);
        for (name, value) in &self.principal.claims {
            write_string(&mut out, if name == claim_types::NAME { Self::DEFAULT } else { name });
            write_string(&mut out, value);
            // Type de valeur, emetteur, emetteur d'origine : les valeurs par defaut.
            for _ in 0..3 {
                write_string(&mut out, Self::DEFAULT);
            }
            int(&mut out, 0);
        }
        // Ni jeton d'origine, ni acteur.
        out.extend_from_slice(&[0, 0]);
        int(&mut out, Self::PROPERTIES_VERSION);
        int(&mut out, self.properties.len() as i32);
        for (name, value) in &self.properties {
            write_string(&mut out, name);
            write_string(&mut out, value);
        }
        out
    }

    /// `None` : pas un cookie de l'administration web, tel que les deux serveurs l'ecrivent.
    fn parse(content: &[u8]) -> Option<Self> {
        let mut reader = Reader(content);
        let expect = |ok: bool| ok.then_some(());
        let count = |reader: &mut Reader| reader.int().filter(|n| (0..=Self::MAX_ITEMS).contains(n));
        expect(reader.int()? == Self::VERSION)?;
        expect(reader.string()? == AdminAuth::SCHEME)?;
        expect(reader.int()? == 1)?;
        expect(reader.string()? == AdminAuth::SCHEME)?;
        expect(reader.string()? == Self::DEFAULT && reader.string()? == Self::DEFAULT)?;
        let mut claims = Vec::new();
        for _ in 0..count(&mut reader)? {
            let name = match reader.string()? {
                Self::DEFAULT => claim_types::NAME,
                name => name,
            };
            claims.push((name.to_owned(), reader.string()?.to_owned()));
            expect([Self::DEFAULT, Self::STRING].contains(&reader.string()?))?;
            reader.string()?;
            reader.string()?;
            expect(reader.int()? == 0)?;
        }
        expect(!reader.flag()? && !reader.flag()?)?;
        expect(reader.int()? == Self::PROPERTIES_VERSION)?;
        let mut properties = Vec::new();
        for _ in 0..count(&mut reader)? {
            properties.push((reader.string()?.to_owned(), reader.string()?.to_owned()));
        }
        Some(Self {
            principal: Principal {
                scheme: AuthScheme::RadioAdmin,
                claims,
            },
            properties,
        })
    }
}

/// Chemin de retour sur : un chemin local ; une adresse absolue n'est acceptee que vers ce meme hote (l'ingress peut la donner entiere) et reduite a son chemin.
/// Tout le reste ramene au tableau de bord.
pub fn safe_return(rd: Option<&str>, host: &str) -> String {
    let mut value = rd.unwrap_or_default().trim().to_owned();
    if value.contains('\\') || value.chars().any(char::is_control) {
        return BASE_PATH.into();
    }
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        let Ok(address) = url::Url::parse(&value) else {
            return BASE_PATH.into();
        };
        if !address.host_str().is_some_and(|h| text::eq_ignore_case(h, host)) {
            return BASE_PATH.into();
        }
        value = address[url::Position::BeforePath..url::Position::AfterQuery].to_owned();
        // `Uri` rend les lettres ecrites en %xx : une page de sortie deguisee est reconnue.
        let path = percent_encoding::percent_decode_str(address.path())
            .decode_utf8_lossy()
            .to_ascii_lowercase();
        if path.starts_with("/admin/login") || path.starts_with("/admin/logout") {
            return BASE_PATH.into();
        }
    }
    let local = value.starts_with('/') && !value.starts_with("//");
    let lower = value.to_ascii_lowercase();
    if !local || lower.starts_with("/admin/login") || lower.starts_with("/admin/logout") {
        return BASE_PATH.into();
    }
    value
}
