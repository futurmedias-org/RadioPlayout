//! Profils d'encodeurs sur SQLite : options de la ligne de commande (« encoder add »), validation, aller-retour en base du codec FLAC et du mount
//! public des titres (ADR-0040).

use std::collections::HashMap;

use radio_contracts::{EncoderProfileDto, EncoderSignalSource, ItemKind, MetadataMode, StreamCodec};
use radio_server_core::encoders::{CommandLineOptions, EncoderProfileService, NowPlayingDisplay, validate};
use radio_server_encoders::FfmpegStreamEncoder;

use crate::common::{TestDatabase, add_station, invalid};

/// Options telles que les produit l'analyseur de la ligne de commande.
fn opts(pairs: &[(&str, &str)]) -> CommandLineOptions {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect::<HashMap<_, _>>()
}

fn parse(name: &str, pairs: &[(&str, &str)], existing: Option<&EncoderProfileDto>) -> radio_server_core::Result<EncoderProfileDto> {
    EncoderProfileService::from_options(1, "Ma radio", name, &opts(pairs), existing)
}

#[tokio::test]
async fn encoder_add_with_codec_flac_round_trips_through_storage_with_the_public_mount_for_titles() {
    let base = TestDatabase::new().await;
    let station = add_station(&base.db, "RADIO").await;
    // radio-server encoder add RADIO stereotool-in --host 127.0.0.1 --port 8000 --mount /live-in --codec flac --password secret --metadata-mount live
    let svc = EncoderProfileService::new(&base.db);
    let options = opts(&[
        ("host", "127.0.0.1"),
        ("port", "8000"),
        ("mount", "/live-in"),
        ("codec", "flac"),
        ("password", "secret"),
        ("metadata-mount", "live"),
    ]);
    let dto = EncoderProfileService::from_options(station, "Ma radio", "stereotool-in", &options, None).unwrap();
    assert_eq!(dto.codec, StreamCodec::Flac);
    assert_eq!(dto.metadata_mode, MetadataMode::Delayed, "mode par defaut");
    let saved = svc.save(&dto).await.unwrap();
    assert!(saved.id > 0);
    assert_eq!(
        saved.metadata_mount.as_deref(),
        Some("/live"),
        "barre oblique ajoutee comme pour le mount"
    );

    let all = svc.get(station).await.unwrap();
    assert_eq!(all, [saved]);
    let stored = &all[0];
    assert_eq!(stored.codec, StreamCodec::Flac);
    assert_eq!(stored.mount, "/live-in");
    assert_eq!(stored.stream_name.as_deref(), Some("Ma radio"), "nom de la station par defaut");
    assert_eq!(FfmpegStreamEncoder::describe(stored.codec, stored.bitrate_kbps), "FLAC sans perte");

    // Modification : les options absentes gardent leurs valeurs ; « --metadata-mount - » efface le mount des titres (alors --metadata off obligatoire
    // en FLAC).
    let change = opts(&[("metadata-mount", "-"), ("metadata", "off")]);
    let again = EncoderProfileService::from_options(station, "Ma radio", "stereotool-in", &change, Some(stored)).unwrap();
    assert_eq!((again.id, again.codec), (stored.id, StreamCodec::Flac));
    assert_eq!((again.host.as_str(), again.password.as_str()), ("127.0.0.1", "secret"));
    assert_eq!(again.metadata_mount, None);
    let saved = svc.save(&again).await.unwrap();
    assert_eq!(saved.metadata_mode, MetadataMode::Off);
    assert_eq!(svc.get(station).await.unwrap(), [saved]);
}

#[test]
fn validation_refuses_flac_without_a_public_mount_unknown_codecs_and_shoutcast_combinations() {
    let flac = [("host", "127.0.0.1"), ("mount", "/live-in"), ("codec", "flac"), ("password", "x")];
    let no_mount = parse("in", &flac, None).unwrap();
    let text = invalid(validate(&no_mount));
    assert!(text.contains("FLAC") && text.contains("--metadata-mount"), "{text}");

    let off = EncoderProfileDto {
        metadata_mode: MetadataMode::Off,
        ..no_mount
    };
    validate(&off).expect("sans titres, un flux FLAC n'a pas besoin de mount public");

    let text = invalid(parse("in", &[("codec", "wav")], None));
    assert!(text.contains("wav") && text.contains("mp3, aac, opus ou flac"), "{text}");
    // Un numero d'enum n'est pas un nom de codec.
    invalid(parse("in", &[("codec", "3")], None));
    assert!(invalid(parse("in", &[("metadata", "later")], None)).contains("off, immediate ou delayed"));

    let shoutcast = [("kind", "shoutcast"), ("host", "h"), ("password", "x")];
    let flac = parse("sc", &[&shoutcast[..], &[("codec", "flac"), ("metadata", "off")]].concat(), None).unwrap();
    assert!(invalid(validate(&flac)).contains("SHOUTcast"));
    let mount = parse("sc", &[&shoutcast[..], &[("metadata-mount", "/live")]].concat(), None).unwrap();
    let text = invalid(validate(&mount));
    assert!(text.contains("--metadata-mount") && text.contains("Icecast"), "{text}");
}

