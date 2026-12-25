//! WebSocket du poste : ce qu'il reçoit du serveur. Pas d'équivalent dans `src/` : ce module tient lieu de `ClientWebSocket`, compression permessage-deflate comprise.
//!
//! Le poste n'envoie que des trames de contrôle (pong, fermeture) : il n'y a pas d'envoi de message.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flate2::{Decompress, FlushDecompress, Status};
use radio_contracts::contract_version;
use reqwest::Upgraded;
use reqwest::header::{CONNECTION, HeaderMap, UPGRADE};
use sha1::{Digest, Sha1};
use tokio::io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::time::{Instant, Interval, MissedTickBehavior, interval_at, timeout};
use url::Url;
use uuid::Uuid;

use super::server_certificate_policy::ServerCertificatePolicy;
use super::transport;

/// Trame envoyée à intervalle régulier pour garder la liaison ouverte à travers les mandataires.
const KEEP_ALIVE: Duration = Duration::from_secs(20);
const CLOSE_LIMIT: Duration = Duration::from_secs(2);
/// Au-delà, le message est refusé : un état complet fait quelques centaines de Ko.
const MAX_MESSAGE: usize = 256 * 1024 * 1024;

const CONTINUATION: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

/// Ouverture refusée ou liaison perdue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebSocketError {
    /// Code HTTP d'un refus d'ouverture (401 : jeton refusé, 404 : antenne absente) ; `None` pour le reste.
    pub status: Option<u16>,
    pub message: String,
}

impl WebSocketError {
    fn new(message: impl Into<String>) -> Self {
        WebSocketError {
            status: None,
            message: message.into(),
        }
    }

    fn lost() -> Self {
        Self::new("The remote party closed the WebSocket connection without completing the close handshake.")
    }
}

impl fmt::Display for WebSocketError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WebSocketError {}

/// Fermeture demandée par le serveur.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CloseReason {
    pub code: Option<u16>,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Text(String),
    Binary(Vec<u8>),
    Close(CloseReason),
}

/// Liaison ouverte. La lâcher la coupe.
pub struct WebSocket {
    reader: ReadHalf<Upgraded>,
    writer: WriteHalf<Upgraded>,
    /// Octets reçus, pas encore lus : l'attente d'une trame peut être abandonnée sans rien perdre.
    received: Vec<u8>,
    message: Vec<u8>,
    message_kind: Option<(u8, bool)>,
    inflater: Option<Inflater>,
    keep_alive: Interval,
    closed: bool,
}

impl fmt::Debug for WebSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WebSocket")
    }
}

