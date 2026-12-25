//! Porte de `Airchecks/AircheckS3Settings.cs`.

use std::fmt;
use std::sync::{Arc, LazyLock};

use chrono::NaiveDate;
use radio_contracts::text::{is_blank, len};
use radio_contracts::{json, time};
use radio_server_data::{DbError, RadioDb, ServerSettingsStore};
use radio_server_encoders::hour_of_stem;
use regex::Regex;
use reqwest::Url;

use self::stored::Stored;
use crate::error::{CoreError, Result};
use crate::security::ServerSecretBox;

mod stored {
    use radio_contracts::record;

    record! {
        /// La cle secrete y est chiffree.
        pub struct Stored {
            pub enabled: bool,
            pub endpoint: String,
            pub region: String,
            pub bucket: String,
            pub prefix: String,
            pub access_key: String,
            pub secret_key: String,
            pub path_style: bool,
            pub local_keep_hours: i32,
            pub max_upload_mbps: i32,
        }
    }
}

/// Reglages du stockage S3 des piges (ADR-0057), pour tout le serveur. `secret_key` est en clair en memoire seulement : ni `Display` ni `Debug` ne
/// l'ecrivent, et rien d'autre ne le fait sortir d'ici que le client S3.
#[derive(Clone, PartialEq, Eq)]
pub struct AircheckS3Settings {
    pub enabled: bool,
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub prefix: String,
    pub access_key: String,
    pub secret_key: String,
    /// Vrai : `https://service/bucket/objet` (MinIO, la plupart des services compatibles) ; faux : `https://bucket.service/objet`.
    pub path_style: bool,
    /// Duree pendant laquelle un fichier reste aussi sur le disque une fois sa copie verifiee.
    pub local_keep_hours: i32,
    /// Plafond de debit des envois et des relectures de verification, en megabits par seconde, pour tout le processus.
    pub max_upload_mbps: i32,
}

impl Default for AircheckS3Settings {
    fn default() -> Self {
        AircheckS3Settings {
            enabled: false,
            endpoint: String::new(),
            region: AircheckS3SettingsStore::DEFAULT_REGION.to_owned(),
            bucket: String::new(),
            prefix: String::new(),
            access_key: String::new(),
            secret_key: String::new(),
            path_style: true,
            local_keep_hours: Self::DEFAULT_LOCAL_KEEP_HOURS,
            max_upload_mbps: Self::DEFAULT_MAX_UPLOAD_MBPS,
        }
    }
}

impl AircheckS3Settings {
    pub const DEFAULT_LOCAL_KEEP_HOURS: i32 = 48;
    pub const MAX_LOCAL_KEEP_HOURS: i32 = 24 * 365;
    pub const DEFAULT_MAX_UPLOAD_MBPS: i32 = 16;
    pub const MAX_UPLOAD_MBPS_LIMIT: i32 = 10_000;

    pub fn has_credentials(&self) -> bool {
        !self.access_key.is_empty() && !self.secret_key.is_empty()
    }

    pub fn has_location(&self) -> bool {
        !self.endpoint.is_empty() && !self.bucket.is_empty()
    }

    /// Dossier commun a toutes les stations : « prefixe/ », ou rien.
    pub(super) fn root(&self) -> String {
        if self.prefix.is_empty() {
            String::new()
        } else {
            format!("{}/", self.prefix)
        }
    }

    /// Prefixe des objets d'une station : « prefixe/STATION/ ».
    pub fn station_prefix(&self, station_code: &str) -> String {
        format!("{}{station_code}/", self.root())
    }

    /// « prefixe/STATION/aaaa-MM-jj/HH.mp3 ».
    /// `stem` : le nom du fichier local, sans extension (« 21 », « 02b » pour l'heure repetee au passage a l'heure d'hiver).
    pub fn key_for(&self, station_code: &str, date: NaiveDate, stem: &str, extension: &str) -> String {
        format!("{}{}/{stem}{extension}", self.station_prefix(station_code), date.format("%Y-%m-%d"))
    }

