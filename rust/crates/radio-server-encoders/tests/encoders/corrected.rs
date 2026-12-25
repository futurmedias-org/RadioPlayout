//! Defauts de la version C# corriges ici (et la seulement). Chaque test dit ce que faisait la version C#.

use std::net::TcpListener;
use std::sync::Arc;
use std::time::Instant;

use radio_contracts::{DateTime, EncoderProfileDto, EncoderState, ItemKind, StreamCodec, StreamServerKind};
use radio_server_encoders::diagnostics::MiniShoutcastServer;
use radio_server_encoders::{
    AudioLogger, AudioLoggerOptions, EncoderManager, FfmpegStreamEncoder, NowPlayingOptions, StreamEncoder, StreamEncoderOptions,
    TonePcmSource, stream_connection_tester,
};

use crate::common::log::Journal;
use crate::common::{TempDir, wait_until};
use crate::{ffmpeg_or_skip, format, profile, secs};

fn tone() -> Arc<TonePcmSource> {
    Arc::new(TonePcmSource::new(format()))
}

fn manager(options: NowPlayingOptions) -> EncoderManager {
    EncoderManager::with_source(1, "RADIO", "ffmpeg", tone(), Some(options))
}

/// Version C# : les exports ecrivaient le meme fichier temporaire en meme temps. Trois titres d'affilee : un ancien titre restait dans le fichier
/// 44 fois sur 200, avec des avertissements au journal.
#[tokio::test(flavor = "multi_thread")]
async fn close_titles_leave_the_last_one_in_the_files_without_a_warning() {
    let dir = TempDir::new("radio-titres-proches");
    let journal = Journal::start();
    for round in 0..200 {
        let file = dir.file(&format!("{round}.txt"));
        let manager = manager(NowPlayingOptions {
            text_file: Some(file.to_string_lossy().into_owned()),
            ..Default::default()
        });
        let exports = ["Un", "Deux", "Trois"].map(|title| {
            manager
                .set_now_playing(ItemKind::Music, "A", title, 1000, DateTime::utc_now())
                .unwrap()
        });
        for export in exports {
            export.await.unwrap();
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "A - Trois", "tour {round}");
    }
    let warnings = journal.matching("Export now-playing");
    assert!(warnings.is_empty(), "{warnings:?}");
}

/// Version C# : le delai de 5 s sortait en `TaskCanceledException`, ni attrapee ni ecrite.
#[tokio::test(flavor = "multi_thread")]
async fn a_webhook_that_never_answers_is_written_to_the_log() {
    let mute = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/muet", mute.local_addr().unwrap());
    let journal = Journal::start();
    let manager = manager(NowPlayingOptions {
        webhook_url: Some(url.clone()),
        ..Default::default()
    });
    let export = manager.set_now_playing(ItemKind::Music, "A", "T", 1000, DateTime::utc_now());
    export.unwrap().await.unwrap();
    assert_eq!(
        journal.matching(&url),
        [format!(
            "Warning Webhook now-playing {url} : The request was canceled due to the configured HttpClient.Timeout of 5 seconds elapsing."
        )]
    );
}

