//! Encodeurs de flux contre des mini-serveurs Icecast / SHOUTcast en boucle locale : poignee de main, octets, reconnexion, metadonnees.

use std::net::TcpListener;
use std::sync::Arc;

use radio_audio::TimeSpan;
use radio_contracts::{DateTime, EncoderProfileDto, EncoderState, ItemKind, MetadataMode, StreamCodec, StreamServerKind};
use radio_server_encoders::diagnostics::{MiniIcecastServer, MiniShoutcastServer};
use radio_server_encoders::{
    EncoderManager, FfmpegStreamEncoder, IcecastSink, NowPlayingOptions, SinkOptions, StreamEncoder, StreamEncoderOptions, StreamSink,
    TonePcmSource, USER_AGENT, now_playing_formatter, parse_stream_codec, try_parse_stream_codec,
};

use crate::common::{TempDir, wait_until};
use crate::{Seen, ffmpeg_or_skip, format, pause_ms, profile, secs};

fn fast() -> StreamEncoderOptions {
    StreamEncoderOptions {
        connect_timeout: TimeSpan::from_secs(3),
        max_backoff: TimeSpan::from_secs(4),
        ..Default::default()
    }
}

fn tone_encoder(profile: EncoderProfileDto, ffmpeg: &str) -> StreamEncoder {
    StreamEncoder::new(profile, ffmpeg, Arc::new(TonePcmSource::new(format())), fast())
}

fn icecast(password: &str) -> MiniIcecastServer {
    let server = MiniIcecastServer::new(0, "source", password);
    server.start().unwrap();
    server
}

fn describe(encoder: &StreamEncoder) -> String {
    let status = encoder.status();
    format!("statut {:?} {:?}", status.state, status.last_error)
}

pub fn free_port_pair() -> u16 {
    for _ in 0..50 {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        if port < u16::MAX && TcpListener::bind(("127.0.0.1", port + 1)).is_ok() {
            return port;
        }
    }
    panic!("pas de paire de ports libre");
}

/// Ce texte s'affiche tel quel : etat de la sortie dans l'administration et au poste, incidents.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_connection_is_written_in_french_with_its_accents() {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let options = SinkOptions {
        host: "127.0.0.1".to_owned(),
        port: i32::from(port),
        mount: "/radio".to_owned(),
        user: "source".to_owned(),
        password: "x".to_owned(),
        content_type: "audio/mpeg".to_owned(),
        bitrate_kbps: 128,
        sample_rate: 48000,
        channels: 2,
        stream_name: None,
        description: None,
        genre: None,
        url: None,
        is_public: false,
        user_agent: USER_AGENT.to_owned(),
        metadata_mount: None,
    };
    let mut sink = IcecastSink::new(options, Some(TimeSpan::from_secs(3)));
    let failure = sink.connect().await.unwrap_err().to_string();
    assert!(failure.starts_with(&format!("connexion à 127.0.0.1:{port} : ")), "{failure}");
}

