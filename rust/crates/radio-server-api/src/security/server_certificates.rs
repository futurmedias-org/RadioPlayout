//! Porte de `Security/ServerCertificates.cs` : le certificat TLS de l'API (ADR-0039).
//!
//! Mode « auto » : certificat auto-signe genere au premier demarrage (ECDSA P-256, dix ans), ecrit en PEM (server.crt / server.key, 0600) dans le dossier TLS et
//! relu tel quel ensuite, celui du serveur C# compris : l'empreinte que les postes epinglent ne change que si on le demande (« radio-server tls renew »). Sinon un
//! certificat fourni : PEM et cle, ou PKCS#12.

use std::io::{self, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use chrono::{Months, TimeDelta, Utc};
use p12_keystore::{KeyStore, Pkcs12ImportPolicy};
use radio_server_core::CoreError;
use rcgen::string::Ia5String;
use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, SanType};
use sha2::{Digest, Sha256};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use x509_parser::prelude::{FromDer, X509Certificate};

use crate::error::{ApiError, Result};

pub struct ServerCertificates;

/// Un certificat, ceux qui le relient a son autorite, et sa cle.
pub struct CertifiedKey {
    pub chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
}

fn file_error(path: &Path, error: impl std::fmt::Display) -> ApiError {
    ApiError::Core(CoreError::Io(io::Error::other(format!("{} : {error}", path.display()))))
}

fn missing(text: String) -> ApiError {
    ApiError::Core(CoreError::Io(io::Error::new(io::ErrorKind::NotFound, text)))
}

impl ServerCertificates {
    pub const CERTIFICATE_FILE_NAME: &str = "server.crt";
    pub const KEY_FILE_NAME: &str = "server.key";
    pub const VALIDITY_YEARS: u32 = 10;

    /// Empreinte SHA-256 du certificat, octets en hexadecimal majuscule separes par « : » (« AB:CD:… ») : ce que les postes epinglent.
    pub fn fingerprint(certificate: &[u8]) -> String {
        let hash = Sha256::digest(certificate);
        hash.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
    }

    pub fn certificate_path(directory: &Path) -> PathBuf {
        directory.join(Self::CERTIFICATE_FILE_NAME)
    }

    pub fn key_path(directory: &Path) -> PathBuf {
        directory.join(Self::KEY_FILE_NAME)
    }

    /// Le certificat auto-signe du dossier, lu s'il existe (les deux fichiers), genere sinon ; vrai s'il vient d'etre cree.
    pub fn load_or_create(directory: &Path) -> Result<(CertifiedKey, bool)> {
        let (certificate, key) = (Self::certificate_path(directory), Self::key_path(directory));
        if certificate.is_file() && key.is_file() {
            return Ok((Self::load_pem(&certificate, Some(&key))?, false));
        }
        Ok((Self::renew(directory)?, true))
    }

