//! Protection des donnees d'ASP.NET Core, au meme format : le serveur C# et celui-ci lisent les cookies l'un de l'autre, avec les memes cles en base.
//!
//! Seul l'algorithme par defaut est ecrit et lu (AES-256-CBC, puis HMAC-SHA256) : le serveur C# n'en a jamais employe d'autre.

use std::sync::Arc;

use aes::Aes256;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use chrono::{SecondsFormat, TimeDelta, Utc};
use radio_contracts::DateTime;
use ring::hmac;
use roxmltree::Document;
use uuid::Uuid;

use crate::error::{ApiError, Result};
use crate::security::DbXmlRepository;
use crate::support::{Clock, Lock, from_base64url, random, to_base64url};

const MAGIC: [u8; 4] = [0x09, 0xf0, 0xc9, 0xf0];
const HEADER: usize = 4 + 16;
const MODIFIER: usize = 16;
const IV: usize = 16;
const MAC: usize = 32;
const BLOCK: usize = 16;
/// Au-dela, ce n'est pas un cookie de ce serveur.
const MAX_PAYLOAD: usize = 64 * 1024;

struct Key {
    id: Uuid,
    creation: DateTime,
    activation: DateTime,
    expiration: DateTime,
    revoked: bool,
    master: Vec<u8>,
}

/// Les cles en base, relues chaque jour et quand une cle inconnue se presente.
pub struct KeyRing {
    repository: DbXmlRepository,
    now: Clock,
    known: Lock<Option<Arc<Ring>>>,
    loading: tokio::sync::Mutex<()>,
}

struct Ring {
    keys: Vec<Key>,
    /// Cle des nouvelles protections.
    default: usize,
    read_at: DateTime,
    refresh_at: DateTime,
}

impl KeyRing {
    /// Duree d'une cle ; passe ce delai elle ouvre encore ce qu'elle a protege.
    const KEY_LIFETIME: TimeDelta = TimeDelta::days(90);
    /// La suivante est creee un peu avant la fin de la precedente, pour que chaque serveur la connaisse a temps.
    const PROPAGATION: TimeDelta = TimeDelta::days(2);
    const REFRESH: TimeDelta = TimeDelta::hours(24);
    /// Une cle inconnue fait relire la base, pas plus souvent que cela : un cookie invente ne doit pas la solliciter.
    const UNKNOWN_KEY_REFRESH: TimeDelta = TimeDelta::seconds(10);

    pub fn new(repository: DbXmlRepository, now: Clock) -> Self {
        Self {
            repository,
            now,
            known: Lock::default(),
            loading: tokio::sync::Mutex::default(),
        }
    }

    async fn ring(&self) -> Result<Arc<Ring>> {
        self.ring_read_after(DateTime::MIN).await
    }

    /// L'anneau connu s'il a ete lu apres `minimum` et n'est pas a rafraichir. Base injoignable : le dernier connu.
    async fn ring_read_after(&self, minimum: DateTime) -> Result<Arc<Ring>> {
        let usable = || {
            let known = self.known.lock().clone();
            known.filter(|r| r.read_at > minimum && (self.now)() < r.refresh_at)
        };
        if let Some(ring) = usable() {
            return Ok(ring);
        }
        let _one = self.loading.lock().await;
        if let Some(ring) = usable() {
            return Ok(ring);
        }
        match self.load().await {
            Ok(ring) => {
                let ring = Arc::new(ring);
                *self.known.lock() = Some(ring.clone());
                Ok(ring)
            }
            Err(failure) => match self.known.lock().clone() {
                Some(ring) => {
                    tracing::warn!("Cles des sessions web non relues ({failure}) : les dernieres connues restent valables");
                    Ok(ring)
                }
                None => Err(failure),
            },
        }
    }

    async fn load(&self) -> Result<Ring> {
        let now = (self.now)();
        let mut keys = parse(&self.repository.all().await?);
        let mut default = default_key(&keys, now);
        let successor = |keys: &[Key], end: DateTime| {
            keys.iter()
                .any(|k| !k.revoked && k.activation <= end && k.expiration > end + Self::PROPAGATION)
        };
        let next = match default {
            None => Some(now),
            Some(i) if keys[i].expiration <= now + Self::PROPAGATION && !successor(&keys, keys[i].expiration) => Some(keys[i].expiration),
            Some(_) => None,
        };
        if let Some(activation) = next {
            let key = Key {
                id: Uuid::new_v4(),
                creation: now,
                activation,
                expiration: now + Self::KEY_LIFETIME,
                revoked: false,
                master: random::<64>().to_vec(),
            };
            match self.repository.store(&to_xml(&key), &format!("key-{}", key.id)).await {
                Ok(()) => {
                    keys.push(key);
                    default = default_key(&keys, now);
                }
                // La cle actuelle vaut encore : on reessaiera a la prochaine lecture.
                Err(failure) if default.is_some() => tracing::warn!("Nouvelle cle des sessions web non ecrite ({failure})"),
                Err(failure) => return Err(failure.into()),
            }
        }
        let default = default.ok_or_else(|| ApiError::invalid("Aucune clé de protection des données utilisable."))?;
        Ok(Ring {
            read_at: now,
            refresh_at: (now + Self::REFRESH).min(keys[default].expiration),
            keys,
            default,
        })
    }
}

