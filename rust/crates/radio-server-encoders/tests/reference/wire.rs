use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_audio::TimeSpan;
use radio_contracts::{EncoderProfileDto, EncoderSignalSource, MetadataMode, OutputTestResultDto, StreamCodec, StreamServerKind};
use radio_server_encoders::{IcecastSink, ShoutcastSink, SinkError, SinkOptions, StreamSink, USER_AGENT, stream_connection_tester};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::lines::Lines;

const TIMEOUT: Option<TimeSpan> = Some(TimeSpan::from_secs(3));

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

/// Un serveur d'un seul echange : garde ce qu'il recoit, repond ce qu'on lui dit une fois la requete finie, puis ferme (ou non).
struct OneShot {
    port: u16,
    got: Arc<Mutex<Vec<u8>>>,
    done: JoinHandle<()>,
}

type Complete = fn(&str) -> bool;

fn head(request: &str) -> bool {
    request.contains("\r\n\r\n")
}

fn line(request: &str) -> bool {
    request.contains('\n')
}

impl OneShot {
    async fn start(reply: &str, complete: Complete, hold: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let got: Arc<Mutex<Vec<u8>>> = Arc::default();
        let (kept, reply) = (got.clone(), reply.as_bytes().to_vec());
        let done = tokio::spawn(async move {
            let _: io::Result<()> = async {
                let (mut client, _) = listener.accept().await?;
                let mut buf = [0u8; 4096];
                let mut replied = false;
                loop {
                    let n = client.read(&mut buf).await?;
                    if n == 0 {
                        return Ok(());
                    }
                    kept.lock().unwrap().extend(&buf[..n]);
                    let ready = complete(&latin1(&kept.lock().unwrap()));
                    if !replied && ready {
                        replied = true;
                        client.write_all(&reply).await?;
                        if !hold {
                            client.shutdown().await?;
                        }
                    }
                }
            }
            .await;
        });
        OneShot { port, got, done }
    }

    /// Attend la fermeture par le client, puis rend ce qu'il a envoye.
    async fn received(self) -> String {
        self.done.await.unwrap();
        latin1(&self.got.lock().unwrap())
            .replace(&format!(":{}", self.port - 1), ":PORT")
            .replace(&format!(":{}", self.port), ":PORT")
    }
}

fn options(port: i32) -> SinkOptions {
    let text = |t: &str| Some(t.to_owned());
    SinkOptions {
        host: "127.0.0.1".to_owned(),
        port,
        mount: "/live".to_owned(),
        user: "source".to_owned(),
        password: "p@ss:é".to_owned(),
        content_type: "audio/mpeg".to_owned(),
        bitrate_kbps: 128,
        sample_rate: 48000,
        channels: 2,
        stream_name: text("Radio Été"),
        description: text("Une\r\ndescription\nlongue"),
        genre: text("Pop"),
        url: text("https://example.test/?a=b&c"),
        is_public: true,
        user_agent: USER_AGENT.to_owned(),
        metadata_mount: None,
    }
}

fn port_of(port: i32) -> impl Fn(&str) -> String {
    move |text| text.replace(&format!(":{port}"), ":PORT")
}