/// ADR-0041 : `--source traite|brut` va jusqu'a la base et revient ; une option absente garde le signal deja enregistre ; mot inconnu refuse. (Les
/// lignes sur la latence calibree sont dans les tests du module `stereo_tool_service`.)
#[tokio::test]
async fn encoder_signal_source_round_trips_and_defaults_to_processed() {
    let base = TestDatabase::new().await;
    let station = add_station(&base.db, "RADIO").await;
    let service = EncoderProfileService::new(&base.db);
    let dry = parse(
        "controle",
        &[("host", "127.0.0.1"), ("mount", "/brut"), ("password", "x"), ("source", "brut")],
        None,
    )
    .unwrap();
    assert_eq!(dry.signal_source, EncoderSignalSource::Dry);
    let stored = service
        .save(&EncoderProfileDto {
            station_id: station,
            ..dry
        })
        .await
        .unwrap();
    assert_eq!(service.get(station).await.unwrap()[0].signal_source, EncoderSignalSource::Dry);
    let source = |name: &str, pairs: &[(&str, &str)], existing| parse(name, pairs, existing).unwrap().signal_source;
    assert_eq!(
        source("controle", &[("bitrate", "96")], Some(&stored)),
        EncoderSignalSource::Dry,
        "option absente : signal garde"
    );
    assert_eq!(
        source("controle", &[("source", "traité")], Some(&stored)),
        EncoderSignalSource::Processed
    );
    assert_eq!(
        source("neuf", &[("host", "h")], None),
        EncoderSignalSource::Processed,
        "traite par defaut"
    );
    assert!(invalid(parse("x", &[("source", "mixte")], None)).contains("traité ou brut"));
}

/// Page « Titrage » de l'administration : format et natures valides, le reste des reglages ne bouge pas.
#[tokio::test]
async fn now_playing_display_is_checked_and_keeps_the_files_and_the_webhook() {
    let base = TestDatabase::new().await;
    let station = add_station(&base.db, "RADIO").await;
    let service = EncoderProfileService::new(&base.db);
    let mut options = service.get_now_playing(station, "RADIO").await.unwrap();
    options.webhook_url = Some("http://127.0.0.1/titres".into());
    service.save_now_playing(station, &options).await.unwrap();

    let display = |title_format, default_display, kinds| NowPlayingDisplay {
        title_format,
        default_display,
        kinds,
        reset_on_other_kinds: true,
    };
    let refuse = async |d: NowPlayingDisplay<'static>| invalid(service.save_now_playing_display(station, "RADIO", &d).await);
    const MUSIC: &[ItemKind] = &[ItemKind::Music];
    assert!(refuse(display(" ", None, MUSIC)).await.contains("Format du titre obligatoire"));
    assert!(refuse(display("{title}", None, &[])).await.contains("au moins une nature"));
    let long: &'static str = Box::leak("t".repeat(129).into_boxed_str());
    assert!(refuse(display(long, None, MUSIC)).await.contains("128 caractères"));
    assert!(refuse(display("{title}", Some(long), MUSIC)).await.contains("Texte par défaut"));

    const KINDS: &[ItemKind] = &[ItemKind::News, ItemKind::Music, ItemKind::News];
    let saved = service
        .save_now_playing_display(station, "RADIO", &display(" {title} ", Some("  "), KINDS))
        .await
        .unwrap();
    assert_eq!(saved.title_format, "{title}");
    assert_eq!(
        saved.default_display.as_deref(),
        Some("RADIO"),
        "sans texte par defaut : le code de la station"
    );
    assert_eq!(saved.webhook_url.as_deref(), Some("http://127.0.0.1/titres"));
    assert_eq!(service.get_now_playing(station, "RADIO").await.unwrap().kinds, saved.kinds);
    assert_eq!(saved.kinds.len(), 2);
}
