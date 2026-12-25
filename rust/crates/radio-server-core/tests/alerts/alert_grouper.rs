//! Regroupement des alertes (ADR-0053) : une annonce, une fin, jamais de rafale.

use chrono::TimeDelta;
use radio_contracts::{DateTime, TimeZone};
use radio_server_core::alerts::{
    AlertEventDefinition, AlertGrouper, AlertNotice, AlertNoticeKind, AlertRule, AlertSignal, AlertStationInfo, alert_events, alert_text,
    discord_alert_message,
};
use radio_server_data::{AlertSeverity, AlertWebhookRow};

const DELAY: TimeDelta = TimeDelta::minutes(5);

struct Bench {
    grouper: AlertGrouper,
    now: DateTime,
    sent: Vec<AlertNotice>,
}

impl Bench {
    fn new() -> Self {
        Bench {
            grouper: AlertGrouper::new(DELAY),
            now: DateTime::utc(2026, 11, 5, 12, 0, 0),
            sent: Vec::new(),
        }
    }

    /// Avance seconde par seconde en faisant les tours.
    fn advance(&mut self, by: TimeDelta) {
        let end = self.now + by;
        loop {
            self.sent.extend(self.grouper.tick(self.now));
            self.now = self.now + TimeDelta::seconds(1);
            if self.now >= end {
                break;
            }
        }
        self.now = end;
        self.sent.extend(self.grouper.tick(self.now));
    }

    fn seconds(&mut self, seconds: i64) {
        self.advance(TimeDelta::seconds(seconds));
    }

    fn minutes(&mut self, minutes: i64) {
        self.advance(TimeDelta::minutes(minutes));
    }

    fn problem_about(&mut self, event: &'static AlertEventDefinition, subject: &str, detail: &str) {
        let signal = AlertSignal::problem(event, Some("RADIO"), Some(detail)).about(subject).at(self.now);
        self.grouper.feed(&signal);
    }

    fn problem(&mut self, event: &'static AlertEventDefinition) {
        self.problem_about(event, "", "problème");
    }

    fn resolved_about(&mut self, event: &'static AlertEventDefinition, subject: &str) {
        let signal = AlertSignal::resolved(event, Some("RADIO"), None).about(subject).at(self.now);
        self.grouper.feed(&signal);
    }

    fn resolved(&mut self, event: &'static AlertEventDefinition) {
        self.resolved_about(event, "");
    }

    fn occurred(&mut self, event: &'static AlertEventDefinition, station: Option<&str>, detail: &str) {
        self.grouper.feed(&AlertSignal::occurred(event, station, Some(detail)).at(self.now));
    }

    fn kinds(&self) -> Vec<AlertNoticeKind> {
        self.sent.iter().map(|n| n.kind).collect()
    }
}

#[test]
fn a_secours_without_source_is_a_warning_with_its_end_and_a_quick_edit_of_the_output_says_nothing() {
    let secours = &alert_events::SECOURS_INACTIVE;
    assert_eq!(secours.severity, AlertSeverity::Warning);
    assert_eq!(secours.key, "secours");
    assert!(std::ptr::eq(alert_events::find(Some("secours")).unwrap(), secours));

    let mut b = Bench::new();
    b.problem_about(secours, "", "La sortie « web » vers /radio est désactivée");
    b.seconds(10);
    b.resolved(secours);
    b.minutes(2);
    assert!(b.sent.is_empty(), "une sortie qu'on retouche ne vaut pas un message");

    b.problem_about(secours, "", "La sortie « web » vers /radio est désactivée");
    b.seconds(31);
    assert_eq!(b.kinds(), [AlertNoticeKind::Opened]);
    let station = AlertStationInfo {
        code: "RADIO".into(),
        name: "Ma radio".into(),
        time_zone: TimeZone::UTC,
    };
    let message = discord_alert_message::build(&b.sent[0], Some(&station));
    assert_eq!(message.title, "Flux de secours sans source");
    let description = message.description.unwrap();
    assert!(
        description.contains("La sortie « web » vers /radio est désactivée"),
        "un montage n'est pas un chemin de fichier : il garde sa barre"
    );
    assert!(message.fields.iter().any(|f| f.name == "Gravité" && f.value == "Attention"));

    b.resolved(secours);
    b.seconds(31);
    let recovered = b.sent.last().unwrap();
    assert_eq!(recovered.kind, AlertNoticeKind::Recovered);
    let end = discord_alert_message::build(recovered, Some(&station));
    assert_eq!(end.title, "Flux de secours de nouveau prêt");
    assert!(end.description.unwrap().starts_with("Flux de secours de nouveau prêt après "));
}

