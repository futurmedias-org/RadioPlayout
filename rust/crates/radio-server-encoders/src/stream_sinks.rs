use std::fmt;
use std::future::pending;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use radio_audio::TimeSpan;
use radio_contracts::{EncoderProfileDto, StreamServerKind, text};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::watch;
use tokio::task::AbortHandle;

use crate::ffmpeg_stream_encoder::FfmpegStreamEncoder;
use crate::pcm_source::BoxFuture;
use crate::support::{ascii, basic, io_message, latin1, url_encode};

/// Echec d'une connexion source ou d'un titre. Le texte s'affiche tel quel ; il ne contient jamais le mot de passe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SinkError {
    Io(String),
    /// Titre refuse par le serveur (code HTTP non 200).
    MetadataRejected {
        status: i32,
        body: String,
    },
}

impl SinkError {
    /// Le serveur dit ne pas connaitre la source du mount. Icecast : « Source does not exist » (journal « metadata on non-existent source ») ;
    /// SHOUTcast : flux inconnu.
    pub fn source_missing(&self) -> bool {
        match self {
            SinkError::Io(_) => false,
            SinkError::MetadataRejected { body, .. } => ["does not exist", "non-existent", "no such", "unknown mount"]
                .iter()
                .any(|marker| contains_ignore_case(body, marker)),
        }
    }
}

impl fmt::Display for SinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SinkError::Io(message) => f.write_str(message),
            SinkError::MetadataRejected { status, .. } => write!(f, "métadonnées refusées (HTTP {status})"),
        }
    }
}

impl std::error::Error for SinkError {}

/// Connexion source vers un serveur de streaming : poignee de main, envoi des octets, mise a jour du titre. L'abandonner ferme la connexion.
/// Une operation s'annule en abandonnant sa future.
pub trait StreamSink: Send + Sync {
    /// Adresse lisible, sans mot de passe.
    fn target(&self) -> String;

    /// Se connecte et negocie ; erreur au message explicite (refus d'authentification, montage occupe, hote injoignable).
    fn connect(&mut self) -> BoxFuture<'_, Result<(), SinkError>>;

    fn write<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), SinkError>>;

    /// Met a jour le titre (connexion HTTP separee, jamais sur le flux) ; [`SinkError::MetadataRejected`] si le serveur refuse.
    fn update_metadata<'a>(&'a self, song: &'a str) -> BoxFuture<'a, Result<(), SinkError>>;

    fn is_connected(&self) -> bool;

    /// Se termine (avec la raison) quand le serveur ferme la connexion source (FIN, ou reset) ; jamais avant la connexion, jamais apres une
    /// fermeture de notre fait. Le serveur n'envoie rien sur une connexion source : une lecture qui rend 0 ou qui echoue est une fermeture
    /// (complement ADR-0013 du 2026-10-08 : Icecast avait ferme la source sur « socket timeout », la socket est restee en CLOSE-WAIT 2 jours).
    fn closed(&self) -> BoxFuture<'static, String>;
}

/// Fabrique d'une connexion : une par tentative, une par titre.
pub type SinkFactory = Arc<dyn Fn() -> Box<dyn StreamSink> + Send + Sync>;

/// Parametres communs aux serveurs. `Debug` cache le mot de passe.
#[derive(Clone, PartialEq, Eq)]
pub struct SinkOptions {
    pub host: String,
    pub port: i32,
    pub mount: String,
    pub user: String,
    pub password: String,
    pub content_type: String,
    pub bitrate_kbps: i32,
    pub sample_rate: i32,
    pub channels: i32,
    pub stream_name: Option<String>,
    pub description: Option<String>,
    pub genre: Option<String>,
    pub url: Option<String>,
    pub is_public: bool,
    pub user_agent: String,
    /// Point de montage qui recoit les titres quand ce n'est pas celui alimente (mount public tenu par Stereo Tool, ADR-0040) ; `None` = le mount alimente.
    pub metadata_mount: Option<String>,
}

/// Agent annonce aux serveurs de streaming.
pub const USER_AGENT: &str = "RadioPlayout/1.0";