fn titled(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

#[tokio::test]
async fn icecast_requests_are_byte_for_byte_those_of_the_csharp_version() {
    let mut w = Lines::open("wire-icecast.txt");
    let bare = |port| SinkOptions {
        stream_name: None,
        description: Some(String::new()),
        genre: None,
        url: None,
        is_public: false,
        mount: "live".to_owned(),
        bitrate_kbps: 0,
        content_type: "audio/ogg".to_owned(),
        channels: 1,
        sample_rate: 44100,
        ..options(port)
    };
    for (name, make) in [("complet", &options as &(dyn Fn(i32) -> SinkOptions + Sync)), ("nu", &bare)] {
        let server = OneShot::start("HTTP/1.0 200 OK\r\n\r\n", head, false).await;
        let port = i32::from(server.port);
        let mut sink = IcecastSink::new(make(port), TIMEOUT);
        sink.connect().await.unwrap();
        sink.write(&[1, 2, 3]).await.unwrap();
        w.add(&format!("{name} cible"), port_of(port)(&sink.target()).as_str());
        w.add(&format!("{name} fermeture"), sink.closed().await.as_str());
        w.add(&format!("{name} connecte"), titled(sink.is_connected()));
        drop(sink);
        w.add(name, server.received().await.as_str());
    }
    let public = |port| SinkOptions {
        metadata_mount: Some("public".to_owned()),
        ..options(port)
    };
    let blank = |port| SinkOptions {
        metadata_mount: Some("  ".to_owned()),
        mount: "sans-barre é".to_owned(),
        ..options(port)
    };
    for (name, make, song) in [
        (
            "titre",
            &options as &(dyn Fn(i32) -> SinkOptions + Sync),
            "Beyoncé - Halo & Co / 100% «été» ~*'()!_.-+\"🎵",
        ),
        ("titre mount", &public, "a b"),
        ("titre mount vide", &blank, ""),
    ] {
        let server = OneShot::start("HTTP/1.0 200 OK\r\n\r\nok", head, false).await;
        let sink = IcecastSink::new(make(server.port.into()), TIMEOUT);
        sink.update_metadata(song).await.unwrap();
        w.add(name, server.received().await.as_str());
    }
    w.finish();
}

#[tokio::test]
async fn shoutcast_requests_are_byte_for_byte_those_of_the_csharp_version() {
    let mut w = Lines::open("wire-shoutcast.txt");
    for (name, mount) in [
        ("v1", "/"),
        ("v2", "/3"),
        ("v2 diese", "#12"),
        ("mount zero", "0"),
        ("mount texte", "/live"),
        ("mount espace", " 7 "),
    ] {
        let server = OneShot::start("OK2\r\nicy-caps:11\r\n\r\n", line, false).await;
        let v2 = mount.trim_matches(['/', '#']).trim().parse::<i32>().is_ok_and(|id| id > 0);
        let make = |port: u16| {
            let mut o = SinkOptions {
                mount: mount.to_owned(),
                ..options(port.into())
            };
            if name == "v2 diese" {
                (o.genre, o.url, o.stream_name, o.is_public, o.bitrate_kbps) = (None, None, None, false, 0);
            }
            o
        };
        let port = if v2 { server.port } else { server.port - 1 };
        let mut sink = ShoutcastSink::new(make(port), TIMEOUT);
        sink.connect().await.unwrap();
        w.add(&format!("{name} cible"), port_of(port.into())(&sink.target()).as_str());
        drop(sink);
        w.add(name, server.received().await.as_str());

        let admin = OneShot::start("HTTP/1.0 200 OK\r\n\r\n", head, false).await;
        let sink = ShoutcastSink::new(make(admin.port), TIMEOUT);
        sink.update_metadata("Beyoncé & Co").await.unwrap();
        w.add(&format!("{name} titre"), admin.received().await.as_str());
    }
    w.finish();
}

fn failure(result: Result<(), SinkError>) -> String {
    match result {
        Ok(()) => "ok".to_owned(),
        Err(e @ SinkError::Io(_)) => format!("IOException: {e}"),
        Err(e) => {
            let missing = titled(e.source_missing());
            let SinkError::MetadataRejected { status, body } = &e else {
                unreachable!()
            };
            format!("MetadataRejected {status} missing={missing} <{body}> {e}")
        }
    }
}

const HTTP_REPLIES: [&str; 19] = [
    "",
    "HTTP/1.0 200 OK\r\n\r\n",
    "HTTP/1.1 200\r\n\r\n",
    "HTTP/1.0 401 Unauthorized\r\nWWW-Authenticate: Basic\r\n\r\n",
    "HTTP/1.0 403 Forbidden\r\nContent-Type: text/plain\r\n\r\nMountpoint in use",
    "HTTP/1.0 403 Mountpoint in use\r\n\r\n",
    "HTTP/1.0 403 Forbidden\r\n\r\nContent-type not supported",
    "HTTP/1.0 403 Forbidden\r\n\r\n",
    "HTTP/1.0 404 Not Found\r\n\r\nperdu",
    "HTTP/1.0 500 Erreur é\r\n\r\n  corps é  ",
    "HTTP/1.1 100 Continue\r\n\r\n",
    "ICY 401 Service Unavailable\r\n\r\n",
    "invalid password\r\n",
    "HTTP/1.0 200 OK\n\n",
    "\r\n\r\n",
    "HTTP/1.0 503 x\r\nServer: SHOUTcast/2\r\n\r\n",
    "garbage",
    " 200 ",
    "HTTP/1.0  200 OK\r\n\r\n",
];

const LINE_REPLIES: [&str; 11] = [
    "",
    "OK2\r\nicy-caps:11\r\n\r\n",
    "ok\n",
    "invalid password\r\n",
    "Invalid Password (stream 3)\r\n",
    "ERROR stream already in use\r\n",
    "Stream In Use\r\n",
    "HTTP/1.0 200 OK\r\n\r\n",
    "é\r\n",
    "OK sans fin",
    "\r\n",
];

#[tokio::test]
async fn server_replies_are_read_like_the_csharp_version() {
    let mut w = Lines::open("replies.txt");
    for reply in HTTP_REPLIES {
        let server = OneShot::start(reply, head, false).await;
        let mut sink = IcecastSink::new(options(server.port.into()), TIMEOUT);
        w.show(&format!("icecast <{reply}>"), failure(sink.connect().await));
        let server = OneShot::start(reply, head, false).await;
        let sink = IcecastSink::new(options(server.port.into()), TIMEOUT);
        w.show(&format!("titre <{reply}>"), failure(sink.update_metadata("x").await));
    }
    for body in [
        "Source does not exist",
        "metadata on non-existent source",
        "No Such mount",
        "Unknown Mount /x",
        "autre chose",
    ] {
        let server = OneShot::start(&format!("HTTP/1.0 400 Bad Request\r\n\r\n{body}"), head, false).await;
        let sink = IcecastSink::new(options(server.port.into()), TIMEOUT);
        w.show(&format!("titre corps <{body}>"), failure(sink.update_metadata("x").await));
    }
    for reply in LINE_REPLIES {
        let server = OneShot::start(reply, line, false).await;
        let v2 = SinkOptions {
            mount: "1".to_owned(),
            ..options(server.port.into())
        };
        let mut sink = ShoutcastSink::new(v2, TIMEOUT);
        w.show(&format!("shoutcast <{reply}>"), failure(sink.connect().await));
    }
    w.finish();
}

fn profile(port: i32, kind: StreamServerKind, mount: &str, host: &str) -> EncoderProfileDto {
    EncoderProfileDto {
        id: 1,
        station_id: 1,
        name: "test".to_owned(),
        is_enabled: true,
        server_kind: kind,
        host: host.to_owned(),
        port,
        mount: mount.to_owned(),
        user: "source".to_owned(),
        password: "p@ss:é".to_owned(),
        codec: StreamCodec::Mp3,
        bitrate_kbps: 96,
        sample_rate: 48000,
        channels: 2,
        stream_name: Some("Radio Test".to_owned()),
        description: None,
        genre: None,
        url: None,
        is_public: false,
        metadata_mode: MetadataMode::Off,
        metadata_delay_seconds: 0,
        processor_command: None,
        extra_ffmpeg_args: None,
        metadata_mount: None,
        signal_source: EncoderSignalSource::Processed,
    }
}

fn shown(r: &OutputTestResultDto, port: i32) -> String {
    let detail = r.detail.as_deref().unwrap_or("<null>");
    format!("{} {} | {} | {detail}", titled(r.success), r.outcome, r.message)
        .replace(&format!(":{port}"), ":PORT")
        .replace(&format!("port {port}"), "port PORT")
}

#[tokio::test]
async fn the_connection_test_says_what_the_csharp_version_says() {
    use StreamServerKind::{Icecast2, Shoutcast};
    const HOST: &str = "127.0.0.1";
    let mut w = Lines::open("tester.txt");
    for reply in HTTP_REPLIES {
        let server = OneShot::start(reply, head, false).await;
        let port = i32::from(server.port);
        let r = stream_connection_tester::test(&profile(port, Icecast2, "/live", HOST), TIMEOUT).await;
        let received = server.received().await;
        w.show(&format!("icecast <{reply}>"), shown(&r, port));
        if reply.is_empty() {
            w.show("icecast requete", received);
        }
    }
    for reply in LINE_REPLIES {
        let server = OneShot::start(reply, line, false).await;
        let port = i32::from(server.port);
        let r = stream_connection_tester::test(&profile(port, Shoutcast, "3", HOST), TIMEOUT).await;
        let received = server.received().await;
        w.show(&format!("shoutcast <{reply}>"), shown(&r, port));
        if reply.is_empty() {
            w.show("shoutcast requete", received);
        }
    }
    for mount in ["0", "-3", "/", "", "live", " 7 ", "#2", "7x"] {
        let server = OneShot::start("OK2\r\n", line, false).await;
        let port = i32::from(server.port);
        let direct = stream_connection_tester::test(&profile(port, Shoutcast, mount, HOST), TIMEOUT).await;
        if !direct.success {
            stream_connection_tester::test(&profile(port - 1, Shoutcast, mount, HOST), TIMEOUT).await;
        }
        let place = match mount {
            // Corrige ici : le flux part sur port + 1, la version C# essayait le port de base.
            "0" | "-3" if !direct.success => "port de base",
            _ if direct.success => "port de base",
            _ => "port + 1",
        };
        w.show(
            &format!("shoutcast mount <{mount}>"),
            format!("{place} {}", server.received().await),
        );
    }
    let hold = OneShot::start("", |_| false, true).await;
    let port = i32::from(hold.port);
    let short = Some(TimeSpan::from_millis(600));
    let r = stream_connection_tester::test(&profile(port, Icecast2, "/live", HOST), short).await;
    w.show("muet", shown(&r, port));
    for (name, p) in [
        ("hote vide", profile(8000, Icecast2, "/live", "  ")),
        ("port 0", profile(0, Icecast2, "/live", HOST)),
        ("port 65536", profile(65536, Shoutcast, "/live", HOST)),
        ("mount vide", profile(8000, Icecast2, " ", HOST)),
        ("port + 1 hors borne", profile(65535, Shoutcast, "", HOST)),
        ("dns", profile(8000, Icecast2, "/live", "nom-inexistant.invalid")),
        ("refus", profile(1, Icecast2, "/live", HOST)),
        ("refus shoutcast v1", profile(1, Shoutcast, "", HOST)),
    ] {
        let r = stream_connection_tester::test(&p, Some(TimeSpan::from_secs(5))).await;
        w.show(name, shown(&r, -1));
    }
    for mount in ["live", " live ", "/live ", " /live"] {
        let server = OneShot::start("HTTP/1.0 200 OK\r\n\r\n", head, false).await;
        let port = i32::from(server.port);
        let r = stream_connection_tester::test(&profile(port, Icecast2, mount, HOST), TIMEOUT).await;
        let received = server.received().await;
        let first = received.split('\r').next().unwrap();
        w.show(&format!("icecast mount <{mount}>"), format!("{} {first}", shown(&r, port)));
    }
    w.finish();
}

/// Accepte une connexion source sur `listener` pendant que `sink` se connecte.
async fn accept(listener: &TcpListener, sink: &mut IcecastSink) -> TcpStream {
    let serve = async {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        assert!(client.read(&mut buf).await.unwrap() > 0);
        client.write_all(b"HTTP/1.0 200 OK\r\n\r\n").await.unwrap();
        client
    };
    let (client, connected) = tokio::join!(serve, sink.connect());
    connected.unwrap();
    client
}

#[tokio::test]
async fn network_errors_read_like_the_csharp_version() {
    let mut w = Lines::open("net-errors.txt");
    for (name, host, port) in [
        ("refus", "127.0.0.1", 1),
        ("dns", "nom-inexistant.invalid", 8000),
        ("port trop grand", "127.0.0.1", 70000),
        ("port zero", "127.0.0.1", 0),
        ("hote vide", "", 8000),
    ] {
        let to = SinkOptions {
            host: host.to_owned(),
            ..options(port)
        };
        w.show(name, failure(IcecastSink::new(to, TIMEOUT).connect().await));
    }
    w.show("non connecte", failure(IcecastSink::new(options(1), None).write(&[0]).await));
    let hold = OneShot::start("", |_| false, true).await;
    let mut sink = IcecastSink::new(options(hold.port.into()), Some(TimeSpan::from_millis(400)));
    w.show("reponse muette", failure(sink.connect().await));

    // Reset par le serveur : raison de la fermeture et de l'ecriture.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut sink = IcecastSink::new(options(port.into()), TIMEOUT);
    let client = accept(&listener, &mut sink).await;
    client.set_zero_linger().unwrap(); // fermeture brutale : reset, sans FIN
    drop(client);
    w.show("reset fermeture", sink.closed().await);
    w.show("reset ecriture", failure(sink.write(&[0]).await));
    w.show("reset ecriture 2", failure(sink.write(&[0]).await));
    // Fermeture propre puis ecritures : la premiere part, le noyau repond par un reset, la suite echoue.
    let mut sink = IcecastSink::new(options(port.into()), TIMEOUT);
    drop(accept(&listener, &mut sink).await);
    w.show("fin fermeture", sink.closed().await);
    sink.write(&[0]).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    w.show("fin ecriture 2", failure(sink.write(&[0]).await));
    w.finish();
}