/// Un evenement ajoute au catalogue n'arrive pas dans les salons existants si personne ne coche sa case : le webhook le recoit tant qu'il ne l'a pas
/// refuse.
#[test]
fn a_webhook_saved_before_the_event_existed_receives_it_until_it_refuses_it() {
    let rule = |events: &str, min_severity| {
        AlertRule::from_row(&AlertWebhookRow {
            name: "ancien".into(),
            url: "x".into(),
            events: events.into(),
            min_severity,
            ..Default::default()
        })
    };
    let secours = &alert_events::SECOURS_INACTIVE;
    let old = "silence,sortie";
    assert!(
        rule(old, AlertSeverity::Warning).matches(secours, Some("RADIO")),
        "il n'a pas pu refuser un evenement qui n'existait pas"
    );
    let chosen = alert_events::chosen_by(old);
    assert!(chosen.iter().any(|k| k == "secours") && chosen.iter().any(|k| k == "silence") && !chosen.iter().any(|k| k == "fichier"));

    let refused = alert_events::to_stored(&["silence"]);
    assert_eq!(alert_events::chosen_by(&refused), ["silence"]);
    assert!(!rule(&refused, AlertSeverity::Warning).matches(secours, Some("RADIO")));

    let chosen = alert_events::to_stored(&["silence", "secours"]);
    assert_eq!(chosen, "silence,secours,!piges-envoi");
    let mut keys = alert_events::chosen_by(&chosen);
    keys.sort();
    assert_eq!(keys, ["secours", "silence"]);
    assert_eq!(
        alert_events::AIRCHECK_ARCHIVE.severity,
        AlertSeverity::Warning,
        "l'antenne et l'enregistrement continuent"
    );
    assert!(
        alert_events::AIRCHECK_ARCHIVE.on_by_default,
        "ajouté après la publication : un webhook existant le reçoit tant qu'il ne l'a pas refusé"
    );

    assert!(
        !rule("silence", AlertSeverity::Critical).matches(secours, Some("RADIO")),
        "gravité Attention, sous le minimum du webhook"
    );
}

#[test]
fn a_problem_is_announced_once_after_its_confirmation_and_not_repeated_while_it_lasts() {
    let mut b = Bench::new();
    b.problem(&alert_events::SILENCE);
    b.seconds(4);
    assert!(b.sent.is_empty(), "confirmation de 5 s");
    b.seconds(1);
    assert_eq!(b.kinds(), [AlertNoticeKind::Opened]);
    b.minutes(180);
    assert_eq!(b.sent.len(), 1, "un probleme qui dure n'envoie rien de plus");
}

#[test]
fn the_end_message_gives_the_duration_from_the_real_start_after_a_short_stabilization() {
    let mut b = Bench::new();
    let real_start = b.now - TimeDelta::seconds(10); // le detecteur declare le silence 10 s apres son debut
    let signal = AlertSignal::problem(&alert_events::SILENCE, Some("RADIO"), Some("problème"))
        .since(Some(real_start))
        .at(b.now);
    b.grouper.feed(&signal);
    b.minutes(2);
    b.resolved(&alert_events::SILENCE);
    b.seconds(29);
    assert_eq!(b.sent.len(), 1, "stabilisation : un retour d'une seconde n'est pas une fin");
    b.seconds(1);
    assert_eq!(b.sent.len(), 2);
    let end = &b.sent[1];
    assert_eq!(end.kind, AlertNoticeKind::Recovered);
    assert_eq!(end.duration, Some(TimeDelta::seconds(130)));
    assert_eq!(alert_text::duration(end.duration.unwrap()), "2 min 10");
    assert!(end.was_announced);
    assert_eq!(end.count, 1);
}

#[test]
fn a_brief_isolated_problem_is_never_announced() {
    let mut b = Bench::new();
    b.problem_about(&alert_events::OUTPUT_DOWN, "web", "problème");
    b.seconds(5);
    b.resolved_about(&alert_events::OUTPUT_DOWN, "web");
    b.minutes(60);
    assert!(b.sent.is_empty(), "une reconnexion de quelques secondes ne vaut pas un message");
}

#[test]
fn brief_problems_that_keep_coming_back_are_announced_as_oscillating() {
    let mut b = Bench::new();
    for i in 0..3 {
        b.problem_about(&alert_events::OUTPUT_DOWN, "web", "problème");
        b.seconds(5);
        if i < 2 {
            b.resolved_about(&alert_events::OUTPUT_DOWN, "web");
            b.seconds(40);
        }
    }
    assert_eq!(b.kinds(), [AlertNoticeKind::Opened]);
    assert_eq!(b.sent[0].count, 3);
}

