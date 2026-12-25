//! Test d'une sortie depuis l'administration, repris de `tests/Radio.Server.Tests/Api/StereoToolApiTests.cs` pour ce qui ne passe pas par l'API
//! (droits et journal d'audit restent a la charge du serveur).

use std::net::TcpListener;

use radio_audio::TimeSpan;
use radio_contracts::{EncoderProfileDto, MetadataMode, OutputTestOutcome, OutputTestResultDto};
use radio_server_encoders::diagnostics::MiniIcecastServer;
use radio_server_encoders::{IcecastSink, SinkOptions, StreamSink, stream_connection_tester};

fn output(port: u16, password: &str) -> EncoderProfileDto {
    EncoderProfileDto {
        password: password.to_owned(),
        metadata_mode: MetadataMode::Off,
        ..crate::profile(port)
    }
}

async fn test(profile: EncoderProfileDto) -> OutputTestResultDto {
    stream_connection_tester::test(&profile, None).await
}

#[tokio::test(flavor = "multi_thread")]
async fn test_connection_reports_refused_password_busy_mount_dns_refusal_and_timeout_in_plain_french() {
    let mini = MiniIcecastServer::new(0, "source", "bon-mot-de-passe");
    mini.set_refuse_busy_mount(true);
    mini.start().unwrap();

    let ok = test(output(mini.port(), "bon-mot-de-passe")).await;
    assert!(ok.success);
    assert_eq!(ok.outcome, OutputTestOutcome::Ok);
    assert!(ok.message.starts_with("Connexion réussie"), "{}", ok.message);
    assert_eq!(mini.bytes_received(), 0, "le test ne diffuse rien");

    let refused = test(output(mini.port(), "mauvais")).await;
    assert_eq!(refused.outcome, OutputTestOutcome::AuthRefused);
    assert!(refused.message.starts_with("Mot de passe refusé"), "{}", refused.message);

    // Une autre source tient deja le point de montage.
    let occupied = EncoderProfileDto {
        mount: "/occupe".to_owned(),
        ..output(mini.port(), "bon-mot-de-passe")
    };
    let mut holder = IcecastSink::new(SinkOptions::from_profile(&occupied), None);
    holder.connect().await.unwrap();
    let busy = test(occupied).await;
    assert_eq!(busy.outcome, OutputTestOutcome::MountInUse);
    assert!(busy.message.contains("déjà utilisé"), "{}", busy.message);

    let closed_port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let closed = test(output(closed_port, "x")).await;
    assert_eq!(closed.outcome, OutputTestOutcome::ConnectionRefused);
    assert!(closed.message.starts_with("Connexion refusée"), "{}", closed.message);

    let unknown = EncoderProfileDto {
        host: "serveur-introuvable.invalid".to_owned(),
        ..output(80, "x")
    };
    let unknown = test(unknown).await;
    assert_eq!(unknown.outcome, OutputTestOutcome::DnsFailure);
    assert!(unknown.message.starts_with("Adresse introuvable"), "{}", unknown.message);

    let invalid = EncoderProfileDto {
        host: String::new(),
        ..output(mini.port(), "x")
    };
    assert_eq!(test(invalid).await.outcome, OutputTestOutcome::Invalid);

    // Un serveur qui accepte la connexion mais ne repond jamais.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let mute = output(silent.local_addr().unwrap().port(), "x");
    let timeout = stream_connection_tester::test(&mute, Some(TimeSpan::from_secs(1))).await;
    assert_eq!(timeout.outcome, OutputTestOutcome::Timeout);
    assert!(timeout.message.contains("ne répond pas"), "{}", timeout.message);
}
