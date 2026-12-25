//! Lignes speciales de playlist : « Commande », « Flux » (ADR-0030) et « extraits à venir » (ADR-0029), et leur prise en charge par le decodeur FFmpeg.

use radio_audio::{AudioDecoderFactory, AudioError, FfmpegDecoderFactory, TimeSpan};
use radio_automation::PlaylistEntry;
use radio_contracts::ItemKind;

use crate::common::{FMT, secs};

fn of_path(path: &str) -> PlaylistEntry {
    PlaylistEntry {
        file_path: path.to_owned(),
        ..Default::default()
    }
}

#[test]
fn command_stream_and_hook_placeholders_are_recognised() {
    let c = PlaylistEntry::command_entry(" InsertList list=PUB15; PlayNext ", Some("Écran"));
    assert!(c.is_command());
    assert_eq!(c.kind, ItemKind::Command);
    assert_eq!(c.command_text(), "InsertList list=PUB15; PlayNext");
    assert_eq!(c.air_length(), TimeSpan::ZERO, "une commande ne prend pas de temps de backtiming");
    assert!(!c.is_stream());

    let s = PlaylistEntry::stream_entry("http://icecast.local:8000/live", Some("Direct"), 1_800_000);
    assert!(s.is_stream());
    assert_eq!(s.kind, ItemKind::Stream);
    assert_eq!(
        s.air_length(),
        secs(1800.0),
        "duree nominale : le flux s'arrete plus tot s'il tombe"
    );
    assert!(!s.is_command());

    assert!(of_path("https://x/y").is_stream(), "le schema suffit, meme sans type");
    assert!(of_path("command:PlayNext").is_command());
    assert!(!PlaylistEntry::is_url_path(Some(r"C:\a.wav")));
    assert!(PlaylistEntry::is_url_path(Some("icecast://user:pass@host:8000/mount")));

    let h = PlaylistEntry::hook_placeholder(4, PlaylistEntry::HOOK_NOMINAL_MS, None);
    assert_eq!(h.hook_count(), 4);
    assert!(h.is_hook_placeholder());
    assert!(!h.is_command());
    assert!(!h.is_stream());
}

#[test]
fn ffmpeg_factory_accepts_urls_without_touching_the_file_system() {
    let f = FfmpegDecoderFactory::new("ffmpeg-inexistant");
    let urls = [
        "http://stream.example/live",
        "https://x/y.mp3",
        "icecast://user:pass@host:8000/mount",
        "srt://host:9000",
    ];
    for url in urls {
        assert!(FfmpegDecoderFactory::is_url(url));
        assert!(f.supports(url));
        f.open(url, FMT).expect("FFmpeg ne demarre qu'a la premiere lecture");
    }
    assert!(!FfmpegDecoderFactory::is_url(r"C:\audio\x.mp3"));
    assert!(matches!(f.open(r"C:\nope\missing.mp3", FMT), Err(AudioError::FileNotFound { .. })));
}
