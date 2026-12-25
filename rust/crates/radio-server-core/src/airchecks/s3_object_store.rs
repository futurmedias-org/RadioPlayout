//! Porte de `Airchecks/S3ObjectStore.cs`. La version C# passe par AWSSDK.S3 ; ici, les memes requetes sont construites et signees dans ce module.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures_util::{Stream, TryStreamExt, stream};
use md5::Md5;
use radio_contracts::DateTime;
use radio_server_data::DbError;
use reqwest::header::{CONTENT_LENGTH, ETAG, HeaderMap, LAST_MODIFIED};
use reqwest::{Body, Client, Method, Response, StatusCode, Url};
use roxmltree::{Document, Node};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, ReadBuf};
use tokio_util::io::StreamReader;
use tokio_util::task::TaskTracker;
use uuid::Uuid;

use super::AircheckS3Settings;
use super::aws_signature::{Signer, UNSIGNED_PAYLOAD, amz_date, encode, query_string};
use crate::support::{HttpFailure, hex, http_client, http_failure, lock, round_trip, with_path};

/// Nature d'un echec du service : [`AircheckStoreError::blocks_everything`] dit si insister sur le fichier suivant a un sens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AircheckStoreFailure {
    Unreachable,
    Denied,
    BucketMissing,
    Refused,
}

/// Echec d'une operation S3, avec un message en francais ecrit ici : jamais le corps de la reponse, qui peut contenir la requete signee. `cause` sert de
/// cle a la regle « une ligne de journal par cause ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AircheckStoreError {
    pub kind: AircheckStoreFailure,
    pub message: String,
    pub cause: String,
}

impl AircheckStoreError {
    pub(super) fn new(kind: AircheckStoreFailure, message: impl Into<String>, cause: impl Into<String>) -> Self {
        AircheckStoreError {
            kind,
            message: message.into(),
            cause: cause.into(),
        }
    }

    /// Service coupe, cle refusee, bucket absent : le fichier suivant echouerait de meme, on attend.
    pub fn blocks_everything(&self) -> bool {
        self.kind != AircheckStoreFailure::Refused
    }

    fn unreachable(message: &str, cause: &str) -> Self {
        Self::new(AircheckStoreFailure::Unreachable, message, cause)
    }

    fn too_late() -> Self {
        Self::unreachable("Le service S3 n'a pas répondu à temps.", "delai")
    }

    /// Reponse qui n'est pas celle d'un service S3 (page d'un mandataire, autre service a cette adresse).
    fn unreadable() -> Self {
        Self::new(
            AircheckStoreFailure::Refused,
            "Échec inattendu pendant l'opération (XmlException).",
            "inattendu:XmlException",
        )
    }

    fn network(error: &reqwest::Error) -> Self {
        match http_failure(error) {
            HttpFailure::Timeout => Self::too_late(),
            HttpFailure::Dns => Self::unreachable("Adresse du service introuvable (DNS) : vérifiez-la.", "dns"),
            HttpFailure::Refused => Self::unreachable("Le service refuse la connexion : vérifiez l'adresse et le port.", "refus"),
            HttpFailure::Tls => Self::unreachable("Certificat TLS du service refusé : le serveur ne lui fait pas confiance.", "tls"),
            HttpFailure::Connect | HttpFailure::Broken => Self::unreachable("Service S3 injoignable (réseau).", "reseau"),
        }
    }

    /// Erreur pendant la lecture d'un corps.
    fn reading(error: &io::Error) -> Self {
        let inner = error.get_ref().and_then(|e| e.downcast_ref::<reqwest::Error>());
        inner.map_or_else(|| Self::unreachable("Service S3 injoignable (réseau).", "reseau"), Self::network)
    }

    /// `status` et `code` disent tout ; `operation` : écrire, lire, effacer, lister.
    pub(super) fn from_status(status: u16, code: &str, operation: &str) -> Self {
        use AircheckStoreFailure::{BucketMissing, Denied, Refused, Unreachable};
        let code = safe_code(code);
        let detail = if code.is_empty() { String::new() } else { format!(", {code}") };
        match (code, status) {
            ("NoSuchBucket", _) => Self::new(
                BucketMissing,
                "Bucket introuvable : vérifiez son nom, l'adresse du service et le style de chemin.",
                code,
            ),
            ("InvalidAccessKeyId", _) => Self::new(Denied, "Clé d'accès inconnue du service.", code),
            ("SignatureDoesNotMatch", _) => Self::new(
                Denied,
                "Signature refusée par le service : clé secrète fausse, ou région incorrecte.",
                code,
            ),
            ("RequestTimeTooSkewed", _) => Self::new(Denied, "L'horloge de ce serveur est trop éloignée de celle du service.", code),
            ("AuthorizationHeaderMalformed", _) => Self::new(Denied, "Région refusée par le service : vérifiez-la.", code),
            ("AccessDenied", _) => {
                let of = if operation.starts_with(['é', 'e']) { "d'" } else { "de " };
                Self::new(
                    Denied,
                    format!("Accès refusé : cette clé n'a pas le droit {of}{operation} dans ce bucket."),
                    format!("{code}:{operation}"),
                )
            }
            (_, 401 | 403) => Self::new(
                Denied,
                format!(
                    "Accès refusé (HTTP {status}) : vérifiez la clé d'accès, la clé secrète et ses droits pour {operation} dans ce bucket."
                ),
                format!("denied:{operation}"),
            ),
            (_, 301 | 302 | 307 | 308) => Self::new(
                Refused,
                format!("Le service redirige (HTTP {status}) : vérifiez l'adresse, la région et le style de chemin."),
                "redirect",
            ),
            (_, 500..) => Self::new(
                Unreachable,
                format!("Le service S3 est en difficulté (HTTP {status}{detail})."),
                format!("http{status}"),
            ),
            _ => Self::new(
                Refused,
                format!("Le service S3 refuse l'opération (HTTP {status}{detail})."),
                format!("http{status}:{code}"),
            ),
        }
    }
}

