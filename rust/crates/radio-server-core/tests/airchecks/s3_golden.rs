//! Memes requetes, signatures et textes d'erreur que le vrai AWSSDK.S3 regle comme le serveur C#.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};

use radio_contracts::DateTime;
use radio_server_core::airchecks::{AircheckS3Settings, AircheckStoreError, LocalFingerprint, S3ObjectStore, SendError, Signer};
use regex::Regex;
use reqwest::Client;
use tokio::io::AsyncReadExt;

use crate::common::fake_s3::{ACCESS_KEY, FakeS3, Received, SECRET_KEY};
use crate::common::http::{HttpServer, Reply, Request, Response, closed_port};
use crate::common::{TempDir, assert_golden, golden};

const FIXED: &str = "piges/RADIO/2026-09-23/21.mp3";

type Line = (String, Option<String>);

fn part_size() -> u64 {
    S3ObjectStore::PART_SIZE as u64
}

fn bytes(count: usize, of: impl Fn(usize) -> usize) -> Vec<u8> {
    (0..count).map(|i| of(i) as u8).collect()
}

/// Ce que ni la signature ni le service ne regardent, et ce qui change a chaque requete.
fn describe(received: &Received, port: u16) -> String {
    static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new("[0-9a-f]{32}\\.txt").unwrap());
    static ABANDONED: LazyLock<Regex> = LazyLock::new(|| Regex::new("abandon-[0-9a-f]{32}").unwrap());
    static HASHES: LazyLock<Regex> = LazyLock::new(|| Regex::new("(content-md5|x-amz-content-sha256): ([^ |]+)").unwrap());
    let ignored = ["user-agent", "accept", "x-amz-date", "authorization"];
    let mut headers: Vec<String> = received
        .headers
        .lines()
        .filter_map(|line| {
            let (name, value) = line.split_once(": ").unwrap();
            let name = name.to_lowercase();
            (!ignored.contains(&name.as_str())).then(|| format!("{name}: {value}"))
        })
        .collect();
    headers.sort();
    let query = if received.query.is_empty() {
        String::new()
    } else {
        format!("?{}", received.query)
    };
    let text = format!(
        "{} {}{query} [{}] {}",
        received.method,
        received.path,
        received.bytes,
        headers.join(" | ")
    );
    let text = text.replace(&format!(":{port}"), ":PORT");
    let text = ABANDONED.replace(&text, "ABANDON").into_owned();
    if !KEY.is_match(&text) {
        return text;
    }
    let text = HASHES.replace_all(&text, |found: &regex::Captures| {
        let value = if &found[2] == "UNSIGNED-PAYLOAD" { &found[2] } else { "EMPREINTE" };
        format!("{}: {value}", &found[1])
    });
    KEY.replace(&text, "ESSAI.txt").into_owned()
}

#[tokio::test]
async fn the_requests_have_the_form_of_the_sdk() {
    let dir = TempDir::new("s3-forme");
    let small = dir.write("small.mp3", bytes(1000, |i| i * 7));
    let threshold = S3ObjectStore::MULTIPART_THRESHOLD as usize;
    let large = dir.write("large.mp3", bytes(threshold + 1000, |i| i * 7 % 251));
    let mut got: Vec<Line> = Vec::new();
    for tls in [false, true] {
        let s3 = if tls { FakeS3::start_tls().await } else { FakeS3::start().await };
        let (settings, http) = if tls {
            let client = Client::builder()
                .no_gzip()
                .no_brotli()
                .no_deflate()
                .danger_accept_invalid_certs(true)
                .resolve("s3.service.test", ([127, 0, 0, 1], s3.port()).into())
                .build()
                .unwrap();
            let settings = AircheckS3Settings {
                endpoint: "https://s3.service.test".into(),
                ..s3.settings()
            };
            (settings, Some(client))
        } else {
            (s3.settings(), None)
        };
        let store = S3ObjectStore::new(&settings, http.clone()).unwrap();
        let plain = LocalFingerprint::compute(&small, part_size()).await.unwrap();
        store.upload(FIXED, &small, &plain, "audio/mpeg", None).await.unwrap();
        store.head(FIXED).await.unwrap().unwrap();
        drop(store.open_read(FIXED, 5).await.unwrap());
        s3.state().list_page_size = 1;
        s3.put("piges/RADIO/2026-09-23/22.mp3", vec![0; 3]);
        assert_eq!(store.list("piges/RADIO/").await.unwrap().len(), 2);
        store.delete(FIXED).await.unwrap();
        let parts = LocalFingerprint::compute(&large, part_size()).await.unwrap();
        store.upload(FIXED, &large, &parts, "audio/mpeg", None).await.unwrap();
        s3.abandon_upload("piges/RADIO/2026-01-01/01.mp3", DateTime::utc(2026, 1, 1, 0, 0, 0));
        assert_eq!(
            store.abort_stale_uploads("piges/RADIO/", DateTime::utc(2026, 6, 1, 0, 0, 0)).await,
            1
        );
        S3ObjectStore::test(&settings, http).await;
        let name = if tls { "https" } else { "http" };
        for (i, received) in s3.requests().iter().enumerate() {
            got.push((format!("{name} {:02}", i + 1), Some(describe(received, s3.port()))));
        }
    }
    for (key, _) in golden("s3-requests.txt").iter().filter(|(k, _)| k.starts_with("adresse ")) {
        let mut words = key.split(' ').skip(1);
        let (endpoint, bucket, style) = (words.next().unwrap(), words.next().unwrap(), words.next().unwrap());
        let settings = AircheckS3Settings {
            endpoint: endpoint.into(),
            bucket: bucket.into(),
            access_key: "a".into(),
            secret_key: "b".into(),
            path_style: style == "chemin",
            ..Default::default()
        };
        let store = S3ObjectStore::new(&settings, None).unwrap();
        got.push((key.clone(), Some(format!("HEAD {}", store.address(FIXED)))));
    }
    // « Expect: 100-continue » : une attente du SDK, sans effet sur ce qui est ecrit.
    let expected: Vec<Line> = golden("s3-requests.txt")
        .into_iter()
        .map(|(key, value)| (key, value.map(|v| v.replace("expect: 100-continue | ", ""))))
        .collect();
    assert_golden(&expected, &got);
}