    /// Remplace le certificat du dossier par un nouveau (nouvelle cle, nouvelle empreinte) : les postes devront oublier l'ancienne.
    pub fn renew(directory: &Path) -> Result<CertifiedKey> {
        std::fs::create_dir_all(directory).map_err(|e| file_error(directory, e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700)).map_err(|e| file_error(directory, e))?;
        }
        let made = Self::generate_self_signed(&Self::host_name(), &Self::local_unicast_addresses())?;
        write_secret(&Self::key_path(directory), &made.key_pem)?;
        write_secret(&Self::certificate_path(directory), &made.certificate_pem)?;
        Ok(made.certified)
    }

    /// Certificat auto-signe valable dix ans, moins cinq minutes de tolerance d'horloge, pour ce nom, localhost, ces adresses et la boucle locale.
    pub fn generate_self_signed(host_name: &str, addresses: &[IpAddr]) -> Result<SelfSigned> {
        let failed = |e: rcgen::Error| ApiError::invalid(format!("Certificat auto-signe impossible a creer : {e}"));
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(failed)?;
        let mut params = CertificateParams::default();
        params.distinguished_name = rcgen::DistinguishedName::new();
        params.distinguished_name.push(DnType::CommonName, host_name);
        // Un nom que le DNS ne connait pas (accents) reste dans le sujet.
        params
            .subject_alt_names
            .extend(Ia5String::try_from(host_name).ok().map(SanType::DnsName));
        if !host_name.eq_ignore_ascii_case("localhost") {
            params
                .subject_alt_names
                .push(SanType::DnsName("localhost".try_into().map_err(failed)?));
        }
        let mut all = vec![IpAddr::from([127, 0, 0, 1]), IpAddr::from([0, 0, 0, 0, 0, 0, 0, 1u16])];
        for address in addresses {
            if !all.contains(address) {
                all.push(*address);
            }
        }
        params.subject_alt_names.extend(all.into_iter().map(SanType::IpAddress));
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let start = Utc::now() - TimeDelta::minutes(5);
        let end = start + Months::new(12 * Self::VALIDITY_YEARS);
        let date =
            |at: chrono::DateTime<Utc>| rcgen::date_time_ymd(1970, 1, 1) + std::time::Duration::from_secs(at.timestamp().unsigned_abs());
        params.not_before = date(start);
        params.not_after = date(end);
        let certificate = params.self_signed(&key).map_err(failed)?;
        Ok(SelfSigned {
            certificate_pem: certificate.pem(),
            key_pem: key.serialize_pem(),
            certified: CertifiedKey {
                chain: vec![certificate.der().clone()],
                key: PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            },
        })
    }

    /// Certificat PEM et sa cle, dans un autre fichier ou dans le meme. Les certificats qui suivent le premier (autorites intermediaires) sont envoyes avec lui.
    pub fn load_pem(certificate: &Path, key: Option<&Path>) -> Result<CertifiedKey> {
        let read = |path: &Path| std::fs::read(path).map_err(|e| file_error(path, e));
        let content = read(certificate)?;
        let chain: Vec<_> = CertificateDer::pem_slice_iter(&content)
            .collect::<std::result::Result<_, _>>()
            .map_err(|e| file_error(certificate, format!("certificat illisible ({e})")))?;
        if chain.is_empty() {
            return Err(file_error(certificate, "aucun certificat"));
        }
        let (path, key) = match key {
            Some(path) => (path, read(path)?),
            None => (certificate, content),
        };
        // Le contenu d'un fichier de cle n'est jamais repris dans une erreur.
        let key = PrivateKeyDer::from_pem_slice(&key).map_err(|_| file_error(path, "cle privee illisible"))?;
        Ok(CertifiedKey { chain, key })
    }

    /// Certificat PKCS#12 (.pfx / .p12) avec sa cle.
    pub fn load_pfx(path: &Path, password: Option<&str>) -> Result<CertifiedKey> {
        let content = std::fs::read(path).map_err(|e| file_error(path, e))?;
        let store = KeyStore::from_pkcs12(&content, password.unwrap_or_default(), Pkcs12ImportPolicy::Relaxed)
            .map_err(|_| file_error(path, "certificat PKCS#12 illisible, ou mot de passe faux"))?;
        let (_, entry) = store.private_key_chain().ok_or_else(|| file_error(path, "aucune cle privee"))?;
        Ok(CertifiedKey {
            chain: entry.certs().iter().map(|c| CertificateDer::from(c.as_der().to_vec())).collect(),
            key: PrivatePkcs8KeyDer::from(entry.key().as_der().to_vec()).into(),
        })
    }

    /// Un certificat auto-signe est son propre emetteur.
    pub fn is_self_signed(certificate: &[u8]) -> bool {
        X509Certificate::from_der(certificate).is_ok_and(|(_, c)| c.subject().as_raw() == c.issuer().as_raw())
    }

    pub fn host_name() -> String {
        hostname::get()
            .ok()
            .and_then(|name| name.into_string().ok())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "localhost".into())
    }

    /// Adresses de la machine, hors boucle locale et lien local. Aucune interface lisible : le certificat porte au moins le nom d'hote et la boucle locale.
    pub fn local_unicast_addresses() -> Vec<IpAddr> {
        let mut list = Vec::new();
        for interface in if_addrs::get_if_addrs().unwrap_or_default() {
            let address = interface.ip();
            let kept = match address {
                IpAddr::V4(a) => !a.is_loopback(),
                IpAddr::V6(a) => !a.is_loopback() && !a.is_multicast() && !a.is_unicast_link_local(),
            };
            if kept && !list.contains(&address) {
                list.push(address);
            }
        }
        list
    }
}

