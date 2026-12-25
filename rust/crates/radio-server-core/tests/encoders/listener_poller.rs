//! Lecture des compteurs d'auditeurs des serveurs de flux (ADR-0031) : Icecast 2, SHOUTcast v2 et v1.

use std::sync::Arc;
use std::time::Duration;

use radio_contracts::{EncoderProfileDto, StreamCodec};
use radio_server_core::encoders::{
    InternalListeners, ListenerPoller, ProfileList, count_listeners, parse_icecast, parse_shoutcast, parse_shoutcast_v1, public_mount,
};

use crate::common::http::{HttpServer, Reply, Request, Response, closed_port, eventually};
use crate::output;

fn profiles(list: Vec<EncoderProfileDto>) -> ProfileList {
    Arc::new(move || {
        let list = list.clone();
        Box::pin(async move { Ok(list) })
    })
}

#[test]
fn icecast_status_json_gives_the_listeners_of_the_mount_object_or_array() {
    let single =
        r#"{"icestats":{"admin":"x","host":"h","source":{"listenurl":"http://h:8000/live","listeners":42,"server_name":"Ma radio"}}}"#;
    assert_eq!(parse_icecast(single, "/live"), Some(42));
    assert_eq!(parse_icecast(single, "live"), Some(42), "avec ou sans barre oblique");
    assert_eq!(parse_icecast(single, "/autre"), Some(42), "une seule source : c'est la notre");

    let many =
        r#"{"icestats":{"source":[{"listenurl":"http://h:8000/live","listeners":42},{"listenurl":"http://h:8000/aac","listeners":7}]}}"#;
    assert_eq!(parse_icecast(many, "/aac"), Some(7));
    assert_eq!(parse_icecast(many, "/live"), Some(42));
    assert_eq!(
        parse_icecast(many, "/inconnu"),
        None,
        "plusieurs sources, aucune ne correspond : inconnu, jamais un zero invente"
    );
    assert_eq!(
        parse_icecast(r#"{"icestats":{"host":"h"}}"#, "/live"),
        None,
        "aucune source connectee"
    );
}

/// Correctif Rust : « /live » se lisait dans « /jazz/live » quand cette source venait d'abord.
#[test]
fn a_mount_that_ends_like_another_one_is_not_taken_for_it() {
    let json = r#"{"icestats":{"source":[{"listenurl":"http://h:8000/jazz/live","listeners":7},{"listenurl":"http://h:8000/live","listeners":42}]}}"#;
    assert_eq!(parse_icecast(json, "/live"), Some(42));
    assert_eq!(parse_icecast(json, "/jazz/live"), Some(7));
}

#[tokio::test]
async fn a_relay_of_the_secours_is_not_counted_as_a_listener() {
    // Relais (ADR-0051) : ffmpeg ecoute le montage local ; ce n'est pas un auditeur de la radio. Sans sortie joignable, le total reste inconnu, jamais
    // un zero invente.
    let status = r#"{"icestats":{"source":{"listenurl":"http://h:8000/live","listeners":5,"stream_start":"x"}}}"#;
    let server = HttpServer::start(Arc::new(move |_: Request| {
        Reply::Send(Response::text(200, "application/json", status))
    }))
    .await;
    let local = EncoderProfileDto {
        port: server.port.into(),
        ..output("web", "127.0.0.1", "/live")
    };
    let internal: InternalListeners = Arc::new(|| Box::pin(async { Ok(2) }));
    let poller = ListenerPoller::new(profiles(vec![local]), Duration::from_millis(50), Some(internal));
    poller.start();
    eventually("un releve", || poller.current().is_some()).await;
    assert_eq!(poller.current(), Some(3));
    poller.dispose().await;
}

#[test]
fn listeners_are_counted_on_the_public_mount_when_the_profile_only_feeds_an_input_mount() {
    // ADR-0040 : le serveur alimente /live-in en FLAC (seul auditeur : Stereo Tool), le public ecoute /live tenu par Stereo Tool.
    let input = EncoderProfileDto {
        codec: StreamCodec::Flac,
        metadata_mount: Some("/live".into()),
        ..output("stereotool-in", "127.0.0.1", "/live-in")
    };
    assert_eq!(public_mount(&input), "/live");
    let without = EncoderProfileDto {
        metadata_mount: None,
        ..input.clone()
    };
    assert_eq!(public_mount(&without), "/live-in");
    let json = r#"{"icestats":{"source":[{"listenurl":"http://h:8000/live-in","listeners":1},{"listenurl":"http://h:8000/live","listeners":57}]}}"#;
    assert_eq!(parse_icecast(json, public_mount(&input)), Some(57));
    assert_eq!(
        parse_icecast(json, &input.mount),
        Some(1),
        "sans mount public, on compterait l'entree : un seul auditeur, Stereo Tool"
    );
}

#[test]
fn shoutcast_v2_json_and_v1_seven_html_are_read() {
    assert_eq!(parse_shoutcast(r#"{"currentlisteners":13,"peaklisteners":40}"#), Some(13));
    let streams = r#"{"streams":[{"id":1,"currentlisteners":5},{"id":2,"currentlisteners":8}]}"#;
    assert_eq!(parse_shoutcast(streams), Some(13));
    assert_eq!(parse_shoutcast(r#"{"version":"2.6"}"#), None);
    let v1 = "<HTML><body>27,1,45,100,20,128,Artiste - Titre</body></html>";
    assert_eq!(parse_shoutcast_v1(v1), Some(27));
    assert_eq!(parse_shoutcast_v1("<html><body>garbage</body></html>"), None);
}

#[tokio::test]
async fn unreachable_server_yields_null_and_the_poller_exposes_nothing() {
    let profile = EncoderProfileDto {
        port: closed_port().await.into(),
        ..output("test", "127.0.0.1", "/live")
    };
    assert_eq!(count_listeners(&profile).await, None);
    let poller = ListenerPoller::new(profiles(Vec::new()), Duration::from_millis(50), None);
    assert_eq!(poller.current(), None, "rien n'a encore ete releve");
    poller.start();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(poller.current(), None, "aucun encodeur : inconnu");
}