impl fmt::Display for AircheckStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AircheckStoreError {}

/// Un code d'erreur du service n'entre dans un message que s'il a la forme d'un code : le reste de la reponse n'en sort pas.
fn safe_code(code: &str) -> &str {
    let is_code = code.len() <= 64 && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.');
    if is_code { code } else { "" }
}

/// Ce qui peut empecher l'envoi d'un fichier.
#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("{0}")]
    Store(#[from] AircheckStoreError),
    /// Le fichier local.
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Db(#[from] DbError),
}

/// Ce que HEAD ou un inventaire dit d'un objet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3ObjectInfo {
    pub key: String,
    pub size_bytes: i64,
    /// Sans guillemets, en minuscules.
    pub etag: String,
    pub last_modified_utc: Option<DateTime>,
}

/// Une etape du bouton « Tester ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AircheckS3TestStep {
    pub label: &'static str,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AircheckS3TestResult {
    pub success: bool,
    pub steps: Vec<AircheckS3TestStep>,
    pub elapsed_ms: u64,
}

impl AircheckS3TestResult {
    pub fn summary(&self) -> &str {
        if self.success {
            return "écriture, relecture, inventaire et effacement réussis";
        }
        self.steps.iter().find(|s| !s.ok).map_or("échec", |s| &s.detail)
    }
}

/// Empreintes d'un fichier local, calculees en une lecture : taille, MD5 et SHA-256 du tout, MD5 de chaque partie et ETag composite (celui que les
/// services rendent pour un envoi en parties).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalFingerprint {
    pub size_bytes: i64,
    pub md5: [u8; 16],
    pub sha256_hex: String,
    pub multipart_etag: String,
    pub part_md5: Vec<[u8; 16]>,
}

impl LocalFingerprint {
    pub async fn compute(path: &Path, part_size: u64) -> io::Result<Self> {
        let path = path.to_owned();
        tokio::task::spawn_blocking(move || with_path(&path, Self::read(&path, part_size)))
            .await
            .map_err(io::Error::other)?
    }

    fn read(path: &Path, part_size: u64) -> io::Result<Self> {
        let mut file = std::fs::File::open(path)?;
        let (mut whole, mut sha, mut composite) = (Md5::new(), Sha256::new(), Md5::new());
        let (mut size, mut part_md5) = (0, Vec::new());
        let mut buffer = vec![0; 256 * 1024];
        loop {
            let mut part = Md5::new();
            let mut window = io::Read::take(&mut file, part_size);
            let mut length = 0;
            loop {
                let n = io::Read::read(&mut window, &mut buffer)?;
                if n == 0 {
                    break;
                }
                whole.update(&buffer[..n]);
                sha.update(&buffer[..n]);
                part.update(&buffer[..n]);
                length += n as i64;
            }
            if length == 0 {
                break;
            }
            size += length;
            let hash: [u8; 16] = part.finalize().into();
            composite.update(hash);
            part_md5.push(hash);
        }
        Ok(LocalFingerprint {
            size_bytes: size,
            md5: whole.finalize().into(),
            sha256_hex: hex(&sha.finalize()),
            multipart_etag: format!("{}-{}", hex(&composite.finalize()), part_md5.len()),
            part_md5,
        })
    }

    /// L'ETag rendu par le service prouve-t-il le contenu ? Faux ne prouve rien : avec un chiffrement cote service, l'ETag n'est pas une empreinte. Il
    /// faut alors relire.
    pub fn etag_proves(&self, etag: &str) -> bool {
        etag.eq_ignore_ascii_case(&hex(&self.md5)) || etag.eq_ignore_ascii_case(&self.multipart_etag)
    }
}

/// Plafond de debit partage : un seul envoi a la fois dans le processus, mais la relecture de verification y passe aussi.
pub struct UploadLimiter {
    bytes_per_second: AtomicI64,
    next_free: Mutex<Instant>,
}

impl UploadLimiter {
    pub fn new(bytes_per_second: i64) -> Self {
        UploadLimiter {
            bytes_per_second: AtomicI64::new(bytes_per_second),
            next_free: Mutex::new(Instant::now()),
        }
    }

    pub fn bytes_per_second(&self) -> i64 {
        self.bytes_per_second.load(Ordering::Relaxed).max(1)
    }

    pub fn set_bytes_per_second(&self, value: i64) {
        self.bytes_per_second.store(value, Ordering::Relaxed);
    }

    pub async fn wait(&self, bytes: usize) {
        let start = {
            let mut next = lock(&self.next_free);
            let start = (*next).max(Instant::now());
            *next = start + Duration::from_secs_f64(bytes as f64 / self.bytes_per_second() as f64);
            start
        };
        tokio::time::sleep_until(start.into()).await;
    }
}

/// Corps d'une reponse GET, en flux.
pub struct S3Body(Pin<Box<dyn AsyncRead + Send>>);

