//! Porte de `Oidc/OidcProvider.cs`.

use std::collections::HashMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::TimeDelta;
use radio_contracts::{AccountAccess, DateTime, PermissionCategory, UserRole, json, legacy_roles, permission_catalog, text};
use radio_server_core::CoreError;
use radio_server_data::{RadioDb, ServerSettingRow, UserRow, params};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use rsa::PrivateKey;
use rsa::pkcs8::EncodePrivateKey;
use rsa::rand_core::{TryCryptoRng, TryRng};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::OnceCell;
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

use super::oidc_options::{OidcClient, OidcMenuEntry, OidcOptions};
use crate::security::{LoginThrottle, LoginThrottleOptions};
use crate::support::{Clock, Lock, fixed_time_equals, random, system_clock, to_base64url};

/// Ce qu'un code d'autorisation a accorde : a qui, pour quelle application, et l'empreinte du mot de passe du compte a cet instant.
#[derive(Clone, Debug)]
pub struct OidcGrant {
    pub client_id: String,
    pub redirect_uri: String,
    pub user_id: i32,
    pub stamp: String,
    pub scopes: Vec<&'static str>,
    pub nonce: Option<String>,
    pub code_challenge: Option<String>,
    pub auth_time_utc: DateTime,
}

/// Refus de l'echange d'un code. Tous deviennent `invalid_grant` pour l'application ; le detail ne va qu'a l'audit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OidcRedeem {
    Unknown,
    Expired,
    Replayed,
    WrongClient,
    WrongRedirect,
    BadVerifier,
}

/// Empreinte d'un code ou d'un jeton : le secret lui-meme n'est jamais garde.
type Fingerprint = [u8; 32];

fn fingerprint(secret: &str) -> Fingerprint {
    Sha256::digest(secret).into()
}

struct CodeEntry {
    grant: OidcGrant,
    expires: DateTime,
    used: bool,
    token: Option<Fingerprint>,
}

#[derive(Default)]
struct Issued {
    codes: HashMap<Fingerprint, CodeEntry>,
    tokens: HashMap<Fingerprint, (OidcGrant, DateTime)>,
    last_purge: Option<DateTime>,
}

/// Le fournisseur de connexion : applications declarees, codes et jetons d'acces en memoire (un redemarrage les perd, l'application refait la connexion),
/// limitation des essais, comparaison des secrets. Rien ne s'execute hors d'une requete : rien ici ne peut toucher l'antenne.
pub struct OidcProvider {
    pub options: OidcOptions,
    pub throttle: LoginThrottle,
    pub signer: OidcSigner,
    now: Clock,
    issued: Lock<Issued>,
}

impl OidcProvider {
    /// Un code vaut 60 secondes et une seule fois.
    pub const CODE_LIFETIME: TimeDelta = TimeDelta::seconds(60);
    const MAX_ENTRIES: usize = 20_000;
    const MIN_SECRET_LENGTH: usize = 16;

    pub fn new(options: OidcOptions, db: &RadioDb) -> Self {
        let now = options.clock.clone().unwrap_or_else(system_clock);
        let throttle = options.throttle.clone().unwrap_or(LoginThrottleOptions {
            max_failures_per_account: 10,
            max_failures_per_address: 30,
            ..Default::default()
        });
        Self {
            throttle: LoginThrottle::with_clock(throttle, now.clone()),
            signer: OidcSigner::new(db),
            options,
            now,
            issued: Lock::default(),
        }
    }

    pub fn utc_now(&self) -> DateTime {
        (self.now)()
    }

    pub fn find(&self, client_id: Option<&str>) -> Option<&OidcClient> {
        self.options.clients.iter().find(|c| Some(c.id.as_str()) == client_id)
    }

    /// Applications a montrer dans le menu a ce compte.
    pub fn menu_for(&self, access: &AccountAccess) -> Vec<OidcMenuEntry> {
        let entries = self.options.clients.iter().filter_map(|client| {
            let url = client.url.clone()?;
            let role = match client.legacy_min_role {
                None => UserRole::Observer,
                Some(_) => legacy_roles::deduce(access, &[] as &[&str]).0,
            };
            client.is_open_to(access, role).then(|| OidcMenuEntry {
                label: client.display_label().to_owned(),
                url,
            })
        });
        entries.collect()
    }

