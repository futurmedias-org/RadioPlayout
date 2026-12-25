//! Petit serveur HTTP/1.1 local : note chaque requête telle qu'elle sort du client et rend les réponses prévues, dans l'ordre. Le même que celui du programme de référence.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use serde::Deserialize;
use url::Url;

/// Statut 0 = couper sans répondre.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Reply {
    pub status: u16,
    pub body: String,
    #[serde(rename = "Type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub headers: Vec<String>,
}

impl Reply {
    pub fn new(status: u16, body: &str) -> Self {
        Reply {
            status,
            body: body.to_owned(),
            kind: (!body.is_empty()).then(|| "application/json; charset=utf-8".to_owned()),
            headers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Received {
    pub line: String,
    pub headers: Vec<String>,
    pub body: String,
}

impl Received {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find_map(|h| {
            let (n, value) = h.split_once(": ")?;
            n.eq_ignore_ascii_case(name).then_some(value)
        })
    }

    /// Sans ce qui ne compte pas entre deux clients : l'ordre et la casse des en-têtes, le « Accept: */* » que reqwest ajoute toujours (il dit la même chose que son absence), et la longueur
    /// d'un multipart, qui suit celle de la date (vérifiée à la réception).
    pub fn normalized(&self) -> Self {
        let multipart = self.header("Content-Type").is_some_and(|t| t.starts_with("multipart/"));
        // Sous Windows, un JSON indenté a des fins de ligne CR LF, pour .NET comme ici ; les références viennent de Linux.
        let indented = cfg!(windows) && self.body.contains('\n') && !multipart;
        let mut headers: Vec<String> = self
            .headers
            .iter()
            .filter_map(|h| {
                let (name, value) = h.split_once(": ")?;
                let name = name.to_ascii_lowercase();
                match name.as_str() {
                    "accept" if value == "*/*" => None,
                    "content-length" if multipart || indented => Some("content-length: LONGUEUR".to_owned()),
                    _ => Some(format!("{name}: {value}")),
                }
            })
            .collect();
        headers.sort();
        let body = if indented {
            self.body.replace("\r\n", "\n")
        } else {
            self.body.clone()
        };
        Received {
            headers,
            body,
            ..self.clone()
        }
    }
}

#[derive(Default)]
struct Script {
    replies: VecDeque<Reply>,
    received: Vec<Received>,
}

pub struct Recorder {
    port: u16,
    script: Arc<Mutex<Script>>,
}

impl Recorder {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let script = Arc::<Mutex<Script>>::default();
        let shared = script.clone();
        thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let shared = shared.clone();
                thread::spawn(move || drop(serve(&client, port, &shared)));
            }
        });
        Recorder { port, script }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn url(&self) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}/", self.port)).unwrap()
    }

    pub fn script(&self, replies: impl IntoIterator<Item = Reply>) {
        *self.script.lock().unwrap() = Script {
            replies: replies.into_iter().collect(),
            received: Vec::new(),
        };
    }

    pub fn received(&self) -> Vec<Received> {
        self.script.lock().unwrap().received.clone()
    }
}

fn serve(client: &TcpStream, port: u16, script: &Mutex<Script>) -> std::io::Result<()> {
    client.set_nodelay(true)?;
    let mut reader = BufReader::new(client);
    let mut line = String::new();
    while reader.read_line(&mut line)? > 0 {
        let first = std::mem::take(&mut line).trim_end().to_owned();
        let mut headers = Vec::new();
        while reader.read_line(&mut line)? > 0 && line != "\r\n" {
            headers.push(std::mem::take(&mut line).trim_end().to_owned());
        }
        line.clear();
        let mut received = Received {
            line: first,
            headers,
            body: String::new(),
        };
        let body = read_body(&mut reader, &received)?;
        received.body = String::from_utf8(body).unwrap_or_else(|e| e.as_bytes().iter().map(|b| char::from(*b)).collect());
        let reply = {
            let mut script = script.lock().unwrap();
            script.received.push(mask(received, port));
            script.replies.pop_front().unwrap_or_else(|| Reply::new(599, "réponse non prévue"))
        };
        if reply.status == 0 {
            return Ok(());
        }
        let mut answer = format!("HTTP/1.1 {} X\r\n", reply.status);
        if !matches!(reply.status, 204 | 304) {
            answer += &format!("Content-Length: {}\r\n", reply.body.len());
        }
        if let Some(kind) = &reply.kind {
            answer += &format!("Content-Type: {kind}\r\n");
        }
        for header in &reply.headers {
            answer += &format!("{header}\r\n");
        }
        answer += "\r\n";
        let mut writer = client;
        writer.write_all(answer.as_bytes())?;
        writer.write_all(reply.body.as_bytes())?;
    }
    Ok(())
}

fn read_body(reader: &mut impl BufRead, request: &Received) -> std::io::Result<Vec<u8>> {
    let mut all = Vec::new();
    if let Some(length) = request.header("Content-Length") {
        all.resize(length.parse().unwrap(), 0);
        reader.read_exact(&mut all)?;
    } else if request.header("Transfer-Encoding") == Some("chunked") {
        loop {
            let mut size = String::new();
            reader.read_line(&mut size)?;
            let size = usize::from_str_radix(size.trim(), 16).unwrap();
            let mut chunk = vec![0; size + 2];
            reader.read_exact(&mut chunk)?;
            all.extend_from_slice(&chunk[..size]);
            if size == 0 {
                break;
            }
        }
    }
    Ok(all)
}

/// Ce qui change d'une exécution à l'autre : le port, le séparateur multipart, les dates et les jetons tirés sur place.
fn mask(mut request: Received, port: u16) -> Received {
    let host = format!("127.0.0.1:{port}");
    let boundary = request
        .header("Content-Type")
        .and_then(|t| t.split_once("boundary=\""))
        .map(|(_, b)| b.trim_end_matches('"').to_owned());
    let clean = |text: &str| {
        let mut text = text.replace(&host, "HOTE");
        if let Some(boundary) = &boundary {
            text = text.replace(boundary.as_str(), "SEPARATEUR");
        }
        text = mask_value(&text, "\"jobToken\":\"", "JETON");
        mask_value(&text, "\"recordedAtUtc\":\"", "DATE")
    };
    for header in &mut request.headers {
        *header = clean(header);
        if header.to_ascii_lowercase().starts_with("sec-websocket-key: ") {
            "Sec-WebSocket-Key: CLE".clone_into(header);
        }
    }
    request.line = clean(&request.line);
    request.body = clean(&request.body);
    request
}

fn mask_value(text: &str, before: &str, name: &str) -> String {
    let Some(at) = text.find(before).map(|at| at + before.len()) else {
        return text.to_owned();
    };
    let end = text[at..].find('"').map_or(text.len(), |n| at + n);
    format!("{}{name}{}", &text[..at], &text[end..])
}
