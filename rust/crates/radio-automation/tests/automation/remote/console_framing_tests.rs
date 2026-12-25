//! Decoupage du flux de la console : messages DHD (FD + longueur, echappements, rejeu de la capture reelle), blocs de 16 alignes ou non, flux brut, hexadecimal.

use std::path::Path;

use radio_automation::remote::ConsoleFraming::{Blocks16, Dhd, Raw};
use radio_automation::remote::*;
use radio_contracts::DateTime;

use super::{block, hex};

/// Octets jetes, recalages et octets en attente du lecteur.
fn counters(reader: &ConsoleFrameReader) -> (i64, i64, usize) {
    (reader.discarded_bytes(), reader.resyncs(), reader.buffered())
}

#[test]
fn aligned_stream_yields_one_frame_per_block_even_when_a_block_is_split_across_reads() {
    let mut reader = ConsoleFrameReader::new(Blocks16);
    let (b1, b2) = (block(2, 0x110E_0001, &[1, 1]), block(2, 0x110E_0001, &[1, 0]));
    assert_eq!(reader.push(&[&b1[..], &b2[..10]].concat()), [&b1[..]]);
    assert_eq!(reader.buffered(), 10);
    assert_eq!(reader.push(&b2[10..]), [&b2[..]]);
    assert_eq!(counters(&reader), (0, 0, 0));
    assert!(ConsoleFrameReader::is_plausible_block(&b1));
}

#[test]
fn misaligned_start_is_resynchronised_by_sliding_one_byte_at_a_time() {
    let mut reader = ConsoleFrameReader::new(Blocks16);
    let garbage = vec![0x11, 0x22, 0x33, 0x44, 0x55];
    let blocks = [
        block(1, 0x110E_0002, &[1]),
        block(1, 0x110E_0002, &[0]),
        block(3, 0x110E_0003, &[0xAA, 0xBB, 0xCC]),
    ];
    assert_eq!(reader.push(&[garbage, blocks.concat()].concat()), blocks);
    assert_eq!(counters(&reader), (5, 1, 0));
}

#[test]
fn a_block_without_markers_is_kept_once_the_following_blocks_confirm_the_alignment() {
    let mut reader = ConsoleFrameReader::new(Blocks16);
    let odd = vec![0xFF; 16]; // pas de marqueurs : octets 1, 14 et 15 non nuls
    let stream = [
        block(1, 0x110E_0002, &[1]),
        odd,
        block(1, 0x110E_0002, &[0]),
        block(0, 0x2200_0000, &[]),
    ];
    let why = "un bloc sans marqueurs au milieu d'un flux aligne est livre tel quel";
    assert_eq!(reader.push(&stream.concat()), stream, "{why}");
    assert_eq!(reader.resyncs(), 0);
}

#[test]
fn a_lone_block_without_markers_waits_for_a_decision_then_drain_delivers_it() {
    let mut reader = ConsoleFrameReader::new(Blocks16);
    let stream = [block(1, 0x110E_0002, &[1]), vec![0x5A; 16], block(1, 0x110E_0002, &[0])];
    assert_eq!(reader.push(&stream.concat()), stream[..1]);
    assert_eq!(reader.buffered(), 32, "trop peu d'octets pour trancher : rien n'est perdu");
    assert_eq!(reader.drain(), stream[1..]);
    assert_eq!(reader.buffered(), 0);
}

#[test]
fn flush_delivers_complete_blocks_and_drops_the_partial_tail() {
    let mut reader = ConsoleFrameReader::new(Blocks16);
    let stream = [block(1, 0x110E_0002, &[1]), vec![1, 0, 0, 0, 0, 0, 0]];
    assert_eq!(reader.push(&stream.concat()).len(), 1);
    assert!(reader.flush().is_empty());
    assert_eq!(reader.buffered(), 0);
    assert_eq!(reader.discarded_bytes(), 7);
}

#[test]
fn raw_mode_delivers_each_read_as_a_frame_and_never_resynchronises() {
    let mut reader = ConsoleFrameReader::new(Raw);
    assert_eq!(reader.push(&[1, 2, 3]), [[1, 2, 3]]);
    let seventeen: Vec<u8> = (0..17).map(|i| i * 0x0F).collect();
    assert_eq!(reader.push(&seventeen), [&seventeen[..]]);
    assert!(reader.push(&[]).is_empty());
    assert!(reader.drain().is_empty());
    assert_eq!(counters(&reader), (0, 0, 0));
}

#[test]
fn hex_helpers_format_compact_and_parse_tolerantly() {
    let bytes = vec![0x0A, 0x00, 0x11, 0x0E];
    assert_eq!(console_hex::format(&bytes), "0A 00 11 0E");
    assert_eq!(console_hex::compact(&bytes), "0A00110E");
    assert_eq!(hex("0a-00:11 0e"), bytes);
    assert_eq!(console_hex::try_parse(Some("0A0")), None, "nombre impair de caracteres");
    for text in [Some("0G"), Some(""), None] {
        assert_eq!(console_hex::try_parse(text), None);
    }
    let frame = ConsoleFrame {
        utc: DateTime::utc_now(),
        bytes,
        framing: Blocks16,
    };
    assert_eq!(frame.hex(), "0A 00 11 0E");
}

