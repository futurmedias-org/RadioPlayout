//! Porte de `Oidc/OidcOptions.cs`.

use axum::http::Uri;
use chrono::TimeDelta;
use radio_contracts::{AccountAccess, UserRole, perm, text};
use serde_json::Value;

use crate::security::LoginThrottleOptions;
use crate::support::Clock;

/// Application declaree (ADR-0058) : elle confie sa connexion a la session de l'administration web. Adresse de retour comparee a l'identique, secret lu dans un
/// fichier a chaque echange. Un compte l'ouvre s'il a le droit « applications.<id> » (ADR-0059).
#[derive(Clone, Debug, PartialEq)]
pub struct OidcClient {
    pub id: String,
    pub redirect_uri: String,
    pub secret_file: String,
    /// Ancien « minRole » des valeurs de deploiement, encore lu pour ne rien ouvrir de plus a la mise a jour : sa valeur s'ajoute au droit.
    pub legacy_min_role: Option<UserRole>,
    pub label: Option<String>,
    pub url: Option<String>,
}

impl OidcClient {
    /// Le droit qui ouvre cette application.
    pub fn permission(&self) -> String {
        perm::application(&self.id)
    }

    /// Ce compte peut-il ouvrir l'application ? `role` : son ancien role, seulement utile a un « minRole » encore declare.
    pub fn is_open_to(&self, access: &AccountAccess, role: UserRole) -> bool {
        access.can(&self.permission(), None) && (access.is_super_admin || self.legacy_min_role.is_none_or(|minimum| role >= minimum))
    }

    /// Libelle du menu ; l'identifiant s'il n'y en a pas.
    pub fn display_label(&self) -> &str {
        self.label.as_deref().filter(|l| !l.trim().is_empty()).unwrap_or(&self.id)
    }
}

/// Entree du menu de l'administration web vers une application declaree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OidcMenuEntry {
    pub label: String,
    pub url: String,
}

/// Reglages du fournisseur de connexion. Ils ne viennent que de la configuration : sans application declaree, aucune route n'existe.
#[derive(Clone)]
pub struct OidcOptions {
    /// Adresse du serveur telle que la voit le navigateur, sans chemin ; jamais deduite de l'hote de la requete.
    pub issuer: String,
    /// Domaine de l'adresse de courriel synthetique des comptes, qui n'en ont pas.
    pub email_domain: String,
    pub clients: Vec<OidcClient>,
    pub access_token_lifetime: TimeDelta,
    /// Accepte `token` et `userinfo` en HTTP en clair depuis le reseau, pour une application voisine dans le meme cluster.
    pub plain_backchannel: bool,
    /// Seuils de la limitation des essais sur `token` ; `None` = defauts.
    pub throttle: Option<LoginThrottleOptions>,
    /// Horloge des tests ; `None` = celle du systeme.
    pub clock: Option<Clock>,
}

impl OidcOptions {
    /// Le jeton d'acces vit peu : l'application ne s'en sert qu'a la connexion.
    pub const DEFAULT_ACCESS_TOKEN_LIFETIME: TimeDelta = TimeDelta::minutes(5);
    /// Au plus la duree maximale d'une session de l'administration : un jeton ne survit pas a la session qui l'a obtenu.
    pub const MAX_ACCESS_TOKEN_MINUTES: u32 = 720;

    pub fn new(issuer: &str, email_domain: &str, clients: Vec<OidcClient>) -> Self {
        Self {
            issuer: issuer.into(),
            email_domain: email_domain.into(),
            clients,
            access_token_lifetime: Self::DEFAULT_ACCESS_TOKEN_LIFETIME,
            plain_backchannel: false,
            throttle: None,
            clock: None,
        }
    }

    /// Lit RADIO_OIDC_ISSUER, RADIO_OIDC_EMAIL_DOMAIN, RADIO_OIDC_CLIENTS (JSON), RADIO_OIDC_ACCESS_TOKEN_MINUTES et RADIO_OIDC_PLAIN_BACKCHANNEL (`config`
    /// recoit le nom sans RADIO_). Rien de declare : `None`, sans bruit. Une declaration fausse ne doit jamais empecher le serveur de demarrer : elle est
    /// signalee au journal, l'application fautive (ou tout le module) reste eteinte. Une valeur illisible n'est jamais remplacee par un defaut plus ouvert.
    pub fn from_configuration(config: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let raw = config("OIDC_CLIENTS").filter(|r| !r.trim().is_empty())?;
        match Self::read(&config, &raw) {
            Ok(options) => Some(options),
            Err(problem) => {
                tracing::error!("OIDC : {problem} ; connexion des applications desactivee");
                None
            }
        }
    }

