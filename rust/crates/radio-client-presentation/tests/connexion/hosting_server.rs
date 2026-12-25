//! Un serveur sur un vrai port local, HTTP et WebSocket : l'adresse d'un poste relie, et une station dont l'antenne tourne ou non.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{Arc, Mutex, MutexGuard},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use radio_contracts::{
    AirLockDto, ApiErrorDto, CategoryDto, CuePointsDto, DateTime, EncoderStatusDto, HealthReportDto, HeartbeatResponse, LoginResponse,
    PlaylistEntryDto, ServerInfoDto, StationStateDto, StationSummaryDto, UserRole, api_error_codes, contract_version,
    station_hosting_states,
};
use url::Url;

use super::{fake_api::user, site::web};

pub const CODE: &str = "TEST-1";

pub struct HostingServer {
    port: u16,
    view: Mutex<View>,
}

pub struct View {
    pub state: &'static str,
    pub reason: Option<&'static str>,
    /// Faux : la station n'est pas dans la liste (desactivee) ; son etat se lit alors par S/state.
    pub listed: bool,
    pub web_socket_accepted: usize,
    pub web_socket_refused: usize,
    log: Vec<String>,
    sockets: Vec<TcpStream>,
    closed: bool,
}

impl HostingServer {
    pub fn start() -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Arc::new(Self {
            port: listener.local_addr().unwrap().port(),
            view: Mutex::new(View {
                state: station_hosting_states::STOPPED,
                reason: Some("station désactivée"),
                listed: true,
                web_socket_accepted: 0,
                web_socket_refused: 0,
                log: Vec::new(),
                sockets: Vec::new(),
                closed: false,
            }),
        });
        let accepting = server.clone();
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                if accepting.view().closed {
                    return;
                }
                let server = accepting.clone();
                std::thread::spawn(move || server.serve(socket.unwrap()));
            }
        });
        server
    }

    pub fn address(&self) -> Url {
        Url::parse(&format!("http://127.0.0.1:{}", self.port)).unwrap()
    }

    pub fn view(&self) -> MutexGuard<'_, View> {
        self.view.lock().unwrap()
    }

    pub fn set(&self, state: &'static str, reason: Option<&'static str>) {
        let mut view = self.view();
        (view.state, view.reason) = (state, reason);
    }

    pub fn count(&self, ends_with: &str) -> usize {
        self.view().log.iter().filter(|path| path.ends_with(ends_with)).count()
    }

    /// La station s'arrete (desactivee) : chaque WebSocket ouvert recoit la fermeture 1001 « station_not_hosted ».
    pub fn stop_station(&self) {
        self.set(station_hosting_states::STOPPED, Some("station désactivée"));
        let reason = api_error_codes::STATION_NOT_HOSTED;
        let close = [&[0x88, 2 + reason.len() as u8][..], &1001_u16.to_be_bytes(), reason.as_bytes()].concat();
        for mut socket in std::mem::take(&mut self.view().sockets) {
            socket.write_all(&close).unwrap();
        }
    }

    /// Le serveur disparait pour de bon.
    pub fn close(&self) {
        let sockets = {
            let mut view = self.view();
            view.closed = true;
            std::mem::take(&mut view.sockets)
        };
        for socket in sockets {
            let _ = socket.shutdown(Shutdown::Both);
        }
        // Reveille l'ecoute, qui se ferme.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }

    fn route(&self, path: &str) -> (u16, String) {
        let view = self.view();
        let (state, on_air) = (view.state, view.state == station_hosting_states::ON_AIR);
        let station = StationSummaryDto {
            id: 1,
            code: CODE.to_owned(),
            name: "Radio Test".to_owned(),
            time_zone: "Europe/Paris".to_owned(),
            is_enabled: true,
            media_count: 12,
            hosted: Some(on_air),
            state: Some(state.to_owned()),
            state_reason: view.reason.filter(|_| !on_air).map(str::to_owned),
            stream_url: on_air.then(|| "https://flux.exemple/test-1".to_owned()),
        };
        let stations: Vec<_> = view.listed.then_some(station).into_iter().collect();
        let refusal = |error: &str, detail: String, code: Option<&str>| {
            let refusal = ApiErrorDto {
                error: error.to_owned(),
                detail: Some(detail),
                code: code.map(str::to_owned),
                ..ApiErrorDto::default()
            };
            (404, web(&refusal))
        };
        let rest = path
            .strip_prefix("/api/stations/TEST-1")
            .or_else(|| path.strip_prefix("/ws/stations/TEST-1").map(|_| "/state"));
        let body = match (path, rest) {
            ("/api/version", _) => web(&ServerInfoDto {
                version: "test".to_owned(),
                contract: contract_version::full(),
                ..ServerInfoDto::default()
            }),
            ("/api/auth/login", _) => web(&LoginResponse {
                token: "jeton-essai".to_owned(),
                expires_utc: DateTime::utc_now().add_ms(12 * 3_600_000),
                user: user(UserRole::Host),
                stations,
                server_contract: contract_version::full(),
                ..LoginResponse::default()
            }),
            ("/api/stations", _) => web(&stations),
            // Donnees de la station : servies qu'elle tourne ou non.
            (_, Some("/categories")) => web(&Vec::<CategoryDto>::new()),
            (_, Some(_)) if !on_air => {
                let words = if state == station_hosting_states::STARTING {
                    "démarrage en cours"
                } else {
                    "arrêtée"
                };
                let reason = view.reason.map(|reason| format!(" — {reason}")).unwrap_or_default();
                return refusal(
                    "station non tenue par ce serveur",
                    format!("{CODE} : {words}{reason}"),
                    Some(api_error_codes::STATION_NOT_HOSTED),
                );
            }
            (_, Some("/state")) => web(&state_on_air()),
            (_, Some("/heartbeat")) => web(&HeartbeatResponse {
                accepted: true,
                server_utc: DateTime::utc_now(),
                lock: AirLockDto::free(1),
                ..HeartbeatResponse::default()
            }),
            (_, Some("/encoders/status")) => web(&Vec::<EncoderStatusDto>::new()),
            (_, Some("/health")) => web(&HealthReportDto::default()),
            _ => return refusal("inconnu", path.to_owned(), None),
        };
        (200, body)
    }

    fn serve(&self, socket: TcpStream) -> Option<()> {
        let mut answers = socket.try_clone().ok()?;
        let mut asks = BufReader::new(socket);
        let mut line = String::new();
        asks.read_line(&mut line).ok()?;
        let path = line.split(' ').nth(1)?.split('?').next()?.to_owned();
        let (mut key, mut length, mut chunked) = (String::new(), 0, false);
        loop {
            let mut header = String::new();
            asks.read_line(&mut header).ok()?;
            let Some((name, value)) = header.trim_end().split_once(": ") else {
                break;
            };
            match name.to_lowercase().as_str() {
                "sec-websocket-key" => value.clone_into(&mut key),
                "content-length" => length = value.parse().ok()?,
                "transfer-encoding" => chunked = true,
                _ => {}
            }
        }
        while chunked {
            let mut size = String::new();
            asks.read_line(&mut size).ok()?;
            let size = usize::from_str_radix(size.trim(), 16).ok()?;
            asks.read_exact(&mut vec![0; size + 2]).ok()?;
            chunked = size > 0;
        }
        asks.read_exact(&mut vec![0; length]).ok()?;

        let (status, body) = self.route(&path);
        let is_web_socket = path.starts_with("/ws/");
        self.view().log.push(path);
        if !is_web_socket || status != 200 {
            self.view().web_socket_refused += usize::from(is_web_socket);
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            return answers.write_all((head + &body).as_bytes()).ok();
        }
        let accept = STANDARD.encode(sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()));
        let head = format!("HTTP/1.1 101 X\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
        let state = format!(r#"{{"type":"state","data":{body}}}"#);
        let size = u16::try_from(state.len()).ok()?.to_be_bytes();
        {
            let mut view = self.view();
            view.web_socket_accepted += 1;
            answers
                .write_all(&[head.as_bytes(), &[0x81, 126], &size, state.as_bytes()].concat())
                .ok()?;
            view.sockets.push(answers);
        }
        // Jusqu'au depart du poste.
        std::io::copy(&mut asks, &mut std::io::sink()).ok().map(drop)
    }
}

fn state_on_air() -> StationStateDto {
    StationStateDto {
        station_id: 1,
        station_code: CODE.to_owned(),
        server_utc: DateTime::utc_now(),
        lock: AirLockDto::free(1),
        server_on_air: true,
        playlist: vec![PlaylistEntryDto {
            id: 1,
            media_item_id: Some(101),
            title: "Titre d'essai".to_owned(),
            artist: "Artiste".to_owned(),
            file_path: "/media/1.mp3".to_owned(),
            duration_ms: 180_000,
            cues: CuePointsDto {
                cue_out_ms: Some(180_000),
                ..CuePointsDto::default()
            },
            ..PlaylistEntryDto::default()
        }],
        current_entry_id: Some(1),
        current_remaining_ms: 150_000,
        current_position_ms: 30_000,
        ..StationStateDto::default()
    }
}

/// L'empreinte que demande l'ouverture d'un WebSocket (RFC 6455) ; rien d'autre dans les tests n'en a besoin.
fn sha1(message: &[u8]) -> [u8; 20] {
    let mut data = message.to_vec();
    data.push(0x80);
    data.resize((data.len() + 8).next_multiple_of(64) - 8, 0);
    data.extend((message.len() as u64 * 8).to_be_bytes());
    let mut state: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    for block in data.as_chunks::<64>().0 {
        let mut words: Vec<u32> = block.as_chunks::<4>().0.iter().map(|word| u32::from_be_bytes(*word)).collect();
        for i in 16..80 {
            words.push((words[i - 3] ^ words[i - 8] ^ words[i - 14] ^ words[i - 16]).rotate_left(1));
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (i, word) in words.into_iter().enumerate() {
            let (f, k) = match i {
                0..20 => ((b & c) | (!b & d), 0x5A82_7999),
                20..40 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..60 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6_u32),
            };
            let next = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(word);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, next);
        }
        for (sum, value) in state.iter_mut().zip([a, b, c, d, e]) {
            *sum = sum.wrapping_add(value);
        }
    }
    let mut digest = [0; 20];
    for (bytes, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *bytes = word.to_be_bytes();
    }
    digest
}
