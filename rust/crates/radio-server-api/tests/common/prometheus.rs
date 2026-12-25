//! Analyseur strict du format texte de Prometheus (0.0.4), plus les regles de « promtool check metrics » qui comptent ici : les tests d'export lisent la sortie
//! reelle de /metrics avec lui. Portage de `Api/PrometheusText.cs`.

use std::collections::{BTreeMap, HashSet};

#[derive(Debug)]
pub struct Sample {
    pub name: String,
    pub labels: BTreeMap<String, String>,
    pub value: f64,
}

#[derive(Debug, Default)]
pub struct Family {
    pub kind: Option<String>,
    pub help: Option<String>,
    pub samples: Vec<Sample>,
}

#[derive(Debug)]
pub struct Families(pub BTreeMap<String, Family>);

/// Toutes les metriques de l'export, une fois la station a l'antenne et ses sorties lancees.
pub const ALL_FAMILIES: [&str; 36] = [
    "radio_server_info",
    "radio_server_uptime_seconds",
    "radio_server_database_cache_age_seconds",
    "radio_metrics_collect_errors_total",
    "process_start_time_seconds",
    "process_cpu_seconds_total",
    "process_resident_memory_bytes",
    "process_num_threads",
    "radio_station_hosted",
    "radio_station_on_air",
    "radio_station_studio_on_air",
    "radio_station_mode",
    "radio_station_item_remaining_seconds",
    "radio_station_schedule_offset_seconds",
    "radio_station_pending_items",
    "radio_station_listeners",
    "radio_station_health_status",
    "radio_station_health_check_status",
    "radio_station_silence_active",
    "radio_station_silence_duration_seconds",
    "radio_station_air_peak_dbfs",
    "radio_station_air_rms_dbfs",
    "radio_station_database_up",
    "radio_station_database_pending_writes",
    "radio_station_scheduled_ahead_seconds",
    "radio_station_media_missing_items",
    "radio_station_secours_ready",
    "radio_encoder_connected",
    "radio_encoder_sent_bytes_total",
    "radio_encoder_reconnects_total",
    "radio_encoder_restarts_total",
    "radio_encoder_dropped_blocks_total",
    "radio_processing_state",
    "radio_processing_output_level_db",
    "radio_processing_restarts_total",
    "radio_incidents_total",
];

/// Metriques du stockage S3 des piges (ADR-0057) : seulement quand l'envoi est actif, donc pas dans [`ALL_FAMILIES`].
pub const AIRCHECK_S3_FAMILIES: [&str; 12] = [
    "radio_aircheck_s3_pending_files",
    "radio_aircheck_s3_pending_bytes",
    "radio_aircheck_s3_oldest_pending_age_seconds",
    "radio_aircheck_s3_late",
    "radio_aircheck_s3_low_disk",
    "radio_aircheck_s3_remote_files",
    "radio_aircheck_s3_missing_files",
    "radio_aircheck_s3_uploaded_files_total",
    "radio_aircheck_s3_uploaded_bytes_total",
    "radio_aircheck_s3_failures_total",
    "radio_aircheck_s3_last_upload_timestamp_seconds",
    "radio_aircheck_local_free_bytes",
];

impl Families {
    /// La valeur d'une serie, par ses etiquettes ; `None` si elle n'existe pas.
    pub fn value(&self, name: &str, labels: &[(&str, &str)]) -> Option<f64> {
        let has = |s: &&Sample| labels.iter().all(|(n, v)| s.labels.get(*n).is_some_and(|found| found == v));
        self.0.get(name)?.samples.iter().find(has).map(|s| s.value)
    }

    pub fn names(&self) -> Vec<&str> {
        self.0.keys().map(String::as_str).collect()
    }
}

fn is_name(text: &str, colon: bool) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || (colon && c == ':');
    !text.is_empty() && !text.starts_with(|c: char| c.is_ascii_digit()) && text.chars().all(word)
}

