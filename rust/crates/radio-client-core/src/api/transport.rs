//! Envoi d'une requête HTTP. Pas d'équivalent dans `src/` : ce module tient lieu de `HttpClientHandler`, avec ses règles (redirections, cookies, nouvel essai d'une requête sans corps).

use std::collections::HashMap;
use std::error::Error as StdError;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{Stream, StreamExt, stream};
use reqwest::header::{ACCEPT_ENCODING, AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap, HeaderValue, LOCATION};
use reqwest::{Client, Method, redirect};
use url::Url;
use uuid::Uuid;

use super::server_certificate_policy::ServerCertificatePolicy;
use super::tls;
use crate::error::{Error, Result, io_message};
use crate::files::{self, lock};
use crate::runtime::{Progress, blocking, report};

const BLOCK: usize = 64 * 1024;
/// Nouveaux essais d'une requête sans corps quand la liaison se ferme sans réponse, comme .NET.
const RETRIES: usize = 3;
const MAX_REDIRECTS: usize = 50;

pub type BodyStream = Pin<Box<dyn Stream<Item = io::Result<Bytes>> + Send>>;

/// Une requête à envoyer telle quelle.
#[derive(Debug, Clone)]
pub struct HttpRequest {
    pub method: Method,
    pub url: Url,
    pub headers: HeaderMap,
    pub body: Option<HttpBody>,
}

/// Corps d'une requête : il se rouvre à chaque envoi (rejeu après un 401, redirection).
#[derive(Clone)]
pub struct HttpBody {
    pub content_type: String,
    /// Longueur annoncée (`Content-Length`) ; `None` : envoi par morceaux (`Transfer-Encoding: chunked`).
    pub length: Option<u64>,
    open: Arc<dyn Fn() -> BodyStream + Send + Sync>,
}

impl fmt::Debug for HttpBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HttpBody({}, {:?})", self.content_type, self.length)
    }
}

impl HttpBody {
    /// Texte de longueur connue (`StringContent`).
    pub fn text(content: impl Into<String>, media_type: &str) -> Self {
        let content = Bytes::from(content.into());
        HttpBody {
            content_type: format!("{media_type}; charset=utf-8"),
            length: Some(content.len() as u64),
            open: Arc::new(move || once(content.clone())),
        }
    }

    /// JSON envoyé par morceaux (`JsonContent`).
    pub(crate) fn json(content: Vec<u8>) -> Self {
        let content = Bytes::from(content);
        HttpBody {
            content_type: "application/json; charset=utf-8".to_owned(),
            length: None,
            open: Arc::new(move || once(content.clone())),
        }
    }

    /// Flux brut, avec la part envoyée rapportée à mesure.
    pub(crate) fn upload(source: Arc<Upload>, length: u64, progress: Option<Progress<f64>>, media_type: &str) -> Self {
        HttpBody {
            content_type: media_type.to_owned(),
            length: (length > 0).then_some(length),
            open: Arc::new(move || source.stream(length, progress.clone())),
        }
    }

    /// Fiche JSON et fichier WAV (`MultipartFormDataContent`).
    pub(crate) fn multipart(meta_json: &str, file_name: &str, source: Arc<Upload>) -> Result<Self> {
        let boundary = Uuid::new_v4();
        let head = Bytes::from(format!(
            "--{boundary}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Disposition: form-data; name=meta\r\n\r\n{meta_json}\r\n\
             --{boundary}\r\nContent-Type: audio/wav\r\nContent-Disposition: form-data; name=file; {}\r\n\r\n",
            disposition_file_name(file_name)?
        ));
        let tail = Bytes::from(format!("\r\n--{boundary}--\r\n"));
        let length = source.remaining()?.map(|n| n + (head.len() + tail.len()) as u64);
        Ok(HttpBody {
            content_type: format!("multipart/form-data; boundary=\"{boundary}\""),
            length,
            open: Arc::new(move || Box::pin(once(head.clone()).chain(source.stream(0, None)).chain(once(tail.clone())))),
        })
    }

