//! Cookies poses par le serveur, ecrits comme ceux d'ASP.NET Core.

use axum::http::header::{COOKIE, SET_COOKIE};
use percent_encoding::percent_decode_str;

use super::context::Ctx;
use super::url::escape;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameSite {
    Strict,
    Lax,
}

/// Un cookie du serveur : toujours HttpOnly, et Secure des que la requete est chiffree.
#[derive(Clone, Copy, Debug)]
pub struct Cookie {
    name: &'static str,
    path: &'static str,
    same_site: SameSite,
}

impl Cookie {
    pub const fn new(name: &'static str, path: &'static str, same_site: SameSite) -> Self {
        Self { name, path, same_site }
    }
}

impl Ctx {
    /// Valeur d'un cookie recu ; la derniere si le nom se repete.
    pub fn cookie(&self, name: &str) -> Option<String> {
        let headers = self.parts.headers.get_all(COOKIE);
        let value = headers
            .iter()
            .filter_map(|header| header.to_str().ok())
            .flat_map(|header| header.split(';'))
            .filter_map(|pair| pair.split_once('='))
            .rfind(|(n, _)| n.trim().eq_ignore_ascii_case(name))?
            .1
            .trim();
        Some(percent_decode_str(value.trim_matches('"')).decode_utf8_lossy().into_owned())
    }

    /// `max_age` : `None` pour un cookie qui disparait avec le navigateur.
    pub fn set_cookie(&self, cookie: &Cookie, value: &str, max_age: Option<i64>) {
        let age = max_age.map(|seconds| format!("; max-age={seconds}")).unwrap_or_default();
        self.write_cookie(cookie, &format!("{}={}{age}", cookie.name, escape(value)));
    }

    pub fn delete_cookie(&self, cookie: &Cookie) {
        self.write_cookie(cookie, &format!("{}=; expires=Thu, 01 Jan 1970 00:00:00 GMT", cookie.name));
    }

    fn write_cookie(&self, cookie: &Cookie, start: &str) {
        let secure = if self.https { "; secure" } else { "" };
        let same_site = match cookie.same_site {
            SameSite::Strict => "strict",
            SameSite::Lax => "lax",
        };
        let text = format!("{start}; path={}{secure}; samesite={same_site}; httponly", cookie.path);
        let Ok(value) = text.parse() else { return };
        let mut out = self.out.lock();
        // Le meme cookie pose deux fois pendant une requete : le dernier seul.
        let prefix = format!("{}=", cookie.name);
        let others: Vec<_> = out
            .get_all(SET_COOKIE)
            .iter()
            .filter(|v| !v.as_bytes().starts_with(prefix.as_bytes()))
            .cloned()
            .collect();
        out.remove(SET_COOKIE);
        for other in others {
            out.append(SET_COOKIE, other);
        }
        out.append(SET_COOKIE, value);
    }
}