pub fn parse(text: &str) -> Result<Families, String> {
    let lines = text.strip_suffix('\n').ok_or("la derniere ligne doit finir par un saut de ligne")?;
    if text.contains('\r') {
        return Err("retour chariot".into());
    }
    let mut families = BTreeMap::<String, Family>::new();
    let mut series = HashSet::new();
    let mut current = String::new();
    for line in lines.split('\n') {
        if line.starts_with('#') {
            let parts: Vec<&str> = line.splitn(4, ' ').collect();
            let ["#", kind @ ("HELP" | "TYPE"), name, value] = parts[..] else {
                return Err(format!("commentaire inattendu : {line}"));
            };
            if !is_name(name, true) {
                return Err(format!("nom invalide : {name}"));
            }
            if current != name {
                if families.contains_key(name) {
                    return Err(format!("famille {name} en deux morceaux"));
                }
                name.clone_into(&mut current);
            }
            let family = families.entry(name.to_owned()).or_default();
            if !family.samples.is_empty() {
                return Err(format!("{kind} de {name} apres ses echantillons"));
            }
            let slot = if kind == "HELP" {
                unescape(value, false).ok_or_else(|| format!("echappement invalide dans le HELP de {name}"))?;
                &mut family.help
            } else if ["counter", "gauge"].contains(&value) {
                &mut family.kind
            } else {
                return Err(format!("type inattendu pour {name} : {value}"));
            };
            if slot.replace(value.to_owned()).is_some() {
                return Err(format!("second {kind} pour {name}"));
            }
            continue;
        }
        let sample = parse_sample(line).ok_or_else(|| format!("echantillon illisible : {line}"))?;
        let family = families.get_mut(&current).filter(|_| current == sample.name);
        let family = family
            .filter(|f| f.help.is_some() && f.kind.is_some())
            .ok_or_else(|| format!("echantillon {} sans HELP et TYPE juste avant", sample.name))?;
        if !series.insert(format!("{}{:?}", sample.name, sample.labels)) {
            return Err(format!("serie en double : {line}"));
        }
        family.samples.push(sample);
    }
    for (name, family) in &families {
        lint(name, family).map_err(|problem| format!("{name} : {problem}"))?;
    }
    Ok(Families(families))
}

fn lint(name: &str, f: &Family) -> Result<(), &'static str> {
    // Unites que promtool refuse au profit de l'unite de base.
    const UNITS: [&str; 11] = [
        "milliseconds",
        "ms",
        "microseconds",
        "minutes",
        "hours",
        "days",
        "weeks",
        "kilobytes",
        "megabytes",
        "gigabytes",
        "percent",
    ];
    let words: Vec<&str> = name.split('_').collect();
    match f {
        _ if f.kind.is_none() || f.help.as_ref().is_none_or(|h| h.trim().is_empty()) => Err("HELP et TYPE obligatoires"),
        _ if f.samples.is_empty() => Err("famille sans echantillon"),
        _ if (f.kind.as_deref() == Some("counter")) != name.ends_with("_total") => Err("un compteur, et lui seul, finit par _total"),
        _ if ["count", "sum", "bucket"].contains(&words[words.len() - 1]) => Err("suffixe reserve aux histogrammes"),
        _ if words[1..].iter().any(|w| UNITS.contains(w)) => Err("unite de base attendue (secondes, octets)"),
        _ if f
            .samples
            .iter()
            .any(|s| s.labels.contains_key("le") || s.labels.contains_key("quantile")) =>
        {
            Err("etiquette reservee")
        }
        _ => Ok(()),
    }
}

fn unescape(text: &str, quote: bool) -> Option<String> {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next()? {
                '\\' => '\\',
                'n' => '\n',
                '"' if quote => '"',
                _ => return None,
            },
            c => c,
        });
    }
    Some(out)
}

fn parse_sample(line: &str) -> Option<Sample> {
    let (name, mut rest) = line.split_at(line.find(['{', ' '])?);
    let mut labels = BTreeMap::new();
    if let Some(inside) = rest.strip_prefix('{') {
        rest = inside;
        loop {
            if let Some(after) = rest.strip_prefix('}') {
                rest = after;
                break;
            }
            let (label, value) = rest.split_once("=\"")?;
            let mut escaped = false;
            let end = value.find(|c| {
                let end = c == '"' && !escaped;
                escaped = c == '\\' && !escaped;
                end
            })?;
            if !is_name(label, false) || labels.insert(label.to_owned(), unescape(&value[..end], true)?).is_some() {
                return None;
            }
            rest = &value[end + 1..];
            match rest.strip_prefix(',') {
                Some(after) => rest = after,
                None if rest.starts_with('}') => {}
                None => return None,
            }
        }
    }
    let raw = rest.strip_prefix(' ')?;
    let value = match raw {
        "NaN" => f64::NAN,
        "+Inf" => f64::INFINITY,
        "-Inf" => f64::NEG_INFINITY,
        // Rust accepterait aussi « inf » ou « infinity ».
        raw if raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'.' | b'-' | b'+' | b'e' | b'E')) => raw.parse().ok()?,
        _ => return None,
    };
    is_name(name, true).then(|| Sample {
        name: name.to_owned(),
        labels,
        value,
    })
}
