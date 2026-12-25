use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, TcpListener as StdListener};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};

use radio_audio::TimeSpan;
use radio_contracts::{DateTime, text};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

use crate::support::{Event, ascii, basic, latin1, lock, unescape_data};

/// Une requete recue par un mini-serveur (diagnostic, tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceivedRequest {
    pub at_utc: DateTime,
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
}

impl ReceivedRequest {
    /// En-tete, casse du nom indifferente.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| text::eq_ignore_case(n, name))
            .map(|(_, value)| value.as_str())
    }
}

/// Mini serveur Icecast 2 : accepte SOURCE / PUT avec authentification Basic, compte les octets recus, repond a /admin/metadata. Sert a tester un
/// encodeur sans Icecast (tests, commande `encoder listen`, preproduction). Ce n'est pas un serveur de diffusion : il n'a pas d'auditeurs.
/// N'ecoute que sur la machine locale. L'abandonner l'arrete.
pub struct MiniIcecastServer {
    core: Arc<Icecast>,
}

struct Icecast {
    port: AtomicU16,
    authorization: String,
    stop: CancellationToken,
    bytes: AtomicI64,
    source_connections: AtomicI32,
    requests: Mutex<Vec<ReceivedRequest>>,
    metadata: Mutex<Vec<String>>,
    last_content_type: Mutex<Option<String>>,
    last_mount: Mutex<Option<String>>,
    first_bytes: Mutex<Vec<u8>>,
    reject_all: AtomicBool,
    refuse_busy_mount: AtomicBool,
    reject_metadata_without_source: AtomicBool,
    source_timeout: Mutex<Option<TimeSpan>>,
    /// Une source par point de montage : numero de la connexion qui le tient.
    busy_mounts: Mutex<HashMap<String, i32>>,
    live_mounts: Mutex<HashMap<String, i32>>,
    sources: Mutex<Vec<CancellationToken>>,
    log: Event<str>,
}

impl MiniIcecastServer {
    /// `port` 0 : choisi par le systeme au demarrage.
    pub fn new(port: u16, user: &str, password: &str) -> Self {
        MiniIcecastServer {
            core: Arc::new(Icecast {
                port: AtomicU16::new(port),
                authorization: format!("Basic {}", basic(user, password)),
                stop: CancellationToken::new(),
                bytes: AtomicI64::new(0),
                source_connections: AtomicI32::new(0),
                requests: Mutex::default(),
                metadata: Mutex::default(),
                last_content_type: Mutex::default(),
                last_mount: Mutex::default(),
                first_bytes: Mutex::default(),
                reject_all: AtomicBool::new(false),
                refuse_busy_mount: AtomicBool::new(false),
                reject_metadata_without_source: AtomicBool::new(false),
                source_timeout: Mutex::new(None),
                busy_mounts: Mutex::default(),
                live_mounts: Mutex::default(),
                sources: Mutex::default(),
                log: Event::new(),
            }),
        }
    }

    /// Ecoute ; a appeler dans un runtime tokio.
    pub fn start(&self) -> io::Result<()> {
        let core = Arc::clone(&self.core);
        let listener = listen(core.port.load(Ordering::Acquire))?;
        core.port.store(listener.local_addr()?.port(), Ordering::Release);
        let stop = core.stop.clone();
        tokio::spawn(accept(listener, stop, move |client| {
            let core = Arc::clone(&core);
            async move { core.handle(client).await }
        }));
        Ok(())
    }

    pub fn port(&self) -> u16 {
        self.core.port.load(Ordering::Acquire)
    }

    pub fn bytes_received(&self) -> i64 {
        self.core.bytes.load(Ordering::Acquire)
    }

    pub fn source_connections(&self) -> i32 {
        self.core.source_connections.load(Ordering::Acquire)
    }

    pub fn requests(&self) -> Vec<ReceivedRequest> {
        lock(&self.core.requests).clone()
    }

    /// Titres recus, dans l'ordre.
    pub fn metadata(&self) -> Vec<String> {
        lock(&self.core.metadata).clone()
    }

    pub fn last_content_type(&self) -> Option<String> {
        lock(&self.core.last_content_type).clone()
    }

    pub fn last_mount(&self) -> Option<String> {
        lock(&self.core.last_mount).clone()
    }

    /// Premiers octets recus du dernier flux (verification du format), 64 au plus.
    pub fn first_bytes(&self) -> Vec<u8> {
        lock(&self.core.first_bytes).clone()
    }