    /// Lit une cle du bucket : seule la forme exacte « prefixe/STATION/aaaa-MM-jj/HH.ext » (ou « HHb.ext ») est reconnue. C'est ce qui borne la purge distante : rien
    /// d'autre n'est jamais efface, meme sous le prefixe.
    pub fn parse_key(&self, key: &str, station_code: &str, extension: &str) -> Option<(NaiveDate, i32)> {
        let rest = key.strip_prefix(&self.station_prefix(station_code))?.strip_suffix(extension)?;
        let (day, hour) = rest.split_once('/')?;
        if day.len() != 10 || hour.len() < 2 {
            return None;
        }
        Some((time::parse_date(day)?, hour_of_stem(hour)?))
    }

    /// Change quand il faut un autre client S3 ; contient le secret : ne sort jamais de cet objet que par comparaison.
    pub(super) fn connection_key(&self) -> String {
        let style = if self.path_style { "1" } else { "0" };
        [
            &self.endpoint,
            &self.region,
            &self.bucket,
            &self.prefix,
            &self.access_key,
            &self.secret_key,
            style,
        ]
        .join("\n")
    }

    /// Change quand l'emplacement des objets change.
    pub(super) fn location_key(&self) -> String {
        [self.endpoint.as_str(), &self.bucket, &self.prefix].join("\n")
    }
}

impl fmt::Display for AircheckS3Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let off = if self.enabled { "" } else { " (désactivé)" };
        write!(f, "S3 {} bucket {} préfixe « {} »{off}", self.endpoint, self.bucket, self.prefix)
    }
}

impl fmt::Debug for AircheckS3Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AircheckS3Settings({self})")
    }
}

/// Saisie de l'administration. `secret_key` absente ou vide : garder la cle enregistree.
#[derive(Clone, Default)]
pub struct AircheckS3Input {
    pub enabled: bool,
    pub endpoint: Option<String>,
    pub region: Option<String>,
    pub bucket: Option<String>,
    pub prefix: Option<String>,
    pub access_key: Option<String>,
    pub secret_key: Option<String>,
    pub path_style: bool,
    pub local_keep_hours: i32,
    pub max_upload_mbps: i32,
}

/// Ce qu'on a lu en base : les reglages, ou le fait qu'il n'y en a pas ; `secret_problem` dit pourquoi la cle secrete enregistree ne se relit pas.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AircheckS3Loaded {
    pub settings: Option<AircheckS3Settings>,
    pub secret_problem: Option<String>,
}

impl AircheckS3Loaded {
    pub fn has_stored_secret(&self) -> bool {
        self.secret_problem.is_some() || self.settings.as_ref().is_some_and(|s| !s.secret_key.is_empty())
    }
}

/// Reglages en base (ServerSettings, une seule ligne JSON : un autre processus ne lit jamais une moitie de reglage), cle secrete chiffree. Modele des
/// webhooks d'alerte pour le reste : ecriture seule, champ vide = inchangee, messages d'erreur qui ne recopient jamais une saisie.
#[derive(Clone)]
pub struct AircheckS3SettingsStore {
    settings: ServerSettingsStore,
    secrets: Option<Arc<ServerSecretBox>>,
}

const SECRET_PURPOSE: &str = "airchecks.s3.secretKey";
const MAX_ENDPOINT: usize = 256;
const MAX_PREFIX: usize = 256;
const MAX_KEY: usize = 256;

static BUCKET: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[A-Za-z0-9][A-Za-z0-9._-]{1,61}[A-Za-z0-9]$").expect("motif"));
static REGION: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[A-Za-z0-9-]{1,64}$").expect("motif"));
static PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[A-Za-z0-9._/-]*$").expect("motif"));

impl AircheckS3SettingsStore {
    pub const SETTING_KEY: &str = "airchecks.s3";
    /// Region par defaut du protocole S3 : les services compatibles qui n'en ont pas l'acceptent.
    pub const DEFAULT_REGION: &str = "us-east-1";

    pub fn new(db: &RadioDb, secrets: Option<Arc<ServerSecretBox>>) -> Self {
        AircheckS3SettingsStore {
            settings: ServerSettingsStore::new(db),
            secrets,
        }
    }

    /// Peut-on enregistrer une cle secrete ? `None` : oui ; sinon la raison.
    pub fn secrets_problem(&self) -> Option<&str> {
        match &self.secrets {
            Some(secrets) => secrets.problem(),
            None => Some("Aucune clé de chiffrement n'est disponible sur ce processus."),
        }
    }