#[tokio::test(flavor = "multi_thread")]
async fn icecast_mp3_handshake_headers_and_bytes_flow() {
    let ffmpeg = ffmpeg_or_skip!();
    let server = icecast("hackme");
    let states = Seen::new();
    let enc = tone_encoder(profile(server.port()), &ffmpeg);
    let seen = states.clone();
    enc.on_status_changed(move |s| seen.push(s.state));
    enc.start().unwrap();
    assert!(
        wait_until(secs(10), || server.bytes_received() > 24_000).await,
        "octets recus : {}, {}",
        server.bytes_received(),
        describe(&enc)
    );
    let status = enc.status();
    assert_eq!(status.state, EncoderState::Streaming);
    assert!(status.bytes_sent > 0);
    assert!(status.connected_since_utc.is_some());
    assert_eq!(status.target, format!("icecast://127.0.0.1:{}/live", server.port()));
    assert_eq!(status.format, "MP3 96 kb/s");
    let states = states.all();
    let connecting = states.iter().position(|s| *s == EncoderState::Connecting).unwrap();
    assert!(states[connecting..].contains(&EncoderState::Streaming), "{states:?}");
    assert_eq!(server.source_connections(), 1);
    assert_eq!(server.last_mount().as_deref(), Some("/live"));
    assert_eq!(server.last_content_type().as_deref(), Some("audio/mpeg"));
    let requests = server.requests();
    let request = requests.iter().find(|r| r.method == "SOURCE").unwrap();
    assert_eq!(request.header("ice-name"), Some("Radio Test"));
    assert_eq!(request.header("ice-audio-info"), Some("bitrate=96;channels=2;samplerate=48000"));
    assert_eq!(request.header("ice-public"), Some("0"));
    let first = server.first_bytes();
    assert_eq!(first[0], 0xFF, "trame MP3 (sync)");
    assert_eq!(first[1] & 0xE0, 0xE0);
    // Debit : ~12 ko/s a 96 kb/s ; en 2 s de plus on doit recevoir au moins 12 ko de plus.
    let before = server.bytes_received();
    pause_ms(2000).await;
    assert!(server.bytes_received() - before > 12_000);
    enc.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_password_retries_with_exponential_backoff_and_reports_401() {
    let ffmpeg = ffmpeg_or_skip!();
    let server = icecast("bon");
    let wrong = EncoderProfileDto {
        password: "mauvais".to_owned(),
        ..profile(server.port())
    };
    let enc = tone_encoder(wrong, &ffmpeg);
    enc.start().unwrap();
    assert!(wait_until(secs(5), || enc.status().state == EncoderState::Retrying).await);
    let status = enc.status();
    assert!(status.last_error.unwrap().contains("401"));
    assert!(status.next_retry_utc.is_some());
    pause_ms(3600).await;
    let attempts = server.requests().iter().filter(|r| r.method == "SOURCE").count();
    assert!(
        (2..=3).contains(&attempts),
        "recul 1 s puis 2 s : 3 tentatives au plus en 3,6 s, vu {attempts}"
    );
    assert_eq!(server.bytes_received(), 0);
    enc.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stream_reconnects_after_the_server_drops_it() {
    let ffmpeg = ffmpeg_or_skip!();
    let server = icecast("hackme");
    let enc = tone_encoder(profile(server.port()), &ffmpeg);
    enc.start().unwrap();
    assert!(wait_until(secs(10), || server.bytes_received() > 5000).await);
    server.drop_sources();
    let back = wait_until(secs(10), || {
        server.source_connections() == 2 && enc.status().state == EncoderState::Streaming
    });
    assert!(back.await, "{}", describe(&enc));
    assert_eq!(enc.status().reconnects, 1);
    let before = server.bytes_received();
    assert!(
        wait_until(secs(10), || server.bytes_received() > before + 5000).await,
        "le flux repart"
    );
    enc.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn metadata_is_sent_immediately_or_after_the_configured_delay_with_utf8_intact() {
    let ffmpeg = ffmpeg_or_skip!();
    let server = icecast("hackme");
    let delayed = tone_encoder(
        EncoderProfileDto {
            name: "delayed".to_owned(),
            metadata_mode: MetadataMode::Delayed,
            metadata_delay_seconds: 2,
            ..profile(server.port())
        },
        &ffmpeg,
    );
    delayed.start().unwrap();
    assert!(wait_until(secs(10), || delayed.status().state == EncoderState::Streaming).await);
    delayed.set_metadata("Angèle - Bruxelles je t'aime & co");
    pause_ms(700).await;
    assert!(server.metadata().is_empty(), "pas avant le delai");
    assert!(wait_until(secs(5), || server.metadata().len() == 1).await);
    assert_eq!(server.metadata(), ["Angèle - Bruxelles je t'aime & co"]);
    // Le serveur a repondu un instant avant que l'encodeur ne note le titre envoye.
    assert!(
        wait_until(secs(2), || delayed.status().last_metadata.as_deref()
            == Some("Angèle - Bruxelles je t'aime & co"))
        .await
    );
    let requests = server.requests();
    let request = requests.iter().rfind(|r| r.path.starts_with("/admin/metadata")).unwrap();
    assert!(
        request.path.contains("mount=%2Flive") && request.path.contains("mode=updinfo"),
        "{}",
        request.path
    );
    assert!(
        request.path.contains("charset=UTF-8"),
        "le titre part en UTF-8 : sans ce parametre, Icecast le lit en Latin-1 et abime les accents"
    );
    assert!(request.header("Authorization").is_some());

    // Un second titre pendant l'attente remplace le premier : un seul envoi.
    delayed.set_metadata("Titre A");
    pause_ms(300).await;
    delayed.set_metadata("Titre B");
    assert!(wait_until(secs(5), || server.metadata().len() == 2).await);
    pause_ms(2500).await;
    assert_eq!(server.metadata().len(), 2);
    assert_eq!(server.metadata()[1], "Titre B");

    let off = tone_encoder(
        EncoderProfileDto {
            name: "off".to_owned(),
            metadata_mode: MetadataMode::Off,
            mount: "/off".to_owned(),
            ..profile(server.port())
        },
        &ffmpeg,
    );
    off.start().unwrap();
    assert!(wait_until(secs(10), || off.status().state == EncoderState::Streaming).await);
    off.set_metadata("Jamais envoye");
    pause_ms(800).await;
    assert!(!server.metadata().iter().any(|m| m == "Jamais envoye"));
    off.dispose().await;
    delayed.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn shoutcast_v1_handshake_icy_headers_and_admin_metadata() {
    let ffmpeg = ffmpeg_or_skip!();
    let base_port = free_port_pair();
    let server = MiniShoutcastServer::new(base_port, "hackme");
    server.start().unwrap();
    let shoutcast = EncoderProfileDto {
        server_kind: StreamServerKind::Shoutcast,
        mount: String::new(),
        ..profile(base_port)
    };
    let enc = tone_encoder(shoutcast.clone(), &ffmpeg);
    enc.start().unwrap();
    assert!(
        wait_until(secs(10), || server.bytes_received() > 10_000).await,
        "{}",
        describe(&enc)
    );
    assert_eq!(server.icy_header("icy-br").as_deref(), Some("96"));
    assert_eq!(server.icy_header("icy-name").as_deref(), Some("Radio Test"));
    assert_eq!(server.icy_header("content-type").as_deref(), Some("audio/mpeg"));
    enc.set_metadata("Stromae - Alors on danse");
    assert!(wait_until(secs(5), || server.metadata().len() == 1).await);
    assert_eq!(server.metadata(), ["Stromae - Alors on danse"]);

    let bad = tone_encoder(
        EncoderProfileDto {
            name: "bad".to_owned(),
            password: "faux".to_owned(),
            ..shoutcast
        },
        &ffmpeg,
    );
    bad.start().unwrap();
    assert!(wait_until(secs(5), || bad.status().state == EncoderState::Retrying).await);
    assert!(bad.status().last_error.unwrap().contains("mot de passe"));
    bad.dispose().await;
    enc.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn aac_opus_and_flac_encoders_produce_a_stream_with_the_right_content_type() {
    let ffmpeg = ffmpeg_or_skip!();
    for (codec, content_type) in [
        (StreamCodec::Aac, "audio/aac"),
        (StreamCodec::Opus, "audio/ogg"),
        (StreamCodec::Flac, "audio/ogg"),
    ] {
        let server = icecast("hackme");
        // FLAC (Ogg, ADR-0040) : sans mount public pour les titres, la validation exigerait --metadata off ; le flux seul est teste ici.
        let metadata_mode = if codec == StreamCodec::Flac {
            MetadataMode::Off
        } else {
            MetadataMode::Immediate
        };
        let enc = tone_encoder(
            EncoderProfileDto {
                codec,
                metadata_mode,
                ..profile(server.port())
            },
            &ffmpeg,
        );
        enc.start().unwrap();
        assert!(
            wait_until(secs(12), || server.bytes_received() > 8000).await,
            "{codec:?} {} ffmpeg: {}",
            describe(&enc),
            FfmpegStreamEncoder::build_arguments(format(), codec, 96, None).unwrap()
        );
        assert_eq!(server.last_content_type().as_deref(), Some(content_type));
        let requests = server.requests();
        let info = requests.iter().find(|r| r.method == "SOURCE").unwrap().header("ice-audio-info");
        let first = server.first_bytes();
        if codec == StreamCodec::Flac {
            // Page Ogg d'en-tete : « OggS », paquet d'identification FLAC (« FLAC » puis le marqueur natif « fLaC ») ; aucun debit annonce.
            assert!(first.starts_with(b"OggS") && first.windows(4).any(|w| w == b"fLaC"));
            assert_eq!(
                info,
                Some("channels=2;samplerate=48000"),
                "sans perte : pas de debit fixe a annoncer"
            );
            assert_eq!(enc.status().format, "FLAC sans perte");
        } else {
            assert_eq!(info, Some("bitrate=96;channels=2;samplerate=48000"));
            if codec == StreamCodec::Opus {
                assert!(first.starts_with(b"OggS"));
            } else {
                assert_eq!(first[0], 0xFF, "ADTS sync");
            }
        }
        enc.dispose().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn flac_input_stream_sends_titles_to_the_public_mount_held_by_stereo_tool() {
    let ffmpeg = ffmpeg_or_skip!();
    let server = icecast("hackme");
    // Chaine ADR-0040 : le serveur pousse /live-in en FLAC, Stereo Tool tient /live ; les titres doivent viser /live (Icecast ignore updinfo
    // sur un mount Ogg).
    let enc = tone_encoder(
        EncoderProfileDto {
            name: "stereotool-in".to_owned(),
            codec: StreamCodec::Flac,
            mount: "/live-in".to_owned(),
            metadata_mount: Some("live".to_owned()),
            ..profile(server.port())
        },
        &ffmpeg,
    );
    enc.start().unwrap();
    assert!(
        wait_until(secs(10), || enc.status().state == EncoderState::Streaming).await,
        "{}",
        describe(&enc)
    );
    assert_eq!(server.last_mount().as_deref(), Some("/live-in"));
    enc.set_metadata("Clara Luciani - Respire encore");
    assert!(wait_until(secs(5), || server.metadata().len() == 1).await);
    assert_eq!(server.metadata(), ["Clara Luciani - Respire encore"]);
    let requests = server.requests();
    let request = requests.iter().rfind(|r| r.path.starts_with("/admin/metadata")).unwrap();
    assert!(
        request.path.contains("mount=%2Flive&"),
        "le mount public, barre oblique ajoutee : {}",
        request.path
    );
    assert!(!request.path.contains("live-in"));
    assert_eq!(
        enc.status().target,
        format!("icecast://127.0.0.1:{}/live-in", server.port()),
        "la cible du flux reste le mount d'entree"
    );
    enc.dispose().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn manager_applies_profiles_and_pushes_now_playing_to_streams_and_files() {
    let ffmpeg = ffmpeg_or_skip!();
    let server = icecast("hackme");
    let dir = TempDir::new("radio-np");
    // Le dossier de l'export n'existe pas encore : l'export le cree.
    let file = |name: &str| dir.file("export").join(name).to_string_lossy().into_owned();
    let options = NowPlayingOptions {
        title_format: "{artist} - {title}".to_owned(),
        default_display: Some("RADIO".to_owned()),
        text_file: Some(file("np.txt")),
        json_file: Some(file("np.json")),
        xml_file: Some(file("np.xml")),
        ..Default::default()
    };
    let read = |name: &str| std::fs::read_to_string(file(name)).unwrap();
    let manager = EncoderManager::with_source(1, "RADIO", &ffmpeg, Arc::new(TonePcmSource::new(format())), Some(options));
    let main = EncoderProfileDto {
        name: "principal".to_owned(),
        ..profile(server.port())
    };
    let off = EncoderProfileDto {
        id: 2,
        name: "off".to_owned(),
        mount: "/off".to_owned(),
        is_enabled: false,
        ..profile(server.port())
    };
    manager.apply([main.clone(), off]).await;
    let names: Vec<_> = manager.statuses().into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["principal"]);
    assert!(wait_until(secs(10), || manager.statuses()[0].state == EncoderState::Streaming).await);

    let export = manager.set_now_playing(ItemKind::Jingle, "", "Jingle RADIO", 8000, DateTime::utc_now());
    assert!(export.is_none());
    assert!(manager.current().is_none(), "un jingle ne change pas le titre");
    let export = manager.set_now_playing(ItemKind::Music, "Daft Punk", "Get Lucky", 248_000, DateTime::utc_now());
    export.unwrap().await.unwrap();
    assert_eq!(manager.current().unwrap().display, "Daft Punk - Get Lucky");
    assert!(wait_until(secs(5), || server.metadata().len() == 1).await);
    assert_eq!(read("np.txt"), "Daft Punk - Get Lucky");
    assert!(read("np.json").contains("\"artist\": \"Daft Punk\""));
    assert!(read("np.xml").contains("<title>Get Lucky</title>"));
    let export = manager.set_now_playing(ItemKind::Music, "Daft Punk", "Get Lucky", 248_000, DateTime::utc_now());
    assert!(export.is_none());
    pause_ms(300).await;
    assert_eq!(server.metadata().len(), 1, "meme titre : pas de renvoi");

    // Profil modifie (debit) : redemarrage ; profil desactive : arret.
    let faster = EncoderProfileDto { bitrate_kbps: 128, ..main };
    manager.apply([faster.clone()]).await;
    assert!(wait_until(secs(10), || server.source_connections() == 2).await);
    manager
        .apply([EncoderProfileDto {
            is_enabled: false,
            ..faster
        }])
        .await;
    assert!(manager.statuses().is_empty());
    manager.dispose().await;
}

#[test]
fn a_command_never_changes_the_title_even_when_other_kinds_reset_it_or_when_every_kind_is_titled() {
    let display = |options: &NowPlayingOptions, kind, title, duration_ms| {
        now_playing_formatter::display(options, "RADIO", kind, "", title, duration_ms, DateTime::utc_now())
    };
    let reset = NowPlayingOptions {
        default_display: Some("Ma radio".to_owned()),
        reset_on_other_kinds: true,
        ..Default::default()
    };
    assert_eq!(
        display(&reset, ItemKind::Jingle, "Jingle", 3000).as_deref(),
        Some("Ma radio"),
        "une autre nature remet le texte par defaut"
    );
    assert_eq!(
        display(&reset, ItemKind::Command, "Commande", 0),
        None,
        "une commande s'execute pendant la chanson : le titre reste"
    );
    let all = NowPlayingOptions {
        kinds: ItemKind::ALL.to_vec(),
        ..Default::default()
    };
    assert_eq!(display(&all, ItemKind::Command, "Commande", 0), None);
    assert_eq!(display(&all, ItemKind::Other, "Émission", 0).as_deref(), Some("Émission"));
}

/// La coupe des lignes de commande (`SplitCommand`, interne) est verifiee dans `support::text`.
#[test]
fn formatter_arguments_and_command_splitting() {
    let shown = |template, kind, artist, title, duration_ms| {
        now_playing_formatter::format(template, "RADIO", kind, artist, title, duration_ms, DateTime::utc_now())
    };
    assert_eq!(
        shown("{artist} - {title}", ItemKind::Music, "Angèle", "Bruxelles", 200_000),
        "Angèle - Bruxelles"
    );
    assert_eq!(shown("{artist} - {title}", ItemKind::Jingle, "", "Jingle", 8000), "Jingle");
    assert_eq!(
        shown("{station} · {title} ({duration})", ItemKind::Music, "A", "B", 185_000),
        "RADIO · B (3:05)"
    );

    let arguments = |codec, bitrate| FfmpegStreamEncoder::build_arguments(format(), codec, bitrate, None).unwrap();
    let mp3 = arguments(StreamCodec::Mp3, 128);
    assert!(mp3.contains("-f f32le -ar 48000 -ac 2 -i pipe:0") && mp3.contains("libmp3lame -b:a 128k -f mp3") && mp3.ends_with("pipe:1"));
    assert!(
        mp3.contains("-probesize 32 -f f32le"),
        "entree brute decrite, rien a sonder : sans cela le FFmpeg 5.1 de Debian retient 1 s de son avant sa premiere trame"
    );
    let opus = arguments(StreamCodec::Opus, 64);
    assert!(opus.contains("libopus") && opus.contains("-f ogg"));
    assert_eq!(FfmpegStreamEncoder::content_type(StreamCodec::Aac), "audio/aac");

    // FLAC sans perte (ADR-0040) : pas de -b:a, Ogg, 24 bits ; description sans kb/s ; noms de codecs de la ligne de commande.
    let flac = arguments(StreamCodec::Flac, 128);
    assert!(flac.contains("-c:a flac") && flac.contains("-sample_fmt s32") && flac.contains("-f ogg"));
    assert!(!flac.contains("-b:a") && flac.ends_with("pipe:1"));
    assert_eq!(FfmpegStreamEncoder::content_type(StreamCodec::Flac), "audio/ogg");
    assert_eq!(FfmpegStreamEncoder::describe(StreamCodec::Flac, 128), "FLAC sans perte");
    assert_eq!(FfmpegStreamEncoder::describe(StreamCodec::Mp3, 128), "MP3 128 kb/s");
    assert!(FfmpegStreamEncoder::is_lossless(StreamCodec::Flac));
    assert!(!FfmpegStreamEncoder::is_lossless(StreamCodec::Opus));
    assert_eq!(
        FfmpegStreamEncoder::nominal_bitrate_kbps(StreamCodec::Flac, 128),
        2304,
        "pire cas 48 kHz stereo 24 bits pour dimensionner la file"
    );
    assert_eq!(FfmpegStreamEncoder::nominal_bitrate_kbps(StreamCodec::Aac, 128), 128);
    assert_eq!(parse_stream_codec(Some("flac")).ok(), Some(StreamCodec::Flac));
    assert_eq!(parse_stream_codec(Some("FLAC")).ok(), Some(StreamCodec::Flac));
    assert_eq!(parse_stream_codec(Some(" Opus ")).ok(), Some(StreamCodec::Opus));
    assert!(try_parse_stream_codec(Some("3")).is_none(), "un nombre n'est pas un nom de codec");
    assert!(try_parse_stream_codec(Some("")).is_none());
    let bad = parse_stream_codec(Some("wav")).unwrap_err().to_string();
    assert!(bad.contains("wav") && bad.contains("mp3, aac, opus ou flac"), "{bad}");

    let flac_profile = EncoderProfileDto {
        codec: StreamCodec::Flac,
        bitrate_kbps: 128,
        mount: "/live-in".to_owned(),
        metadata_mode: MetadataMode::Off,
        metadata_mount: Some("/live".to_owned()),
        ..profile(8000)
    };
    let sink = SinkOptions::from_profile(&flac_profile);
    assert_eq!(
        (sink.bitrate_kbps, sink.content_type.as_str(), sink.metadata_mount.as_deref()),
        (0, "audio/ogg", Some("/live"))
    );
    let sink = SinkOptions::from_profile(&EncoderProfileDto {
        codec: StreamCodec::Mp3,
        metadata_mount: Some(" ".to_owned()),
        ..flac_profile
    });
    assert_eq!((sink.bitrate_kbps, sink.metadata_mount), (128, None));
}