impl AsyncRead for S3Body {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.0.as_mut().poll_read(cx, buf)
    }
}

/// Client S3 des piges (ADR-0057) : les quelques operations utiles, avec des delais courts sur tout ce qui n'est pas un transfert. L'adresse, la region
/// et le style de chemin viennent des reglages : aucun fournisseur n'est connu du code. Ni somme CRC32 ni en-tetes de fin « aws-chunked » : plusieurs
/// services compatibles les refusent. L'integrite passe par Content-MD5, compris partout.
///
/// Abandonner un envoi en parties en cours (tache annulee) le rend au service, en arriere-plan : [`settled`](Self::settled) l'attend.
#[derive(Clone)]
pub struct S3ObjectStore {
    client: Arc<S3Client>,
    cleanup: TaskTracker,
}

/// Au-dela, envoi en plusieurs parties : une heure a 128 kb/s (57 Mo) passe d'un coup, une heure a 320 kb/s (144 Mo) par morceaux.
pub(super) const MULTIPART_THRESHOLD: i64 = 64 * 1024 * 1024;
/// Taille d'une partie ; le minimum du protocole est de 5 Mo.
pub(super) const PART_SIZE: i64 = 16 * 1024 * 1024;
const SMALL_OPERATION: Duration = Duration::from_secs(15);
const TEST_FOLDER: &str = ".radio-test";

async fn within<T, E: From<AircheckStoreError>>(delay: Duration, act: impl Future<Output = Result<T, E>>) -> Result<T, E> {
    tokio::time::timeout(delay, act)
        .await
        .unwrap_or_else(|_| Err(AircheckStoreError::too_late().into()))
}

/// Marge d'un transfert au debit plafonne : quatre fois le temps prevu, plus cinq minutes.
fn transfer_deadline(bytes: i64, limiter: Option<&Arc<UploadLimiter>>) -> Duration {
    let rate = limiter.map_or(2_000_000, |l| l.bytes_per_second());
    Duration::from_secs(5 * 60) + Duration::from_secs_f64(4.0 * bytes as f64 / rate as f64)
}

impl S3ObjectStore {
    pub const MULTIPART_THRESHOLD: i64 = MULTIPART_THRESHOLD;
    pub const PART_SIZE: i64 = PART_SIZE;