    pub fn open(&self) -> BodyStream {
        (self.open)()
    }

    /// Tout le corps (serveurs simulés des tests).
    pub async fn read(&self) -> io::Result<Vec<u8>> {
        let mut stream = self.open();
        let mut all = Vec::new();
        while let Some(chunk) = stream.next().await {
            all.extend_from_slice(&chunk?);
        }
        Ok(all)
    }
}

fn once(content: Bytes) -> BodyStream {
    Box::pin(stream::iter((!content.is_empty()).then_some(Ok(content))))
}

/// `filename=…; filename*=…` comme .NET : jeton nu, texte entre guillemets, ou base64 dès qu'un accent apparaît.
fn disposition_file_name(name: &str) -> Result<String> {
    if name.contains(['"', '\r', '\n']) {
        return Err(Error::InvalidArgument(format!("The format of value '{name}' is invalid.")));
    }
    let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
    let plain = if !name.is_ascii() {
        use base64::Engine as _;
        format!("\"=?utf-8?B?{}?=\"", base64::engine::general_purpose::STANDARD.encode(name))
    } else if name.bytes().all(token) {
        name.to_owned()
    } else {
        format!("\"{name}\"")
    };
    let mut starred = String::with_capacity(name.len());
    for b in name.bytes() {
        if token(b) && !b"*'%".contains(&b) {
            starred.push(char::from(b));
        } else {
            starred.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(format!("filename={plain}; filename*=utf-8''{starred}"))
}

// ------------------------------------------------------------------ flux envoyé

pub trait ReadSeek: Read + Seek + Send {}
impl<T: Read + Seek + Send> ReadSeek for T {}

/// Ce qu'on envoie en flux. Un flux qui ne sait pas revenir à son début ne se rejoue pas après un 401.
pub enum UploadSource {
    Seekable(Box<dyn ReadSeek>),
    Once(Box<dyn Read + Send>),
}

impl fmt::Debug for UploadSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            UploadSource::Seekable(_) => "UploadSource::Seekable",
            UploadSource::Once(_) => "UploadSource::Once",
        })
    }
}

impl From<std::fs::File> for UploadSource {
    fn from(file: std::fs::File) -> Self {
        UploadSource::Seekable(Box::new(file))
    }
}

impl UploadSource {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let read = match self {
                UploadSource::Seekable(s) => s.read(buffer),
                UploadSource::Once(s) => s.read(buffer),
            };
            match read {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                read => return read,
            }
        }
    }
}

/// Le flux et sa position de départ ; chaque ouverture repart de là.
pub(crate) struct Upload {
    source: Mutex<UploadSource>,
    start: u64,
    replayable: bool,
    opened: AtomicBool,
}

impl Upload {
    pub(crate) fn new(mut source: UploadSource) -> Result<Arc<Self>> {
        let (start, replayable) = match &mut source {
            UploadSource::Seekable(s) => (s.stream_position()?, true),
            UploadSource::Once(_) => (0, false),
        };
        Ok(Arc::new(Upload {
            source: Mutex::new(source),
            start,
            replayable,
            opened: AtomicBool::new(false),
        }))
    }

    pub(crate) fn replayable(&self) -> bool {
        self.replayable
    }

    fn remaining(&self) -> Result<Option<u64>> {
        match &mut *lock(&self.source) {
            UploadSource::Once(_) => Ok(None),
            UploadSource::Seekable(s) => {
                let end = s.seek(SeekFrom::End(0))?;
                s.seek(SeekFrom::Start(self.start))?;
                Ok(Some(end.saturating_sub(self.start)))
            }
        }
    }

    fn rewind(&self) -> io::Result<()> {
        // Le verrou attend la lecture en cours d'un envoi abandonné : elle ne peut plus déplacer la position ensuite.
        match &mut *lock(&self.source) {
            UploadSource::Seekable(s) => s.seek(SeekFrom::Start(self.start)).map(drop),
            UploadSource::Once(_) if self.opened.load(Ordering::SeqCst) => Err(io::Error::other("flux deja envoye")),
            UploadSource::Once(_) => Ok(()),
        }
    }

