//! Porte de `Security/ServerSecretBox.cs`.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use radio_contracts::text;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::hkdf;
use ring::rand::{SecureRandom, SystemRandom};

use crate::error::{CoreError, Result};
use crate::support::{convert_from_base64, read_text};

const VERSION: &str = "v1";
const NONCE_BYTES: usize = 12;
const TAG_BYTES: usize = 16;
const KEY_BYTES: usize = 32;
pub const KEY_FILE_NAME: &str = "secrets.key";

/// Chiffrement au repos d'un secret garde en base (ADR-0057) : AES-256-GCM, cle hors de la base. Une cle rangee dans la meme base ne protegerait de rien
/// (ADR-0053) : elle vient donc de `RADIO_SECRETS_KEY`, sinon d'un fichier tire au sort au premier besoin et garde a cote du certificat TLS (droits 600
/// sous Linux). Le but (`purpose`) entre dans les donnees authentifiees : un secret recopie vers un autre reglage ne se dechiffre pas. Sans cle
/// disponible, rien n'est ecrit en clair : [`protect`](Self::protect) rend une erreur, l'appelant l'explique.
pub struct ServerSecretBox(std::result::Result<LessSafeKey, String>);

impl ServerSecretBox {
    /// Pourquoi aucune cle n'est disponible ; `None` quand tout va bien. Sans valeur secrete.
    pub fn problem(&self) -> Option<&str> {
        self.0.as_ref().err().map(String::as_str)
    }

    pub fn is_available(&self) -> bool {
        self.0.is_ok()
    }

    /// D'ou vient la cle : `RADIO_SECRETS_KEY` (texte d'au moins 32 caracteres), sinon `key_directory`/secrets.key, cree s'il manque.
    pub fn from_configuration(configured_key: Option<&str>, key_directory: Option<&Path>) -> Self {
        if let Some(key) = configured_key.map(str::trim).filter(|k| !k.is_empty()) {
            if text::len(key) < 32 {
                return Self::unavailable("RADIO_SECRETS_KEY est trop courte (32 caractères au moins).");
            }
            return Self::from_key(key.as_bytes());
        }
        let Some(directory) = key_directory.filter(|d| !text::is_blank(d.to_str())) else {
            return Self::unavailable("Aucune clé de chiffrement : définissez RADIO_SECRETS_KEY.");
        };
        match read_or_create(directory) {
            Ok(raw) if raw.len() < KEY_BYTES => Self::unavailable(format!(
                "Le fichier {KEY_FILE_NAME} est trop court : définissez RADIO_SECRETS_KEY ou remplacez-le."
            )),
            Ok(raw) => Self::from_key(&raw),
            Err(error) => {
                tracing::warn!("Secrets : clé de chiffrement illisible ou impossible à créer ({error}) ; rien ne sera écrit en clair");
                Self::unavailable(format!(
                    "Le fichier {KEY_FILE_NAME} est illisible ou impossible à créer : définissez RADIO_SECRETS_KEY, ou vérifiez les droits du dossier."
                ))
            }
        }
    }

    /// Cle fournie directement (tests).
    pub fn from_key(material: &[u8]) -> Self {
        match derive(material) {
            Some(key) => ServerSecretBox(Ok(key)),
            None => Self::unavailable("Aucune clé de chiffrement."),
        }
    }

    /// Aucune cle, avec la raison a afficher.
    pub fn unavailable(problem: impl Into<String>) -> Self {
        ServerSecretBox(Err(problem.into()))
    }

    /// Texte chiffre : « v1.nonce.tag.chiffre » en base64. Erreur (HTTP 409) sans cle.
    pub fn protect(&self, secret: &str, purpose: &str) -> Result<String> {
        let key = self.0.as_ref().map_err(|problem| CoreError::invalid(problem.as_str()))?;
        let failed = |_| CoreError::invalid("Chiffrement impossible.");
        let mut nonce = [0; NONCE_BYTES];
        SystemRandom::new().fill(&mut nonce).map_err(failed)?;
        let mut cipher = secret.as_bytes().to_vec();
        let tag = key
            .seal_in_place_separate_tag(Nonce::assume_unique_for_key(nonce), Aad::from(purpose), &mut cipher)
            .map_err(failed)?;
        Ok(format!(
            "{VERSION}.{}.{}.{}",
            STANDARD.encode(nonce),
            STANDARD.encode(tag),
            STANDARD.encode(cipher)
        ))
    }

    /// `None` sans cle, avec une autre cle, un autre but ou un texte altere : l'appelant le dit et redemande le secret, il ne l'invente jamais.
    pub fn unprotect(&self, stored: Option<&str>, purpose: &str) -> Option<String> {
        let key = self.0.as_ref().ok()?;
        let mut parts = stored?.split('.');
        let (version, nonce, tag, cipher) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
        if version != VERSION || parts.next().is_some() {
            return None;
        }
        let nonce: [u8; NONCE_BYTES] = convert_from_base64(nonce)?.try_into().ok()?;
        let tag = convert_from_base64(tag).filter(|t| t.len() == TAG_BYTES)?;
        let mut sealed = convert_from_base64(cipher)?;
        sealed.extend(tag);
        let plain = key
            .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(purpose), &mut sealed)
            .ok()?;
        Some(String::from_utf8_lossy(plain).into_owned())
    }
}

fn derive(material: &[u8]) -> Option<LessSafeKey> {
    let secret = hkdf::Salt::new(hkdf::HKDF_SHA256, &[]).extract(material);
    let expanded = secret.expand(&[b"radio-server/secrets/v1"], &AES_256_GCM).ok()?;
    Some(LessSafeKey::new(UnboundKey::from(expanded)))
}

/// Nom de l'exception du C#, pour le journal : la cause sans le chemin ni le contenu.
fn error_name(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::PermissionDenied | io::ErrorKind::IsADirectory => "UnauthorizedAccessException",
        io::ErrorKind::NotFound => "DirectoryNotFoundException",
        _ => "IOException",
    }
}

fn read_or_create(directory: &Path) -> std::result::Result<Vec<u8>, &'static str> {
    let path = directory.join(KEY_FILE_NAME);
    if !path.is_file() {
        create_key_file(directory, &path).map_err(|e| error_name(&e))?;
    }
    let text = read_text(&path).map_err(|e| error_name(&e))?;
    convert_from_base64(text.trim()).ok_or("FormatException")
}

fn create_key_file(directory: &Path, path: &Path) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    let mut key = [0; KEY_BYTES];
    SystemRandom::new()
        .fill(&mut key)
        .map_err(|_| io::Error::other("generateur aleatoire indisponible"))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = match options.open(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(()), // un autre processus l'a cree entre-temps : c'est le sien qu'on lit
        file => file?,
    };
    // Disque plein : un fichier vide resterait la, et la cle manquerait pour toujours une fois la place revenue.
    if let Err(error) = file.write_all(STANDARD.encode(key).as_bytes()) {
        drop(file);
        drop(fs::remove_file(path));
        return Err(error);
    }
    tracing::info!(
        "Secrets : clé de chiffrement créée dans {} (à sauvegarder à part de la base)",
        path.display()
    );
    Ok(())
}