    /// `http` : le client a utiliser (tests : joindre un faux service sous une adresse quelconque) ; aucune redirection ne doit y etre suivie, elle
    /// menerait ailleurs que l'adresse reglee.
    pub fn new(settings: &AircheckS3Settings, http: Option<Client>) -> Result<Self, AircheckStoreError> {
        let refused = || {
            AircheckStoreError::new(
                AircheckStoreFailure::Denied,
                "La bibliothèque S3 refuse ces réglages : vérifiez l'adresse et la région.",
                "reglages",
            )
        };
        let http = match http {
            Some(http) => http,
            None => http_client()
                .user_agent("RadioPlayoutServer")
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| refused())?,
        };
        let (base, bucket_path) = address(settings).ok_or_else(refused)?;
        let port = base.port().map(|p| format!(":{p}")).unwrap_or_default();
        let host = format!("{}{port}", base.host_str().ok_or_else(refused)?);
        Ok(S3ObjectStore {
            client: Arc::new(S3Client {
                http,
                https: base.scheme() == "https",
                base,
                host,
                bucket_path,
                signer: Signer::new(&settings.access_key, &settings.secret_key, &settings.region),
            }),
            cleanup: TaskTracker::new(),
        })
    }

    /// Attend que les envois en parties abandonnes soient rendus au service.
    pub async fn settled(&self) {
        self.cleanup.close();
        self.cleanup.wait().await;
    }

    /// Adresse demandee pour un objet.
    #[cfg(feature = "testing")]
    pub fn address(&self, key: &str) -> String {
        self.client.url(Some(key)).to_string()
    }

    /// L'objet, ou `None` s'il n'existe pas.
    pub async fn head(&self, key: &str) -> Result<Option<S3ObjectInfo>, AircheckStoreError> {
        let head = async { Ok(self.client.send(Method::HEAD, Some(key), &[], Payload::None, &[]).await) };
        match within(SMALL_OPERATION, head).await? {
            Ok(response) => {
                let headers = response.headers();
                let size = header(headers, CONTENT_LENGTH.as_str()).and_then(|v| v.parse().ok());
                let modified = header(headers, LAST_MODIFIED.as_str());
                Ok(Some(S3ObjectInfo {
                    key: key.to_owned(),
                    size_bytes: size.unwrap_or(0),
                    etag: clean_etag(header(headers, ETAG.as_str()).unwrap_or_default()),
                    last_modified_utc: modified.and_then(|m| Some(chrono::DateTime::parse_from_rfc2822(m).ok()?.to_utc().into())),
                }))
            }
            Err(Failure::Service { status: 404, code }) if code != "NoSuchBucket" => Ok(None),
            Err(failure) => Err(failure.translate("lire")),
        }
    }

    /// Envoie un fichier local : d'un seul tenant, ou en parties au-dela de [`MULTIPART_THRESHOLD`](Self::MULTIPART_THRESHOLD) (avortees en cas d'echec).
    /// Le debit est plafonne.
    pub async fn upload(
        &self,
        key: &str,
        path: &Path,
        fingerprint: &LocalFingerprint,
        content_type: &str,
        limiter: Option<&Arc<UploadLimiter>>,
    ) -> Result<(), SendError> {
        let deadline = transfer_deadline(fingerprint.size_bytes, limiter);
        if fingerprint.size_bytes >= MULTIPART_THRESHOLD {
            return within(deadline, self.upload_parts(key, path, fingerprint, content_type, limiter)).await;
        }
        let payload = Payload::File(FileWindow {
            path: path.to_owned(),
            offset: 0,
            length: fingerprint.size_bytes,
            md5: fingerprint.md5,
            sha256: Some(fingerprint.sha256_hex.clone()),
            limiter: limiter.cloned(),
        });
        let put = async {
            let sent = self
                .client
                .send(Method::PUT, Some(key), &[], payload, &[("content-type", content_type)])
                .await;
            sent.map_err(|e| e.into_send_error("écrire"))
        };
        within(deadline, put).await?;
        Ok(())
    }

    async fn upload_parts(
        &self,
        key: &str,
        path: &Path,
        fingerprint: &LocalFingerprint,
        content_type: &str,
        limiter: Option<&Arc<UploadLimiter>>,
    ) -> Result<(), SendError> {
        let failed = |e: Failure| e.into_send_error("écrire");
        let client = &self.client;
        let headers = [("content-type", content_type)];
        let started = client.send_xml(Method::POST, Some(key), &[("uploads", "")], None, &headers).await;
        let started = started.map_err(failed)?;
        let upload_id = started.text("InitiateMultipartUploadResult", "UploadId")?;
        // Une partie abandonnee se paye au stockage : on la rend tout de suite, a l'arret du serveur compris. Le nettoyage periodique rattrape l'echec de
        // celui-ci.
        let mut pending = PendingUpload {
            store: self.clone(),
            key: key.to_owned(),
            upload_id: Some(upload_id.clone()),
        };
        let send_all = async {
            let mut complete = String::from("<CompleteMultipartUpload xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">");
            for (i, md5) in fingerprint.part_md5.iter().enumerate() {
                let offset = i as i64 * PART_SIZE;
                let number = (i + 1).to_string();
                let part = Payload::File(FileWindow {
                    path: path.to_owned(),
                    offset,
                    length: PART_SIZE.min(fingerprint.size_bytes - offset),
                    md5: *md5,
                    sha256: None,
                    limiter: limiter.cloned(),
                });
                let query = [("partNumber", number.as_str()), ("uploadId", &upload_id)];
                let headers = [("content-type", "text/plain")];
                let sent = client.send(Method::PUT, Some(key), &query, part, &headers).await.map_err(failed)?;
                let etag = header(sent.headers(), ETAG.as_str()).unwrap_or_default();
                let etag = etag.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
                complete += &format!("<Part><ETag>{etag}</ETag><PartNumber>{number}</PartNumber></Part>");
            }
            complete += "</CompleteMultipartUpload>";
            let query = [("uploadId", upload_id.as_str())];
            let headers = [("content-type", "application/xml"), ("x-amz-api-version", "2006-03-01")];
            let body = Some(complete.into_bytes());
            let done = client
                .send_xml(Method::POST, Some(key), &query, body, &headers)
                .await
                .map_err(failed)?;
            done.read("CompleteMultipartUploadResult", |_| Some(()))?;
            Ok::<_, SendError>(())
        };
        match send_all.await {
            Ok(()) => {
                pending.upload_id = None;
                Ok(())
            }
            Err(error) => {
                pending.abort().await;
                Err(error)
            }
        }
    }

    async fn abort_upload(&self, key: &str, upload_id: &str) -> Result<(), Failure> {
        let query = [("uploadId", upload_id)];
        self.client.send(Method::DELETE, Some(key), &query, Payload::None, &[]).await?;
        Ok(())
    }

    /// Corps de l'objet a partir d'une position, en flux : rien n'est garde en memoire.
    pub async fn open_read(&self, key: &str, offset: i64) -> Result<S3Body, AircheckStoreError> {
        let range = format!("bytes={offset}-");
        let headers = [("range", range.as_str())];
        let get = async {
            let sent = self.client.send(Method::GET, Some(key), &[], Payload::None, &headers).await;
            sent.map_err(|e| e.translate("lire"))
        };
        // Le delai ne porte que sur l'obtention de la reponse : la lecture du corps, elle, dure ce qu'elle dure.
        let response = within(SMALL_OPERATION, get).await?;
        if offset > 0 && response.status() == StatusCode::OK {
            // La plage n'est pas respectee : ce qui arrive n'est pas ce qui est demande.
            return Err(AircheckStoreError::from_status(200, "", "lire"));
        }
        let bytes = response.bytes_stream().map_err(io::Error::other);
        Ok(S3Body(Box::pin(StreamReader::new(bytes))))
    }

    /// Relit l'objet et rend son SHA-256 : la seule preuve qui ne depende d'aucune convention du service.
    pub async fn hash_object(
        &self,
        key: &str,
        size_bytes: i64,
        limiter: Option<&Arc<UploadLimiter>>,
    ) -> Result<String, AircheckStoreError> {
        let mut sha = Sha256::new();
        let read = async {
            // Une plage sur un objet vide serait refusee (416).
            if size_bytes > 0 {
                let mut body = self.open_read(key, 0).await?;
                let mut buffer = vec![0; 64 * 1024];
                loop {
                    let n = body.read(&mut buffer).await.map_err(|e| AircheckStoreError::reading(&e))?;
                    if n == 0 {
                        break;
                    }
                    sha.update(&buffer[..n]);
                    if let Some(limiter) = limiter {
                        limiter.wait(n).await;
                    }
                }
            }
            Ok(hex(&sha.finalize()))
        };
        within(transfer_deadline(size_bytes, limiter), read).await
    }

    pub async fn delete(&self, key: &str) -> Result<(), AircheckStoreError> {
        let delete = async {
            let sent = self.client.send(Method::DELETE, Some(key), &[], Payload::None, &[]).await;
            sent.map_err(|e| e.translate("effacer"))
        };
        within(SMALL_OPERATION, delete).await?;
        Ok(())
    }

    /// Inventaire sous un prefixe, page par page. Tout ou rien : un inventaire incomplet ferait croire a des objets disparus.
    pub async fn list(&self, prefix: &str) -> Result<Vec<S3ObjectInfo>, AircheckStoreError> {
        let mut objects = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut query = vec![("list-type", "2")];
            if let Some(token) = &token {
                query.push(("continuation-token", token));
            }
            query.push(("prefix", prefix));
            let page = async {
                let sent = self.client.send_xml(Method::GET, None, &query, None, &[]).await;
                sent.map_err(|e| e.translate("lister"))
            };
            let page = within(Duration::from_secs(30), page).await?;
            let (found, next) = page.objects()?;
            objects.extend(found);
            match next {
                // Un service qui rendrait toujours la meme suite ne finirait jamais.
                Some(next) if token.as_ref() == Some(&next) => return Err(AircheckStoreError::unreadable()),
                Some(next) => token = Some(next),
                None => return Ok(objects),
            }
        }
    }

    /// Rend les envois en parties abandonnes sous un prefixe (arret brutal du serveur). Un service qui ne le sait pas faire n'en fait pas une erreur : ce
    /// n'est que du menage.
    pub async fn abort_stale_uploads(&self, prefix: &str, older_than_utc: DateTime) -> usize {
        let mut aborted = 0;
        let clean = async {
            let query = [("uploads", ""), ("prefix", prefix)];
            let sent = self.client.send_xml(Method::GET, None, &query, None, &[]).await;
            let page = sent.map_err(|e| e.translate("lister"))?;
            for (key, upload_id, initiated) in page.uploads()? {
                if initiated.is_some_and(|at| at < older_than_utc) && key.starts_with(prefix) {
                    self.abort_upload(&key, &upload_id).await.map_err(|e| e.translate("effacer"))?;
                    aborted += 1;
                }
            }
            Ok::<_, AircheckStoreError>(())
        };
        _ = within(Duration::from_secs(30), clean).await;
        aborted
    }

    /// Bouton « Tester » : ecrit, relit, liste et efface un petit objet sous le prefixe, et dit quelle etape echoue. N'efface rien d'autre que l'objet
    /// qu'il a ecrit. Aucune cle secrete dans le resultat.
    pub async fn test(settings: &AircheckS3Settings, http: Option<Client>) -> AircheckS3TestResult {
        let watch = Instant::now();
        let mut steps = Vec::new();
        let mut step = |label, ok, detail: String| {
            steps.push(AircheckS3TestStep { label, ok, detail });
            ok
        };
        match S3ObjectStore::new(settings, http) {
            Ok(store) => store.try_out(&format!("{}{TEST_FOLDER}/", settings.root()), &mut step).await,
            Err(error) => {
                step("Écriture", false, error.message);
            }
        }
        AircheckS3TestResult {
            success: steps.len() == 4 && steps.iter().all(|s| s.ok),
            steps,
            elapsed_ms: watch.elapsed().as_millis() as u64,
        }
    }

    async fn try_out(&self, folder: &str, step: &mut (impl FnMut(&'static str, bool, String) -> bool + Send)) {
        let key = format!("{folder}{}.txt", Uuid::new_v4().simple());
        let content = format!("Essai du serveur d'antenne {}\n", round_trip(DateTime::utc_now())).into_bytes();
        let put = async {
            let body = Payload::Bytes(content.clone());
            let sent = self
                .client
                .send(Method::PUT, Some(&key), &[], body, &[("content-type", "text/plain")])
                .await;
            sent.map_err(|e| e.translate("écrire"))
        };
        if let Err(error) = within(SMALL_OPERATION, put).await {
            step("Écriture", false, error.message);
            return;
        }
        step("Écriture", true, format!("objet d'essai écrit ({} octets)", content.len()));

        let read = async {
            let mut body = self.open_read(&key, 0).await?;
            let mut copy = Vec::new();
            body.read_to_end(&mut copy).await.map_err(|e| AircheckStoreError::reading(&e))?;
            Ok::<_, AircheckStoreError>(copy == content)
        };
        match within(2 * SMALL_OPERATION, read).await {
            Ok(true) => step("Relecture", true, "le contenu relu est identique".to_owned()),
            Ok(false) => step("Relecture", false, "le contenu relu diffère de ce qui a été écrit".to_owned()),
            Err(error) => step("Relecture", false, error.message),
        };
        match self.list(folder).await {
            Ok(objects) if objects.iter().any(|o| o.key == key) => {
                step("Inventaire", true, "l'objet d'essai apparaît dans la liste".to_owned())
            }
            Ok(_) => step(
                "Inventaire",
                false,
                "l'objet d'essai n'apparaît pas dans la liste : la purge distante ne fonctionnera pas".to_owned(),
            ),
            Err(error) => step("Inventaire", false, format!("{error} La purge distante en a besoin.")),
        };
        match self.delete(&key).await {
            Ok(()) => step("Effacement", true, "objet d'essai effacé".to_owned()),
            Err(error) => step(
                "Effacement",
                false,
                format!("{error} L'objet d'essai reste dans le bucket, sous {folder}."),
            ),
        };
    }
}

/// Un envoi en parties commence : rendu au service s'il n'aboutit pas, meme quand la tache qui l'attend est abandonnee.
struct PendingUpload {
    store: S3ObjectStore,
    key: String,
    upload_id: Option<String>,
}

impl PendingUpload {
    fn aborting(&mut self) -> Option<impl Future<Output = ()> + Send + 'static> {
        let upload_id = self.upload_id.take()?;
        let (store, key) = (self.store.clone(), self.key.clone());
        Some(async move {
            // Echec sans suite : le menage periodique repassera.
            _ = tokio::time::timeout(Duration::from_secs(5), store.abort_upload(&key, &upload_id)).await;
        })
    }

    async fn abort(&mut self) {
        // Dans sa propre tache : elle finit meme si celle-ci est abandonnee.
        if let Some(aborting) = self.aborting() {
            _ = self.store.cleanup.spawn(aborting).await;
        }
    }
}

