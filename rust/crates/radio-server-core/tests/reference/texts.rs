//! Regles pures : noms de fichiers, textes montres a Discord, adresses, durees, codes, statistiques des serveurs de diffusion, manifestes.

use std::cmp::Ordering;

use chrono::{NaiveDate, TimeDelta};
use radio_contracts::{AsRunExportFormat, DateTime, ItemKind};
use radio_server_core::administration::StationAdminService;
use radio_server_core::airchecks::AircheckS3Settings;
use radio_server_core::alerts::{AlertWebhookService, DiscordWebhookUrl, alert_events, alert_text};
use radio_server_core::encoders::{HouseIcecastOptions, StereoToolStore, parse_icecast, parse_shoutcast, parse_shoutcast_v1};
use radio_server_core::encoders::{relay_rules, safe_name, stereo_tool_settings};
use radio_server_core::reporting::ReportService;
use radio_server_core::updates::PosteFeedMirror;
use radio_server_core::{MediaLibraryService, sanitize_file_name};
use serde_json::Value;

use super::{flag, or_empty, or_null};
use crate::common::{assert_golden, golden};

fn s3() -> AircheckS3Settings {
    AircheckS3Settings {
        enabled: true,
        endpoint: "https://s3.exemple.org".into(),
        bucket: "piges".into(),
        prefix: "a/b".into(),
        access_key: "x".into(),
        secret_key: "y".into(),
        ..Default::default()
    }
}

fn int(value: &Value) -> i32 {
    value.as_i64().unwrap().try_into().unwrap()
}

fn answer(what: &str, args: &[Value]) -> String {
    let given = |i: usize| args[i].as_str();
    let text = |i: usize| args[i].as_str().unwrap_or_default();
    match what {
        "fichier" => sanitize_file_name(text(0)),
        "preset" => safe_name(given(0)),
        "propre" => alert_text::clean(given(0), int(&args[1]) as usize),
        "adresse?" => flag(AlertWebhookService::looks_like_address(given(0))).to_owned(),
        "duree" => alert_text::duration(TimeDelta::milliseconds(int(&args[0]).into())),
        "hms" => ReportService::hms(int(&args[0])),
        "webhook" => DiscordWebhookUrl::mask(given(0)),
        "evenements" => alert_events::chosen_by(text(0)).join(","),
        "rangés" => alert_events::to_stored(&text(0).split(',').collect::<Vec<_>>()),
        "evenement" => {
            let e = alert_events::find(given(0)).unwrap();
            format!(
                "{}|{}|{}|{}|{}|{}|{}|{}",
                e.label,
                e.severity,
                alert_events::severity_label(e.severity),
                e.help,
                or_empty(e.recovery_title),
                e.confirm_seconds,
                flag(e.on_by_default),
                flag(e.has_end())
            )
        }
        "mount" => or_null(relay_rules::normalize(given(0))),
        "mount-station" => HouseIcecastOptions::mount_for(text(0)),
        "maison" => {
            let house = HouseIcecastOptions::from_config(|key| args[0].get(key)?.as_str().map(str::to_owned));
            or_null(house.map(|h| {
                format!(
                    "{h}|{}|{}|{}|{}|{}",
                    h.port,
                    h.source_user,
                    or_empty(h.source_password.as_ref().map(String::len)),
                    or_empty(h.public_url.as_ref()),
                    or_empty(h.public_url_for("RADIO"))
                )
            }))
        }
        "icecast" => or_null(parse_icecast(text(0), text(1)).map(|n| n.to_string())),
        "shoutcast" => or_null(parse_shoutcast(text(0)).map(|n| n.to_string())),
        "shoutcast-v1" => or_null(parse_shoutcast_v1(text(0)).map(|n| n.to_string())),
        "niveau" => stereo_tool_settings::clamp_output_gain_db(args[0].as_f64().unwrap()).to_string(),
        "niveau-lu" => stereo_tool_settings::parse_output_gain_db(given(0)).to_string(),
        "licence" => or_null(StereoToolStore::licence_error(given(0)).map(str::to_owned)),
        "licence-texte" => StereoToolStore::licence_text(given(0).is_some(), given(0)),
        "code-station" => or_null(StationAdminService::code_error(given(0))),
        "fuseau" => or_null(StationAdminService::time_zone_error(given(0))),
        "nature" => MediaLibraryService::kind_label(ItemKind::from_value(int(&args[0]))).to_owned(),
        "releve" => ReportService::file_name_for(
            text(0),
            AsRunExportFormat::from_value(int(&args[1])),
            DateTime::local(2026, 7, 1, 0, 0, 0),
            DateTime::local(2026, 8, 1, 0, 0, 0),
        ),
        "cle-s3" => match s3().parse_key(text(0), "RADIO", ".mp3") {
            Some((date, hour)) => format!("{date} {hour}"),
            None => "non".to_owned(),
        },
        "cle-s3-ecrite" => s3().key_for(
            text(0),
            NaiveDate::from_ymd_opt(2026, 7, 1).unwrap(),
            &format!("{:02}", int(&args[1])),
            ".mp3",
        ),
        "s3-texte" => {
            let off = AircheckS3Settings {
                enabled: false,
                endpoint: "http://a".into(),
                bucket: "b".into(),
                ..Default::default()
            };
            format!("{}|{off}", s3())
        }
        "versions" => match PosteFeedMirror::compare(text(0), text(1)) {
            Ordering::Less => "-1",
            Ordering::Equal => "0",
            Ordering::Greater => "1",
        }
        .to_owned(),
        "manifeste" => match PosteFeedMirror::parse(text(0), "stable") {
            Ok(m) => {
                let files: Vec<_> = m.files.iter().map(|f| format!("{}:{}:{}", f.name, f.size, f.sha256)).collect();
                format!(
                    "{}|{}|{}|{}|{}.{}|{}",
                    m.channel,
                    m.version,
                    or_empty(m.commit),
                    or_empty(m.built_utc.map(|d| d.naive().format("%Y-%m-%d %H:%M:%S"))),
                    m.contract_major,
                    m.contract_minor,
                    files.join(",")
                )
            }
            // Le detail d'un JSON illisible est celui du lecteur.
            Err(text) if text.starts_with("manifeste illisible") => "REFUS manifeste illisible".to_owned(),
            Err(text) => format!("REFUS {text}"),
        },
        other => panic!("cas inconnu : {other}"),
    }
}

#[test]
fn pure_rules_answer_like_the_reference() {
    let expected = golden("texts.txt");
    assert!(expected.len() > 300);
    let got: Vec<_> = expected
        .iter()
        .map(|(key, _)| {
            let (what, args) = key.split_once(' ').unwrap();
            let args: Vec<Value> = serde_json::from_str(args).unwrap();
            (key.clone(), Some(answer(what, &args)))
        })
        .collect();
    assert_golden(&expected, &got);
}