    pub async fn load(&self) -> std::result::Result<AircheckS3Loaded, DbError> {
        let row = self.settings.get(Self::SETTING_KEY).await?;
        let Some(text) = row.filter(|t| !is_blank(Some(t))) else {
            return Ok(AircheckS3Loaded::default());
        };
        let stored = match json::DEFAULT.from_str::<Option<Stored>>(&text) {
            Ok(Some(stored)) => stored,
            Ok(None) => return Ok(AircheckS3Loaded::default()),
            Err(_) => {
                return Ok(AircheckS3Loaded {
                    settings: None,
                    secret_problem: Some("Réglages S3 illisibles en base : enregistrez-les à nouveau.".to_owned()),
                });
            }
        };
        let secrets = self.secrets.as_ref();
        let secret = secrets.and_then(|s| s.unprotect(Some(&stored.secret_key), SECRET_PURPOSE));
        let secret_problem = (secret.is_none() && !stored.secret_key.is_empty()).then(|| {
            "La clé secrète enregistrée ne se déchiffre pas ici (clé de chiffrement RADIO_SECRETS_KEY ou secrets.key absente ou différente) : saisissez-la à nouveau."
                .to_owned()
        });
        let settings = AircheckS3Settings {
            enabled: stored.enabled,
            endpoint: stored.endpoint,
            region: stored.region,
            bucket: stored.bucket,
            prefix: stored.prefix,
            access_key: stored.access_key,
            secret_key: secret.unwrap_or_default(),
            path_style: stored.path_style,
            local_keep_hours: stored.local_keep_hours,
            max_upload_mbps: stored.max_upload_mbps,
        };
        Ok(AircheckS3Loaded {
            settings: Some(settings),
            secret_problem,
        })
    }

    /// Saisie validee et mise en forme, sans rien enregistrer (bouton de test, enregistrement). Cle secrete vide : celle enregistree.
    /// [`CoreError::Argument`] : le message ne recopie jamais la saisie.
    pub fn resolve(&self, input: &AircheckS3Input, loaded: &AircheckS3Loaded) -> Result<AircheckS3Settings> {
        let refused = |message: &str| Err(CoreError::argument(message));
        let endpoint = normalize_endpoint(typed(&input.endpoint))?;
        let bucket = typed(&input.bucket);
        if !BUCKET.is_match(bucket) {
            return refused("Nom de bucket refusé : de 3 à 63 caractères, lettres, chiffres, points et tirets.");
        }
        let region = Some(typed(&input.region)).filter(|r| !r.is_empty()).unwrap_or(Self::DEFAULT_REGION);
        if !REGION.is_match(region) {
            return refused("Région refusée : lettres, chiffres et tirets.");
        }
        let access_key = typed(&input.access_key);
        let bad_key = |key: &str| len(key) > MAX_KEY || key.contains(char::is_whitespace);
        if access_key.is_empty() {
            return refused("Saisissez la clé d'accès.");
        }
        if bad_key(access_key) {
            return refused("Clé d'accès refusée : sans espace, 256 caractères au plus.");
        }
        if !(0..=AircheckS3Settings::MAX_LOCAL_KEEP_HOURS).contains(&input.local_keep_hours) {
            return Err(CoreError::argument(format!(
                "Conservation locale de 0 à {} heures.",
                AircheckS3Settings::MAX_LOCAL_KEEP_HOURS
            )));
        }
        if !(1..=AircheckS3Settings::MAX_UPLOAD_MBPS_LIMIT).contains(&input.max_upload_mbps) {
            return Err(CoreError::argument(format!(
                "Débit maximal de 1 à {} Mb/s.",
                AircheckS3Settings::MAX_UPLOAD_MBPS_LIMIT
            )));
        }
        let secret = typed(&input.secret_key);
        if bad_key(secret) {
            return refused("Clé secrète refusée : sans espace, 256 caractères au plus.");
        }
        let kept = loaded.settings.as_ref().map(|s| s.secret_key.as_str()).unwrap_or_default();
        Ok(AircheckS3Settings {
            enabled: input.enabled,
            endpoint,
            region: region.to_owned(),
            bucket: bucket.to_owned(),
            prefix: normalize_prefix(typed(&input.prefix))?,
            access_key: access_key.to_owned(),
            secret_key: if secret.is_empty() { kept } else { secret }.to_owned(),
            path_style: input.path_style,
            local_keep_hours: input.local_keep_hours,
            max_upload_mbps: input.max_upload_mbps,
        })
    }