impl Drop for PendingUpload {
    fn drop(&mut self) {
        if let Some(aborting) = self.aborting()
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            self.store.cleanup.spawn_on(aborting, &runtime);
        }
    }
}

// ------------------------------------------------------------------ requetes

struct S3Client {
    http: Client,
    https: bool,
    /// Adresse du service, bucket compris en style d'hote virtuel.
    base: Url,
    /// En-tete Host.
    host: String,
    /// « /bucket » en style de chemin, vide sinon.
    bucket_path: String,
    signer: Signer,
}

/// Ce qu'une requete envoie.
enum Payload {
    None,
    Bytes(Vec<u8>),
    File(FileWindow),
}

/// Une tranche d'un fichier local, relue depuis le debut a chaque essai, a debit plafonne.
struct FileWindow {
    path: PathBuf,
    offset: i64,
    length: i64,
    md5: [u8; 16],
    /// Calcule au besoin (http seulement).
    sha256: Option<String>,
    limiter: Option<Arc<UploadLimiter>>,
}

/// Echec d'une requete, avant qu'on sache la dire.
enum Failure {
    Service { status: u16, code: String },
    Network(AircheckStoreError),
    File(io::Error),
}

impl Failure {
    fn translate(self, operation: &str) -> AircheckStoreError {
        match self {
            Failure::Service { status, code } => AircheckStoreError::from_status(status, &code, operation),
            Failure::Network(error) => error,
            Failure::File(error) => AircheckStoreError::reading(&error),
        }
    }

