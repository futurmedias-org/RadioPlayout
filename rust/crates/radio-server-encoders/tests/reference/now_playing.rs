use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::thread;

use radio_contracts::{DateTime, ItemKind, NowPlayingDto};
use radio_server_encoders::{NowPlayingExporter, NowPlayingOptions, now_playing_formatter};

use crate::common::TempDir;
use crate::common::log::ThreadLines;
use crate::lines::Lines;

fn started() -> DateTime {
    DateTime::utc(2026, 11, 5, 7, 8, 9)
}

#[test]
fn titles_are_formatted_like_the_csharp_version() {
    let mut w = Lines::open("now-playing-format.txt");
    let templates = [
        "{artist} - {title}",
        "{ARTIST} – {Title}",
        "{station} {kind} {duration} {started}",
        "{title}",
        "{artist}{title}{inconnu}",
        "",
        "   ",
        "- {artist} -",
        "À l'antenne : {title} ({artist})",
    ];
    let items = [
        ("Daft Punk", "One More Time", 320_357),
        ("", "Sans artiste", 59_999),
        ("Sans titre", "", 60_000),
        ("", "", 0),
        (" ", " ", -61_000),
        ("{title} & co", "{artist}", 3_600_000),
        ("Édith", "Non, je ne regrette rien", 3_665_000),
        ("- tiret -", "– demi –", 86_399_999),
    ];
    let mut i = 0;
    for template in templates {
        for (artist, title, ms) in items {
            let text = now_playing_formatter::format(template, "RADIO", ItemKind::Music, artist, title, ms, started());
            let key = format!("{i:03}");
            if template.contains("{duration}") && ms >= 3_600_000 {
                // Les heures manquaient.
                let (long, short) = match ms {
                    3_600_000 => (" 1:00:00 ", " 0:00 "),
                    3_665_000 => (" 1:01:05 ", " 1:05 "),
                    _ => (" 23:59:59 ", " 59:59 "),
                };
                assert!(text.contains(long), "{text}");
                w.corrected(&key, &text, text.replace(long, short));
            } else {
                w.add(&key, text.as_str());
            }
            i += 1;
        }
    }

    let station = || Some("Ma radio".to_owned());
    let options = [
        NowPlayingOptions::default(),
        NowPlayingOptions {
            default_display: station(),
            ..Default::default()
        },
        NowPlayingOptions {
            default_display: station(),
            reset_on_other_kinds: true,
            ..Default::default()
        },
        NowPlayingOptions {
            reset_on_other_kinds: true,
            ..Default::default()
        },
        NowPlayingOptions {
            title_format: "{title}".to_owned(),
            default_display: station(),
            kinds: vec![ItemKind::Music, ItemKind::Jingle, ItemKind::Command],
            ..Default::default()
        },
    ];
    for (o, options) in options.iter().enumerate() {
        for &kind in ItemKind::ALL {
            for (artist, title) in [("A", "T"), ("", "")] {
                let text = now_playing_formatter::display(options, "RADIO", kind, artist, title, 1000, started());
                w.add(&format!("affichage {o} {} [{artist}]", kind.value()), text.as_deref());
            }
        }
    }
    w.finish();
}

fn plain() -> NowPlayingDto {
    NowPlayingDto {
        station_id: 7,
        station_code: "RADIO".to_owned(),
        started_at_utc: started(),
        kind: ItemKind::Music,
        title: "Non, je ne regrette rien".to_owned(),
        artist: "Édith Piaf".to_owned(),
        duration_ms: 142_000,
        display: "Édith Piaf - Non, je ne regrette rien".to_owned(),
    }
}

fn special() -> NowPlayingDto {
    NowPlayingDto {
        station_id: -1,
        station_code: "R&\"D\"\t\n\r<é>'".to_owned(),
        started_at_utc: DateTime::from_ticks(started().ticks() + 1_234_567, started().kind()),
        kind: ItemKind::Jingle,
        title: "a<b>&\"c\"'d'\r\ne\nf\tg]]>\rh".to_owned(),
        artist: String::new(),
        duration_ms: 0,
        display: "€ 🎵 a\u{2028}b".to_owned(),
    }
}

fn path(dir: &Path, name: &str) -> Option<String> {
    Some(dir.join(name).to_string_lossy().into_owned())
}