    /// Enregistre. Rend les reglages et le texte d'audit, qui dit ce qui est regle et que les cles changent, jamais leur valeur.
    pub async fn save(&self, input: &AircheckS3Input) -> Result<(AircheckS3Settings, String)> {
        let before = self.load().await?;
        let s = self.resolve(input, &before)?;
        if s.secret_key.is_empty() {
            return Err(CoreError::argument(
                before.secret_problem.as_deref().unwrap_or("Saisissez la clé secrète."),
            ));
        }
        let secrets = match (&self.secrets, self.secrets_problem()) {
            (Some(secrets), None) => secrets,
            (_, problem) => {
                return Err(CoreError::argument(format!(
                    "Clé secrète non enregistrée : {}",
                    problem.unwrap_or_default()
                )));
            }
        };
        let stored = Stored {
            enabled: s.enabled,
            endpoint: s.endpoint.clone(),
            region: s.region.clone(),
            bucket: s.bucket.clone(),
            prefix: s.prefix.clone(),
            access_key: s.access_key.clone(),
            secret_key: secrets.protect(&s.secret_key, SECRET_PURPOSE)?,
            path_style: s.path_style,
            local_keep_hours: s.local_keep_hours,
            max_upload_mbps: s.max_upload_mbps,
        };
        let text = json::DEFAULT.to_string(&stored).expect("reglages en JSON");
        self.settings.set(Self::SETTING_KEY, &text).await?;
        let mut audit = format!(
            "{}, adresse {}, région {}, bucket {}, préfixe « {} », style de chemin {}, conservation locale {} h, débit {} Mb/s",
            if s.enabled { "actif" } else { "désactivé" },
            s.endpoint,
            s.region,
            s.bucket,
            s.prefix,
            if s.path_style { "oui" } else { "non" },
            s.local_keep_hours,
            s.max_upload_mbps
        );
        match &before.settings {
            Some(old) => {
                if old.access_key != s.access_key {
                    audit += " · clé d'accès modifiée";
                }
                if !typed(&input.secret_key).is_empty() {
                    audit += " · clé secrète modifiée";
                }
            }
            None => audit += " (création)",
        }
        Ok((s, audit))
    }

    /// Retire les reglages et la cle. Rien n'est efface du bucket ; vrai si des reglages existaient.
    pub async fn remove(&self) -> std::result::Result<bool, DbError> {
        self.settings.remove(Self::SETTING_KEY).await
    }
}

fn typed(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or_default().trim()
}

fn normalize_endpoint(text: &str) -> Result<String> {
    let refused = || {
        CoreError::argument(
            "Adresse du service refusée : il faut une adresse http ou https complète, sans identifiant, sans chemin ni paramètre (https://s3.exemple.org).",
        )
    };
    if text.is_empty() {
        return Err(CoreError::argument("Saisissez l'adresse du service."));
    }
    let url = Url::parse(text).ok().filter(|_| len(text) <= MAX_ENDPOINT && text.contains("://"));
    let url = url.ok_or_else(refused)?;
    let extra = |part: Option<&str>| part.is_some_and(|p| !p.is_empty());
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || extra(url.password())
        || extra(url.query())
        || extra(url.fragment())
        || url.path() != "/"
    {
        return Err(refused());
    }
    // Sans le port quand c'est celui du protocole.
    Ok(url.origin().ascii_serialization())
}

fn normalize_prefix(text: &str) -> Result<String> {
    let prefix = text.trim_matches('/');
    let bad = len(prefix) > MAX_PREFIX || !PREFIX.is_match(prefix) || prefix.split('/').any(|p| matches!(p, "" | "." | ".."));
    if bad && !prefix.is_empty() {
        return Err(CoreError::argument(
            "Préfixe refusé : lettres, chiffres, points, tirets et barres obliques, sans « .. ».",
        ));
    }
    Ok(prefix.to_owned())
}