/// Certificat neuf et ses fichiers.
pub struct SelfSigned {
    pub certified: CertifiedKey,
    pub certificate_pem: String,
    pub key_pem: String,
}

/// Ecriture atomique d'un fichier lisible par le seul proprietaire (0600 hors Windows).
fn write_secret(path: &Path, content: &str) -> Result<()> {
    let temporary = path.with_extension(match path.extension().and_then(|e| e.to_str()) {
        Some(extension) => format!("{extension}.tmp"),
        None => "tmp".into(),
    });
    let write = || {
        if temporary.exists() {
            std::fs::remove_file(&temporary)?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = options.open(&temporary)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    };
    write().map_err(|e| file_error(path, e))
}

/// Materiel TLS de l'API : certificat, empreinte, origine, et le port reellement ecoute.
pub struct TlsMaterial {
    pub config: Arc<ServerConfig>,
    pub fingerprint: String,
    pub self_signed: bool,
    /// « certificat auto-signe genere dans … », « certificat PEM … » : pour le journal.
    pub description: String,
    port: AtomicU16,
}

impl TlsMaterial {
    fn new(certified: CertifiedKey, description: String) -> Result<Self> {
        let leaf = certified
            .chain
            .first()
            .ok_or_else(|| ApiError::argument(format!("{description} : aucun certificat")))?;
        let (fingerprint, self_signed) = (ServerCertificates::fingerprint(leaf), ServerCertificates::is_self_signed(leaf));
        #[allow(deprecated)] // « no support for post-quantum algorithms » : sans objet pour ces postes.
        let mut config = ServerConfig::builder_with_provider(Arc::new(ring::default_provider()))
            .with_safe_default_protocol_versions()
            .and_then(|b| b.with_no_client_auth().with_single_cert(certified.chain, certified.key))
            .map_err(|e| ApiError::argument(format!("{description} : inutilisable ({e})")))?;
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Self {
            config: Arc::new(config),
            fingerprint,
            self_signed,
            description,
            port: AtomicU16::new(0),
        })
    }

    /// Port HTTPS effectif, connu une fois le serveur demarre.
    pub fn port(&self) -> u16 {
        self.port.load(Ordering::Relaxed)
    }

    pub(crate) fn set_port(&self, port: u16) {
        self.port.store(port, Ordering::Relaxed);
    }

    /// Lit la configuration : « off » (ou vide) = pas de TLS ; « auto » = certificat auto-signe de `directory` (cree s'il manque) ; sinon un chemin : .pfx / .p12
    /// avec `pfx_password`, ou PEM avec la cle `key_path` (ou dans le meme fichier).
    pub fn resolve(mode: &str, key_path: Option<&Path>, pfx_password: Option<&str>, directory: Option<&Path>) -> Result<Option<Self>> {
        let value = mode.trim();
        if value.is_empty() || value == "0" || ["off", "false"].iter().any(|v| value.eq_ignore_ascii_case(v)) {
            return Ok(None);
        }
        if value.eq_ignore_ascii_case("auto") {
            let directory = directory
                .filter(|d| !d.as_os_str().is_empty())
                .ok_or_else(|| ApiError::argument("TLS auto : dossier du certificat requis (RADIO_TLS_DIR)"))?;
            let (certified, created) = ServerCertificates::load_or_create(directory)?;
            let origin = if created { "genere" } else { "lu" };
            let description = format!("certificat auto-signe {origin} dans {}", full_path(directory));
            return Self::new(certified, description).map(Some);
        }
        let path = Path::new(value);
        if !path.is_file() {
            return Err(missing(format!("Certificat TLS introuvable : {value}")));
        }
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        if extension == "pfx" || extension == "p12" {
            let certified = ServerCertificates::load_pfx(path, pfx_password)?;
            return Self::new(certified, format!("certificat PKCS#12 {value}")).map(Some);
        }
        if let Some(key) = key_path.filter(|k| !k.is_file()) {
            return Err(missing(format!("Cle privee TLS introuvable : {}", key.display())));
        }
        Self::new(ServerCertificates::load_pem(path, key_path)?, format!("certificat PEM {value}")).map(Some)
    }
}