    fn read(config: &impl Fn(&str) -> Option<String>, raw: &str) -> Result<Self, String> {
        let issuer = read_issuer(&config("OIDC_ISSUER").unwrap_or_default());
        let domain = config("OIDC_EMAIL_DOMAIN").unwrap_or_default().trim().to_lowercase();
        if !is_domain(&domain) {
            return Err("RADIO_OIDC_EMAIL_DOMAIN manquant ou illisible (attendu : radio.example.org)".into());
        }
        let issuer = issuer.ok_or("RADIO_OIDC_ISSUER manquant ou illisible (attendu : l'adresse https du serveur, sans chemin)")?;
        let given = |name: &str| config(name).filter(|v| !v.is_empty());
        let mut options = Self::new(&issuer, &domain, Vec::new());
        if let Some(minutes) = given("OIDC_ACCESS_TOKEN_MINUTES") {
            let max = Self::MAX_ACCESS_TOKEN_MINUTES;
            let minutes = Some(&minutes)
                .filter(|m| m.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|m| m.parse::<u32>().ok())
                .filter(|m| (1..=max).contains(m))
                .ok_or(format!("RADIO_OIDC_ACCESS_TOKEN_MINUTES illisible (de 1 a {max})"))?;
            options.access_token_lifetime = TimeDelta::minutes(minutes.into());
        }
        if let Some(flag) = given("OIDC_PLAIN_BACKCHANNEL") {
            options.plain_backchannel = match flag.trim().to_ascii_lowercase().as_str() {
                "true" => true,
                "false" => false,
                _ => return Err("RADIO_OIDC_PLAIN_BACKCHANNEL illisible (true ou false)".into()),
            };
        }
        let Ok(Value::Array(declared)) = serde_json::from_str(raw) else {
            return Err("declaration illisible (JsonException)".into());
        };
        options.clients = read_clients(&declared);
        if options.clients.is_empty() {
            return Err("aucune application utilisable dans RADIO_OIDC_CLIENTS".into());
        }
        Ok(options)
    }
}

fn read_clients(declared: &[Value]) -> Vec<OidcClient> {
    let mut clients: Vec<OidcClient> = Vec::new();
    for (index, element) in declared.iter().enumerate() {
        let given = |name: &str| element.get(name).and_then(Value::as_str);
        let id = given("id").unwrap_or_default().trim();
        match read_client(id, given, &clients) {
            Ok(client) => {
                if let Some(role) = client.legacy_min_role {
                    tracing::warn!(
                        "OIDC : application {id} : minRole {role} encore lu, en plus du droit {} ; a remplacer par des regles sur ce droit (ADR-0059)",
                        client.permission()
                    );
                }
                clients.push(client);
            }
            Err(reason) => {
                let name = if is_client_id(id) {
                    id.to_owned()
                } else {
                    format!("n° {}", index + 1)
                };
                tracing::error!("OIDC : application {name} ignoree : {reason}");
            }
        }
    }
    clients
}

fn read_client<'a>(id: &str, given: impl Fn(&str) -> Option<&'a str>, known: &[OidcClient]) -> Result<OidcClient, &'static str> {
    let trimmed = |name: &str| given(name).map(|v| v.trim().to_owned());
    if !is_client_id(id) {
        return Err("identifiant illisible (minuscules, chiffres, . _ -)");
    }
    if known.iter().any(|c| c.id == id) {
        return Err("identifiant deja declare");
    }
    let redirect_uri = trimmed("redirectUri")
        .filter(|a| is_http_address(a))
        .ok_or("redirectUri doit etre une adresse http(s) complete, sans fragment")?;
    let secret_file = trimmed("secretFile").filter(|f| !f.is_empty()).ok_or("secretFile manquant")?;
    let url = trimmed("url").filter(|u| !u.is_empty());
    if url.as_deref().is_some_and(|u| !is_http_address(u)) {
        return Err("url doit etre une adresse http(s) complete");
    }
    let role = match given("minRole").filter(|r| !r.is_empty()) {
        None => None,
        Some(role) => Some(
            UserRole::parse(role.trim())
                .filter(|r| r.name().is_some())
                .ok_or("minRole inconnu (Observer, Host, Programmer, Admin)")?,
        ),
    };
    Ok(OidcClient {
        id: id.into(),
        redirect_uri,
        secret_file,
        legacy_min_role: role.filter(|r| *r > UserRole::Observer),
        label: trimmed("label"),
        url,
    })
}

fn read_issuer(raw: &str) -> Option<String> {
    let value = raw.trim().trim_end_matches('/');
    let (scheme, address) = http_address(value)?;
    let host = address.host()?;
    let is_loopback = text::eq_ignore_case(host, "localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    let bare = address.path() == "/" && !value.contains('?');
    (bare && (scheme == "https" || is_loopback)).then(|| value.to_owned())
}

fn is_http_address(value: &str) -> bool {
    http_address(value).is_some()
}

/// Adresse http(s) complete, sans fragment, ni nom d'utilisateur, ni blanc.
fn http_address(value: &str) -> Option<(String, Uri)> {
    if value.contains('#') || value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let address: Uri = value.parse().ok()?;
    let scheme = address.scheme_str()?.to_ascii_lowercase();
    let authority = address.authority()?;
    let sound =
        !authority.host().is_empty() && !authority.as_str().contains('@') && (authority.port().is_none() || authority.port_u16().is_some());
    (sound && (scheme == "http" || scheme == "https")).then_some((scheme, address))
}

fn is_client_id(id: &str) -> bool {
    let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    (1..=64).contains(&id.len()) && plain(id.as_bytes()[0]) && id.bytes().all(|b| plain(b) || b"._-".contains(&b))
}

/// « radio.example.org » : deux parties au moins, en minuscules.
fn is_domain(domain: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && !p.starts_with('-')
            && !p.ends_with('-')
            && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    domain.len() <= 190 && domain.contains('.') && domain.split('.').all(part)
}