impl WebSocket {
    /// Ouvre la liaison (`url` en ws:// ou wss://), sous la même règle de certificat que le REST ; ni cookie ni redirection. Sans délai : l'appelant abandonne le futur.
    pub async fn connect(url: &Url, certificates: Option<Arc<ServerCertificatePolicy>>) -> Result<Self, WebSocketError> {
        let mut http = url.clone();
        http.set_scheme(if url.scheme() == "wss" { "https" } else { "http" })
            .map_err(|()| WebSocketError::new("adresse illisible"))?;
        let key = STANDARD.encode(Uuid::new_v4().as_bytes());
        let failed = |message: String| WebSocketError::new(format!("Unable to connect to the remote server : {message}"));
        let client = transport::net_client(&http, certificates)
            .and_then(|b| b.build().map_err(|e| transport::http_error(&e, &http)))
            .map_err(|e| failed(e.to_string()))?;
        let request = client
            .get(http.clone())
            .header("X-Radio-Contract", contract_version::full())
            .header(CONNECTION, "Upgrade")
            .header(UPGRADE, "websocket")
            .header("Sec-WebSocket-Key", &key)
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Extensions", "permessage-deflate; client_max_window_bits");
        let response = request
            .send()
            .await
            .map_err(|e| failed(transport::http_error(&e, &http).to_string()))?;
        let status = response.status().as_u16();
        if status != 101 {
            return Err(WebSocketError {
                status: Some(status),
                message: format!("The server returned status code '{status}' when status code '101' was expected."),
            });
        }
        let headers = response.headers().clone();
        let expected = STANDARD.encode(Sha1::digest(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11")));
        if header(&headers, "Sec-WebSocket-Accept") != Some(&expected) {
            return Err(WebSocketError::new("The 'Sec-WebSocket-Accept' header value is invalid."));
        }
        let extensions = header(&headers, "Sec-WebSocket-Extensions")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let inflater = extensions.contains("permessage-deflate").then(|| Inflater {
            stream: Decompress::new(false),
            keeps_context: !extensions.contains("server_no_context_takeover"),
        });
        let upgraded = response
            .upgrade()
            .await
            .map_err(|e| failed(transport::http_error(&e, &http).to_string()))?;
        let (reader, writer) = tokio::io::split(upgraded);
        let mut keep_alive = interval_at(Instant::now() + KEEP_ALIVE, KEEP_ALIVE);
        keep_alive.set_missed_tick_behavior(MissedTickBehavior::Delay);
        Ok(WebSocket {
            reader,
            writer,
            received: Vec::new(),
            message: Vec::new(),
            message_kind: None,
            inflater,
            keep_alive,
            closed: false,
        })
    }

    /// Message suivant, entier ; répond aux pings et entretient la liaison en attendant.
    pub async fn receive(&mut self) -> Result<Message, WebSocketError> {
        if self.closed {
            return Err(WebSocketError::lost());
        }
        loop {
            while let Some(frame) = self.take_frame()? {
                if let Some(message) = self.handle(frame).await? {
                    return Ok(message);
                }
            }
            let mut block = [0u8; 16 * 1024];
            let read = tokio::select! {
                read = self.reader.read(&mut block) => read,
                _ = self.keep_alive.tick() => {
                    self.send(PONG, &[]).await?;
                    continue;
                }
            };
            match read {
                Ok(0) | Err(_) => return Err(WebSocketError::lost()),
                Ok(n) => self.received.extend_from_slice(&block[..n]),
            }
        }
    }

    /// Accuse la fermeture demandée par le serveur (il l'attend 2 s) ; une liaison déjà perdue est ignorée.
    pub async fn acknowledge_close(&mut self) {
        let closing = async {
            self.send(CLOSE, &1000u16.to_be_bytes()).await?;
            self.writer.shutdown().await.map_err(|_| WebSocketError::lost())
        };
        if !matches!(timeout(CLOSE_LIMIT, closing).await, Ok(Ok(()))) {
            tracing::debug!("WebSocket : fermeture non accusée");
        }
    }

    async fn handle(&mut self, frame: Frame) -> Result<Option<Message>, WebSocketError> {
        let protocol = |what: &str| WebSocketError::new(format!("The WebSocket received an invalid frame : {what}."));
        match frame.opcode {
            PING => self.send(PONG, &frame.payload).await?,
            PONG => {}
            CLOSE => {
                self.closed = true;
                let reason = match frame.payload.as_slice() {
                    [] => CloseReason::default(),
                    [high, low, text @ ..] => CloseReason {
                        code: Some(u16::from_be_bytes([*high, *low])),
                        description: String::from_utf8_lossy(text).into_owned(),
                    },
                    [_] => return Err(protocol("fermeture d'un octet")),
                };
                return Ok(Some(Message::Close(reason)));
            }
            TEXT | BINARY if self.message_kind.is_none() => {
                if frame.compressed && self.inflater.is_none() {
                    return Err(protocol("compression non négociée"));
                }
                self.message_kind = Some((frame.opcode, frame.compressed));
                self.message = frame.payload;
                return self.finish(frame.last);
            }
            CONTINUATION if self.message_kind.is_some() && !frame.compressed => {
                if self.message.len() + frame.payload.len() > MAX_MESSAGE {
                    return Err(protocol("message trop long"));
                }
                self.message.extend_from_slice(&frame.payload);
                return self.finish(frame.last);
            }
            other => return Err(protocol(&format!("type {other}"))),
        }
        Ok(None)
    }

    /// Fin d'un message : les octets sont décodés d'un coup, un caractère coupé entre deux fragments n'est jamais remplacé par « � ».
    fn finish(&mut self, last: bool) -> Result<Option<Message>, WebSocketError> {
        if !last {
            return Ok(None);
        }
        let mut content = std::mem::take(&mut self.message);
        let Some((kind, compressed)) = self.message_kind.take() else {
            return Ok(None);
        };
        if compressed && let Some(inflater) = &mut self.inflater {
            content = inflater.inflate(content)?;
        }
        Ok(Some(if kind == TEXT {
            Message::Text(
                String::from_utf8(content).map_err(|_| WebSocketError::new("The WebSocket received a text message with invalid UTF-8."))?,
            )
        } else {
            Message::Binary(content)
        }))
    }

    /// Une trame entière en tête des octets reçus.
    fn take_frame(&mut self) -> Result<Option<Frame>, WebSocketError> {
        let [first, second, rest @ ..] = self.received.as_slice() else {
            return Ok(None);
        };
        if first & 0x30 != 0 || second & 0x80 != 0 {
            return Err(WebSocketError::new(
                "The WebSocket received a frame with one or more reserved bits set, or masked.",
            ));
        }
        let (length, header) = match second & 0x7F {
            126 => match rest {
                [a, b, ..] => (u64::from(u16::from_be_bytes([*a, *b])), 4),
                _ => return Ok(None),
            },
            127 => match rest.first_chunk::<8>() {
                Some(bytes) => (u64::from_be_bytes(*bytes), 10),
                None => return Ok(None),
            },
            n => (u64::from(n), 2),
        };
        let length = usize::try_from(length).ok().filter(|n| *n <= MAX_MESSAGE);
        let length = length.ok_or_else(|| WebSocketError::new("The WebSocket received a frame that is too long."))?;
        if self.received.len() < header + length {
            return Ok(None);
        }
        let frame = Frame {
            last: first & 0x80 != 0,
            compressed: first & 0x40 != 0,
            opcode: first & 0x0F,
            payload: self.received[header..header + length].to_vec(),
        };
        self.received.drain(..header + length);
        Ok(Some(frame))
    }

    /// Trame de contrôle (125 octets au plus), masquée comme tout ce qu'envoie un client.
    async fn send(&mut self, opcode: u8, payload: &[u8]) -> Result<(), WebSocketError> {
        let payload = &payload[..payload.len().min(125)];
        let mask = &Uuid::new_v4().into_bytes()[..4];
        let mut frame = vec![0x80 | opcode, 0x80 | payload.len() as u8];
        frame.extend_from_slice(mask);
        frame.extend(payload.iter().zip(mask.iter().cycle()).map(|(b, m)| b ^ m));
        let sent = async {
            self.writer.write_all(&frame).await?;
            self.writer.flush().await
        };
        sent.await.map_err(|_| WebSocketError::lost())
    }
}

struct Frame {
    last: bool,
    compressed: bool,
    opcode: u8,
    payload: Vec<u8>,
}

/// permessage-deflate (RFC 7692), sens serveur vers poste : l'état complet poussé 4 fois par seconde se compresse très bien.
struct Inflater {
    stream: Decompress,
    /// Le serveur continue son dictionnaire d'un message à l'autre.
    keeps_context: bool,
}

impl Inflater {
    fn inflate(&mut self, mut content: Vec<u8>) -> Result<Vec<u8>, WebSocketError> {
        let damaged = || WebSocketError::new("The WebSocket received a compressed message that cannot be read.");
        // Fin de bloc que l'expéditeur retire (RFC 7692, 7.2.2).
        content.extend_from_slice(&[0, 0, 0xFF, 0xFF]);
        if !self.keeps_context {
            self.stream.reset(false);
        }
        let mut out = Vec::with_capacity(content.len() * 4);
        let start = self.stream.total_in();
        loop {
            let read = (self.stream.total_in() - start) as usize;
            if out.len() == out.capacity() {
                out.reserve(out.capacity().max(4096));
            }
            let status = self
                .stream
                .decompress_vec(&content[read..], &mut out, FlushDecompress::Sync)
                .map_err(|_| damaged())?;
            let all_read = (self.stream.total_in() - start) as usize == content.len();
            if out.len() > MAX_MESSAGE {
                return Err(damaged());
            }
            match status {
                Status::StreamEnd => {
                    self.stream.reset(false);
                    return Ok(out);
                }
                // Tout est lu et la sortie n'est pas pleine : le message est complet.
                Status::Ok | Status::BufError if all_read && out.len() < out.capacity() => return Ok(out),
                Status::Ok | Status::BufError if out.len() == out.capacity() => {}
                Status::Ok => {}
                Status::BufError => return Err(damaged()),
            }
        }
    }
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}
