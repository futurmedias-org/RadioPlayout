//! Porte de `IcecastStatusTests.cs`, et le sondage lui-meme. Les textes viennent d'un vrai Icecast 2.4.4. Le piege : une seconde apres la perte de la source, un
//! montage avec fallback-mount reparait dans la liste, sans source ; la seule presence du montage ne prouve rien.

use std::time::Duration;

use radio_contracts::DateTime;
use radio_server_core::secours::{IcecastStatusMonitor, IcecastStatusSample, SourceMonitor};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::common::playout::wait_until;

const NO_SOURCE: &str = r#"{"icestats":{"admin":"test@localhost","host":"localhost","location":"test","server_id":"Icecast 2.4.4","server_start":"Thu, 05 Nov 2026 16:44:59 +0000","server_start_iso8601":"2026-11-05T16:44:59+0000","dummy":null}}"#;
const ONE_SOURCE: &str = r#"{"icestats":{"admin":"test@localhost","host":"localhost","location":"test","server_id":"Icecast 2.4.4","server_start":"Thu, 05 Nov 2026 16:44:59 +0000","server_start_iso8601":"2026-11-05T16:44:59+0000","source":{"genre":"various","listener_peak":1,"listeners":1,"listenurl":"http://localhost:8000/radio","server_description":"Unspecified description","server_name":"Unspecified name","server_type":"audio/mpeg","stream_start":"Thu, 05 Nov 2026 16:45:14 +0000","stream_start_iso8601":"2026-11-05T16:45:14+0000","title":"BeyoncÃ© - \"Quote\" \\back & <tag> it's","dummy":null}}}"#;
const PHANTOM_AFTER_LOSS: &str = r#"{"icestats":{"admin":"test@localhost","host":"localhost","location":"test","server_id":"Icecast 2.4.4","server_start":"Thu, 05 Nov 2026 16:44:59 +0000","server_start_iso8601":"2026-11-05T16:44:59+0000","source":{"listeners":0,"listenurl":"http://localhost:8000/radio","dummy":null}}}"#;
const SEVERAL: &str = r#"{"icestats":{"server_id":"Icecast 2.4.4","source":[{"listeners":0,"listenurl":"http://radio-icecast:8000/autre","dummy":null},{"listeners":3,"listenurl":"http://radio-icecast:8000/radio","stream_start_iso8601":"2026-11-05T16:45:14+0000","dummy":null}]}}"#;

fn parse(text: &str) -> IcecastStatusSample {
    IcecastStatusSample::parse(text, DateTime::utc(2026, 11, 5, 12, 0, 0))
}

#[test]
fn a_mount_has_a_source_only_when_it_has_a_stream_start() {
    assert!(parse(ONE_SOURCE).has_source("/radio"));
    let phantom = parse(PHANTOM_AFTER_LOSS);
    assert!(phantom.reachable());
    assert!(
        !phantom.has_source("/radio"),
        "le montage reparait une seconde apres la perte, servi par son repli : sa source n'est pas revenue"
    );
}

#[test]
fn no_source_one_source_or_several_are_all_read() {
    let none = parse(NO_SOURCE);
    assert!(none.reachable());
    assert!(none.sources().is_empty());
    let several = parse(SEVERAL);
    assert!(several.has_source("/radio"));
    assert!(several.has_source("radio"), "le / de tete n'a pas d'importance");
    assert!(!several.has_source("/autre"));
    assert!(!several.has_source("/rad"));
}

#[test]
fn an_unreadable_answer_says_nothing_about_the_source() {
    assert!(!parse("<html>erreur</html>").reachable(), "ce n'est pas une perte de source");
    assert!(!parse("{}").reachable());
    assert!(!IcecastStatusSample::unreachable(DateTime::utc_now(), None).has_source("/radio"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_monitor_polls_the_server_and_says_when_it_no_longer_answers() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = i32::from(listener.local_addr().unwrap().port());
    // Le serveur ne repond qu'ensuite : un releve tres rapide ne peut pas passer devant.
    let monitor = IcecastStatusMonitor::new(Duration::from_millis(20));
    assert!(
        !monitor.latest("127.0.0.1", port).reachable(),
        "rien n'est encore lu, et l'appel n'attend pas"
    );
    let server = tokio::spawn(async move {
        loop {
            let (mut client, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut request = [0; 2048];
                let read = client.read(&mut request).await.unwrap();
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                assert!(request.starts_with("GET /status-json.xsl HTTP/1.1\r\n"), "{request}");
                let length = ONE_SOURCE.len();
                let head =
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
                client.write_all((head + ONE_SOURCE).as_bytes()).await.unwrap();
            });
        }
    });
    wait_until("premier releve", 10.0, || monitor.latest("127.0.0.1", port).has_source("/radio")).await;
    server.abort();
    wait_until("serveur arrete", 10.0, || !monitor.latest("127.0.0.1", port).reachable()).await;
    assert!(monitor.latest("127.0.0.1", port).error().is_some());
}
