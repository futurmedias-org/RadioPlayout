//! Client WebSocket minimal : la poignee de main et les trames telles que le test les ecrit.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::wire::{self, Answer};

pub struct WsClient {
    stream: TcpStream,
    pub answer: Answer,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Message {
    Text(String),
    Close(Option<u16>, String),
    /// Connexion fermee sans prevenir.
    Gone,
}

impl WsClient {
    /// Ouvre ; une reponse autre que 101 est rendue telle quelle.
    pub async fn open(port: u16, target: &str, headers: &[(&str, &str)]) -> Result<Self, Answer> {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut request = format!(
            "GET {target} HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {}\r\n",
            STANDARD.encode(b"seize octets ici")
        );
        for (name, value) in headers {
            request += &format!("{name}: {value}\r\n");
        }
        stream.write_all((request + "\r\n").as_bytes()).await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            match stream.read_u8().await {
                Ok(byte) => head.push(byte),
                Err(e) => panic!("connexion fermee pendant la poignee de main : {e}"),
            }
        }
        let mut answer = wire::parse(&head, true);
        if answer.status == 101 {
            return Ok(WsClient { stream, answer });
        }
        let length = answer.header("content-length").and_then(|l| l.parse().ok()).unwrap_or(0);
        answer.body = vec![0; length];
        stream.read_exact(&mut answer.body).await.unwrap();
        Err(answer)
    }

    async fn frame(&mut self, code: u8, content: &[u8]) {
        const MASK: [u8; 4] = [7, 77, 177, 27];
        let mut frame = vec![0x80 | code];
        match content.len() {
            n if n < 126 => frame.push(0x80 | n as u8),
            n => {
                frame.push(0x80 | 126);
                frame.extend((n as u16).to_be_bytes());
            }
        }
        frame.extend(MASK);
        frame.extend(content.iter().zip(MASK.iter().cycle()).map(|(b, m)| b ^ m));
        // Le serveur a pu couper : la lecture suivante le dira.
        _ = self.stream.write_all(&frame).await;
    }

    pub async fn send(&mut self, text: &str) {
        self.frame(1, text.as_bytes()).await;
    }

    pub async fn close(&mut self) {
        self.frame(8, &1000u16.to_be_bytes()).await;
    }

    async fn read(&mut self) -> std::io::Result<Message> {
        let mut text = Vec::new();
        loop {
            let [first, second] = [self.stream.read_u8().await?, self.stream.read_u8().await?];
            let length = match second & 0x7f {
                126 => u64::from(self.stream.read_u16().await?),
                127 => self.stream.read_u64().await?,
                n => u64::from(n),
            };
            let mut content = vec![0; length as usize];
            self.stream.read_exact(&mut content).await?;
            match first & 0x0f {
                0..=2 => {
                    text.extend(content);
                    if first & 0x80 != 0 {
                        return Ok(Message::Text(String::from_utf8(text).unwrap()));
                    }
                }
                8 => {
                    let code = content.first_chunk().map(|c| u16::from_be_bytes(*c));
                    let reason = content.get(2..).unwrap_or_default();
                    return Ok(Message::Close(code, String::from_utf8_lossy(reason).into_owned()));
                }
                9 => self.frame(10, &content).await,
                _ => {}
            }
        }
    }

    /// Prochain message ; les pings recoivent leur reponse.
    pub async fn next(&mut self) -> Message {
        let read = tokio::time::timeout(std::time::Duration::from_secs(30), self.read());
        read.await.expect("aucun message en 30 s").unwrap_or(Message::Gone)
    }
}