/// La cle activee le plus recemment, si elle vaut encore.
fn default_key(keys: &[Key], now: DateTime) -> Option<usize> {
    keys.iter()
        .enumerate()
        .filter(|(_, k)| k.activation <= now && !k.revoked)
        .max_by_key(|(_, k)| k.activation)
        .filter(|(_, k)| k.expiration > now)
        .map(|(i, _)| i)
}

fn to_xml(key: &Key) -> String {
    let date = |d: DateTime| d.to_utc().to_rfc3339_opts(SecondsFormat::Micros, true);
    format!(
        concat!(
            r#"<key id="{}" version="1"><creationDate>{}</creationDate><activationDate>{}</activationDate><expirationDate>{}</expirationDate>"#,
            r#"<descriptor deserializerType="Microsoft.AspNetCore.DataProtection.AuthenticatedEncryption.ConfigurationModel.AuthenticatedEncryptorDescriptorDeserializer, "#,
            r#"Microsoft.AspNetCore.DataProtection, Version=8.0.0.0, Culture=neutral, PublicKeyToken=adb9793829ddae60">"#,
            r#"<descriptor><encryption algorithm="AES_256_CBC" /><validation algorithm="HMACSHA256" />"#,
            r#"<masterKey p4:requiresEncryption="true" xmlns:p4="http://schemas.asp.net/2015/03/dataProtection"><value>{}</value></masterKey>"#,
            r#"</descriptor></descriptor></key>"#
        ),
        key.id,
        date(key.creation),
        date(key.activation),
        date(key.expiration),
        STANDARD.encode(&key.master)
    )
}

/// Un element illisible, ou d'un autre algorithme, est ignore : les autres cles servent quand meme.
fn parse(elements: &[String]) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut revoked: Vec<(Option<Uuid>, DateTime)> = Vec::new();
    for element in elements {
        let read = Document::parse(element).ok().and_then(|doc| {
            let root = doc.root_element();
            match root.tag_name().name() {
                "key" => keys.push(parse_key(root)?),
                "revocation" => {
                    let id = root.children().find(|n| n.has_tag_name("key"))?.attribute("id")?;
                    let id = if id == "*" { None } else { Some(id.parse().ok()?) };
                    revoked.push((id, date_of(root, "revocationDate")?));
                }
                _ => return None,
            }
            Some(())
        });
        if read.is_none() {
            tracing::warn!("Cle des sessions web illisible en base : ignoree");
        }
    }
    for key in &mut keys {
        key.revoked = revoked.iter().any(|(id, at)| match id {
            Some(id) => *id == key.id,
            // Revocation de toutes les cles d'avant cette date.
            None => key.creation < *at,
        });
    }
    keys
}

fn date_of(node: roxmltree::Node, name: &str) -> Option<DateTime> {
    let text = node.children().find(|n| n.has_tag_name(name))?.text()?;
    Some(chrono::DateTime::parse_from_rfc3339(text.trim()).ok()?.with_timezone(&Utc).into())
}

fn parse_key(node: roxmltree::Node) -> Option<Key> {
    let algorithm = |name: &str| node.descendants().find(|n| n.has_tag_name(name))?.attribute("algorithm");
    if algorithm("encryption") != Some("AES_256_CBC") || algorithm("validation") != Some("HMACSHA256") {
        return None;
    }
    let master = node.descendants().find(|n| n.has_tag_name("masterKey"))?;
    let value = master.children().find(|n| n.has_tag_name("value"))?.text()?;
    Some(Key {
        id: node.attribute("id")?.parse().ok()?,
        creation: date_of(node, "creationDate")?,
        activation: date_of(node, "activationDate")?,
        expiration: date_of(node, "expirationDate")?,
        revoked: false,
        master: STANDARD.decode(value.trim()).ok().filter(|m| m.len() >= 32)?,
    })
}

/// Protege des donnees pour un usage : ce qu'un usage protege, aucun autre ne l'ouvre.
#[derive(Clone)]
pub struct Protector {
    ring: Arc<KeyRing>,
    purposes: Arc<[u8]>,
    unknown_seen: Arc<Lock<Option<DateTime>>>,
}

impl Protector {
    /// `purposes` : la suite des usages, a commencer par le nom de l'application (« radio-server »).
    pub fn new(ring: &Arc<KeyRing>, purposes: &[&str]) -> Self {
        let mut encoded = u32::try_from(purposes.len()).expect("quelques usages").to_be_bytes().to_vec();
        for purpose in purposes {
            write_string(&mut encoded, purpose);
        }
        Self {
            ring: ring.clone(),
            purposes: encoded.into(),
            unknown_seen: Arc::default(),
        }
    }

