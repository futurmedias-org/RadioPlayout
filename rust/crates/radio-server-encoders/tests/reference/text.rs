use radio_audio::AudioFormat;
use radio_contracts::StreamCodec;
use radio_server_encoders::{FfmpegStreamEncoder, StreamRelay, parse_stream_codec};

use crate::lines::Lines;

fn text(name: &str, result: Result<String, radio_contracts::ArgumentError>) -> String {
    result.unwrap_or_else(|e| format!("!{name}: {e}"))
}

fn titled(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

/// Arguments de FFmpeg (encodeur et relais), types, debits annonces, noms de codecs. Le decoupage des lignes de commande, interne, se compare
/// dans `src/support/text.rs` et `src/ffmpeg_stream_encoder.rs`.
#[test]
fn ffmpeg_arguments_are_those_of_the_csharp_version() {
    let mut w = Lines::open("arguments.txt");
    let range = "ArgumentOutOfRangeException";
    for codec in StreamCodec::ALL.iter().copied().chain([StreamCodec::Unknown(9)]) {
        let id = codec.value();
        for rate in [44100, 48000] {
            for ch in [1, 2] {
                let line = FfmpegStreamEncoder::build_arguments(AudioFormat::new(rate, ch), codec, 192, None);
                w.add(&format!("encoder {id} {rate} {ch}"), text(range, line).as_str());
            }
        }
        for extra in ["", "  ", "-af volume=0.5", " -metadata title=\"Ma radio\" "] {
            let line = FfmpegStreamEncoder::build_arguments(AudioFormat::new(48000, 2), codec, 96, Some(extra));
            w.add(&format!("encoder {id} extra <{extra}>"), text(range, line).as_str());
        }
        let relay = StreamRelay::build_arguments("http://127.0.0.1:8000/radio", codec);
        w.add(&format!("relay {id}"), text(range, relay).as_str());
        w.add(&format!("content-type {id}"), FfmpegStreamEncoder::content_type(codec));
        w.add(&format!("lossless {id}"), titled(FfmpegStreamEncoder::is_lossless(codec)));
        w.add(&format!("describe {id}"), FfmpegStreamEncoder::describe(codec, 128).as_str());
        w.show(&format!("nominal {id}"), FfmpegStreamEncoder::nominal_bitrate_kbps(codec, 320));
    }
    for t in [
        None,
        Some(""),
        Some("mp3"),
        Some(" MP3 "),
        Some("Flac"),
        Some("opus"),
        Some("AAC"),
        Some("0"),
        Some("1"),
        Some("-1"),
        Some("+1"),
        Some("ogg"),
        Some("mp3,aac"),
        Some("mp3, opus"),
        Some("aac,flac"),
    ] {
        let parsed = parse_stream_codec(t).map(|c| c.to_string());
        w.add(
            &format!("codec <{}>", t.unwrap_or("null")),
            text("ArgumentException", parsed).as_str(),
        );
    }
    w.skip("split-command");
    w.finish();
}

/// `F0`, `F1`, `F2`, `Math.Round` : les ecritures de nombres dont dependent les textes affiches et les journaux.
#[test]
fn numbers_are_written_like_dotnet() {
    let mut w = Lines::open("numbers.txt");
    let values = [
        0.0,
        0.05,
        0.15,
        0.25,
        0.35,
        0.45,
        0.5,
        1.5,
        2.5,
        3.5,
        0.005,
        0.015,
        0.125,
        0.375,
        1.005,
        12.345,
        99.95,
        999.949,
        1234.5678,
        -0.5,
        -0.04,
        -1.25,
        1e-9,
        123456789.55,
        2.675,
        6.6666,
        0.1 + 0.2,
        1.0,
        10.0,
        100.5,
        101.5,
    ];
    let shown = |v: f64| {
        // .NET passe a l'ecriture scientifique sous 1e-5 : aucun texte du serveur n'en porte.
        if v != 0.0 && v.abs() < 1e-5 {
            format!("{v:E}").replace("E-", "E-0")
        } else {
            v.to_string()
        }
    };
    for v in values {
        let k = shown(v);
        w.show(&format!("F0 {k}"), format!("{v:.0}"));
        w.show(&format!("F1 {k}"), format!("{v:.1}"));
        w.show(&format!("F2 {k}"), format!("{v:.2}"));
        w.show(&format!("round1 {k}"), shown((v * 10.0).round_ties_even() / 10.0));
        w.show(&format!("round0 {k}"), shown(v.round_ties_even()));
        w.show(&format!("text {k}"), k.clone());
    }
    w.finish();
}