    fn into_send_error(self, operation: &str) -> SendError {
        match self {
            Failure::File(error) => SendError::Io(error),
            other => SendError::Store(other.translate(operation)),
        }
    }

    /// Un deuxieme essai peut suffire : coupure, service qui hoquette.
    fn is_passing(&self) -> bool {
        match self {
            Failure::Service { status, code } => {
                matches!(status, 500 | 502 | 503 | 504) || matches!(code.as_str(), "RequestTimeout" | "SlowDown")
            }
            Failure::Network(error) => error.cause == "reseau",
            Failure::File(_) => false,
        }
    }
}

/// Adresse de base, et chemin du bucket. Le style d'hote virtuel demande un nom d'hote et un bucket qui puisse en faire partie : sinon le bucket reste
/// dans le chemin, comme avec AWSSDK.S3.
fn address(settings: &AircheckS3Settings) -> Option<(Url, String)> {
    let mut base = Url::parse(&settings.endpoint).ok()?;
    let bucket = &settings.bucket;
    let label = |l: &str| {
        let inner = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
        !l.is_empty()
            && l.bytes().all(|b| inner(b) || b == b'-')
            && l.bytes().next().is_some_and(inner)
            && l.bytes().last().is_some_and(inner)
    };
    // Un certificat « *.service » ne couvre pas un bucket qui contient un point.
    let host_name = bucket.split('.').all(label) && (base.scheme() == "http" || !bucket.contains('.'));
    if settings.path_style || !host_name || base.domain().is_none() {
        return Some((base, format!("/{}", encode(bucket, false))));
    }
    let host = format!("{bucket}.{}", base.domain()?);
    base.set_host(Some(&host)).ok()?;
    Some((base, String::new()))
}

impl S3Client {
    fn url(&self, key: Option<&str>) -> Url {
        let mut url = self.base.clone();
        url.set_path(&format!("{}/{}", self.bucket_path, encode(key.unwrap_or_default(), true)));
        url
    }