impl SinkOptions {
    /// Debit annonce au serveur : 0 pour un codec sans perte (rien d'annonce, le debit du profil ne s'applique pas).
    pub fn from_profile(p: &EncoderProfileDto) -> Self {
        SinkOptions {
            host: p.host.clone(),
            port: p.port,
            mount: p.mount.clone(),
            user: p.user.clone(),
            password: p.password.clone(),
            content_type: FfmpegStreamEncoder::content_type(p.codec).to_owned(),
            bitrate_kbps: if FfmpegStreamEncoder::is_lossless(p.codec) {
                0
            } else {
                p.bitrate_kbps
            },
            sample_rate: p.sample_rate,
            channels: p.channels,
            stream_name: p.stream_name.clone(),
            description: p.description.clone(),
            genre: p.genre.clone(),
            url: p.url.clone(),
            is_public: p.is_public,
            user_agent: USER_AGENT.to_owned(),
            metadata_mount: p.metadata_mount.clone().filter(|m| !text::is_blank(Some(m))),
        }
    }
}

impl fmt::Debug for SinkOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SinkOptions")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("mount", &self.mount)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

/// Connexion du type voulu ; `timeout` : 10 s par defaut.
pub fn create_sink(kind: StreamServerKind, options: SinkOptions, timeout: Option<TimeSpan>) -> Box<dyn StreamSink> {
    match kind {
        StreamServerKind::Shoutcast => Box::new(ShoutcastSink::new(options, timeout)),
        _ => Box::new(IcecastSink::new(options, timeout)),
    }
}

pub(crate) fn contains_ignore_case(text: &str, ascii_part: &str) -> bool {
    text.to_ascii_lowercase().contains(ascii_part)
}

/// Pourquoi une connexion TCP n'a pas abouti.
pub(crate) enum ConnectError {
    TimedOut,
    /// Nom inconnu du DNS (ou DNS injoignable), avec le texte du systeme.
    Dns(String),
    /// Port ou adresse que .NET refuse avant d'essayer : son message, et le nom de son exception.
    Argument(&'static str, &'static str),
    Io(io::Error),
}

impl ConnectError {
    pub fn message(&self) -> String {
        match self {
            ConnectError::TimedOut => String::new(),
            ConnectError::Dns(message) => message.clone(),
            ConnectError::Argument(message, _) => (*message).to_owned(),
            ConnectError::Io(error) => io_message(error),
        }
    }
}

/// Connexion TCP sans attente de regroupement (NoDelay), vers la premiere adresse du nom qui repond.
pub(crate) async fn connect_tcp(host: &str, port: i32, timeout: Duration) -> Result<TcpStream, ConnectError> {
    let Ok(port) = u16::try_from(port) else {
        return Err(ConnectError::Argument(
            "Specified argument was out of the range of valid values. (Parameter 'port')",
            "ArgumentOutOfRangeException",
        ));
    };
    if host.is_empty() {
        return Err(ConnectError::Argument(
            "The value cannot be an empty string. (Parameter 'host')",
            "ArgumentException",
        ));
    }
    let connecting = async {
        let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, port)).await.map_err(dns_error)?.collect();
        let mut failure = ConnectError::Dns("Name or service not known".to_owned());
        for address in addresses {
            match TcpStream::connect(address).await {
                Ok(stream) => {
                    stream.set_nodelay(true).map_err(ConnectError::Io)?;
                    return Ok(stream);
                }
                Err(error) => failure = ConnectError::Io(error),
            }
        }
        Err(failure)
    };
    tokio::time::timeout(timeout, connecting)
        .await
        .unwrap_or(Err(ConnectError::TimedOut))
}

fn dns_error(error: io::Error) -> ConnectError {
    let text = error.to_string();
    match text.strip_prefix("failed to lookup address information: ") {
        Some(detail) if error.raw_os_error().is_none() => ConnectError::Dns(detail.to_owned()),
        _ => ConnectError::Io(error),
    }
}

/// Memes messages que les exceptions de `NetworkStream`.
pub(crate) fn read_error(error: &io::Error) -> SinkError {
    SinkError::Io(format!("Unable to read data from the transport connection: {}.", io_message(error)))
}

