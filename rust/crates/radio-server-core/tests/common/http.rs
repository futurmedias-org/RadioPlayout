//! Petit serveur HTTP/1.1 sur la boucle locale, pour les faux services des tests.

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;

#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    /// Chemin tel que recu, encode.
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        let found = self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
        found.map(|(_, value)| value.as_str())
    }

    /// Un parametre decode ; vide s'il n'a pas de valeur.
    pub fn param(&self, name: &str) -> Option<String> {
        let mut pairs = self.query.split('&').map(|p| p.split_once('=').unwrap_or((p, "")));
        pairs.find(|(n, _)| *n == name).map(|(_, value)| unescape(value))
    }

    pub fn has(&self, name: &str) -> bool {
        self.param(name).is_some()
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

pub fn unescape(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        match (first, tail) {
            (b'%', [a, b, after @ ..]) => {
                bytes.push(u8::from_str_radix(std::str::from_utf8(&[*a, *b]).unwrap(), 16).unwrap());
                rest = after;
            }
            _ => {
                bytes.push(*first);
                rest = tail;
            }
        }
    }
    String::from_utf8(bytes).unwrap()
}

#[derive(Debug, Clone, Default)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn status(status: u16) -> Self {
        Response {
            status,
            ..Default::default()
        }
    }

    pub fn text(status: u16, content_type: &str, body: impl Into<String>) -> Self {
        Self::status(status)
            .with("Content-Type", content_type)
            .body(body.into().into_bytes())
    }

    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    pub fn body(mut self, body: Vec<u8>) -> Self {
        self.body = body;
        self
    }
}

pub enum Reply {
    Send(Response),
    /// Reponse envoyee apres ce delai.
    Later(Duration, Response),
    /// Connexion coupee sans reponse.
    Abort,
    /// Rien, tant que le client attend.
    Silence,
}

pub trait Service: Send + Sync + 'static {
    /// Nombre d'octets du corps apres lequel couper la connexion.
    fn abort_after(&self, _head: &Request) -> Option<usize> {
        None
    }

    fn answer(&self, request: Request) -> Reply;
}

impl<F: Fn(Request) -> Reply + Send + Sync + 'static> Service for F {
    fn answer(&self, request: Request) -> Reply {
        self(request)
    }
}

/// Arrete a la destruction.
pub struct HttpServer {
    pub port: u16,
    task: JoinHandle<()>,
}

impl HttpServer {
    pub async fn start(service: Arc<impl Service>) -> Self {
        Self::listen(service, None).await
    }

    /// Certificat de test auto-signe.
    pub async fn start_tls(service: Arc<impl Service>) -> Self {
        let test = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
        #[allow(deprecated, reason = "certificat de test, en local")]
        let provider = tokio_rustls::rustls::crypto::ring::default_provider();
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![test.cert.der().clone()],
                PrivateKeyDer::Pkcs8(test.signing_key.serialize_der().into()),
            )
            .unwrap();
        Self::listen(service, Some(TlsAcceptor::from(Arc::new(config)))).await
    }

    async fn listen(service: Arc<impl Service>, tls: Option<TlsAcceptor>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let (service, tls) = (service.clone(), tls.clone());
                connections.spawn(async move {
                    match tls {
                        None => serve(BufReader::new(socket), &*service).await,
                        Some(tls) => {
                            if let Ok(socket) = tls.accept(socket).await {
                                serve(BufReader::new(socket), &*service).await;
                            }
                        }
                    }
                });
            }
        });
        HttpServer { port, task }
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Les requetes d'une connexion, l'une apres l'autre ; toute erreur la ferme.
async fn serve<S: AsyncRead + AsyncWrite + Unpin>(mut socket: BufReader<S>, service: &impl Service) {
    while let Some(mut request) = read_head(&mut socket).await {
        if request.header("Expect").is_some() && socket.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await.is_err() {
            return;
        }
        assert!(
            request.header("Transfer-Encoding").is_none(),
            "corps par morceaux : taille non annoncee"
        );
        let length: usize = request.header("Content-Length").map_or(0, |l| l.parse().unwrap());
        let limit = service.abort_after(&request).filter(|limit| *limit < length);
        let mut body = vec![0; limit.unwrap_or(length)];
        if socket.read_exact(&mut body).await.is_err() || limit.is_some() {
            return;
        }
        request.body = body;
        let head_only = request.method == "HEAD";
        let response = match service.answer(request) {
            Reply::Send(response) => response,
            Reply::Later(delay, response) => {
                tokio::time::sleep(delay).await;
                response
            }
            Reply::Abort => return,
            Reply::Silence => {
                // Jusqu'a ce que le client s'en aille.
                _ = socket.read_u8().await;
                return;
            }
        };
        let mut head = format!("HTTP/1.1 {} Test\r\n", response.status);
        if !response.headers.iter().any(|(name, _)| *name == "Content-Length") && response.status != 204 {
            head += &format!("Content-Length: {}\r\n", response.body.len());
        }
        for (name, value) in &response.headers {
            head += &format!("{name}: {value}\r\n");
        }
        head += "\r\n";
        let mut bytes = head.into_bytes();
        if !head_only {
            bytes.extend(&response.body);
        }
        if socket.write_all(&bytes).await.is_err() || socket.flush().await.is_err() {
            return;
        }
    }
}

async fn read_head(socket: &mut (impl AsyncBufReadExt + Unpin)) -> Option<Request> {
    let mut line = String::new();
    socket.read_line(&mut line).await.ok().filter(|n| *n > 0)?;
    let mut parts = line.split(' ');
    let (method, target) = (parts.next()?.to_owned(), parts.next()?.to_owned());
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        socket.read_line(&mut line).await.ok().filter(|n| *n > 0)?;
        match line.trim_end().split_once(':') {
            Some((name, value)) => headers.push((name.to_owned(), value.trim().to_owned())),
            None => break,
        }
    }
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    Some(Request {
        method,
        path: path.to_owned(),
        query: query.to_owned(),
        headers,
        body: Vec::new(),
    })
}

/// Un port ou personne n'ecoute.
pub async fn closed_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

/// Attend qu'une condition devienne vraie, dix secondes au plus.
pub async fn eventually(what: &str, mut condition: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if condition() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("jamais arrive : {what}");
}