    /// Une requete signee ; un second essai apres une panne passagere. Rend la reponse si elle est un succes.
    async fn send(
        &self,
        method: Method,
        key: Option<&str>,
        query: &[(&str, &str)],
        mut payload: Payload,
        headers: &[(&str, &str)],
    ) -> Result<Response, Failure> {
        let mut url = self.url(key);
        let path = url.path().to_owned();
        let written = query_string(query);
        url.set_query(Some(written.as_str()).filter(|q| !q.is_empty()));

        let mut signed: Vec<(&str, String)> = vec![("host", self.host.clone())];
        signed.extend(headers.iter().map(|(name, value)| (*name, (*value).to_owned())));
        let hash = match &mut payload {
            Payload::None => {
                if method == Method::POST {
                    signed.push(("content-length", "0".to_owned()));
                }
                hex(&Sha256::digest([]))
            }
            Payload::Bytes(bytes) => {
                signed.push(("content-md5", STANDARD.encode(Md5::digest(&bytes))));
                signed.push(("content-length", bytes.len().to_string()));
                let plain = !self.https || method == Method::POST;
                if plain {
                    hex(&Sha256::digest(&bytes))
                } else {
                    UNSIGNED_PAYLOAD.to_owned()
                }
            }
            Payload::File(window) => {
                signed.push(("content-md5", STANDARD.encode(window.md5)));
                signed.push(("content-length", window.length.to_string()));
                // Sur https, pas de double lecture du fichier pour signer.
                if self.https {
                    UNSIGNED_PAYLOAD.to_owned()
                } else {
                    window.sha256().await.map_err(Failure::File)?
                }
            }
        };
        signed.push(("x-amz-content-sha256", hash.clone()));

        for attempt in 0.. {
            let now = DateTime::utc_now();
            let mut request = self.http.request(method.clone(), url.clone());
            let date = amz_date(now);
            let mut all: Vec<(&str, &str)> = signed.iter().map(|(name, value)| (*name, value.as_str())).collect();
            all.push(("x-amz-date", &date));
            let authorization = self.signer.authorization(method.as_str(), &path, query, &all, &hash, now);
            for (name, value) in all.iter().filter(|(name, _)| *name != "host") {
                request = request.header(*name, *value);
            }
            request = request.header("authorization", authorization);
            request = match &payload {
                Payload::None => request,
                Payload::Bytes(bytes) => request.body(bytes.clone()),
                Payload::File(window) => request.body(Body::wrap_stream(window.open().await.map_err(Failure::File)?)),
            };
            let failure = match request.send().await {
                Ok(response) if response.status().is_success() => return Ok(response),
                Ok(response) => Failure::of(response).await,
                Err(error) => Failure::Network(AircheckStoreError::network(&error)),
            };
            if attempt > 0 || !failure.is_passing() {
                return Err(failure);
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        unreachable!("la boucle rend un resultat")
    }
}

impl Failure {
    /// Le code du service quand la reponse en porte un, sinon le nom du statut.
    async fn of(response: Response) -> Self {
        let status = response.status();
        let body = response.bytes().await.unwrap_or_default();
        let text = String::from_utf8_lossy(&body);
        let text = text.trim_start_matches('\u{feff}');
        let code = match Document::parse(text) {
            Ok(page) => {
                let root = page.root_element();
                let code = (root.tag_name().name() == "Error").then(|| child(root, "Code")).flatten();
                code.map(str::to_owned)
            }
            // Erreur coupee ou mal formee : son code s'il est entier, sinon aucun.
            Err(_) => text.find("<Error").map(|at| {
                let code = text[at..].split_once("<Code>").and_then(|(_, rest)| rest.split_once("</Code>"));
                code.map(|(code, _)| code.to_owned()).unwrap_or_default()
            }),
        };
        Failure::Service {
            status: status.as_u16(),
            code: code.unwrap_or_else(|| status_name(status.as_u16())),
        }
    }
}

impl FileWindow {
    async fn sha256(&mut self) -> io::Result<String> {
        if let Some(known) = &self.sha256 {
            return Ok(known.clone());
        }
        let (path, offset, length) = (self.path.clone(), self.offset, self.length);
        let hash = tokio::task::spawn_blocking(move || {
            use std::io::{Read, Seek};
            let mut file = std::fs::File::open(&path)?;
            file.seek(io::SeekFrom::Start(offset as u64))?;
            let (mut window, mut sha) = (file.take(length as u64), Sha256::new());
            let mut buffer = vec![0; 256 * 1024];
            loop {
                match window.read(&mut buffer)? {
                    0 => return Ok::<_, io::Error>(hex(&sha.finalize())),
                    n => sha.update(&buffer[..n]),
                }
            }
        });
        let hash = with_path(&self.path, hash.await.map_err(io::Error::other)?)?;
        self.sha256 = Some(hash.clone());
        Ok(hash)
    }

    /// Le fichier, ouvert maintenant : son absence se dit avant tout echange avec le service.
    async fn open(&self) -> io::Result<impl Stream<Item = io::Result<Vec<u8>>> + Send + 'static> {
        const CHUNK: i64 = 64 * 1024;
        let mut file = with_path(&self.path, tokio::fs::File::open(&self.path).await)?;
        file.seek(io::SeekFrom::Start(self.offset as u64)).await?;
        let start = (file, self.length, self.limiter.clone());
        Ok(stream::try_unfold(start, |(mut file, left, limiter)| async move {
            if left <= 0 {
                return Ok(None);
            }
            let wanted = left.min(CHUNK) as usize;
            if let Some(limiter) = &limiter {
                limiter.wait(wanted).await;
            }
            let mut chunk = vec![0; wanted];
            let n = file.read(&mut chunk).await?;
            if n == 0 {
                // Fichier raccourci : la taille annoncee ne sera pas tenue, l'envoi echoue.
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            chunk.truncate(n);
            Ok(Some((chunk, (file, left - n as i64, limiter))))
        }))
    }
}

// ------------------------------------------------------------------ reponses

fn header<'h>(headers: &'h HeaderMap, name: &str) -> Option<&'h str> {
    headers.get(name)?.to_str().ok()
}