pub(crate) fn write_error(error: &io::Error) -> SinkError {
    SinkError::Io(format!("Unable to write data to the transport connection: {}.", io_message(error)))
}

pub(crate) const REPLY_TIMEOUT: &str = "réponse du serveur : délai dépassé";

async fn connect(host: &str, port: i32, timeout: TimeSpan) -> Result<TcpStream, SinkError> {
    connect_tcp(host, port, timeout.to_duration()).await.map_err(|error| {
        SinkError::Io(match error {
            ConnectError::TimedOut => format!("connexion à {host}:{port} : délai dépassé ({:.0} s)", timeout.total_seconds()),
            error => format!("connexion à {host}:{port} : {}", error.message()),
        })
    })
}

/// Lit jusqu'a une ligne vide (fin d'en-tetes HTTP) ou jusqu'au delai. Octet par octet : ce qui suit reste a lire. Rend le texte lu (Latin-1).
async fn read_headers(stream: &mut TcpStream, timeout: TimeSpan) -> Result<String, SinkError> {
    read_until(stream, timeout, 16 * 1024, |head| {
        head.ends_with(b"\r\n\r\n") || head.ends_with(b"\n\n")
    })
    .await
}

async fn read_until(stream: &mut TcpStream, timeout: TimeSpan, max: usize, done: impl Fn(&[u8]) -> bool) -> Result<String, SinkError> {
    let mut head = Vec::new();
    let reading = async {
        let mut byte = [0u8];
        while head.len() < max {
            if stream.read(&mut byte).await? == 0 {
                break;
            }
            head.push(byte[0]);
            if done(&head) {
                break;
            }
        }
        Ok(())
    };
    match tokio::time::timeout(timeout.to_duration(), reading).await {
        Ok(Ok(())) => Ok(latin1(&head)),
        Ok(Err(error)) => Err(read_error(&error)),
        Err(_) => Err(SinkError::Io(REPLY_TIMEOUT.to_owned())),
    }
}

/// Requete HTTP GET courte (une connexion), rend (code, corps).
async fn simple_get(
    host: &str,
    port: i32,
    path_and_query: &str,
    headers: &[String],
    timeout: TimeSpan,
) -> Result<(i32, String), SinkError> {
    let mut stream = connect(host, port, timeout).await?;
    let mut request = format!("GET {path_and_query} HTTP/1.0\r\nHost: {host}\r\n");
    for header in headers {
        request.push_str(header);
        request.push_str("\r\n");
    }
    request.push_str("Connection: close\r\n\r\n");
    stream.write_all(&ascii(&request)).await.map_err(|e| write_error(&e))?;
    let head = read_headers(&mut stream, timeout).await?;
    let first = head.split('\n').next().unwrap_or_default();
    let status = first.split(' ').nth(1).and_then(text::parse_int).unwrap_or(0);
    // Un corps interrompu ne compte pas : le code suffit.
    let body = tokio::time::timeout(timeout.to_duration(), read_body(&mut stream)).await;
    Ok((status, body.ok().and_then(Result::ok).unwrap_or_default()))
}

async fn read_body(stream: &mut TcpStream) -> io::Result<String> {
    let mut buf = [0u8; 4096];
    let mut body = String::new();
    loop {
        let n = stream.read(&mut buf).await?;
        if n == 0 || body.len() >= 64 * 1024 {
            return Ok(body);
        }
        body.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
}

/// Connexion source etablie : moitie ecriture, et guet de la fermeture par le serveur.
///
/// Le guet (`PeerCloseWatch`) est une lecture en attente sur la socket (le serveur n'envoie rien apres sa reponse) : elle se termine sur FIN (0
/// octet) ou sur reset (erreur). Les octets eventuels (en-tetes tardifs de SHOUTcast) sont ignores.
struct SourceConnection {
    writer: OwnedWriteHalf,
    broken: bool,
    closed: watch::Receiver<Option<String>>,
    watching: AbortHandle,
}

impl SourceConnection {
    fn new(stream: TcpStream) -> Self {
        let (reader, writer) = stream.into_split();
        let (publish, closed) = watch::channel(None);
        let watching = tokio::spawn(async move {
            let reason = wait_for_close(reader).await;
            publish.send_replace(Some(reason));
        });
        SourceConnection {
            writer,
            broken: false,
            closed,
            watching: watching.abort_handle(),
        }
    }

    fn is_open(&self) -> bool {
        !self.broken && self.closed.borrow().is_none()
    }

    async fn write(&mut self, data: &[u8]) -> Result<(), SinkError> {
        self.writer.write_all(data).await.map_err(|error| {
            self.broken = true;
            write_error(&error)
        })
    }

    fn closed(&self) -> BoxFuture<'static, String> {
        let mut closed = self.closed.clone();
        Box::pin(async move {
            let reason = match closed.wait_for(Option::is_some).await {
                Ok(reason) => reason.clone(),
                Err(_) => None,
            };
            match reason {
                Some(reason) => reason,
                // Notre fermeture n'est pas celle du serveur.
                None => pending().await,
            }
        })
    }
}

