//! Reglages de l'API de `run`, et le premier compte.

use std::net::IpAddr;

use radio_contracts::{UserRole, UserUpsertRequest};
use radio_server_api::ApiOptions;
use radio_server_api::oidc::OidcOptions;
use radio_server_api::security::{SessionService, TotpService, UserService};

use crate::configuration::Settings;
use crate::error::{HostError, Result};
use crate::options::Options;

const GENERATED_PASSWORD_LENGTH: usize = 14;

/// Aucun compte : un administrateur, avec le mot de passe de RADIO_ADMIN_PASSWORD (jamais ecrit au journal), sinon tire au sort et ecrit une fois.
pub async fn create_first_account(settings: &Settings) -> Result<()> {
    let users = UserService::new(settings.db()?);
    if users.count().await? > 0 {
        return Ok(());
    }
    let given = settings
        .config
        .owned("ADMIN_PASSWORD")
        .filter(|password| !password.trim().is_empty());
    let password = given
        .clone()
        .unwrap_or_else(|| UserService::generate_password(GENERATED_PASSWORD_LENGTH));
    let request = UserUpsertRequest {
        username: "admin".to_owned(),
        display_name: "Administrateur".to_owned(),
        password: Some(password.clone()),
        role: UserRole::Admin,
        is_enabled: true,
        allowed_stations: None,
        is_super_admin: None,
        rules: None,
    };
    users.upsert(&request, None).await?;
    match given {
        Some(_) => tracing::warn!("Aucun compte : administrateur « admin » cree avec le mot de passe de RADIO_ADMIN_PASSWORD"),
        None => tracing::warn!(
            "Aucun compte : administrateur « admin » cree avec le mot de passe {password} (change-le : radio-server user set admin --password ...)"
        ),
    }
    Ok(())
}

/// L'option de la ligne de commande l'emporte sur la variable, et la variable sur la valeur par defaut.
pub fn options(settings: &Settings, options: &Options) -> Result<ApiOptions> {
    let config = &settings.config;
    let text = |option: &str, variable: &str| options.get(option).or(config.get(variable));
    let port = |option: &str, variable: &str, fallback: i32| to_port(options.int(option, config.int(variable).unwrap_or(fallback)), option);
    let bind = text("api-bind", "API_BIND").unwrap_or("0.0.0.0");
    let bind_address: IpAddr = bind
        .parse()
        .map_err(|_| HostError::argument(format!("Adresse d'ecoute de l'API illisible : {bind}")))?;
    let session = SessionService::parse_duration;
    Ok(ApiOptions {
        bind_address,
        port: port("api-port", "API_PORT", 8080)?,
        jwt_secret: config.owned("API_SECRET"),
        tls: text("api-tls", "API_TLS").unwrap_or("auto").to_owned(),
        tls_port: port("api-tls-port", "API_TLS_PORT", 8443)?,
        tls_key: config.get("API_TLS_KEY").map(Into::into),
        tls_pfx_password: config.owned("API_TLS_PFX_PASSWORD"),
        tls_directory: Some(settings.tls_directory.clone()),
        http: text("api-http", "API_HTTP").unwrap_or("public").to_owned(),
        probe_port: to_port(config.int("PROBE_PORT").unwrap_or(0).max(0), "RADIO_PROBE_PORT")?,
        metrics_port: to_port(config.int("METRICS_PORT").unwrap_or(0).max(0), "RADIO_METRICS_PORT")?,
        trusted_proxies: config.owned("TRUSTED_PROXIES"),
        oidc: OidcOptions::from_configuration(|key| config.owned(key)),
        totp: TotpService::parse_required(config.get("TOTP"))?,
        totp_reverify: session(
            config.get("TOTP_REVERIFY"),
            SessionService::DEFAULT_REVERIFY,
            SessionService::MIN_REVERIFY,
            SessionService::MAX_REVERIFY,
            "RADIO_TOTP_REVERIFY",
        )?,
        session_remember: session(
            config.get("SESSION_REMEMBER"),
            SessionService::DEFAULT_REMEMBER,
            SessionService::MIN_REMEMBER,
            SessionService::MAX_REMEMBER,
            "RADIO_SESSION_REMEMBER",
        )?,
        ..ApiOptions::default()
    })
}

fn to_port(value: i32, name: &str) -> Result<u16> {
    u16::try_from(value).map_err(|_| HostError::argument(format!("Port hors bornes : {name} {value} (0 a 65535)")))
}
