//! Porte de `Security/TokenService.cs`.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::TimeDelta;
use radio_contracts::{DateTime, contract_version, json};
use radio_server_core::CoreError;
use radio_server_data::{RadioDb, ServerSettingRow, UserRow, params};
use ring::{hkdf, hmac};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::principal::{AuthScheme, Principal, claim_types};
use super::session_service::{ISSUED_CLAIM, SESSION_CLAIM};
use crate::support::{from_base64url, random, to_base64url, unix_seconds};

/// Jetons porteurs au format JWT (HS256), emis et verifies ici : en-tete et charge utile en base64url, signature HMAC-SHA256 avec un secret serveur genere au
/// premier demarrage et conserve en base (ServerSettings) pour survivre aux redemarrages et etre partage par plusieurs instances sur la meme base.
pub struct TokenService {
    secret: Vec<u8>,
    key: hmac::Key,
    lifetime: TimeDelta,
}

impl TokenService {
    pub const SETTING_KEY: &str = "api.jwt.secret";
    pub const DEFAULT_LIFETIME: TimeDelta = TimeDelta::hours(12);

    pub fn new(secret: &[u8], lifetime: Option<TimeDelta>) -> Result<Self, CoreError> {
        if secret.len() < 32 {
            return Err(CoreError::Argument("Secret de 32 octets minimum.".into()));
        }
        Ok(Self {
            secret: secret.to_vec(),
            key: hmac::Key::new(hmac::HMAC_SHA256, secret),
            lifetime: lifetime.unwrap_or(Self::DEFAULT_LIFETIME),
        })
    }

    /// Charge (ou cree) le secret en base ; un secret explicite (configuration) est prioritaire.
    pub async fn create(db: &RadioDb, configured_secret: Option<&str>, lifetime: Option<TimeDelta>) -> Result<Self, CoreError> {
        if let Some(secret) = configured_secret.filter(|s| !s.trim().is_empty()) {
            return Self::new(&Sha256::digest(secret.as_bytes()), lifetime);
        }
        let read = async || {
            db.context()
                .query::<ServerSettingRow>()
                .filter("`Key` = ?", params![Self::SETTING_KEY])
                .column::<String>("`Value`")
                .await
        };
        let stored = match read().await? {
            Some(value) => value,
            None => {
                let mut row = ServerSettingRow {
                    key: Self::SETTING_KEY.into(),
                    value: STANDARD.encode(random::<48>()),
                    updated_at_utc: DateTime::utc_now(),
                };
                match db.context().add(&mut row).await {
                    Ok(()) => row.value,
                    // Deux processus au tout premier demarrage : le secret de l'autre fait foi.
                    Err(error) => read().await?.ok_or(error)?,
                }
            }
        };
        let secret = STANDARD
            .decode(stored.trim())
            .map_err(|_| CoreError::InvalidOperation(format!("Le réglage {} est illisible.", Self::SETTING_KEY)))?;
        Self::new(&secret, lifetime)
    }

    /// Cle de 32 octets derivee du secret de l'API pour un usage donne (HKDF) : le secret de signature des jetons n'est jamais employe tel quel ailleurs
    /// (ADR-0056).
    pub fn derive_key(&self, purpose: &str) -> [u8; 32] {
        let mut key = [0; 32];
        hkdf::Salt::new(hkdf::HKDF_SHA256, &[])
            .extract(&self.secret)
            .expand(&[purpose.as_bytes()], hkdf::HKDF_SHA256)
            .and_then(|okm| okm.fill(&mut key))
            .expect("32 octets tiennent dans une derivation HKDF");
        key
    }

    /// `session_id` : session du poste (contrat 1.23), ecrite dans « sid » ; `None` pour un jeton sans session. Rend le jeton et sa fin.
    pub fn issue(&self, user: &UserRow, session_id: Option<&str>) -> (String, DateTime) {
        let now = DateTime::utc_now();
        let expires = now + self.lifetime;
        // role et stations ne decident plus de rien ici : une image plus ancienne, apres un retour arriere, les exige pour reconnaitre ce jeton (ADR-0059).
        let mut payload = Map::new();
        payload.insert("sub".into(), json!(user.id.to_string()));
        payload.insert("name".into(), json!(user.username));
        payload.insert("display".into(), json!(user.display_name));
        payload.insert("role".into(), json!(user.role.to_string()));
        payload.insert("stations".into(), json!(user.allowed_stations));
        payload.insert(ISSUED_CLAIM.into(), json!(unix_seconds(now)));
        payload.insert("exp".into(), json!(unix_seconds(expires)));
        payload.insert("contract".into(), json!(contract_version::MAJOR));
        if let Some(session) = session_id {
            payload.insert(SESSION_CLAIM.into(), json!(session));
        }
        let body = json::DEFAULT.to_vec(&payload).expect("textes et nombres");
        let signed = format!("{}.{}", to_base64url(br#"{"alg":"HS256","typ":"JWT"}"#), to_base64url(body));
        let signature = to_base64url(hmac::sign(&self.key, signed.as_bytes()));
        (format!("{signed}.{signature}"), expires)
    }

    /// Valide signature et expiration ; rend l'identite ou `None`.
    pub fn validate(&self, token: &str) -> Option<Principal> {
        let (signed, signature) = token.rsplit_once('.')?;
        let (_, body) = signed.split_once('.').filter(|(_, body)| !body.contains('.'))?;
        hmac::verify(&self.key, signed.as_bytes(), &from_base64url(signature)?).ok()?;
        let root: Map<String, Value> = serde_json::from_slice(&from_base64url(body)?).ok()?;
        if root.get("exp")?.as_i64()? < unix_seconds(DateTime::utc_now()) {
            return None;
        }
        let required = |name: &str| root.get(name)?.as_str().map(str::to_owned);
        let mut claims = vec![
            (claim_types::NAME_IDENTIFIER, required("sub")?),
            (claim_types::NAME, required("name")?),
            (claim_types::DISPLAY, required("display").unwrap_or_default()),
        ];
        // Session du poste (contrat 1.23) et emission : l'etat de la session (code du telephone attendu, deconnexion) se lit par elles (SessionService).
        if let Some(session) = required(SESSION_CLAIM) {
            claims.push((SESSION_CLAIM, session));
        }
        if let Some(Value::Number(issued)) = root.get(ISSUED_CLAIM) {
            claims.push((ISSUED_CLAIM, issued.as_i64()?.to_string()));
        }
        Some(Principal::new(AuthScheme::Bearer, claims))
    }
}