// ------------------------------------------------------------------ DHD : FD LEN charge utile echappee (protocole reel, capture du 2026-09-24)

#[test]
fn dhd_reader_delivers_the_unescaped_message_with_its_prefix() {
    for (wire, expected) in [
        (
            "FD 0E 50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6",
            "FD 0E 50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6",
        ),
        (
            "FD 0E 50 00 80 D1 F8 0D 1F 80 BA 6B A6 80 BA 6B A6",
            "FD 0E 50 00 80 D1 FD 1F 80 BA 6B A6 80 BA 6B A6",
        ),
        (
            "FD 0E 50 00 80 CF F8 0C F8 0F 80 BA 6B A6 80 BA 6B A6",
            "FD 0E 50 00 80 CF FC FF 80 BA 6B A6 80 BA 6B A6",
        ),
        (
            "FD 0E 50 00 80 CF 9C F8 09 80 BA 6B A6 80 BA 6B A6",
            "FD 0E 50 00 80 CF 9C F9 80 BA 6B A6 80 BA 6B A6",
        ),
        (
            "FD 0E 50 00 80 CF 8C F8 08 80 BA 6B A6 80 BA 6B A6",
            "FD 0E 50 00 80 CF 8C F8 80 BA 6B A6 80 BA 6B A6",
        ),
        (
            "FD 0E 50 00 80 CF 0C F0 80 BA 6B A6 80 BA 6B A6",
            "FD 0E 50 00 80 CF 0C F0 80 BA 6B A6 80 BA 6B A6",
        ),
        ("FD 04 47 00 0F 01", "FD 04 47 00 0F 01"),
        ("FD 06 C9 02 60 28 00 0C", "FD 06 C9 02 60 28 00 0C"),
        ("FD 06 C9 10 60 20 00 0F", "FD 06 C9 10 60 20 00 0F"),
    ] {
        let mut reader = ConsoleFrameReader::new(Dhd);
        let frames = reader.push(&hex(wire));
        assert_eq!(frames, [hex(expected)], "{wire}");
        assert_eq!(counters(&reader), (0, 0, 0));
        assert!(!matches!(
            ConsoleMessage::parse(&frames[0]),
            None | Some(ConsoleMessage::Unknown { .. })
        ));
    }
}

#[test]
fn dhd_reader_splits_two_messages_in_one_read_and_reassembles_one_message_pushed_byte_by_byte() {
    let mut reader = ConsoleFrameReader::new(Dhd);
    let two = reader.push(&hex("FD 04 47 00 0F 01 FD 06 C9 02 60 28 00 0C"));
    assert_eq!(two, [hex("FD 04 47 00 0F 01"), hex("FD 06 C9 02 60 28 00 0C")]);

    let wire = hex("FD 0E 50 00 80 CF F8 0C F8 0F 80 BA 6B A6 80 BA 6B A6");
    let mut got = Vec::new();
    for (i, byte) in wire.iter().enumerate() {
        got.extend(reader.push(&[*byte]));
        if i < wire.len() - 1 {
            assert_eq!(reader.buffered(), i + 1, "les octets du message en cours sont comptes");
        }
    }
    assert_eq!(got, [hex("FD 0E 50 00 80 CF FC FF 80 BA 6B A6 80 BA 6B A6")]);
    assert_eq!(counters(&reader), (0, 0, 0));

    // Un echappement en attente entre deux lectures.
    assert!(reader.push(&hex("FD 06 C9 02 60 28 00 F8")).is_empty());
    assert_eq!(reader.push(&hex("0D")), [hex("FD 06 C9 02 60 28 00 FD")]);
}

#[test]
fn dhd_reader_discards_noise_before_a_start_byte_and_aberrant_lengths_with_one_resync_per_hole() {
    let mut reader = ConsoleFrameReader::new(Dhd);
    assert_eq!(reader.push(&hex("11 22 33 FD 04 47 00 05 01")), [hex("FD 04 47 00 05 01")]);
    assert_eq!(counters(&reader), (3, 1, 0));

    // LEN = 0 et LEN > 64 : du bruit ; le FD suivant recale.
    assert_eq!(reader.push(&hex("FD 00 FD 7F AA BB FD 04 47 00 05 00")), [hex("FD 04 47 00 05 00")]);
    assert_eq!(counters(&reader), (3 + 6, 2, 0), "un seul trou : FD 00, FD 7F, AA, BB");

    // Un message coupe par un nouveau FD est abandonne (ses octets sont jetes), le nouveau message est livre.
    assert_eq!(
        reader.push(&hex("FD 06 C9 02 60 FD 06 C9 03 60 28 00 0C")),
        [hex("FD 06 C9 03 60 28 00 0C")]
    );
    assert_eq!(counters(&reader), (9 + 5, 3, 0));
}

