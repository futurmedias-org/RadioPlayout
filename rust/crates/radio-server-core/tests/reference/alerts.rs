//! Une nuit d'alertes : ce que Discord recoit, a l'octet pres.

use chrono::TimeDelta;
use radio_contracts::DateTime;
use radio_server_core::alerts::{AlertGrouper, AlertSignal, AlertStationInfo, alert_events, discord_alert_message as message};

use crate::common::{assert_golden, golden};

#[test]
fn grouped_alerts_are_the_messages_of_the_reference() {
    let t0 = DateTime::utc(2026, 7, 1, 10, 0, 0);
    let station = AlertStationInfo {
        code: "RADIO".into(),
        name: "Ma *radio*".into(),
        time_zone: "Europe/Paris".parse().unwrap(),
    };
    let after = |seconds: &str| t0 + TimeDelta::seconds(seconds.parse().unwrap());
    let given = |text: &'static str| Some(text).filter(|t| !t.is_empty());
    let expected = golden("alerts.txt");
    let mut grouper = AlertGrouper::new(TimeDelta::seconds(20));
    let mut got = Vec::new();
    for (step, _) in &expected {
        let parts: Vec<&'static str> = String::leak(step.clone()).split('|').collect();
        let mut sent = String::new();
        match parts[..] {
            ["tic", seconds] => {
                let notices = grouper.tick(after(seconds));
                let known = |code: Option<&str>| (code == Some("RADIO")).then_some(&station);
                let embeds: Vec<_> = notices
                    .iter()
                    .map(|n| message::build(n, known(n.station_code.as_deref())))
                    .collect();
                if !embeds.is_empty() {
                    sent = message::payload(&embeds);
                }
            }
            ["essai", name] => sent = message::test_payload(name, t0),
            [what, event, station, subject, detail, seconds] => {
                let event = alert_events::find(Some(event)).unwrap();
                let (station, detail) = (given(station), given(detail));
                let signal = match what {
                    "probleme" => AlertSignal::problem(event, station, detail),
                    "retabli" => AlertSignal::resolved(event, station, detail),
                    "annule" => AlertSignal::cancelled(event, station),
                    "passe" => AlertSignal::occurred(event, station, detail),
                    other => panic!("{other}"),
                };
                grouper.feed(&signal.about(subject).at(after(seconds)));
            }
            _ => panic!("{step}"),
        }
        got.push((step.clone(), Some(sent)));
    }
    assert_golden(&expected, &got);
}