fn full_path(path: &Path) -> String {
    std::path::absolute(path).unwrap_or_else(|_| path.to_owned()).display().to_string()
}

/// Commandes « radio-server tls fingerprint | renew ».
pub struct TlsCommands;

impl TlsCommands {
    /// Execute la sous-commande ; 0 = fait, 2 = sous-commande inconnue (l'appelant affiche l'aide).
    pub fn run(command: &str, directory: &Path, output: &mut dyn Write) -> Result<i32> {
        let written = |e: io::Error| ApiError::Core(CoreError::Io(e));
        let (certificate, key) = (
            ServerCertificates::certificate_path(directory),
            ServerCertificates::key_path(directory),
        );
        let text = match command.to_ascii_lowercase().as_str() {
            "fingerprint" => {
                let (made, created) = ServerCertificates::load_or_create(directory)?;
                let leaf = &made.chain[0];
                let (_, read) = X509Certificate::from_der(leaf).map_err(|e| file_error(&certificate, e))?;
                let end = chrono::DateTime::from_timestamp(read.validity().not_after.timestamp(), 0).unwrap_or_default();
                let created = if created {
                    format!(
                        "Certificat auto-signe genere dans {} ({} / {})\n",
                        full_path(directory),
                        ServerCertificates::CERTIFICATE_FILE_NAME,
                        ServerCertificates::KEY_FILE_NAME
                    )
                } else {
                    String::new()
                };
                format!(
                    "{created}Empreinte SHA-256 : {}\nSujet {}, valable jusqu'au {} ; fichiers {} et {}\n\
                     A communiquer aux studios : le poste enregistre cette empreinte au premier contact et refuse toute autre.\n",
                    ServerCertificates::fingerprint(leaf),
                    read.subject(),
                    end.with_timezone(&chrono::Local).format("%Y-%m-%d"),
                    certificate.display(),
                    key.display()
                )
            }
            "renew" => {
                let previous = std::fs::read(&certificate)
                    .ok()
                    .and_then(|content| CertificateDer::from_pem_slice(&content).ok())
                    .map(|old| format!(" (ancienne : {})", ServerCertificates::fingerprint(&old)))
                    .unwrap_or_default();
                let made = ServerCertificates::renew(directory)?;
                format!(
                    "Nouveau certificat auto-signe ecrit dans {}\nEmpreinte SHA-256 : {}{previous}\n\
                     Attention : les postes qui avaient enregistre l'ancienne empreinte refuseront la connexion tant qu'ils ne l'auront pas oubliee\n\
                     (Parametres > Serveur > Oublier l'empreinte). Redemarrez le serveur (conteneur ou pod) pour qu'il serve le nouveau certificat\n",
                    full_path(directory),
                    ServerCertificates::fingerprint(&made.chain[0])
                )
            }
            _ => return Ok(2),
        };
        output.write_all(text.as_bytes()).map_err(written)?;
        Ok(0)
    }
}