    pub fn set_reject_all(&self, value: bool) {
        self.core.reject_all.store(value, Ordering::Release);
    }

    /// Comme un vrai Icecast : une seule source par point de montage, la seconde recoit « 403 Mountpoint in use ».
    pub fn set_refuse_busy_mount(&self, value: bool) {
        self.core.refuse_busy_mount.store(value, Ordering::Release);
    }

    /// Comme le source-timeout d'Icecast (10 s par defaut chez lui) : une source qui n'envoie rien pendant ce delai est deconnectee
    /// (« Disconnecting source due to socket timeout ») et son mount disparait. `None` = jamais.
    pub fn set_source_timeout(&self, value: Option<TimeSpan>) {
        *lock(&self.core.source_timeout) = value;
    }

    /// Comme Icecast : un titre pour un mount sans source recoit « 400 Source does not exist » (« metadata on non-existent source »).
    pub fn set_reject_metadata_without_source(&self, value: bool) {
        self.core.reject_metadata_without_source.store(value, Ordering::Release);
    }

    pub fn on_log(&self, handler: impl Fn(&str) + Send + Sync + 'static) {
        self.core.log.subscribe(handler);
    }

    /// Oublie les sources (mounts inconnus pour les titres) sans fermer leurs connexions : un serveur qui a perdu la source sans le dire.
    pub fn forget_sources(&self) {
        lock(&self.core.live_mounts).clear();
    }

    /// Points de montage tenus par une source connectee en ce moment.
    pub fn live_mounts(&self) -> Vec<String> {
        lock(&self.core.live_mounts).keys().cloned().collect()
    }

    /// Coupe toutes les sources connectees (simule un redemarrage du serveur).
    pub fn drop_sources(&self) {
        for source in std::mem::take(&mut *lock(&self.core.sources)) {
            source.cancel();
        }
    }
}

impl Drop for MiniIcecastServer {
    fn drop(&mut self) {
        self.core.stop.cancel();
    }
}

impl Icecast {
    async fn handle(&self, mut stream: TcpStream) -> io::Result<()> {
        let head = read_headers(&mut stream).await?;
        let mut lines = head.split('\n').map(|l| l.trim_end_matches('\r'));
        let mut first = lines.next().unwrap_or_default().split(' ');
        let (Some(method), Some(path)) = (first.next(), first.next()) else {
            return Ok(());
        };
        let request = ReceivedRequest {
            at_utc: DateTime::utc_now(),
            method: method.to_owned(),
            path: path.to_owned(),
            headers: lines
                .filter_map(|l| l.split_once(':'))
                .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
                .collect(),
        };
        lock(&self.requests).push(request.clone());
        let authorized = request.header("Authorization") == Some(self.authorization.as_str());
        self.log
            .raise(&format!("{method} {path} auth={}", if authorized { "ok" } else { "refusee" }));

        if matches!(method, "SOURCE" | "PUT") {
            if !authorized || self.reject_all.load(Ordering::Acquire) {
                let refusal = "HTTP/1.0 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"Icecast2 Server\"\r\n\r\n";
                return write(&mut stream, refusal).await;
            }
            if self.refuse_busy_mount.load(Ordering::Acquire) && lock(&self.busy_mounts).contains_key(path) {
                return write(
                    &mut stream,
                    "HTTP/1.0 403 Forbidden\r\nContent-Type: text/plain\r\n\r\nMountpoint in use",
                )
                .await;
            }
            return self.source(stream, &request).await;
        }
        if method == "GET" && path.starts_with("/admin/metadata") {
            if !authorized {
                return write(&mut stream, "HTTP/1.0 401 Unauthorized\r\n\r\n").await;
            }
            let mount = query_value(path, "mount");
            let live = mount.as_ref().is_some_and(|m| lock(&self.live_mounts).contains_key(m));
            if self.reject_metadata_without_source.load(Ordering::Acquire) && !live {
                self.log
                    .raise(&format!("metadata on non-existent source {}", mount.unwrap_or_default()));
                let refusal = "HTTP/1.0 400 Bad Request\r\nContent-Type: text/xml\r\n\r\n<?xml version=\"1.0\"?><iceresponse><message>Source does not exist</message><return>0</return></iceresponse>";
                return write(&mut stream, refusal).await;
            }
            lock(&self.metadata).extend(query_value(path, "song"));
            let accepted = "HTTP/1.0 200 OK\r\nContent-Type: text/xml\r\n\r\n<?xml version=\"1.0\"?><iceresponse><message>Metadata update successful</message><return>1</return></iceresponse>";
            return write(&mut stream, accepted).await;
        }
        write(&mut stream, "HTTP/1.0 404 Not Found\r\n\r\n").await
    }