impl Drop for SourceConnection {
    fn drop(&mut self) {
        self.watching.abort();
    }
}

async fn wait_for_close(mut reader: OwnedReadHalf) -> String {
    let mut buf = [0u8; 512];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => return "le serveur a fermé la connexion source".to_owned(),
            Ok(_) => {}
            Err(error) => return format!("connexion source interrompue : {}", read_error(&error)),
        }
    }
}

fn not_connected() -> SinkError {
    SinkError::Io("non connecté".to_owned())
}

/// Icecast 2 : methode SOURCE (HTTP/1.0, compatible 2.3 a 2.5 et libshout), authentification Basic, en-tetes ice-*, reponse 200 attendue avant
/// d'envoyer le flux. Metadonnees : GET /admin/metadata?mode=updinfo (MP3 / AAC ; les flux Ogg portent leurs propres commentaires, la mise a jour
/// est ignoree par le serveur), sur le mount alimente ou sur `metadata_mount` quand le flux public est tenu par un autre processus (Stereo Tool,
/// ADR-0040).
pub struct IcecastSink {
    options: SinkOptions,
    timeout: TimeSpan,
    connection: Option<SourceConnection>,
}

impl IcecastSink {
    pub fn new(options: SinkOptions, timeout: Option<TimeSpan>) -> Self {
        IcecastSink {
            options,
            timeout: timeout.unwrap_or(TimeSpan::from_secs(10)),
            connection: None,
        }
    }

    fn mount(&self) -> String {
        slash(&self.options.mount)
    }

    /// Mount des titres : celui du profil s'il est renseigne, sinon le mount alimente.
    pub fn metadata_mount(&self) -> String {
        match self.options.metadata_mount.as_deref() {
            Some(mount) if !text::is_blank(Some(mount)) => slash(mount),
            _ => self.mount(),
        }
    }

    fn request(&self) -> String {
        let o = &self.options;
        let mut request = format!(
            "SOURCE {} HTTP/1.0\r\nHost: {}:{}\r\nAuthorization: Basic {}\r\nUser-Agent: {}\r\nContent-Type: {}\r\nice-public: {}\r\n",
            self.mount(),
            o.host,
            o.port,
            basic(&o.user, &o.password),
            o.user_agent,
            o.content_type,
            i32::from(o.is_public)
        );
        for (name, value) in [
            ("name", &o.stream_name),
            ("description", &o.description),
            ("genre", &o.genre),
            ("url", &o.url),
        ] {
            if let Some(value) = value.as_deref().filter(|v| !v.is_empty()) {
                request.push_str(&format!("ice-{name}: {}\r\n", value.replace(['\r', '\n'], " ")));
            }
        }
        // Sans perte : pas de debit annonce (il n'y en a pas de fixe).
        let bitrate = if o.bitrate_kbps > 0 {
            format!("bitrate={};", o.bitrate_kbps)
        } else {
            String::new()
        };
        request.push_str(&format!(
            "ice-audio-info: {bitrate}channels={};samplerate={}\r\n\r\n",
            o.channels, o.sample_rate
        ));
        request
    }