#[tokio::test]
async fn exported_files_and_their_warnings_are_those_of_the_csharp_version() {
    let mut w = Lines::open("now-playing-files.txt");
    let temp = TempDir::new("ref-nowplaying");
    let root = temp.text();
    let control = NowPlayingDto {
        title: "x\u{1}y".to_owned(),
        ..plain()
    };
    let control_in_code = NowPlayingDto {
        station_code: "x\u{1f}y".to_owned(),
        ..plain()
    };
    for (name, np) in [
        ("simple", plain()),
        ("special", special()),
        ("controle", control),
        ("controle code", control_in_code),
    ] {
        let dir = temp.file(name).join("sous-dossier");
        let log = ThreadLines::start();
        let options = NowPlayingOptions {
            text_file: path(&dir, "np.txt"),
            json_file: path(&dir, "np.json"),
            xml_file: path(&dir, "np.xml"),
            ..Default::default()
        };
        NowPlayingExporter::new(options).export(&np).await;
        for file in ["np.txt", "np.json", "np.xml"] {
            let content = std::fs::read(dir.join(file)).ok().map(|b| String::from_utf8(b).unwrap());
            w.add(&format!("{name} {file}"), content.as_deref());
        }
        let mut files: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        w.show(&format!("{name} fichiers"), files.join(" "));
        w.show(&format!("{name} journal"), log.joined().replace(&root, "RACINE"));
    }
    // Chemins impossibles : un fichier a la place du dossier, un dossier a la place du fichier.
    let file = temp.file("fichier");
    std::fs::write(&file, "").unwrap();
    std::fs::create_dir(temp.file("dossier")).unwrap();
    for (name, text_file) in [
        ("dossier impossible", path(&file, "np.txt")),
        ("destination dossier", path(temp.path(), "dossier")),
    ] {
        let log = ThreadLines::start();
        let options = NowPlayingOptions {
            text_file,
            ..Default::default()
        };
        NowPlayingExporter::new(options).export(&plain()).await;
        w.show(&format!("{name} journal"), log.joined().replace(&root, "RACINE"));
    }
    w.finish();
}

/// Un en-tete de plus que .NET, `Accept: */*` ; sa place et la casse des noms ne comptent pas en HTTP.
fn normalised(request: &str) -> String {
    let (head, body) = request.split_once("\r\n\r\n").unwrap();
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap();
    let mut headers: Vec<(String, String)> = lines
        .map(|l| l.split_once(": ").map(|(n, v)| (n.to_ascii_lowercase(), v.to_owned())).unwrap())
        .filter(|(n, v)| !(n == "accept" && v == "*/*"))
        .collect();
    headers.sort_by_key(|(n, _)| ["host", "content-type", "content-length"].iter().position(|k| k == n));
    let headers: Vec<String> = headers.iter().map(|(n, v)| format!("{n}: {v}")).collect();
    format!("{first}\r\n{}\r\n\r\n{body}", headers.join("\r\n"))
        .replace("\r\nhost:", "\r\nHost:")
        .replace("\r\ncontent-type:", "\r\nContent-Type:")
        .replace("\r\ncontent-length:", "\r\nContent-Length:")
}

#[tokio::test]
async fn the_webhook_request_is_that_of_the_csharp_version() {
    let mut w = Lines::open("now-playing-webhook.txt");
    for (name, reply) in [
        ("200", "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"),
        ("204", "HTTP/1.1 204 No Content\r\n\r\n"),
        ("500", "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let server = thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = client.read(&mut buf).unwrap();
                received.extend(&buf[..n]);
                let text: String = received.iter().map(|&b: &u8| char::from(b)).collect();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    continue;
                };
                let length = head.to_ascii_lowercase();
                let length = length.split("\r\n").find_map(|l| l.strip_prefix("content-length: ")).unwrap();
                if body.chars().count() >= length.parse().unwrap() {
                    client.write_all(reply.as_bytes()).unwrap();
                    return text;
                }
            }
        });
        let log = ThreadLines::start();
        let options = NowPlayingOptions {
            webhook_url: Some(format!("http://127.0.0.1:{port}/hook?a=1&b=é")),
            ..Default::default()
        };
        NowPlayingExporter::new(options).export(&special()).await;
        let request = server.join().unwrap();
        w.show(&format!("{name} requête"), normalised(&request).replace(&port, "PORT"));
        w.show(&format!("{name} journal"), log.joined().replace(&port, "PORT"));
    }
    for (name, url) in [
        ("refus", "http://127.0.0.1:9/hook"),
        ("relative", "pas une adresse"),
        ("inconnu", "http://hote.invalid/hook"),
    ] {
        let log = ThreadLines::start();
        let options = NowPlayingOptions {
            webhook_url: Some(url.to_owned()),
            ..Default::default()
        };
        NowPlayingExporter::new(options).export(&plain()).await;
        w.show(&format!("{name} journal"), log.joined());
    }
    w.finish();
}