#[test]
fn an_oscillating_problem_makes_no_burst() {
    let mut b = Bench::new();
    // 30 minutes : 20 s de panne, 40 s de retour, longtemps apres la confirmation des deux cotes.
    for _ in 0..30 {
        b.problem_about(&alert_events::OUTPUT_DOWN, "web", "problème");
        b.seconds(25);
        b.resolved_about(&alert_events::OUTPUT_DOWN, "web");
        b.seconds(35);
    }
    b.minutes(10);
    let sent = &b.sent;
    assert!(
        sent.len() <= 2 + 6 + 1,
        "l'annonce et sa fin, puis un message par délai de 5 min, là où 60 messages seraient partis"
    );
    assert!(sent.len() > 2, "un problème qui revient ne disparaît pas pour autant");
    assert_eq!(
        sent.last().unwrap().kind,
        AlertNoticeKind::Recovered,
        "le dernier message dit que c'est fini"
    );
    assert!(sent[1..].windows(2).all(|w| w[1].at_utc - w[0].at_utc >= DELAY));
    assert_eq!(
        sent[2..].iter().map(|n| n.count).sum::<usize>(),
        29,
        "rien n'est perdu : chaque panne suivante est comptée une fois"
    );
}

#[test]
fn a_return_shorter_than_the_stabilization_keeps_the_same_episode_and_tells_it_in_one_update() {
    let mut b = Bench::new();
    b.problem(&alert_events::SILENCE);
    b.seconds(10);
    assert_eq!(b.sent.len(), 1);
    b.resolved(&alert_events::SILENCE);
    b.seconds(5);
    b.problem(&alert_events::SILENCE);
    b.minutes(5);
    assert_eq!(b.sent.len(), 2);
    assert_eq!(b.sent[1].kind, AlertNoticeKind::Update);
    assert_eq!(b.sent[1].count, 1);
    b.minutes(20);
    assert_eq!(b.sent.len(), 2);
}

#[test]
fn a_problem_coming_back_right_after_its_end_waits_for_the_delay() {
    use AlertNoticeKind::{Opened, Recovered};
    let mut b = Bench::new();
    b.problem(&alert_events::GENERATION_FAILED);
    b.seconds(1);
    b.resolved(&alert_events::GENERATION_FAILED);
    b.seconds(30);
    assert_eq!(b.kinds(), [Opened, Recovered]);
    b.problem(&alert_events::GENERATION_FAILED);
    b.minutes(4);
    assert_eq!(b.sent.len(), 2, "moins de 5 min depuis le dernier message");
    b.minutes(1);
    assert_eq!(b.kinds(), [Opened, Recovered, Opened]);
}

#[test]
fn a_problem_that_came_and_went_during_the_delay_is_summarized_afterwards() {
    let mut b = Bench::new();
    b.problem(&alert_events::GENERATION_FAILED);
    b.seconds(1);
    b.resolved(&alert_events::GENERATION_FAILED);
    b.seconds(30);
    b.problem(&alert_events::GENERATION_FAILED);
    b.seconds(10);
    b.resolved(&alert_events::GENERATION_FAILED);
    b.minutes(10);
    assert_eq!(b.sent.len(), 3);
    assert_eq!(b.sent[2].kind, AlertNoticeKind::Recovered);
    assert!(!b.sent[2].was_announced);
}

#[test]
fn several_outputs_falling_together_make_one_message_and_end_together() {
    let mut b = Bench::new();
    b.problem_about(&alert_events::OUTPUT_DOWN, "web", "web coupée");
    b.problem_about(&alert_events::OUTPUT_DOWN, "hd", "hd coupée");
    b.seconds(20);
    assert_eq!(b.sent.len(), 1);
    let mut details = b.sent[0].details.clone();
    details.sort();
    assert_eq!(details, ["hd coupée", "web coupée"]);
    assert_eq!(b.sent[0].count, 1, "une seule panne, pas une oscillation");
    b.minutes(1);
    b.resolved_about(&alert_events::OUTPUT_DOWN, "web");
    b.minutes(1);
    assert_eq!(b.sent.len(), 1, "hd reste coupée");
    b.resolved_about(&alert_events::OUTPUT_DOWN, "hd");
    b.seconds(30);
    assert_eq!(b.kinds(), [AlertNoticeKind::Opened, AlertNoticeKind::Recovered]);
}