    async fn open(&mut self) -> Result<(), SinkError> {
        self.connection = None;
        let mut stream = connect(&self.options.host, self.options.port, self.timeout).await?;
        stream.write_all(self.request().as_bytes()).await.map_err(|e| write_error(&e))?;
        let response = read_headers(&mut stream, self.timeout).await?;
        let first = response.split('\n').next().unwrap_or_default().trim();
        if !first.contains(" 200") {
            return Err(SinkError::Io(if first.is_empty() {
                "le serveur a fermé la connexion sans répondre".to_owned()
            } else if first.contains(" 401") {
                "authentification refusée (401) : utilisateur ou mot de passe source".to_owned()
            } else if first.contains(" 403") {
                "refus du serveur (403) : montage occupé, source non autorisée ou format refusé".to_owned()
            } else {
                format!("réponse du serveur : {first}")
            }));
        }
        self.connection = Some(SourceConnection::new(stream));
        Ok(())
    }

    async fn send_title(&self, song: &str) -> Result<(), SinkError> {
        let o = &self.options;
        // charset : le titre est encode en UTF-8, et Icecast le lit en Latin-1 sans ce parametre (« Beyoncé » devient « BeyoncÃ© »).
        let query = format!(
            "/admin/metadata?mode=updinfo&mount={}&song={}&charset=UTF-8",
            url_encode(&self.metadata_mount()),
            url_encode(song)
        );
        let headers = [
            format!("Authorization: Basic {}", basic(&o.user, &o.password)),
            format!("User-Agent: {}", o.user_agent),
        ];
        accepted(simple_get(&o.host, o.port, &query, &headers, self.timeout).await?)
    }
}

fn accepted((status, body): (i32, String)) -> Result<(), SinkError> {
    if status == 200 {
        Ok(())
    } else {
        Err(SinkError::MetadataRejected { status, body })
    }
}

fn slash(mount: &str) -> String {
    if mount.starts_with('/') {
        mount.to_owned()
    } else {
        format!("/{mount}")
    }
}

impl StreamSink for IcecastSink {
    fn target(&self) -> String {
        format!("icecast://{}:{}{}", self.options.host, self.options.port, self.mount())
    }

    fn connect(&mut self) -> BoxFuture<'_, Result<(), SinkError>> {
        Box::pin(self.open())
    }

    fn write<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), SinkError>> {
        write_to(self.connection.as_mut(), data)
    }

    fn update_metadata<'a>(&'a self, song: &'a str) -> BoxFuture<'a, Result<(), SinkError>> {
        Box::pin(self.send_title(song))
    }

    fn is_connected(&self) -> bool {
        self.connection.as_ref().is_some_and(SourceConnection::is_open)
    }

    fn closed(&self) -> BoxFuture<'static, String> {
        closed_of(self.connection.as_ref())
    }
}

fn write_to<'a>(connection: Option<&'a mut SourceConnection>, data: &'a [u8]) -> BoxFuture<'a, Result<(), SinkError>> {
    Box::pin(async move {
        match connection {
            Some(connection) => connection.write(data).await,
            None => Err(not_connected()),
        }
    })
}

/// Jamais termine pour un sink pas encore connecte.
fn closed_of(connection: Option<&SourceConnection>) -> BoxFuture<'static, String> {
    match connection {
        Some(connection) => connection.closed(),
        None => Box::pin(pending()),
    }
}

/// SHOUTcast : connexion sur port + 1 (v1) ou port avec « mot de passe:#id » (v2 mode compatible), mot de passe puis en-tetes icy-*, reponse
/// « OK2 » attendue. Metadonnees : GET /admin.cgi?pass=...&mode=updinfo&song=... sur le port de base (User-Agent contenant « Mozilla », exige par
/// le serveur).
pub struct ShoutcastSink {
    options: SinkOptions,
    timeout: TimeSpan,
    connection: Option<SourceConnection>,
}

/// Numero de flux ecrit dans un montage SHOUTcast (« 1 », « /2 », « #3 »), quel que soit son signe.
fn mount_number(mount: &str) -> Option<i32> {
    text::parse_int(mount.trim_matches(['/', '#']))
}

/// Identifiant de flux v2 : montage "1", "2"... ; vide, "/" ou tout autre texte = v1.
pub(crate) fn shoutcast_stream_id(mount: &str) -> Option<i32> {
    mount_number(mount).filter(|&id| id > 0)
}