    async fn source(&self, stream: TcpStream, request: &ReceivedRequest) -> io::Result<()> {
        let id = self.source_connections.fetch_add(1, Ordering::AcqRel) + 1;
        let dropped = CancellationToken::new();
        lock(&self.sources).push(dropped.clone());
        *lock(&self.last_content_type) = request.header("Content-Type").map(str::to_owned);
        *lock(&self.last_mount) = Some(request.path.clone());
        lock(&self.busy_mounts).insert(request.path.clone(), id);
        lock(&self.live_mounts).insert(request.path.clone(), id);
        let _released = Released {
            server: self,
            path: &request.path,
            id,
        };
        tokio::select! {
            () = dropped.cancelled() => Ok(()),
            ended = self.receive(stream, request) => ended,
        }
    }

    async fn receive(&self, mut stream: TcpStream, request: &ReceivedRequest) -> io::Result<()> {
        let expects = request
            .header("Expect")
            .is_some_and(|e| e.to_ascii_lowercase().contains("100-continue"));
        write(
            &mut stream,
            if expects {
                "HTTP/1.1 100 Continue\r\n\r\n"
            } else {
                "HTTP/1.0 200 OK\r\n\r\n"
            },
        )
        .await?;
        let mut buf = vec![0u8; 16 * 1024];
        let mut first = true;
        loop {
            let timeout = *lock(&self.source_timeout);
            let n = match timeout {
                Some(timeout) => match tokio::time::timeout(timeout.to_duration(), stream.read(&mut buf)).await {
                    Ok(n) => n?,
                    Err(_) => {
                        self.log.raise(&format!("source {} : socket timeout, deconnexion", request.path));
                        return Ok(());
                    }
                },
                None => stream.read(&mut buf).await?,
            };
            if n == 0 {
                return Ok(());
            }
            if first {
                *lock(&self.first_bytes) = buf[..n.min(64)].to_vec();
                first = false;
            }
            self.bytes.fetch_add(n as i64, Ordering::AcqRel);
        }
    }
}

/// Rend le point de montage a la fin de la source, s'il est encore le sien.
struct Released<'a> {
    server: &'a Icecast,
    path: &'a str,
    id: i32,
}

impl Drop for Released<'_> {
    fn drop(&mut self) {
        for mounts in [&self.server.busy_mounts, &self.server.live_mounts] {
            let mut mounts = lock(mounts);
            if mounts.get(self.path) == Some(&self.id) {
                mounts.remove(self.path);
            }
        }
    }
}

/// Mini serveur SHOUTcast v1 : port de base pour /admin.cgi, port + 1 pour la source (mot de passe, OK2, en-tetes icy-*). L'abandonner l'arrete.
pub struct MiniShoutcastServer {
    core: Arc<Shoutcast>,
}

struct Shoutcast {
    port: u16,
    password: String,
    stop: CancellationToken,
    bytes: AtomicI64,
    source_connections: AtomicI32,
    metadata: Mutex<Vec<String>>,
    icy_headers: Mutex<Vec<(String, String)>>,
}

impl MiniShoutcastServer {
    pub fn new(base_port: u16, password: &str) -> Self {
        MiniShoutcastServer {
            core: Arc::new(Shoutcast {
                port: base_port,
                password: password.to_owned(),
                stop: CancellationToken::new(),
                bytes: AtomicI64::new(0),
                source_connections: AtomicI32::new(0),
                metadata: Mutex::default(),
                icy_headers: Mutex::default(),
            }),
        }
    }

    /// Ecoute ; a appeler dans un runtime tokio.
    pub fn start(&self) -> io::Result<()> {
        let (admin, source) = (listen(self.core.port)?, listen(self.core.port + 1)?);
        let core = Arc::clone(&self.core);
        tokio::spawn(accept(admin, self.core.stop.clone(), move |client| {
            let core = Arc::clone(&core);
            async move { core.handle_admin(client).await }
        }));
        let core = Arc::clone(&self.core);
        tokio::spawn(accept(source, self.core.stop.clone(), move |client| {
            let core = Arc::clone(&core);
            async move { core.handle_source(client).await }
        }));
        Ok(())
    }

    pub fn port(&self) -> u16 {
        self.core.port
    }