#[test]
fn the_signatures_are_those_of_the_sdk() {
    let signer = Signer::new(ACCESS_KEY, SECRET_KEY, "test-region-1");
    let requests = golden("s3-signatures.txt");
    assert!(requests.len() > 30);
    for (method, text) in requests {
        let text = text.unwrap();
        let mut lines = text.split('\n');
        let (path, query) = (lines.next().unwrap(), lines.next().unwrap().trim_start_matches('?'));
        let headers: Vec<(String, &str)> = lines
            .map(|l| l.split_once(": ").unwrap())
            .map(|(name, value)| (name.to_lowercase(), value))
            .collect();
        let header = |name: &str| headers.iter().find(|(n, _)| n == name).unwrap().1;
        let authorization = header("authorization");
        let signed = authorization.split("SignedHeaders=").nth(1).unwrap().split(',').next().unwrap();
        let signed: Vec<(&str, &str)> = signed.split(';').map(|name| (name, header(name))).collect();
        let pairs: Vec<(String, String)> = query
            .split('&')
            .filter(|p| !p.is_empty())
            .map(|p| p.split_once('=').unwrap_or((p, "")))
            .map(|(name, value)| (name.to_owned(), crate::common::http::unescape(value)))
            .collect();
        let pairs: Vec<(&str, &str)> = pairs.iter().map(|(n, v)| (n.as_str(), v.as_str())).collect();
        let at = chrono::NaiveDateTime::parse_from_str(header("x-amz-date"), "%Y%m%dT%H%M%SZ").unwrap();
        let computed = signer.authorization(&method, path, &pairs, &signed, header("x-amz-content-sha256"), at.and_utc().into());
        assert_eq!(
            computed.replace(", ", ","),
            authorization.replace(", ", ","),
            "{method} {path} {query}"
        );
    }
}

fn said<T: ToString>(result: Result<T, AircheckStoreError>) -> String {
    match result {
        Ok(value) => value.to_string(),
        Err(e) => {
            let blocks = if e.blocks_everything() { "True" } else { "False" };
            format!("{:?} | {} | {} | {blocks}", e.kind, e.message, e.cause)
        }
    }
}

fn sent(result: Result<(), SendError>) -> String {
    said(result.map(|()| "fait").map_err(|e| match e {
        SendError::Store(error) => error,
        other => panic!("{other}"),
    }))
}

