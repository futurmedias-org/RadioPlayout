//! Lecture des tags, comparee a celle du C# (TagLibSharp) sur les memes fichiers.
//!
//! `golden/tags` : fichiers ecrits par ffmpeg, par TagLibSharp (`riche.*`) et octet par octet (cas ou les bibliotheques divergent) ; `golden/tags.txt` : ce
//! que le C# en lit.

use std::fmt::Write;
use std::path::Path;

use radio_server_data::scanning::{FileTags, read_tags};

fn text(value: Option<&str>) -> String {
    value.map_or("null".into(), |v| {
        format!(
            "\"{}\"",
            v.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
        )
    })
}

fn number(value: Option<i32>) -> String {
    value.map_or("null".into(), |v| v.to_string())
}

fn describe(name: &str, t: &FileTags) -> String {
    let mut out = format!("{name}\n");
    let lines = [
        ("Title", text(Some(&t.title))),
        ("Artist", text(Some(&t.artist))),
        ("Album", text(t.album.as_deref())),
        ("AlbumArtist", text(t.album_artist.as_deref())),
        ("Year", number(t.year)),
        ("Genre", text(t.genre.as_deref())),
        ("Publisher", text(t.publisher.as_deref())),
        ("Author", text(t.author.as_deref())),
        ("Composer", text(t.composer.as_deref())),
        ("Isrc", text(t.isrc.as_deref())),
        ("Bpm", number(t.bpm)),
        ("MusicalKey", text(t.musical_key.as_deref())),
        ("Comment", text(t.comment.as_deref())),
        ("DurationMs", number(Some(t.duration_ms))),
        ("SampleRate", number(t.sample_rate)),
        ("Channels", number(t.channels)),
        ("BitrateKbps", number(t.bitrate_kbps)),
        ("Codec", text(t.codec.as_deref())),
    ];
    for (field, value) in lines {
        writeln!(out, "  {field} = {value}").unwrap();
    }
    out
}

/// Ecarts connus. `None` : la valeur du C# est fausse, celle du Rust n'est pas figee ici.
const KNOWN: &[(&str, &str, Option<&str>)] = &[
    // TagLibSharp ne mesure pas un flux ADTS brut (36 003 kbit/s).
    ("Brut - Aac.aac", "DurationMs", None),
    ("Brut - Aac.aac", "BitrateKbps", None),
    // Le C# y compte les en-tetes du fichier.
    ("id3.aiff", "BitrateKbps", Some("128")),
    // Le silence d'amorce d'un Opus, 6 ms.
    ("riche.opus", "DurationMs", Some("1000")),
    ("tags.opus", "DurationMs", Some("1000")),
    // Texte RIFF qui n'est pas de l'UTF-8 : le C# garde « \u{fffd}t\u{fffd} », ici le champ est absent.
    ("infolatin.wav", "Title", Some("\"infolatin\"")),
    // Champ present deux fois : le C# garde le premier, ou les deux pour IART.
    ("deux.mp3", "Title", Some("\"Deux\"")),
    ("deux.mp3", "Artist", Some("\"B\"")),
    ("videinfo.wav", "AlbumArtist", Some("\"A\"")),
    ("g2.mp3", "Year", Some("2003")),
];

#[test]
fn tags_are_those_the_csharp_reads() {
    let golden = include_str!("golden/tags.txt");
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/tags");
    let mut differences = String::new();
    for expected in golden.split_inclusive("\n").fold(Vec::<String>::new(), |mut files, line| {
        if !line.starts_with("  ") {
            files.push(String::new());
        }
        files.last_mut().unwrap().push_str(line);
        files
    }) {
        let name = expected.lines().next().unwrap();
        let read = describe(name, &read_tags(directory.join(name).to_str().unwrap()));
        for (a, b) in expected.lines().zip(read.lines()).filter(|(a, b)| a != b) {
            let (field, value) = b.trim().split_once(" = ").unwrap();
            // Une annee ID3v1 a trois chiffres (« 199 ») n'est pas lue.
            let short_year = name.starts_with("v1genre") && b.trim() == "Year = null";
            if short_year
                || KNOWN
                    .iter()
                    .any(|(n, f, v)| *n == name && *f == field && v.is_none_or(|v| v == value))
            {
                continue;
            }
            writeln!(differences, "{name} : C# {} ; Rust {}", a.trim(), b.trim()).unwrap();
        }
    }
    assert_eq!(differences, "");
}