fn clean_etag(etag: &str) -> String {
    etag.trim().trim_matches('"').to_ascii_lowercase()
}

/// Texte d'une reponse XML du service.
struct XmlPage(String);

impl S3Client {
    /// Une requete dont la reponse est un XML. Le service peut annoncer un echec dans une reponse 200 : un second essai, comme pour une panne.
    async fn send_xml(
        &self,
        method: Method,
        key: Option<&str>,
        query: &[(&str, &str)],
        body: Option<Vec<u8>>,
        headers: &[(&str, &str)],
    ) -> Result<XmlPage, Failure> {
        for attempt in 0.. {
            let payload = body.clone().map_or(Payload::None, Payload::Bytes);
            let response = self.send(method.clone(), key, query, payload, headers).await?;
            let status = response.status().as_u16();
            let bytes = response
                .bytes()
                .await
                .map_err(|e| Failure::Network(AircheckStoreError::network(&e)))?;
            let page = XmlPage(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_owned());
            let root = Document::parse(&page.0).ok().map(|p| p.root_element().tag_name().name().to_owned());
            if root.as_deref() != Some("Error") {
                return Ok(page);
            }
            if attempt > 0 {
                return Err(Failure::Service {
                    status,
                    code: status_name(status),
                });
            }
        }
        unreachable!("la boucle rend un resultat")
    }
}

fn child<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.children().find(|c| c.tag_name().name() == name)?.text()
}

impl XmlPage {
    fn read<T>(&self, root: &str, read: impl FnOnce(Node<'_, '_>) -> Option<T>) -> Result<T, AircheckStoreError> {
        let page = Document::parse(&self.0).ok();
        let node = page.as_ref().map(Document::root_element).filter(|r| r.tag_name().name() == root);
        node.and_then(read).ok_or_else(AircheckStoreError::unreadable)
    }

    fn text(&self, root: &str, name: &str) -> Result<String, AircheckStoreError> {
        self.read(root, |node| child(node, name).filter(|t| !t.is_empty()).map(str::to_owned))
    }

    /// Les objets d'une page d'inventaire, et la suite a demander.
    fn objects(&self) -> Result<(Vec<S3ObjectInfo>, Option<String>), AircheckStoreError> {
        self.read("ListBucketResult", |node| {
            let contents = node.children().filter(|c| c.tag_name().name() == "Contents");
            let objects = contents.map(|c| {
                Some(S3ObjectInfo {
                    key: child(c, "Key")?.to_owned(),
                    size_bytes: child(c, "Size").and_then(|s| s.trim().parse().ok()).unwrap_or(0),
                    etag: clean_etag(child(c, "ETag").unwrap_or_default()),
                    last_modified_utc: child(c, "LastModified").and_then(instant),
                })
            });
            let objects = objects.collect::<Option<Vec<_>>>()?;
            if !child(node, "IsTruncated").is_some_and(|t| t.trim().eq_ignore_ascii_case("true")) {
                return Some((objects, None));
            }
            Some((objects, Some(child(node, "NextContinuationToken")?.to_owned())))
        })
    }

    /// Cle, identifiant et debut des envois en parties non termines.
    fn uploads(&self) -> Result<Vec<(String, String, Option<DateTime>)>, AircheckStoreError> {
        self.read("ListMultipartUploadsResult", |node| {
            let uploads = node.children().filter(|c| c.tag_name().name() == "Upload");
            let read = uploads.map(|u| {
                Some((
                    child(u, "Key")?.to_owned(),
                    child(u, "UploadId")?.to_owned(),
                    child(u, "Initiated").and_then(instant),
                ))
            });
            read.collect()
        })
    }
}

fn instant(text: &str) -> Option<DateTime> {
    Some(chrono::DateTime::parse_from_rfc3339(text.trim()).ok()?.to_utc().into())
}

/// Nom d'un statut dans .NET (`HttpStatusCode`), que la version C# montre quand le service ne donne pas de code.
fn status_name(status: u16) -> String {
    let name = match status {
        200 => "OK",
        300 => "MultipleChoices",
        304 => "NotModified",
        305 => "UseProxy",
        400 => "BadRequest",
        402 => "PaymentRequired",
        404 => "NotFound",
        405 => "MethodNotAllowed",
        406 => "NotAcceptable",
        407 => "ProxyAuthenticationRequired",
        408 => "RequestTimeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "LengthRequired",
        412 => "PreconditionFailed",
        413 => "RequestEntityTooLarge",
        414 => "RequestUriTooLong",
        415 => "UnsupportedMediaType",
        416 => "RequestedRangeNotSatisfiable",
        417 => "ExpectationFailed",
        421 => "MisdirectedRequest",
        422 => "UnprocessableEntity",
        423 => "Locked",
        424 => "FailedDependency",
        426 => "UpgradeRequired",
        428 => "PreconditionRequired",
        429 => "TooManyRequests",
        431 => "RequestHeaderFieldsTooLarge",
        451 => "UnavailableForLegalReasons",
        500 => "InternalServerError",
        501 => "NotImplemented",
        502 => "BadGateway",
        503 => "ServiceUnavailable",
        504 => "GatewayTimeout",
        505 => "HttpVersionNotSupported",
        506 => "VariantAlsoNegotiates",
        507 => "InsufficientStorage",
        508 => "LoopDetected",
        510 => "NotExtended",
        511 => "NetworkAuthenticationRequired",
        other => return other.to_string(),
    };
    name.to_owned()
}
