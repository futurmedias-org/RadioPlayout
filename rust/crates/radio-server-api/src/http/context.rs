//! Une requete, telle que la voit un gestionnaire (`HttpContext`).

use std::net::IpAddr;
use std::ops::Deref;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::header::HOST;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use radio_contracts::AccountAccess;
use serde::de::DeserializeOwned;

use super::reply::{Failure, empty};
use super::routing::RouteValues;
use super::url::{Fields, starts_with_segments};
use super::{Services, body};
use crate::admin::{Form, IssuedToken, StationChoice};
use crate::security::Principal;
use crate::support::Lock;

/// D'ou vient la requete : connexion, puis mandataire de confiance.
#[derive(Clone, Copy, Debug)]
pub struct Origin {
    pub address: IpAddr,
    /// Interface d'une adresse IPv6 locale (« %2 »), 0 sinon.
    pub scope: u32,
    pub https: bool,
}

impl Origin {
    /// Texte de l'adresse, comme l'ecrit .NET.
    fn text(&self) -> String {
        match self.scope {
            0 => self.address.to_string(),
            scope => format!("{}%{scope}", self.address),
        }
    }
}

/// Les services du serveur sont accessibles directement : `ctx.users`, `ctx.audit`…
pub struct Ctx {
    services: Arc<Services>,
    /// Requete d'origine sans son corps ; elle garde ce qu'il faut pour ouvrir un WebSocket.
    pub parts: Parts,
    /// Sous verrou, seulement pour qu'une requete se partage entre fils (`Sync`).
    body: Lock<Option<Body>>,
    /// Chemin decode.
    pub path: String,
    pub query: Fields,
    pub route: RouteValues,
    pub https: bool,
    /// Adresse du client ; celle du poste derriere un mandataire declare.
    pub address: IpAddr,
    remote: String,
    /// Identite etablie avant le gestionnaire ; `None` : anonyme.
    pub principal: Option<Principal>,
    /// Droits relus de cette identite ; une page de l'administration web seulement.
    pub rights: AccountAccess,
    /// Formulaire d'une page de l'administration web, son jeton deja verifie.
    pub form: Form,
    /// Gestionnaire choisi par `?handler=` dans une page de l'administration web.
    pub handler: &'static str,
    /// Droits dont l'un ouvre ce gestionnaire ; vide : tout compte connecte. Une page de station les verifie sur sa station.
    pub needed: &'static [&'static str],
    /// La station d'une page de station, et celles ou ce compte a le droit de cette page.
    pub station: StationChoice,
    pub(crate) issued_token: IssuedToken,
    pub(super) out: Arc<Lock<HeaderMap>>,
}

impl Deref for Ctx {
    type Target = Services;
    fn deref(&self) -> &Services {
        &self.services
    }
}

impl Ctx {
    pub(super) fn new(services: Arc<Services>, parts: Parts, body: Body, path: String, origin: Origin) -> Self {
        Self {
            services,
            query: Fields::parse(parts.uri.query().unwrap_or_default()),
            parts,
            body: Lock::new(Some(body)),
            path,
            route: RouteValues::default(),
            https: origin.https,
            address: origin.address,
            remote: origin.text(),
            principal: None,
            rights: AccountAccess::NONE,
            form: Form::default(),
            handler: "",
            needed: &[],
            station: StationChoice::default(),
            issued_token: IssuedToken::default(),
            out: Arc::default(),
        }
    }

    pub fn services(&self) -> &Arc<Services> {
        &self.services
    }

    pub fn method(&self) -> &Method {
        &self.parts.method
    }

    /// Adresse du client, pour l'audit et la limitation des tentatives.
    pub fn remote(&self) -> Option<&str> {
        Some(&self.remote)
    }

    /// Premiere valeur d'un en-tete, s'il est lisible.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.parts.headers.get(name)?.to_str().ok()
    }

    /// Hote et port demandes par le client.
    pub fn host(&self) -> &str {
        self.parts
            .uri
            .authority()
            .map(|a| a.as_str())
            .or_else(|| self.header(HOST.as_str()))
            .unwrap_or_default()
    }

    /// Hote seul, sans le port ; une adresse IPv6 garde ses crochets.
    pub fn host_name(&self) -> &str {
        let host = self.host();
        match host.rfind(':') {
            Some(colon) if !host.ends_with(']') => &host[..colon],
            _ => host,
        }
    }

    pub fn under(&self, base: &str) -> bool {
        starts_with_segments(&self.path, base)
    }

    /// Chemin et parametres, tels que le client les a envoyes.
    pub fn path_and_query(&self) -> &str {
        self.parts.uri.path_and_query().map_or("/", |p| p.as_str())
    }

    /// Pose un en-tete sur la reponse, quelle qu'elle soit.
    pub fn set_header(&self, name: impl Into<HeaderName>, value: &str) {
        if let Ok(value) = HeaderValue::from_str(value) {
            self.out.lock().insert(name.into(), value);
        }
    }

    /// L'en-tete est deja pose.
    pub fn has_header(&self, name: &HeaderName) -> bool {
        self.out.lock().contains_key(name)
    }

    /// Contrat annonce par le poste : en-tete X-Radio-Contract, sinon `?contract=`.
    pub fn announced_contract(&self) -> Option<&str> {
        match self.parts.headers.get("x-radio-contract") {
            Some(value) => value.to_str().ok().or(Some("")),
            None => self.query.first("contract"),
        }
    }

    /// Compte connecte. A n'appeler que dans une route qui en demande un : la barriere a deja refuse les autres.
    pub fn user(&self) -> Result<&Principal, Failure> {
        self.principal.as_ref().ok_or_else(|| crate::security::challenge().into())
    }

    /// Corps brut, a lire une seule fois ; pour un envoi de fichier.
    pub fn take_body(&mut self) -> Body {
        self.body.lock().take().unwrap_or_default()
    }

    pub async fn bytes(&mut self, limit: usize) -> Result<Bytes, Failure> {
        let body = self.take_body();
        Ok(body::read(&self.parts.headers, body, limit).await?)
    }

    /// Corps JSON obligatoire : 400 sans corps ou illisible, 403 pour un autre type, 415 sans type, 413 au-dela de `limit`.
    pub async fn json<T: DeserializeOwned>(&mut self, limit: usize) -> Result<T, Failure> {
        self.optional_json(limit)
            .await?
            .ok_or_else(|| empty(StatusCode::BAD_REQUEST).into())
    }

    pub async fn optional_json<T: DeserializeOwned>(&mut self, limit: usize) -> Result<Option<T>, Failure> {
        let body = self.take_body();
        Ok(body::read_json(&self.parts.headers, body, limit).await?)
    }

    /// Formulaire application/x-www-form-urlencoded ; `None` pour un autre type de corps.
    pub async fn form(&mut self, limit: usize) -> Result<Option<Fields>, Failure> {
        let kind = self.header("content-type").unwrap_or_default();
        let kind = kind.split(';').next().unwrap_or_default().trim();
        if !kind.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
            return Ok(None);
        }
        let content = self.bytes(limit).await?;
        Ok(Some(Fields::parse(&String::from_utf8_lossy(&content))))
    }

    /// Un parametre obligatoire de l'adresse de la route.
    pub fn route_value(&self, name: &str) -> &str {
        self.route.get(name).unwrap_or_default()
    }
}