    /// Le catalogue des droits de ce serveur : avec une entree par application declaree.
    pub fn catalog(&self) -> Vec<PermissionCategory> {
        let applications: Vec<_> = self.options.clients.iter().map(|c| (&c.id, c.display_label())).collect();
        permission_catalog::with_applications(&applications)
    }

    /// Compare le secret a temps constant, relu a chaque fois : un secret change s'applique sans relancer le serveur. Illisible ou trop court : personne n'entre,
    /// une ligne au journal (le chemin, jamais le contenu).
    pub async fn secret_matches(&self, client: Option<&OidcClient>, provided: Option<&str>) -> bool {
        let mut expected = String::new();
        if let Some(client) = client {
            match tokio::fs::read_to_string(&client.secret_file).await {
                Ok(content) => expected = content.trim_start_matches('\u{feff}').trim().to_owned(),
                Err(error) => tracing::error!(
                    "OIDC : secret de l'application {} illisible dans {} ({})",
                    client.id,
                    client.secret_file,
                    error.kind()
                ),
            }
            if !expected.is_empty() && text::len(&expected) < Self::MIN_SECRET_LENGTH {
                tracing::error!(
                    "OIDC : secret de l'application {} trop court ({} caracteres au moins), refuse",
                    client.id,
                    Self::MIN_SECRET_LENGTH
                );
                expected.clear();
            }
        }
        // Meme travail avec ou sans application connue : la reponse ne dit pas si l'identifiant existe.
        let same = fixed_time_equals(&fingerprint(provided.unwrap_or_default()), &fingerprint(&expected));
        same && !expected.is_empty()
    }

    /// Code a usage unique ; `None` quand la memoire reservee est pleine.
    pub fn issue_code(&self, grant: OidcGrant) -> Option<String> {
        let code = to_base64url(random::<32>());
        let now = (self.now)();
        let mut issued = self.issued.lock();
        self.purge_if_due(&mut issued, now);
        if issued.codes.len() >= Self::MAX_ENTRIES {
            return None;
        }
        let entry = CodeEntry {
            grant,
            expires: now + Self::CODE_LIFETIME,
            used: false,
            token: None,
        };
        issued.codes.insert(fingerprint(&code), entry);
        Some(code)
    }

    /// Echange d'un code contre son accord. Un second usage echoue et retire le jeton deja delivre (RFC 6749, 4.1.2) ; une adresse de retour, une application ou une
    /// preuve PKCE fausses brulent le code : il a fuite.
    pub fn redeem(
        &self,
        code: Option<&str>,
        client_id: &str,
        redirect_uri: Option<&str>,
        verifier: Option<&str>,
    ) -> Result<OidcGrant, OidcRedeem> {
        let code = code.filter(|c| !c.is_empty()).ok_or(OidcRedeem::Unknown)?;
        let mut issued = self.issued.lock();
        let Issued { codes, tokens, .. } = &mut *issued;
        let entry = codes.get_mut(&fingerprint(code)).ok_or(OidcRedeem::Unknown)?;
        if entry.used {
            if let Some(token) = entry.token {
                tokens.remove(&token);
            }
            return Err(OidcRedeem::Replayed);
        }
        entry.used = true;
        let grant = &entry.grant;
        if (self.now)() >= entry.expires {
            Err(OidcRedeem::Expired)
        } else if grant.client_id != client_id {
            Err(OidcRedeem::WrongClient)
        } else if Some(grant.redirect_uri.as_str()) != redirect_uri {
            Err(OidcRedeem::WrongRedirect)
        } else if !verifier_matches(grant.code_challenge.as_deref(), verifier) {
            Err(OidcRedeem::BadVerifier)
        } else {
            Ok(grant.clone())
        }
    }

    /// Jeton d'acces opaque (rien dedans), garde en memoire par son empreinte, rattache au code qui l'a obtenu.
    pub fn issue_access_token(&self, code: &str, grant: OidcGrant) -> String {
        let token = to_base64url(random::<32>());
        let key = fingerprint(&token);
        let now = (self.now)();
        let mut issued = self.issued.lock();
        self.purge_if_due(&mut issued, now);
        // Toujours plein apres la purge : le jeton qui expire le plus tot laisse sa place.
        if issued.tokens.len() >= Self::MAX_ENTRIES
            && let Some(first) = issued.tokens.iter().min_by_key(|(_, (_, end))| *end).map(|(key, _)| *key)
        {
            issued.tokens.remove(&first);
        }
        issued.tokens.insert(key, (grant, now + self.options.access_token_lifetime));
        if let Some(entry) = issued.codes.get_mut(&fingerprint(code)) {
            entry.token = Some(key);
        }
        token
    }