    fn stream(self: &Arc<Self>, length: u64, progress: Option<Progress<f64>>) -> BodyStream {
        let state = (self.clone(), progress, 0u64, false);
        Box::pin(stream::try_unfold(state, move |(source, progress, sent, started)| async move {
            if !started {
                report(progress.as_ref(), 0.0);
            }
            let reader = source.clone();
            let chunk = blocking(move || {
                if !started {
                    reader.rewind()?;
                    reader.opened.store(true, Ordering::SeqCst);
                }
                let mut buffer = vec![0u8; BLOCK];
                let n = lock(&reader.source).read(&mut buffer)?;
                buffer.truncate(n);
                io::Result::Ok(Bytes::from(buffer))
            })
            .await?;
            if chunk.is_empty() {
                report(progress.as_ref(), 1.0);
                return Ok(None);
            }
            let sent = sent + chunk.len() as u64;
            if length > 0 {
                if sent > length {
                    return Err(io::Error::other("le fichier dépasse la longueur annoncée"));
                }
                report(progress.as_ref(), (sent as f64 / length as f64).min(1.0));
            }
            Ok(Some((chunk, (source, progress, sent, true))))
        }))
    }
}

// ------------------------------------------------------------------ réponse

/// Réponse dont l'en-tête est arrivé ; le corps se lit ensuite, une fois.
pub struct HttpResponse {
    pub status: u16,
    pub headers: HeaderMap,
    body: BodyStream,
}

impl fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HttpResponse({})", self.status)
    }
}

impl HttpResponse {
    /// Réponse toute faite (serveurs simulés des tests).
    pub fn new(status: u16, headers: HeaderMap, body: impl Into<Bytes>) -> Self {
        HttpResponse {
            status,
            headers,
            body: once(body.into()),
        }
    }

    pub fn json(status: u16, body: impl Into<Bytes>) -> Self {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
        Self::new(status, headers, body)
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// Taille annoncée du corps, tel qu'il sera lu (absente après décompression).
    pub fn content_length(&self) -> Option<u64> {
        self.headers.get(CONTENT_LENGTH)?.to_str().ok()?.trim().parse().ok()
    }

    pub async fn next_chunk(&mut self) -> io::Result<Option<Bytes>> {
        self.body.next().await.transpose()
    }

    pub async fn bytes(&mut self) -> io::Result<Vec<u8>> {
        let mut all = Vec::new();
        while let Some(chunk) = self.next_chunk().await? {
            all.extend_from_slice(&chunk);
        }
        Ok(all)
    }
}

/// Ce qui porte les requêtes : le réseau en service ([`NetTransport`]), un serveur simulé dans les tests.
#[async_trait]
pub trait HttpTransport: Send + Sync {
    /// Rend la main dès l'en-tête de la réponse. Une réponse d'erreur n'est pas un échec ; l'échec est une liaison impossible ou coupée.
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse>;
}

/// Le réseau, en HTTP/1.1. Un client par serveur visé : la règle de certificat du poste dépend du port, que la poignée de main TLS ne connaît pas.
pub struct NetTransport {
    policy: Option<Arc<ServerCertificatePolicy>>,
    cookies: Arc<reqwest::cookie::Jar>,
    clients: Mutex<HashMap<(String, u16), Client>>,
}

impl fmt::Debug for NetTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NetTransport")
    }
}

impl NetTransport {
    /// `policy` : règle de certificat du poste, qui demande aussi des réponses compressées ; sans elle, seuls les certificats reconnus par le système passent.
    pub fn new(policy: Option<Arc<ServerCertificatePolicy>>) -> Self {
        NetTransport {
            policy,
            cookies: Arc::default(),
            clients: Mutex::default(),
        }
    }