/// Port des sources : celui du serveur en v2, port + 1 en v1.
pub(crate) fn shoutcast_source_port(port: i32, stream_id: Option<i32>) -> i32 {
    if stream_id.is_some() { port } else { port.wrapping_add(1) }
}

/// Ligne d'identification d'une source SHOUTcast.
pub(crate) fn shoutcast_login(password: &str, stream_id: Option<i32>) -> Vec<u8> {
    ascii(&match stream_id {
        Some(id) => format!("{password}:#{id}\r\n"),
        None => format!("{password}\r\n"),
    })
}

impl ShoutcastSink {
    pub fn new(options: SinkOptions, timeout: Option<TimeSpan>) -> Self {
        ShoutcastSink {
            options,
            timeout: timeout.unwrap_or(TimeSpan::from_secs(10)),
            connection: None,
        }
    }

    async fn open(&mut self) -> Result<(), SinkError> {
        self.connection = None;
        let o = &self.options;
        let id = shoutcast_stream_id(&o.mount);
        let port = shoutcast_source_port(o.port, id);
        let mut stream = connect(&o.host, port, self.timeout).await?;
        stream
            .write_all(&shoutcast_login(&o.password, id))
            .await
            .map_err(|e| write_error(&e))?;
        let reply = read_until(&mut stream, self.timeout, 1024, |line| line.ends_with(b"\n")).await?;
        let reply = reply.replace(['\r', '\n'], "");
        if !contains_ignore_case(reply.get(..2).unwrap_or_default(), "ok") {
            return Err(SinkError::Io(if reply.is_empty() {
                "le serveur a fermé la connexion (mot de passe refusé ?)".to_owned()
            } else if contains_ignore_case(&reply, "invalid password") {
                "mot de passe refusé".to_owned()
            } else {
                format!("réponse du serveur : {reply}")
            }));
        }
        let headers = format!(
            "icy-name:{}\r\nicy-genre:{}\r\nicy-url:{}\r\nicy-pub:{}\r\nicy-br:{}\r\ncontent-type:{}\r\n\r\n",
            o.stream_name.as_deref().unwrap_or("Radio"),
            o.genre.as_deref().unwrap_or_default(),
            o.url.as_deref().unwrap_or_default(),
            i32::from(o.is_public),
            o.bitrate_kbps,
            o.content_type
        );
        stream.write_all(headers.as_bytes()).await.map_err(|e| write_error(&e))?;
        self.connection = Some(SourceConnection::new(stream));
        Ok(())
    }

    async fn send_title(&self, song: &str) -> Result<(), SinkError> {
        let o = &self.options;
        let sid = shoutcast_stream_id(&self.options.mount)
            .map(|id| format!("&sid={id}"))
            .unwrap_or_default();
        let query = format!(
            "/admin.cgi?pass={}&mode=updinfo&song={}{sid}",
            url_encode(&o.password),
            url_encode(song)
        );
        let headers = [format!("User-Agent: Mozilla/5.0 (compatible; {})", o.user_agent)];
        accepted(simple_get(&o.host, o.port, &query, &headers, self.timeout).await?)
    }
}

impl StreamSink for ShoutcastSink {
    fn target(&self) -> String {
        let id = shoutcast_stream_id(&self.options.mount)
            .map(|id| format!("/#{id}"))
            .unwrap_or_default();
        format!("shoutcast://{}:{}{id}", self.options.host, self.options.port)
    }

    fn connect(&mut self) -> BoxFuture<'_, Result<(), SinkError>> {
        Box::pin(self.open())
    }

    fn write<'a>(&'a mut self, data: &'a [u8]) -> BoxFuture<'a, Result<(), SinkError>> {
        write_to(self.connection.as_mut(), data)
    }

    fn update_metadata<'a>(&'a self, song: &'a str) -> BoxFuture<'a, Result<(), SinkError>> {
        Box::pin(self.send_title(song))
    }

    fn is_connected(&self) -> bool {
        self.connection.as_ref().is_some_and(SourceConnection::is_open)
    }

    fn closed(&self) -> BoxFuture<'static, String> {
        closed_of(self.connection.as_ref())
    }
}