    pub fn find_access_token(&self, token: &str) -> Option<OidcGrant> {
        let key = fingerprint(token);
        let mut issued = self.issued.lock();
        let (grant, expires) = issued.tokens.get(&key)?;
        if (self.now)() < *expires {
            return Some(grant.clone());
        }
        issued.tokens.remove(&key);
        None
    }

    pub fn revoke_access_token(&self, token: &str) {
        self.issued.lock().tokens.remove(&fingerprint(token));
    }

    /// Le menage se fait a la delivrance, au plus une fois par minute, ou quand c'est plein. Un code reste connu aussi longtemps que son jeton : un rejeu tardif le
    /// retire encore.
    fn purge_if_due(&self, issued: &mut Issued, now: DateTime) {
        let recent = issued.last_purge.is_some_and(|at| now - at < TimeDelta::minutes(1));
        if recent && issued.codes.len() < Self::MAX_ENTRIES && issued.tokens.len() < Self::MAX_ENTRIES {
            return;
        }
        issued.last_purge = Some(now);
        issued.codes.retain(|_, c| now < c.expires + self.options.access_token_lifetime);
        issued.tokens.retain(|_, (_, expires)| now < *expires);
    }
}

fn verifier_matches(challenge: Option<&str>, verifier: Option<&str>) -> bool {
    let verifier = verifier.unwrap_or_default();
    match challenge {
        None => verifier.is_empty(),
        Some(challenge) => {
            !verifier.is_empty() && fixed_time_equals(to_base64url(Sha256::digest(verifier)).as_bytes(), challenge.as_bytes())
        }
    }
}

/// Signature des `id_token` (RS256, l'algorithme que tout client OIDC doit connaitre). La cle est creee a la premiere demande et gardee en base (ServerSettings),
/// comme le secret des jetons des postes. Jamais lue au demarrage : une base coupee n'empeche rien d'autre.
pub struct OidcSigner {
    db: RadioDb,
    key: OnceCell<SigningKey>,
}

struct SigningKey {
    pair: RsaKeyPair,
    /// Empreinte RFC 7638.
    id: String,
    modulus: String,
    exponent: String,
}

fn unreadable() -> CoreError {
    CoreError::InvalidOperation(format!("Le réglage {} est illisible.", OidcSigner::SETTING_KEY))
}

impl OidcSigner {
    pub const SETTING_KEY: &str = "oidc.signing.rsa";

    fn new(db: &RadioDb) -> Self {
        Self {
            db: db.clone(),
            key: OnceCell::new(),
        }
    }

    async fn key(&self) -> Result<&SigningKey, CoreError> {
        self.key
            .get_or_try_init(async || SigningKey::read(&self.read_or_create().await?))
            .await
    }

    async fn stored(&self) -> Result<Option<Vec<u8>>, CoreError> {
        let value = self
            .db
            .context()
            .query::<ServerSettingRow>()
            .filter("`Key` = ?", params![Self::SETTING_KEY])
            .column::<String>("`Value`")
            .await?;
        value.map(|v| STANDARD.decode(v.trim()).map_err(|_| unreadable())).transpose()
    }

    async fn read_or_create(&self) -> Result<Vec<u8>, CoreError> {
        if let Some(der) = self.stored().await? {
            return Ok(der);
        }
        // Un tirage de cle RSA occupe un coeur un moment.
        let created = tokio::task::spawn_blocking(|| {
            let key = PrivateKey::new(&mut SystemRng, 2048).ok()?;
            Some(key.to_pkcs8_der().ok()?.as_bytes().to_vec())
        });
        let created = created
            .await
            .ok()
            .flatten()
            .ok_or_else(|| CoreError::InvalidOperation("Clé de signature impossible à créer.".into()))?;
        let mut row = ServerSettingRow {
            key: Self::SETTING_KEY.into(),
            value: STANDARD.encode(&created),
            updated_at_utc: DateTime::utc_now(),
        };
        match self.db.context().add(&mut row).await {
            Ok(()) => Ok(created),
            // Un autre processus sur la meme base l'a creee en meme temps : la sienne fait foi.
            Err(error) => Ok(self.stored().await?.ok_or(error)?),
        }
    }