    fn client(&self, url: &Url) -> Result<Client> {
        let (host, port) = origin(url);
        let mut clients = lock(&self.clients);
        if let Some(client) = clients.get(&(host.clone(), port)) {
            return Ok(client.clone());
        }
        let compressed = self.policy.is_some();
        let builder = net_client(url, self.policy.clone())?
            .cookie_provider(self.cookies.clone())
            .gzip(compressed)
            .deflate(compressed)
            .brotli(compressed);
        let client = builder.build().map_err(|e| http_error(&e, url))?;
        clients.insert((host, port), client.clone());
        Ok(client)
    }

    /// Un aller-retour, sans suivre de redirection.
    async fn round_trip(&self, request: &HttpRequest) -> Result<reqwest::Response> {
        let client = self.client(&request.url)?;
        let mut attempt = 0;
        loop {
            let mut builder = client
                .request(request.method.clone(), request.url.clone())
                .headers(request.headers.clone());
            if self.policy.is_some() {
                builder = builder.header(ACCEPT_ENCODING, "gzip, deflate, br");
            }
            match &request.body {
                Some(body) => {
                    builder = builder.header(CONTENT_TYPE, &body.content_type);
                    if let Some(length) = body.length {
                        builder = builder.header(CONTENT_LENGTH, length);
                    }
                    builder = builder.body(reqwest::Body::wrap_stream(body.open()));
                }
                None if request.method == Method::POST || request.method == Method::PUT => builder = builder.header(CONTENT_LENGTH, 0),
                None => {}
            }
            match builder.send().await {
                Ok(response) => return Ok(response),
                Err(e) if request.body.is_none() && attempt < RETRIES && closed_without_answer(&e) => attempt += 1,
                Err(e) => return Err(self.refusal(&e, &request.url).unwrap_or_else(|| http_error(&e, &request.url))),
            }
        }
    }

    /// Un refus de certificat sort de la liaison sans le pourquoi : on le remplace par le message de la politique.
    fn refusal(&self, e: &reqwest::Error, url: &Url) -> Option<Error> {
        let (host, port) = origin(url);
        tls_failure(e)
            .then(|| self.policy.as_ref()?.last_refusal(&host, port))
            .flatten()
            .map(Error::CertificateRejected)
    }
}

#[async_trait]
impl HttpTransport for NetTransport {
    async fn send(&self, mut request: HttpRequest) -> Result<HttpResponse> {
        for _ in 0..MAX_REDIRECTS {
            let response = self.round_trip(&request).await?;
            let Some(target) = redirect_target(&request.url, &response) else {
                return Ok(received(response));
            };
            let status = response.status().as_u16();
            if (request.method == Method::POST && status <= 302) || (status == 303 && request.method != Method::GET) {
                request.method = Method::GET;
                request.body = None;
            }
            request.headers.remove(AUTHORIZATION);
            request.url = target;
        }
        self.round_trip(&request).await.map(received)
    }
}

/// Adresse suivante, si c'en est une que .NET suit : jamais de https vers http.
fn redirect_target(from: &Url, response: &reqwest::Response) -> Option<Url> {
    if !matches!(response.status().as_u16(), 300..=303 | 307 | 308) {
        return None;
    }
    let location = response.headers().get(LOCATION)?.to_str().ok()?;
    let target = from.join(location).ok()?;
    let allowed = matches!((from.scheme(), target.scheme()), ("http", "http" | "https") | ("https", "https"));
    allowed.then_some(target)
}

fn received(response: reqwest::Response) -> HttpResponse {
    HttpResponse {
        status: response.status().as_u16(),
        headers: response.headers().clone(),
        body: Box::pin(response.bytes_stream().map(|chunk| chunk.map_err(|e| read_error(&e)))),
    }
}

/// Coupure pendant la lecture du corps (`HttpIOException`).
fn read_error(e: &reqwest::Error) -> io::Error {
    let ended = hyper_error(e).is_some_and(|h| h.is_incomplete_message() || h.is_body_write_aborted());
    let message = if ended {
        "The response ended prematurely. (ResponseEnded)".to_owned()
    } else {
        source_of::<io::Error>(e).map_or_else(|| "The response ended prematurely. (ResponseEnded)".to_owned(), io_message)
    };
    io::Error::new(io::ErrorKind::UnexpectedEof, message)
}

