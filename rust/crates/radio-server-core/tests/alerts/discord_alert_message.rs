//! Messages Discord des alertes : contenu, limites, aucune mention ni adresse interne.

use chrono::TimeDelta;
use radio_contracts::{DateTime, text};
use radio_server_core::alerts::discord_alert_message::{self as message, COLOR_CRITICAL, COLOR_INFO, COLOR_RECOVERED, COLOR_WARNING};
use radio_server_core::alerts::{AlertEventDefinition, AlertNotice, AlertNoticeKind, AlertStationInfo, alert_events, alert_text};
use radio_server_core::grid_time::find_time_zone;
use serde_json::Value;

fn at() -> DateTime {
    DateTime::utc(2026, 11, 5, 12, 34, 56)
}

fn station(name: &str) -> AlertStationInfo {
    AlertStationInfo {
        code: "RADIO".into(),
        name: name.into(),
        time_zone: find_time_zone(Some("Europe/Paris")),
    }
}

fn notice(event: &'static AlertEventDefinition, kind: AlertNoticeKind, details: &[&str], count: usize) -> AlertNotice {
    AlertNotice {
        event,
        kind,
        station_code: Some("RADIO".into()),
        details: details.iter().map(|&d| d.to_owned()).collect(),
        count,
        since_utc: at(),
        at_utc: at(),
        duration: None,
        was_announced: true,
    }
}

fn parse(payload: &str) -> Value {
    serde_json::from_str(payload).unwrap()
}

fn embed(notice: &AlertNotice) -> Value {
    embed_for(notice, Some(&station("Ma radio")))
}

fn embed_for(notice: &AlertNotice, station: Option<&AlertStationInfo>) -> Value {
    parse(&message::payload(&[message::build(notice, station)]))["embeds"][0].clone()
}

fn field<'a>(embed: &'a Value, name: &str) -> Option<&'a str> {
    let fields = embed["fields"].as_array().unwrap();
    fields.iter().find(|f| f["name"] == name).map(|f| f["value"].as_str().unwrap())
}

#[test]
fn a_problem_shows_station_local_time_event_severity_and_detail() {
    let e = embed(&AlertNotice {
        since_utc: at() - TimeDelta::seconds(15),
        ..notice(&alert_events::SILENCE, AlertNoticeKind::Opened, &["Plus aucun son à l'antenne."], 1)
    });
    assert_eq!(e["title"], "Silence à l'antenne");
    assert_eq!(e["description"], "Plus aucun son à l'antenne.");
    assert_eq!(e["color"], COLOR_CRITICAL);
    assert_eq!(e["timestamp"], "2026-11-05T12:34:56Z");
    assert_eq!(field(&e, "Station"), Some("Ma radio (RADIO)"));
    assert_eq!(
        field(&e, "Heure de la station"),
        Some("05/11/2026 13:34:56"),
        "heure de Paris en novembre"
    );
    assert_eq!(field(&e, "Événement"), Some("Silence à l'antenne"));
    assert_eq!(field(&e, "Gravité"), Some("Critique"));
    assert_eq!(field(&e, "Depuis"), Some("05/11 13:34:41"));
}

#[test]
fn the_color_follows_the_severity() {
    for (key, color) in [("silence", COLOR_CRITICAL), ("fichier", COLOR_WARNING), ("demarrage", COLOR_INFO)] {
        let event = alert_events::find(Some(key)).unwrap();
        assert_eq!(embed(&notice(event, AlertNoticeKind::Occurred, &[], 1))["color"], color, "{key}");
    }
}

#[test]
fn an_end_is_green_and_says_how_long_it_lasted() {
    let e = embed(&AlertNotice {
        since_utc: at() - TimeDelta::seconds(130),
        duration: Some(TimeDelta::seconds(130)),
        ..notice(&alert_events::SILENCE, AlertNoticeKind::Recovered, &[], 1)
    });
    assert_eq!(e["title"], "Retour du son");
    assert_eq!(e["description"], "Retour du son après 2 min 10.");
    assert_eq!(e["color"], COLOR_RECOVERED);
    assert_eq!(field(&e, "Gravité"), Some("Rétabli"));
    assert_eq!(field(&e, "Depuis"), None);
}

#[test]
fn oscillation_and_grouped_occurrences_are_written_out() {
    let description = |n: &AlertNotice| embed(n)["description"].as_str().unwrap().to_owned();
    let output = &alert_events::OUTPUT_DOWN;
    let opened = notice(output, AlertNoticeKind::Opened, &["La sortie « web » est coupée."], 4);
    assert!(description(&opened).contains("revient sans cesse : 4 fois"));
    let ended = description(&AlertNotice {
        duration: Some(TimeDelta::minutes(5)),
        ..notice(output, AlertNoticeKind::Recovered, &[], 4)
    });
    assert!(
        ended.contains("Sortie reconnectée après 5 min 00") && ended.contains("4 fois"),
        "{ended}"
    );
    let grouped = notice(&alert_events::UNREADABLE_FILE, AlertNoticeKind::Occurred, &["a.mp3", "b.mp3"], 12);
    assert_eq!(embed(&grouped)["title"], "Fichier illisible (12 fois)");
    assert!(description(&grouped).contains("… et 10 autre(s)"));
}