    pub fn bytes_received(&self) -> i64 {
        self.core.bytes.load(Ordering::Acquire)
    }

    pub fn source_connections(&self) -> i32 {
        self.core.source_connections.load(Ordering::Acquire)
    }

    /// Titres recus, dans l'ordre.
    pub fn metadata(&self) -> Vec<String> {
        lock(&self.core.metadata).clone()
    }

    /// Dernier en-tete icy-* recu sous ce nom, casse indifferente.
    pub fn icy_header(&self, name: &str) -> Option<String> {
        let headers = lock(&self.core.icy_headers);
        headers
            .iter()
            .rev()
            .find(|(n, _)| text::eq_ignore_case(n, name))
            .map(|(_, value)| value.clone())
    }
}

impl Drop for MiniShoutcastServer {
    fn drop(&mut self) {
        self.core.stop.cancel();
    }
}

impl Shoutcast {
    async fn handle_source(&self, mut stream: TcpStream) -> io::Result<()> {
        let login = read_line(&mut stream).await?;
        if login.split(':').next() != Some(self.password.as_str()) {
            return write(&mut stream, "invalid password\r\n").await;
        }
        write(&mut stream, "OK2\r\nicy-caps:11\r\n\r\n").await?;
        let head = read_headers(&mut stream).await?;
        let headers = head.split('\n').filter_map(|l| l.trim_end_matches('\r').split_once(':'));
        lock(&self.icy_headers).extend(headers.map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned())));
        self.source_connections.fetch_add(1, Ordering::AcqRel);
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            match stream.read(&mut buf).await? {
                0 => return Ok(()),
                n => self.bytes.fetch_add(n as i64, Ordering::AcqRel),
            };
        }
    }

    async fn handle_admin(&self, mut stream: TcpStream) -> io::Result<()> {
        let head = read_headers(&mut stream).await?;
        let path = head.split('\n').next().and_then(|line| line.split(' ').nth(1)).unwrap_or_default();
        let ok = path.starts_with("/admin.cgi")
            && query_value(path, "pass").as_ref() == Some(&self.password)
            && query_value(path, "mode").as_deref() == Some("updinfo");
        if ok {
            lock(&self.metadata).extend(query_value(path, "song"));
        }
        write(
            &mut stream,
            if ok {
                "HTTP/1.0 200 OK\r\n\r\nUpdated"
            } else {
                "HTTP/1.0 401 Unauthorized\r\n\r\n"
            },
        )
        .await
    }
}

fn listen(port: u16) -> io::Result<TcpListener> {
    let listener = StdListener::bind((Ipv4Addr::LOCALHOST, port))?;
    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

async fn accept<F>(listener: TcpListener, stop: CancellationToken, handler: impl Fn(TcpStream) -> F)
where
    F: Future<Output = io::Result<()>> + Send + 'static,
{
    loop {
        let client = tokio::select! {
            () = stop.cancelled() => return,
            client = listener.accept() => client,
        };
        let Ok((client, _)) = client else { return };
        let (handling, stop) = (handler(client), stop.clone());
        tokio::spawn(async move {
            tokio::select! {
                () = stop.cancelled() => {}
                // Client parti en cours de route : rien a faire.
                ended = handling => drop(ended),
            }
        });
    }
}

/// Valeur d'un parametre de l'adresse.
fn query_value(path: &str, name: &str) -> Option<String> {
    let (_, query) = path.split_once('?')?;
    let value = query.split('&').filter_map(|p| p.split_once('=')).find(|(n, _)| *n == name)?.1;
    Some(unescape_data(&value.replace('+', " ")))
}

async fn write(stream: &mut TcpStream, text: &str) -> io::Result<()> {
    stream.write_all(&ascii(text)).await
}

async fn read_headers(stream: &mut TcpStream) -> io::Result<String> {
    let mut head = Vec::new();
    let mut byte = [0u8];
    while head.len() < 32 * 1024 && !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).await? == 0 {
            break;
        }
        head.push(byte[0]);
    }
    Ok(latin1(&head))
}

async fn read_line(stream: &mut TcpStream) -> io::Result<String> {
    let mut line = Vec::new();
    let mut byte = [0u8];
    while line.len() < 1024 {
        if stream.read(&mut byte).await? == 0 || byte[0] == b'\n' {
            break;
        }
        if byte[0] != b'\r' {
            line.push(byte[0]);
        }
    }
    Ok(latin1(&line))
}