/// Version C# : un fichier impossible a ouvrir a l'heure ronde (ici un dossier a sa place) arretait l'enregistrement jusqu'a l'heure suivante,
/// meme quand l'obstacle disparaissait aussitot.
#[tokio::test(flavor = "multi_thread")]
async fn an_hour_file_that_could_not_be_opened_is_retried_without_waiting_for_the_next_hour() {
    let ffmpeg = ffmpeg_or_skip!();
    let root = TempDir::new("radio-logger-reprise");
    let journal = Journal::start();
    let options = AudioLoggerOptions {
        min_free_bytes: 0,
        ..AudioLoggerOptions::new(root.path(), "RADIO")
    };
    // Dix fois plus vite que l'horloge : 10:59:50, l'heure ronde dans une seconde, un nouvel essai par seconde.
    let (start, started) = (DateTime::utc(2026, 9, 21, 10, 59, 50), Instant::now());
    let now = Arc::new(move || start.add_ms(started.elapsed().as_millis() as i64 * 10));
    let logger = AudioLogger::with_time(options, &ffmpeg, tone(), now).unwrap();
    let blocked = root.file("RADIO/2026-09-21/11.mp3");
    std::fs::create_dir_all(&blocked).unwrap();
    logger.start().unwrap();
    assert!(logger.status().is_recording);

    assert!(wait_until(secs(10), || !logger.status().is_recording).await);
    assert!(wait_until(secs(2), || logger.status().last_error.is_some()).await);
    let said = |text: &str| {
        journal
            .matching(text)
            .into_iter()
            .filter(|l| l.contains("Logger d'antenne"))
            .count()
    };
    crate::pause_ms(2500).await;
    assert_eq!(said("nouvel essai toutes les 10 s"), 1, "une seule ligne, pas une par essai");
    assert!(!logger.status().is_recording);

    std::fs::remove_dir(&blocked).unwrap();
    assert!(
        wait_until(secs(5), || blocked.is_file() && logger.status().is_recording).await,
        "{:?}",
        logger.status().last_error
    );
    assert!(wait_until(secs(2), || logger.status().last_error.is_none()).await);
    let before = logger.status().bytes_written;
    assert!(wait_until(secs(5), || logger.status().bytes_written > before).await);
    logger.dispose().await;
}

/// Version C# : le test essayait le port de base pour un montage « 0 », alors que le flux part sur port + 1 : il annoncait un refus pour une sortie
/// qui marche.
#[tokio::test(flavor = "multi_thread")]
async fn the_connection_test_tries_the_port_that_the_stream_will_use() {
    let base_port = crate::stream_encoder::free_port_pair();
    let server = MiniShoutcastServer::new(base_port, "hackme");
    server.start().unwrap();
    for mount in ["", "0", "-3"] {
        let output = EncoderProfileDto {
            server_kind: StreamServerKind::Shoutcast,
            mount: mount.to_owned(),
            ..profile(base_port)
        };
        let result = stream_connection_tester::test(&output, None).await;
        assert!(result.success, "montage « {mount} » : {}", result.message);
    }
}

/// Version C# : le titre d'un element qui part pendant l'arret d'un encodeur levait `ObjectDisposedException` chez l'appelant.
#[tokio::test(flavor = "multi_thread")]
async fn a_title_sent_to_a_stopped_encoder_is_ignored() {
    let encoder = StreamEncoder::new(profile(1), "ffmpeg", tone(), StreamEncoderOptions::default());
    encoder.dispose().await;
    encoder.set_metadata("Trop tard");
    assert_eq!(encoder.status().state, EncoderState::Stopped);
}

/// Version C# : le FFmpeg deja lance restait en vie, sans proprietaire, quand le processeur externe ne se lancait pas.
#[cfg(target_os = "linux")]
#[test]
fn ffmpeg_does_not_outlive_an_external_processor_that_cannot_start() {
    let ffmpeg = ffmpeg_or_skip!();
    let marker = format!("comment=orphelin-{}", std::process::id());
    let running = || {
        let processes = std::fs::read_dir("/proc").unwrap().flatten();
        processes
            .filter_map(|p| std::fs::read(p.path().join("cmdline")).ok())
            .any(|line| line.windows(marker.len()).any(|w| w == marker.as_bytes()))
    };
    let encoder = |processor| {
        let extra = format!("-metadata {marker}");
        FfmpegStreamEncoder::new(
            &ffmpeg,
            format(),
            StreamCodec::Mp3,
            96,
            Arc::new(|_: &[u8]| {}),
            processor,
            Some(&extra),
        )
    };
    let alone = encoder(None);
    alone.start().unwrap();
    assert!(running(), "FFmpeg se reconnait a sa ligne de commande");
    alone.stop();

    let failing = encoder(Some("/nexiste/processeur"));
    assert!(failing.start().is_err());
    drop(failing);
    assert!(crate::common::wait_blocking(secs(5), || !running()));
}