#[test]
fn another_output_falling_later_gives_one_update_per_delay() {
    let mut b = Bench::new();
    b.problem_about(&alert_events::OUTPUT_DOWN, "web", "web coupée");
    b.seconds(20);
    b.problem_about(&alert_events::OUTPUT_DOWN, "hd", "hd coupée");
    b.minutes(1);
    assert_eq!(b.sent.len(), 1);
    b.minutes(4);
    assert_eq!(b.sent.len(), 2);
    assert_eq!(b.sent[1].kind, AlertNoticeKind::Update);
    assert!(b.sent[1].details.contains(&"hd coupée".to_owned()));
}

#[test]
fn a_daily_reminder_of_the_same_problem_is_sent_as_an_update() {
    let mut b = Bench::new();
    b.problem_about(&alert_events::LOW_HORIZON, "", "jeudi");
    b.seconds(1);
    b.minutes(24 * 60);
    b.problem_about(&alert_events::LOW_HORIZON, "", "vendredi");
    b.seconds(1);
    assert_eq!(b.kinds(), [AlertNoticeKind::Opened, AlertNoticeKind::Update]);
    assert_eq!(b.sent[1].details, ["vendredi"]);
}

#[test]
fn occurrences_first_goes_out_then_the_others_are_counted_in_one_message_per_delay() {
    let mut b = Bench::new();
    b.occurred(&alert_events::UNREADABLE_FILE, Some("RADIO"), "a.mp3");
    b.seconds(1);
    assert_eq!(b.kinds(), [AlertNoticeKind::Occurred]);
    assert_eq!(b.sent[0].count, 1);
    for i in 0..40 {
        b.occurred(&alert_events::UNREADABLE_FILE, Some("RADIO"), &format!("f{i}.mp3"));
        b.seconds(1);
    }
    assert_eq!(b.sent.len(), 1);
    b.minutes(5);
    assert_eq!(b.sent.len(), 2);
    assert_eq!(b.sent[1].count, 40);
    assert_eq!(b.sent[1].details.len(), 5, "les premiers noms, pas toute la liste");
    b.minutes(60);
    assert_eq!(b.sent.len(), 2, "plus rien a dire");
}

#[test]
fn stations_and_events_are_grouped_apart() {
    let mut b = Bench::new();
    b.occurred(&alert_events::UNREADABLE_FILE, Some("RADIO"), "a.mp3");
    b.occurred(&alert_events::UNREADABLE_FILE, Some("AUTRE"), "b.mp3");
    b.occurred(&alert_events::SERVER_STARTED, None, "démarré");
    b.seconds(1);
    let mut groups: Vec<_> = b.sent.iter().map(|n| (n.station_code.as_deref(), n.event.key)).collect();
    groups.sort();
    assert_eq!(
        groups,
        [(None, "demarrage"), (Some("AUTRE"), "fichier"), (Some("RADIO"), "fichier")]
    );
}

#[test]
fn a_cancelled_problem_closes_without_a_message_and_an_end_without_start_says_nothing() {
    let mut b = Bench::new();
    b.problem(&alert_events::SILENCE);
    b.seconds(10);
    assert_eq!(b.sent.len(), 1);
    b.grouper
        .feed(&AlertSignal::cancelled(&alert_events::SILENCE, Some("RADIO")).at(b.now));
    b.minutes(60);
    assert_eq!(b.sent.len(), 1, "la station s'est arretee : son silence ne « revient » pas");

    b.resolved_about(&alert_events::OUTPUT_DOWN, "web");
    b.minutes(60);
    assert_eq!(b.sent.len(), 1, "une fin sans debut connu ne dit rien");
}

#[test]
fn the_stabilization_never_exceeds_a_short_delay() {
    let mut g = AlertGrouper::new(TimeDelta::seconds(10));
    let t = DateTime::utc(2026, 11, 5, 12, 0, 0);
    let after = |seconds| t + TimeDelta::seconds(seconds);
    g.feed(&AlertSignal::problem(&alert_events::GENERATION_FAILED, Some("RADIO"), Some("x")).at(t));
    assert_eq!(g.tick(t).len(), 1);
    g.feed(&AlertSignal::resolved(&alert_events::GENERATION_FAILED, Some("RADIO"), None).at(after(1)));
    assert!(g.tick(after(10)).is_empty());
    let end = g.tick(after(11));
    assert_eq!(end.len(), 1);
    assert_eq!(end[0].kind, AlertNoticeKind::Recovered);
}

#[test]
fn durations_are_written_for_a_human() {
    for (seconds, expected) in [(12, "12 s"), (130, "2 min 10"), (3900, "1 h 05 min"), (93600, "1 j 2 h")] {
        assert_eq!(alert_text::duration(TimeDelta::seconds(seconds)), expected);
    }
}