    pub async fn protect(&self, data: &[u8]) -> Result<String> {
        let ring = self.ring.ring().await?;
        let key = &ring.keys[ring.default];
        let modifier = random::<MODIFIER>();
        let iv = random::<IV>();
        let (encryption, validation) = self.subkeys(key, &modifier);
        let cipher = cbc::Encryptor::<Aes256>::new(&encryption.into(), &iv.into()).encrypt_padded_vec::<Pkcs7>(data);
        let mut mac = hmac::Context::with_key(&validation);
        mac.update(&iv);
        mac.update(&cipher);
        let payload = [&MAGIC[..], &key.id.to_bytes_le(), &modifier, &iv, &cipher, mac.sign().as_ref()].concat();
        Ok(to_base64url(payload))
    }

    /// `None` : pas de ce serveur, d'un autre usage, modifie, ou protege par une cle revoquee.
    pub async fn unprotect(&self, text: &str) -> Result<Option<Vec<u8>>> {
        if text.len() > MAX_PAYLOAD {
            return Ok(None);
        }
        let Some(payload) = from_base64url(text) else { return Ok(None) };
        if payload.len() < HEADER + MODIFIER + IV + BLOCK + MAC || payload[..4] != MAGIC {
            return Ok(None);
        }
        let (header, rest) = payload.split_at(HEADER);
        let id = Uuid::from_slice_le(&header[4..]).expect("16 octets");
        let mut ring = self.ring.ring().await?;
        if !ring.keys.iter().any(|k| k.id == id) {
            // Cle creee a l'instant par un autre serveur de la meme base.
            let now = (self.ring.now)();
            let due = {
                let mut seen = self.unknown_seen.lock();
                let due = seen.is_none_or(|at| now - at >= KeyRing::UNKNOWN_KEY_REFRESH);
                if due {
                    *seen = Some(now);
                }
                due
            };
            if due {
                ring = self.ring.ring_read_after(ring.read_at).await?;
            }
        }
        let Some(key) = ring.keys.iter().find(|k| k.id == id && !k.revoked) else {
            return Ok(None);
        };
        let (modifier, rest) = rest.split_at(MODIFIER);
        let (signed, mac) = rest.split_at(rest.len() - MAC);
        let (encryption, validation) = self.subkeys(key, modifier);
        if hmac::verify(&validation, signed, mac).is_err() {
            return Ok(None);
        }
        let (iv, cipher) = signed.split_at(IV);
        let iv: [u8; IV] = iv.try_into().expect("16 octets");
        Ok(cbc::Decryptor::<Aes256>::new(&encryption.into(), &iv.into())
            .decrypt_padded_vec::<Pkcs7>(cipher)
            .ok())
    }

    /// Cles de cette protection (NIST SP 800-108, mode compteur, HMAC-SHA512) : l'etiquette lie la cle et l'usage, le contexte l'algorithme et le tirage. Un
    /// seul bloc de 64 octets donne les deux cles.
    fn subkeys(&self, key: &Key, modifier: &[u8]) -> ([u8; 32], hmac::Key) {
        let label = [&MAGIC[..], &key.id.to_bytes_le(), &self.purposes].concat();
        derive(&key.master, &label, &[context_header(), modifier].concat())
    }
}

fn derive(master: &[u8], label: &[u8], context: &[u8]) -> ([u8; 32], hmac::Key) {
    let mut mac = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA512, master));
    mac.update(&1u32.to_be_bytes());
    mac.update(label);
    mac.update(&[0]);
    mac.update(context);
    mac.update(&512u32.to_be_bytes());
    let block = mac.sign();
    let (encryption, validation) = block.as_ref().split_at(32);
    (
        encryption.try_into().expect("32 octets"),
        hmac::Key::new(hmac::HMAC_SHA256, validation),
    )
}

/// Description de l'algorithme, avec un essai a vide : une cle ne sert jamais sous un autre algorithme.
fn context_header() -> &'static [u8] {
    static HEADER: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| {
        let (encryption, validation) = derive(&[], &[], &[]);
        let mut header = vec![0, 0];
        for size in [32u32, 16, 32, 32] {
            header.extend_from_slice(&size.to_be_bytes());
        }
        header.extend(cbc::Encryptor::<Aes256>::new(&encryption.into(), &[0; IV].into()).encrypt_padded_vec::<Pkcs7>(&[]));
        header.extend_from_slice(hmac::sign(&validation, &[]).as_ref());
        header
    });
    &HEADER
}

/// `BinaryWriter.Write(string)` : longueur en octets sur 7 bits par octet, puis le texte en UTF-8.
pub(crate) fn write_string(out: &mut Vec<u8>, text: &str) {
    let mut length = text.len();
    while length >= 0x80 {
        out.push((length & 0x7f) as u8 | 0x80);
        length >>= 7;
    }
    out.push(length as u8);
    out.extend_from_slice(text.as_bytes());
}

/// `BinaryReader`, sans jamais sortir des donnees.
pub(crate) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    pub fn int(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    pub fn flag(&mut self) -> Option<bool> {
        Some(self.take(1)?[0] != 0)
    }

    pub fn string(&mut self) -> Option<&'a str> {
        let mut length = 0usize;
        for shift in (0..35).step_by(7) {
            let byte = self.take(1)?[0];
            length |= usize::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return std::str::from_utf8(self.take(length)?).ok();
            }
        }
        None
    }
}