#[test]
fn mentions_can_never_ping_anyone() {
    let detail = "Fichier @everyone <@123456> <@&789> @here.mp3";
    let n = notice(&alert_events::UNREADABLE_FILE, AlertNoticeKind::Occurred, &[detail], 1);
    let payload = message::payload(&[message::build(&n, Some(&station("Radio @everyone")))]);
    let root = parse(&payload);
    assert_eq!(root["allowed_mentions"]["parse"].as_array().unwrap().len(), 0);
    assert_eq!(root["username"], "Radio Playout");
    let shown = root.to_string();
    for mention in ["@everyone", "@here", "<@123456>", "<@&789>"] {
        assert!(!payload.contains(mention) && !shown.contains(mention), "{mention}");
    }
}

#[test]
fn internal_paths_and_addresses_never_leave_the_server() {
    for (text, expected) in [
        (
            "Fichier illisible : /srv/audio/musique/Mes titres/Artiste - Titre.mp3",
            "Fichier illisible : Artiste - Titre.mp3",
        ),
        ("Fichier illisible : /srv/audio/L'été 2026/a.mp3", "Fichier illisible : a.mp3"),
        (
            "Voix pendant « Titre » : fichier manquant (/var/lib/radio/vt/RADIO/voix 12.wav) ; l'élément passe sans elle.",
            "Voix pendant « Titre » : fichier manquant (voix 12.wav) ; l'élément passe sans elle.",
        ),
        (
            "Voix pendant « Titre » pas prête à son départ (/x/y/z.wav) : l'élément est passé sans elle.",
            "Voix pendant « Titre » pas prête à son départ (z.wav) : l'élément est passé sans elle.",
        ),
        (r"Fichier illisible : D:\Audio\Mes titres\b.flac", "Fichier illisible : b.flac"),
        (r"Fichier illisible : \\nas01\audio\c.mp3", "Fichier illisible : c.mp3"),
        (
            "Stereo Tool introuvable (/opt/stereotool/stereo_tool_cmd)",
            "Stereo Tool introuvable (stereo_tool_cmd)",
        ),
        (
            "connexion à icecast://source:motdepasse@flux.interne:8000/live refusée",
            "connexion à [adresse masquée] refusée",
        ),
        ("voir https://intranet.exemple/a?b=c ici", "voir [adresse masquée] ici"),
        ("hôte 10.0.12.5:3306 injoignable", "hôte [adresse masquée] injoignable"),
        (
            "Planifiée jusqu'au jeu 12/11 à 14:00 (3,2 j)",
            "Planifiée jusqu'au jeu 12/11 à 14:00 (3,2 j)",
        ),
        ("Sortie « web/hd » coupée", "Sortie « web/hd » coupée"),
        ("Version 1.2.3 et et/ou", "Version 1.2.3 et et/ou"),
    ] {
        assert_eq!(alert_text::clean(Some(text), alert_text::DEFAULT_LENGTH), expected);
    }
}

#[test]
fn text_is_bounded_under_the_discord_limits_and_control_characters_are_removed() {
    assert_eq!(text::len(&alert_text::clean(Some(&"x".repeat(5000)), 900)), 900);
    assert_eq!(alert_text::clean(Some("a\u{7}b\r\nc"), 900), "ab\nc");
    assert_eq!(alert_text::clean(None, 900), "");
    let long = "y".repeat(2000);
    let n = notice(&alert_events::OUTPUT_DOWN, AlertNoticeKind::Update, &[long.as_str(); 5], 3);
    let embed = message::build(&n, Some(&station(&"n".repeat(500))));
    assert!(text::len(&embed.title) <= 256);
    assert!(text::len(embed.description.as_deref().unwrap()) <= 4096);
    assert!(embed.fields.iter().all(|f| text::len(&f.value) <= 1024 && text::len(f.name) <= 256));
    assert!(
        embed.size() < message::MAX_MESSAGE_SIZE,
        "un embed seul tient toujours dans un message"
    );
}

#[test]
fn a_server_wide_event_names_no_station_and_a_test_looks_like_a_test() {
    let detail = "Serveur démarré, version 1.0.0. 3 station(s) à l'antenne.";
    let n = AlertNotice {
        station_code: None,
        ..notice(&alert_events::SERVER_STARTED, AlertNoticeKind::Occurred, &[detail], 1)
    };
    let e = embed_for(&n, None);
    assert_eq!(field(&e, "Station"), Some("Tout le serveur"));
    assert_eq!(field(&e, "Heure (UTC)"), Some("05/11/2026 12:34:56"));

    let test = parse(&message::test_payload("Salon technique", at()));
    assert_eq!(test["allowed_mentions"]["parse"].as_array().unwrap().len(), 0);
    assert_eq!(test["embeds"][0]["title"], "Test d'alerte");
}