    /// JWT signe ; `claims` en est la charge utile telle quelle.
    pub async fn sign(&self, claims: &Map<String, Value>) -> Result<String, CoreError> {
        let key = self.key().await?;
        let encode = |value: &Map<String, Value>| to_base64url(json::DEFAULT.to_vec(value).expect("textes et nombres"));
        let mut header = Map::new();
        header.insert("alg".into(), json!("RS256"));
        header.insert("typ".into(), json!("JWT"));
        header.insert("kid".into(), json!(key.id));
        let signed = format!("{}.{}", encode(&header), encode(claims));
        let mut signature = vec![0; key.pair.public().modulus_len()];
        key.pair
            .sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), signed.as_bytes(), &mut signature)
            .map_err(|_| CoreError::InvalidOperation("Signature impossible.".into()))?;
        Ok(format!("{signed}.{}", to_base64url(signature)))
    }

    /// Partie publique de la cle, pour `/oidc/jwks`.
    pub async fn jwks(&self) -> Result<Value, CoreError> {
        let key = self.key().await?;
        Ok(json!({ "keys": [{ "kty": "RSA", "use": "sig", "alg": "RS256", "kid": key.id, "n": key.modulus, "e": key.exponent }] }))
    }
}

impl SigningKey {
    fn read(der: &[u8]) -> Result<Self, CoreError> {
        let pair = RsaKeyPair::from_pkcs8(der).map_err(|_| unreadable())?;
        let public = ring::rsa::PublicKeyComponents::<Vec<u8>>::from(pair.public());
        let (modulus, exponent) = (to_base64url(public.n), to_base64url(public.e));
        let canonical = format!(r#"{{"e":"{exponent}","kty":"RSA","n":"{modulus}"}}"#);
        Ok(Self {
            pair,
            id: to_base64url(Sha256::digest(canonical)),
            modulus,
            exponent,
        })
    }
}

/// Le hasard du systeme, sous la forme que demande `rsa`.
struct SystemRng;

impl TryRng for SystemRng {
    type Error = std::convert::Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        Ok(u32::from_ne_bytes(random()))
    }

    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        Ok(u64::from_ne_bytes(random()))
    }

    fn try_fill_bytes(&mut self, out: &mut [u8]) -> Result<(), Self::Error> {
        SystemRandom::new().fill(out).expect("generateur aleatoire du systeme");
        Ok(())
    }
}

impl TryCryptoRng for SystemRng {}

/// Nom d'un compte pour une application.
pub(super) fn display_name(user: &UserRow) -> &str {
    if user.display_name.trim().is_empty() {
        &user.username
    } else {
        &user.display_name
    }
}

/// Partie locale de l'adresse synthetique d'un compte. L'identifiant en minuscules si c'est deja une partie locale correcte (« julie »). Sinon lettres sans
/// accent, le reste en tirets, suivi de « +numero du compte » : deux identifiants qui se ramenent au meme texte (« Éric », « Eric ») ne se confondent pas.
pub fn local_part(username: &str, id: i32) -> String {
    let simple_lower = |c: char| {
        let mut lower = c.to_lowercase();
        if lower.len() == 1 { lower.next().unwrap_or(c) } else { c }
    };
    let lowered: String = username.trim().chars().map(simple_lower).collect();
    let mut clean = String::with_capacity(lowered.len());
    for c in lowered.nfd().filter(|c| c.general_category() != GeneralCategory::NonspacingMark) {
        match c {
            c if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') => clean.push(c),
            // .NET compte un caractere hors du plan de base pour deux.
            c => clean.push_str(&"--"[..c.len_utf16()]),
        }
    }
    while clean.contains("..") {
        clean = clean.replace("..", ".");
    }
    let mut clean = clean.trim_matches(['.', '-']);
    if clean == lowered && (1..=64).contains(&clean.len()) {
        return clean.to_owned();
    }
    let suffix = format!("+{id}");
    if clean.is_empty() {
        clean = "compte";
    }
    if clean.len() > 64 - suffix.len() {
        clean = clean[..64 - suffix.len()].trim_end_matches(['.', '-']);
    }
    format!("{clean}{suffix}")
}
