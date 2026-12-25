//! Fonctions sans état comparées à celles du C# (`golden/pure.json`) : chaque ligne donne une entrée et ce que le C# en a fait.

use std::collections::BTreeMap;
use std::io::Cursor;

use radio_audio::{AudioFormat, DspStage, TimeSpan};
use radio_client_core::ClientConfig;
use radio_client_core::api::api_client::{ApiClient, token_times};
use radio_client_core::api::token_renewer::TokenRenewer;
use radio_client_core::audio_api_policy;
use radio_client_core::client_themes;
use radio_client_core::listen_volume::{ListenVolumeStage, ListenVolumes};
use radio_client_core::local_media_cache::LocalMediaCache;
use radio_client_core::media_store::PathMapping;
use radio_client_core::station_ordering;
use radio_client_core::user_admin_store::user_admin_rules;
use radio_client_core::wav_peak_reader;
use url::Url;

use super::round_trip;
use super::scratch::Scratch;

type Section = BTreeMap<String, Option<String>>;

fn check(name: &str, convert: impl Fn(&str) -> Option<String>) {
    check_where(name, |_| true, convert);
}

fn check_where(name: &str, keep: impl Fn(&str) -> bool, convert: impl Fn(&str) -> Option<String>) {
    let golden: BTreeMap<String, Section> = serde_json::from_str(include_str!("../golden/pure.json")).unwrap();
    let section = &golden[name];
    assert!(!section.is_empty());
    let failures: Vec<String> = section
        .iter()
        .filter(|(input, _)| keep(input))
        .filter_map(|(input, csharp)| {
            let rust = convert(input);
            (rust != *csharp).then(|| format!("{input:?}\n  C#   {csharp:?}\n  Rust {rust:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "{name} : {} écarts\n{}", failures.len(), failures.join("\n"));
}

fn flag(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

#[test]
fn update_addresses() {
    check("adresse_mise_a_jour", |line| {
        let (update, server) = line.split_once('|').unwrap();
        ClientConfig::derive_update_url(Some(update), Some(server))
    });
}

#[test]
fn fingerprints() {
    check("empreinte", |f| {
        let normalized = ClientConfig::normalize_fingerprint(f);
        let valid = flag(ClientConfig::is_fingerprint(&normalized));
        Some(format!("{normalized} {valid} {}", flag(ClientConfig::is_fingerprint(f))))
    });
}

#[test]
fn mapped_paths() {
    check("chemins", |line| {
        let mut parts = line.splitn(3, '|');
        let mapping = PathMapping::new(parts.next().unwrap(), parts.next().unwrap());
        Some(mapping.map(parts.next().unwrap()))
    });
}

#[test]
fn cached_file_names() {
    let tmp = Scratch::new();
    let cache = LocalMediaCache::new(tmp.dir(), 0).unwrap();
    check("cache", |path| {
        Some(cache.local_path_for(path).file_name().unwrap().to_str().unwrap().to_owned())
    });
}

#[test]
fn composed_themes() {
    check("themes", |description| {
        let theme = client_themes::compose(description)?;
        let mut colors: Vec<String> = theme.colors.iter().map(|(name, color)| format!("{name}={color}")).collect();
        colors.sort_by(|a, b| a.split('=').next().cmp(&b.split('=').next()));
        Some(format!("{} {}", theme.name, colors.join(" ")))
    });
}

#[test]
fn token_dates() {
    check("jeton", |token| {
        let (issued, expires) = token_times::read(Some(token));
        let shown = |date: Option<_>| date.map(round_trip).unwrap_or_default();
        Some(format!("{} {}", shown(issued), shown(expires)))
    });
}

#[test]
fn renewal_schedule() {
    check("renouvellement", |line| {
        let (what, value) = line.split_once(' ').unwrap();
        Some(match what {
            "seuil" => {
                let ticks = value.parse::<f64>().unwrap() * 600_000_000.0;
                TokenRenewer::threshold(TimeSpan::from_ticks(ticks as i64)).ticks().to_string()
            }
            _ => TokenRenewer::retry_delay(value.parse().unwrap()).total_seconds().to_string(),
        })
    });
}

#[tokio::test]
async fn socket_addresses() {
    check("socket", |line| {
        let (base, code) = line.split_once('|').unwrap();
        let api = ApiClient::new(Url::parse(base).unwrap(), None);
        Some(api.web_socket_url(code).unwrap().to_string())
    });
}

#[test]
fn account_rules() {
    check("comptes", |line| {
        if line == "stations" {
            return Some(user_admin_rules::normalize_stations(&[" a ", "B", "b", "", "é"].map(str::to_owned)).join(","));
        }
        let (what, value) = line.split_once(' ').unwrap();
        if what == "nom" {
            return user_admin_rules::username_error(value);
        }
        let error = |required| user_admin_rules::password_error(value, required).unwrap_or_default();
        Some(format!("{}|{}", error(true), error(false)))
    });
}

#[test]
fn station_order() {
    const CODES: [&str; 5] = ["RADIO2", "alpha", "Beta", "RADIO1", "été"];
    check("ordre", |line| {
        if line == "propre" {
            return Some(station_ordering::clean([" a ", "A", "", "b"]).join(","));
        }
        let (what, preferred) = line.split_once(' ').unwrap();
        let preferred: Vec<String> = preferred.split(',').filter(|c| !c.is_empty()).map(str::to_owned).collect();
        Some(match what {
            "tri" => station_ordering::sort(CODES, |c| c, &preferred).join(","),
            _ => station_ordering::merge(&CODES, &preferred).join(","),
        })
    });
}

#[test]
fn listening_volumes() {
    let stage = ListenVolumeStage::new();
    stage.prepare(AudioFormat::new(48000, 2));
    let mut blocks = Vec::new();
    for gain in [1.0, 0.25, f32::NAN, 0.0] {
        stage.set_target_gain(gain);
        let mut samples: Vec<f32> = (0..1024i16)
            .map(|i| (f32::from(i) * 0.1).sin() * if i % 2 == 0 { 0.5 } else { -1.2 })
            .collect();
        stage.process(&mut samples, 512).unwrap();
        let hash = samples
            .iter()
            .fold(2_166_136_261u32, |h, v| (h ^ v.to_bits()).wrapping_mul(16_777_619));
        let (left, right) = stage.input_peak();
        blocks.push(format!("{hash:08X} {} {left} {right}", stage.current_gain()));
    }
    // Les blocs partent d'un sinus, dont le dernier bit change avec la bibliothèque du système : ils ne se comparent que là où ils ont été écrits.
    let keep = |line: &str| cfg!(target_os = "linux") || !line.starts_with("bloc ");
    check_where("volume", keep, |line| {
        if let Some(block) = line.strip_prefix("bloc ") {
            return Some(blocks[block.parse::<usize>().unwrap()].clone());
        }
        let percent = line.parse().unwrap();
        let db = ListenVolumes::to_db(percent);
        let db = if db.is_infinite() { "-Infinity".to_owned() } else { db.to_string() };
        Some(format!("{:08X} {db}", ListenVolumes::to_linear(percent).to_bits()))
    });
}

#[test]
fn wave_peaks() {
    check("ondes", |line| {
        let (name, hex) = line.split_once('|').unwrap();
        let bytes: Vec<u8> = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
            .collect();
        let wave = wav_peak_reader::read(&mut Cursor::new(bytes), wav_peak_reader::MS_PER_COLUMN);
        Some(match wave {
            Ok(Some(w)) => {
                let peaks: String = w.peaks.iter().map(|p| format!("{p:02X}")).collect();
                format!("{} {} {peaks}", w.duration_ms, w.ms_per_column)
            }
            // Un bloc « fmt » de moins de 16 octets fait sortir le C# de son tableau : ici, ce n'est pas un WAV.
            Ok(None) if name == "format_court" => "ArgumentOutOfRangeException".to_owned(),
            Ok(None) => "nul".to_owned(),
            Err(_) => "EndOfStreamException".to_owned(),
        })
    });
}

#[test]
fn audio_drivers() {
    check("api_audio", |line| {
        let (value, mac) = line.split_once('|').unwrap();
        Some(audio_api_policy::name(audio_api_policy::resolve_for(value, mac == "True")).to_owned())
    });
}