#[tokio::test]
async fn the_errors_are_told_like_in_csharp() {
    let dir = TempDir::new("s3-erreurs");
    let small = dir.write("small.mp3", bytes(1000, |i| i * 7));
    let plain = LocalFingerprint::compute(&small, part_size()).await.unwrap();
    let expected = golden("s3-errors.txt");
    let mut got: Vec<Line> = Vec::new();

    let odd = [
        (403, "vide", ""),
        (503, "vide", ""),
        (403, "page", "<html><body><p>Accès <b>interdit</p></body></html>"),
        (503, "page", "<html><body>Bad</body></html>"),
        (503, "texte", "upstream connect error"),
        (404, "autre-xml", "<Reponse><Code>NoSuchBucket</Code></Reponse>"),
        (200, "vide", ""),
        (200, "page", "<html><body><p>Bienvenue</p></body></html>"),
        (200, "texte", "bonjour"),
        (200, "erreur", "<Error><Code>InternalError</Code><Message>x</Message></Error>"),
    ];
    for (status, name, body) in odd {
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let server = HttpServer::start(Arc::new(move |_: Request| {
            seen.fetch_add(1, Ordering::SeqCst);
            Reply::Send(Response::text(status, "text/plain", body))
        }))
        .await;
        let settings = AircheckS3Settings {
            endpoint: format!("http://127.0.0.1:{}", server.port),
            bucket: "piges-test".into(),
            access_key: "a".into(),
            secret_key: "b".into(),
            ..Default::default()
        };
        let store = S3ObjectStore::new(&settings, None).unwrap();
        let huge = LocalFingerprint {
            size_bytes: S3ObjectStore::MULTIPART_THRESHOLD,
            ..plain.clone()
        };
        let mut say = |operation: &str, text: String| {
            let tries = count.swap(0, Ordering::SeqCst);
            got.push((
                format!("corps {status} {name} {operation}"),
                Some(format!("{text} | essais {tries}")),
            ));
        };
        say("put", sent(store.upload(FIXED, &small, &plain, "audio/mpeg", None).await));
        say("list", said(store.list("x").await.map(|l| format!("{} objets", l.len()))));
        say("multipart", sent(store.upload(FIXED, &small, &huge, "audio/mpeg", None).await));
    }

    let refusals = expected.iter().filter_map(|(key, _)| key.strip_suffix(" head"));
    for refusal in refusals {
        let (status, code) = refusal.split_once(' ').unwrap();
        let status = status.parse().unwrap();
        let s3 = FakeS3::start().await;
        for verb in ["PUT", "GET", "HEAD", "DELETE", "LIST"] {
            s3.state().refuse.insert(verb, (status, code.to_owned().leak()));
        }
        let store = S3ObjectStore::new(&s3.settings(), None).unwrap();
        let mut say = |operation: &str, text: String| {
            let tries = std::mem::take(&mut s3.state().requests).len();
            got.push((format!("{refusal} {operation}"), Some(format!("{text} | essais {tries}"))));
        };
        say(
            "head",
            said(store.head(FIXED).await.map(|o| if o.is_none() { "absent" } else { "présent" })),
        );
        say("put", sent(store.upload(FIXED, &small, &plain, "audio/mpeg", None).await));
        say("get", said(store.open_read(FIXED, 0).await.map(|_| "fait")));
        say("delete", said(store.delete(FIXED).await.map(|()| "fait")));
        say("list", said(store.list("x").await.map(|_| "fait")));
    }

    let s3 = FakeS3::start().await;
    let mut test = async |name: &str, settings: AircheckS3Settings| {
        let result = S3ObjectStore::test(&settings, None).await;
        let word = |ok: bool| if ok { "True" } else { "False" };
        let steps: Vec<String> = result
            .steps
            .iter()
            .map(|s| format!("{} : {} : {}", s.label, word(s.ok), s.detail))
            .collect();
        let text = format!("{} | {} | {}", word(result.success), result.summary(), steps.join(" | "));
        let text = Regex::new("\\([0-9]+ octets\\)").unwrap().replace(&text, "(N octets)").into_owned();
        got.push((format!("essai {name}"), Some(text)));
    };
    let with = |change: &dyn Fn(&mut AircheckS3Settings)| {
        let mut settings = s3.settings();
        change(&mut settings);
        settings
    };
    test("réussi", s3.settings()).await;
    test("bucket faux", with(&|s| s.bucket = "autre".into())).await;
    s3.state().refuse.insert("LIST", (403, "AccessDenied"));
    test("sans inventaire", s3.settings()).await;
    s3.state().refuse.insert("DELETE", (403, "AccessDenied"));
    test("sans effacement", with(&|s| s.prefix = String::new())).await;
    s3.state().refuse.clear();
    s3.state().corrupt_on_write = true;
    test("altéré", s3.settings()).await;
    s3.state().down = true;
    test("coupé", s3.settings()).await;
    let nobody = closed_port().await;
    test("personne", with(&|s| s.endpoint = format!("http://127.0.0.1:{nobody}"))).await;
    test("nom", with(&|s| s.endpoint = "http://nom.invalid".into())).await;
    let tls = FakeS3::start_tls().await;
    let refused = S3ObjectStore::test(&tls.settings(), None).await;
    got.push(("essai certificat".into(), Some(refused.summary().to_owned())));

    // Corrige : une reponse 200 qui n'est pas celle d'un service S3 (vide, page d'un mandataire) passait pour un inventaire vide, et la purge declarait
    // toutes les heures disparues ; un debut d'envoi en parties sans identifiant se disait « HTTP 0 ».
    const NOT_S3: &str = "Refused | Échec inattendu pendant l'opération (XmlException). | inattendu:XmlException | False | essais 1";
    let expected: Vec<Line> = expected
        .into_iter()
        .map(|(key, value)| {
            let fixed = ["corps 200 vide", "corps 200 page"].iter().any(|k| key.starts_with(k)) && !key.ends_with("put");
            let value = if fixed { Some(NOT_S3.to_owned()) } else { value };
            (key, value)
        })
        .collect();
    assert_golden(&expected, &got);
}

/// Relit un corps entier.
pub async fn read_all(mut body: impl tokio::io::AsyncRead + Unpin) -> Vec<u8> {
    let mut copy = Vec::new();
    body.read_to_end(&mut copy).await.unwrap();
    copy
}