/// Ce que partagent les requêtes et le WebSocket : HTTP/1.1, proxy du système, TLS avec la règle du poste, aucune redirection suivie par reqwest.
pub(super) fn net_client(url: &Url, policy: Option<Arc<ServerCertificatePolicy>>) -> Result<reqwest::ClientBuilder> {
    let (host, port) = origin(url);
    Ok(Client::builder()
        .use_preconfigured_tls(tls::client_config(host, port, policy)?)
        .redirect(redirect::Policy::none())
        .http1_only()
        .http1_title_case_headers()
        // Un WebSocket ne demande pas de réponse compressée ; les requêtes le décident ensuite.
        .no_gzip()
        .no_deflate()
        .no_brotli()
        .pool_idle_timeout(Duration::from_secs(60)))
}

/// Hôte (une adresse IPv6 garde ses crochets, comme `Uri.Host`) et port visés.
pub(super) fn origin(url: &Url) -> (String, u16) {
    (
        url.host_str().unwrap_or_default().to_owned(),
        url.port_or_known_default().unwrap_or(0),
    )
}

/// L'adresse d'une requête : `path` tel que le client l'écrit, complété sur la base comme `new Uri(base, path)`.
pub(super) fn join(base: &Url, path: &str) -> Result<Url> {
    base.join(&files::escape_path(path))
        .map_err(|e| Error::InvalidArgument(format!("Invalid URI: {e}")))
}

// ------------------------------------------------------------------ erreurs

/// Première cause de type `T`, y compris celles que porte une erreur d'entrée-sortie.
fn source_of<'a, T: StdError + 'static>(e: &'a (dyn StdError + 'static)) -> Option<&'a T> {
    let mut current = Some(e);
    while let Some(e) = current {
        if let Some(found) = e.downcast_ref::<T>() {
            return Some(found);
        }
        current = match e.downcast_ref::<io::Error>().and_then(io::Error::get_ref) {
            Some(inner) => Some(inner),
            None => e.source(),
        };
    }
    None
}

fn hyper_error(e: &reqwest::Error) -> Option<&hyper::Error> {
    source_of::<hyper::Error>(e)
}

fn closed_without_answer(e: &reqwest::Error) -> bool {
    if e.is_connect() {
        return false;
    }
    hyper_error(e).is_some_and(hyper::Error::is_incomplete_message)
        || source_of::<io::Error>(e).is_some_and(|io| {
            matches!(
                io.kind(),
                io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted | io::ErrorKind::BrokenPipe
            )
        })
}

pub(super) fn tls_failure(e: &reqwest::Error) -> bool {
    source_of::<rustls::Error>(e).is_some()
}

/// Message d'une liaison impossible, comme `HttpRequestException`.
pub(super) fn http_error(e: &reqwest::Error, url: &Url) -> Error {
    if tls_failure(e) {
        return Error::Http("The SSL connection could not be established, see inner exception.".to_owned());
    }
    if e.is_connect()
        && let Some(io) = deepest_io(e)
    {
        let message = io_message(io);
        let message = message.strip_prefix("failed to lookup address information: ").unwrap_or(&message);
        let (host, port) = origin(url);
        return Error::Http(format!("{message} ({host}:{port})"));
    }
    if e.is_body() {
        return Error::Http("Error while copying content to a stream.".to_owned());
    }
    Error::Http("An error occurred while sending the request.".to_owned())
}

/// L'erreur du système, au fond des enveloppes.
fn deepest_io(e: &reqwest::Error) -> Option<&io::Error> {
    let mut found = source_of::<io::Error>(e)?;
    while let Some(inner) = found.get_ref().and_then(|i| source_of::<io::Error>(i)) {
        found = inner;
    }
    Some(found)
}