#[test]
fn dhd_reader_never_delivers_a_partial_message_drain_is_empty_and_flush_drops_it() {
    let mut reader = ConsoleFrameReader::new(Dhd);
    assert!(reader.push(&hex("FD 06 C9 02 60")).is_empty());
    assert_eq!(reader.buffered(), 5);
    assert!(reader.drain().is_empty(), "jamais de message partiel en DHD");
    assert_eq!(reader.buffered(), 5, "vider ne jette rien : la suite peut arriver");
    assert_eq!(reader.push(&hex("28 00 0C")), [hex("FD 06 C9 02 60 28 00 0C")]);

    assert!(reader.push(&hex("FD 0E 50 00 80")).is_empty());
    assert!(reader.flush().is_empty());
    assert_eq!(reader.buffered(), 0);
    assert_eq!(reader.discarded_bytes(), 5, "le partiel est jete a la fin de la connexion");
    reader.reset();
    assert_eq!(reader.push(&hex("FD 04 47 00 05 01")).len(), 1);
}

/// Blocs de 16 octets coupes n'importe ou par l'ancien decoupage (seconde session de la capture) : recolles dans l'ordre, ils redonnent les messages.
#[test]
fn dhd_reader_recovers_every_message_from_the_misaligned_blocks_of_the_old_framing() {
    let blocks = [
        "80 CC EC CE FD 06 C8 02 03 44 00 12 FD 0E 50 00",
        "80 CC BC CB 80 BA 6B A6 80 CD 5C D5 FD 06 C8 02",
        "03 44 00 12 FD 0E 50 00 80 CE F8 0C EF 80 BA 6B",
        "A6 80 CD 5C D5 FD 06 C8 02 03 44 00 12 FD 0E 50",
        "00 80 CE F8 0C EF 80 BA 6B A6 80 CD 5C D5 FD 06",
        "C8 02 03 44 00 12 FD 0E 50 00 80 CE F8 0C EF 80",
        "BA 6B A6 80 CE 1C E1 FD 06 C8 02 03 44 00 12 FD",
        "0E 50 00 80 CE F8 0C EF 80 BA 6B A6 80 CE 1C E1",
        "FD 06 C8 02 03 44 00 12 FD 0E 50 00 80 CD BC DB",
        "80 BA 6B A6 80 CE 1C E1 FD 06 C8 02 03 44 00 12",
    ];
    let mut reader = ConsoleFrameReader::new(Dhd);
    let (mut meters, mut values) = (Vec::new(), Vec::new());
    for frame in blocks.iter().flat_map(|b| reader.push(&hex(b))) {
        match ConsoleMessage::parse(&frame).unwrap() {
            ConsoleMessage::Meters(m) => meters.push(m),
            ConsoleMessage::FaderValue(v) => values.push(v),
            other => panic!("message inattendu : {other:?}"),
        }
    }
    assert_eq!(counters(&reader), (4, 1, 0), "le premier bloc commence au milieu d'un message");
    assert_eq!((meters.len(), values.len()), (6, 7));
    let expected = ConsoleFaderValue {
        fader: 2,
        value: 0x344,
        extra: 0x12,
    };
    assert!(values.iter().all(|v| *v == expected));
    assert!(
        meters.iter().any(|m| m.pairs[0] == (0xCEF, 0xCEF)),
        "l'echappement F8 0C se leve en FC"
    );
    let text = "Mesureurs : CEF/CEF · BA6/BA6 · CE1/CE1";
    assert!(meters.into_iter().any(|m| ConsoleMessage::Meters(m).describe() == text));
}

/// Rejeu de la capture entiere de la vraie console (2026-09-24, une ligne « horodatage RX hex » par lecture TCP) : tout se decode, rien n'est jete.
#[test]
fn dhd_reader_replays_the_whole_real_capture_without_loss() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/Radio.Tests/Fixtures/console-capture-20260924.log");
    let capture = std::fs::read_to_string(path).expect("capture de la console");
    let mut reader = ConsoleFrameReader::new(Dhd);
    let (mut reads, mut keys, mut states, mut meters, mut others) = (0, 0, 0, 0, 0);
    let mut fader2 = Vec::new();
    for line in capture.lines() {
        let parts: Vec<_> = line.split_whitespace().collect();
        let [_, "RX", bytes] = parts[..] else { continue };
        reads += 1;
        for frame in reader.push(&hex(bytes)) {
            match ConsoleMessage::parse(&frame) {
                Some(ConsoleMessage::Key(_)) => keys += 1,
                Some(ConsoleMessage::FaderState(s)) => {
                    states += 1;
                    if s.fader == 2 {
                        fader2.push(s.state);
                    }
                }
                Some(ConsoleMessage::Meters(_)) => meters += 1,
                _ => others += 1,
            }
        }
    }
    assert_eq!((reads, keys, states, meters, others), (10_835, 229, 134, 10_472, 0));
    assert_eq!(counters(&reader), (0, 0, 0));
    for state in [0x6028, 0x0028, 0x2028] {
        assert!(fader2.contains(&state));
    }
}
