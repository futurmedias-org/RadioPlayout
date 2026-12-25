//! Envoi des alertes (ADR-0053) sur un faux Discord local : filtres par webhook, 429 respecte, nouveaux essais puis abandon journalise, refus
//! definitif, redirection non suivie, serveur muet sans effet sur l'appelant, files pleines, base coupee, secret absent du journal.

use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::TimeDelta;
use radio_contracts::DateTime;
use radio_server_core::alerts::{
    AlertEventDefinition, AlertHub, AlertHubOptions, AlertSignal, AlertWebhookService, DiscordSendOutcome, DiscordWebhookUrl, alert_events,
};
use radio_server_data::{AlertSeverity, AlertWebhookRow, DbProvider, RadioDb, ServerSettingsStore, Station, params};

use crate::common::http::{Reply, Request, Response, eventually};
use crate::common::log::ThreadLines;
use crate::common::{Clock, TempDir, TestDatabase, sql};
use crate::fake_discord::{FakeDiscord, TOKEN, no_content, url};

const MS: Duration = Duration::from_millis(1);
const SALON: &str = "112233445566778899";

struct Bench {
    base: TestDatabase,
    discord: FakeDiscord,
    /// Le runtime d'un test tient sur son thread : ce sont ses lignes a lui.
    journal: ThreadLines,
}

impl Bench {
    async fn new() -> Self {
        Self::on(FakeDiscord::start().await).await
    }

    async fn answering(respond: impl Fn(usize, &Request) -> Reply + Send + Sync + 'static) -> Self {
        Self::on(FakeDiscord::respond(respond).await).await
    }

    async fn on(discord: FakeDiscord) -> Self {
        let journal = ThreadLines::start();
        let base = TestDatabase::new().await;
        for (code, name) in [("RADIO", "Ma radio"), ("AUTRE", "Autre radio")] {
            let mut station = Station {
                code: code.into(),
                name: name.into(),
                time_zone: "Europe/Paris".into(),
                ..Default::default()
            };
            base.db.context().add(&mut station).await.unwrap();
        }
        Bench { base, discord, journal }
    }

    async fn webhook(&self, name: &str, change: impl FnOnce(&mut AlertWebhookRow)) -> i32 {
        let keys: Vec<_> = alert_events::all().iter().map(|e| e.key).collect();
        let mut row = AlertWebhookRow {
            name: name.into(),
            url: url(SALON),
            events: keys.join(","),
            min_severity: AlertSeverity::Info,
            group_seconds: 300,
            is_enabled: true,
            ..Default::default()
        };
        change(&mut row);
        self.base.db.context().add(&mut row).await.unwrap();
        row.id
    }

    fn options() -> AlertHubOptions {
        AlertHubOptions {
            tick: 20 * MS,
            reload_every: 200 * MS,
            min_spacing: MS,
            backoff: vec![20 * MS],
            flush_on_stop: 300 * MS,
            ..Default::default()
        }
    }

    async fn hub(&self) -> AlertHub {
        self.hub_with(Duration::from_secs(1), Self::options()).await
    }

    async fn hub_with(&self, timeout: Duration, options: AlertHubOptions) -> AlertHub {
        let hub = AlertHub::new(&self.base.db, self.discord.client(timeout), options);
        hub.start().await;
        hub
    }

    async fn received(&self, count: usize) {
        eventually(&format!("{count} requête(s) reçue(s) par le faux Discord"), || {
            self.discord.count() >= count
        })
        .await;
    }

    async fn logged(&self, text: &str) {
        eventually(text, || !self.matching(text).is_empty()).await;
    }

    fn matching(&self, text: &str) -> Vec<String> {
        self.journal.lines().into_iter().filter(|l| l.contains(text)).collect()
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let all = self.journal.lines().join("\n");
            assert!(
                !all.contains(TOKEN) && !all.contains("/webhooks/"),
                "le jeton n'entre jamais au journal, quoi qu'il arrive"
            );
        }
    }
}

fn file(station: &str, detail: &str) -> AlertSignal {
    AlertSignal::occurred(&alert_events::UNREADABLE_FILE, Some(station), Some(detail))
}

fn fact() -> AlertSignal {
    file("RADIO", "Fichier illisible : a.mp3")
}

fn started() -> AlertSignal {
    AlertSignal::occurred(&alert_events::SERVER_STARTED, None, Some("démarré"))
}

async fn abandoned(hub: &AlertHub, id: i32) {
    eventually("abandon compté", || hub.status_of(id).is_some_and(|s| s.abandoned == 1)).await;
}

fn last_failure(hub: &AlertHub, id: i32) -> String {
    hub.status_of(id).unwrap().last_failure.unwrap()
}

/// Les evenements sans fin : le regroupement les laisse tous passer.
fn occurrences() -> impl Iterator<Item = &'static AlertEventDefinition> {
    alert_events::all().iter().copied().filter(|e| !e.has_end())
}

#[tokio::test]
async fn an_alert_reaches_the_webhooks_that_asked_for_it_and_only_those() {
    let b = Bench::new().await;
    b.webhook("technique", |w| {
        w.url = url("100000000001");
        w.stations = "RADIO".into();
        w.min_severity = AlertSeverity::Critical;
    })
    .await;
    b.webhook("général", |w| w.url = url("100000000002")).await;
    b.webhook("fichiers", |w| {
        w.url = url("100000000003");
        w.events = "fichier".into();
    })
    .await;
    b.webhook("éteint", |w| {
        w.url = url("100000000004");
        w.is_enabled = false;
    })
    .await;
    let hub = b.hub().await;

    hub.raise(fact()); // attention, RADIO : ni « technique » (gravite), ni « éteint »
    b.received(2).await;
    tokio::time::sleep(200 * MS).await;
    let requests = b.discord.requests();
    let mut paths: Vec<_> = requests.iter().map(|r| r.path.clone()).collect();
    paths.sort();
    let expected = ["100000000002", "100000000003"].map(|id| format!("/api/webhooks/{id}/{TOKEN}"));
    assert_eq!(paths, expected);
    assert!(requests.iter().all(|r| r.original_host == "discord.com"));

    hub.raise(AlertSignal::problem(&alert_events::GENERATION_FAILED, Some("AUTRE"), Some("échec")));
    b.received(3).await;
    tokio::time::sleep(200 * MS).await;
    let last = b.discord.requests().pop().unwrap();
    assert!(
        last.path.contains("100000000002"),
        "« technique » n'a que RADIO et « fichiers » pas cet événement"
    );
    assert_eq!(last.titles(), ["Génération en échec"]);
}

#[tokio::test]
async fn a_429_is_respected_then_the_message_goes_through() {
    let b = Bench::answering(|n, _| match n {
        1 => Reply::Send(Response::status(429).with("Retry-After", "1")),
        _ => no_content(),
    })
    .await;
    let id = b.webhook("salon", |_| {}).await;
    let hub = b.hub().await;
    hub.raise(fact());
    b.received(2).await;
    let requests = b.discord.requests();
    assert!(
        requests[1].at_utc - requests[0].at_utc >= TimeDelta::milliseconds(950),
        "rien avant la fin de Retry-After"
    );
    eventually("message compté comme envoyé", || hub.status_of(id).is_some_and(|s| s.sent == 1)).await;
    assert_eq!(hub.status_of(id).unwrap().abandoned, 0);
}

#[tokio::test]
async fn a_429_can_give_its_wait_in_the_body_with_decimals() {
    let body = r#"{"message":"You are being rate limited.","retry_after":0.6,"global":false}"#;
    let b = Bench::answering(move |n, _| match n {
        1 => Reply::Send(Response::text(429, "application/json", body)),
        _ => no_content(),
    })
    .await;
    b.webhook("salon", |_| {}).await;
    let hub = b.hub().await;
    hub.raise(fact());
    b.received(2).await;
    let requests = b.discord.requests();
    assert!(requests[1].at_utc - requests[0].at_utc >= TimeDelta::milliseconds(550));
}

#[tokio::test]
async fn a_very_long_retry_after_abandons_the_message_and_stays_silent_until_then() {
    let b = Bench::answering(|_, _| Reply::Send(Response::status(429).with("Retry-After", "3600"))).await;
    let id = b
        .webhook("salon bridé", |w| {
            w.group_seconds = 30;
        })
        .await;
    let hub = b.hub().await;
    hub.raise(fact());
    b.received(1).await;
    abandoned(&hub, id).await;
    hub.raise(started());
    tokio::time::sleep(300 * MS).await;
    assert_eq!(b.discord.count(), 1, "plus rien vers Discord pendant la pause demandée");
    let lines = b.matching("salon bridé");
    assert!(lines.iter().any(|l| l.contains("Discord limite les envois")), "{lines:?}");
}

#[tokio::test]
async fn failures_are_retried_a_few_times_then_abandoned_with_a_log_line() {
    let b = Bench::answering(|_, _| Reply::Send(Response::status(503))).await;
    let id = b.webhook("salon en panne", |_| {}).await;
    let hub = b.hub().await;
    hub.raise(fact());
    abandoned(&hub, id).await;
    assert_eq!(b.discord.count(), AlertHubOptions::default().max_attempts);
    let lines = b.matching("salon en panne");
    assert!(
        lines.iter().any(|l| l.contains("abandonné") && l.contains("Discord répond 503")),
        "{lines:?}"
    );
    assert!(last_failure(&hub, id).contains("503"));
}

#[tokio::test]
async fn a_definitive_refusal_is_not_retried_and_pauses_the_webhook() {
    let b = Bench::answering(|_, _| Reply::Send(Response::status(404))).await;
    let id = b.webhook("salon", |_| {}).await;
    let hub = b.hub().await;
    hub.raise(fact());
    abandoned(&hub, id).await;
    hub.raise(started());
    tokio::time::sleep(300 * MS).await;
    assert_eq!(b.discord.count(), 1, "un webhook supprimé n'est pas relancé");
    assert!(last_failure(&hub, id).contains("404"));
}

/// Correctif Rust : le refus d'une ancienne adresse, recu apres son changement, mettait la nouvelle en pause dix minutes.
#[tokio::test]
async fn a_refusal_of_the_previous_address_does_not_pause_the_new_one() {
    let b = Bench::answering(|_, request| {
        if request.path.contains("100000000001") {
            Reply::Later(600 * MS, Response::status(404))
        } else {
            no_content()
        }
    })
    .await;
    let id = b.webhook("salon", |w| w.url = url("100000000001")).await;
    let hub = b.hub_with(Duration::from_secs(3), Bench::options()).await;
    hub.raise(fact());
    b.received(1).await;
    let changed = b
        .base
        .db
        .context()
        .query::<AlertWebhookRow>()
        .filter("`Id` = ?", params![id])
        .update("`Url` = ?", params![url("100000000002")])
        .await;
    assert_eq!(changed.unwrap(), 1);
    tokio::time::sleep(400 * MS).await; // la nouvelle adresse est lue pendant l'envoi vers l'ancienne
    abandoned(&hub, id).await;
    hub.raise(started());
    b.received(2).await;
    assert!(b.discord.requests()[1].path.contains("100000000002"));
}

#[tokio::test]
async fn a_redirect_is_never_followed() {
    let b = Bench::answering(|_, _| Reply::Send(Response::status(302).with("Location", "/ailleurs/adresse-interne"))).await;
    let id = b.webhook("salon", |_| {}).await;
    let hub = b.hub().await;
    hub.raise(fact());
    abandoned(&hub, id).await;
    let requests = b.discord.requests();
    assert_eq!(requests.len(), 1);
    assert!(
        requests[0].path.starts_with("/api/webhooks/"),
        "la cible de la redirection n'a jamais été appelée"
    );
    assert!(last_failure(&hub, id).contains("redirection"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_silent_discord_never_slows_the_caller_nor_the_other_webhooks_and_never_holds_the_stop() {
    let b = Bench::answering(|_, request| {
        if request.path.contains("100000000001") {
            Reply::Silence
        } else {
            no_content()
        }
    })
    .await;
    b.webhook("muet", |w| w.url = url("100000000001")).await;
    b.webhook("vivant", |w| w.url = url("100000000002")).await;
    let options = AlertHubOptions {
        backoff: vec![Duration::from_secs(30)],
        ..Bench::options()
    };
    let hub = b.hub_with(Duration::from_secs(1), options).await;

    let watch = Instant::now();
    for i in 0..100_000 {
        hub.raise(file("RADIO", &format!("Fichier illisible : {}.mp3", i % 3)));
    }
    assert!(
        watch.elapsed() < Duration::from_secs(2),
        "un appel de l'antenne n'attend jamais le réseau : 100 000 signaux pendant que Discord ne répond pas"
    );

    eventually("l'autre webhook reçoit quand même", || {
        b.discord.requests().iter().any(|r| r.path.contains("100000000002"))
    })
    .await;
    let stop = Instant::now();
    hub.dispose().await;
    assert!(
        stop.elapsed() < Duration::from_secs(3),
        "le serveur s'arrête même si Discord ne répond pas"
    );
}

#[tokio::test]
async fn a_closed_port_is_a_failure_like_any_other_and_nothing_throws() {
    let client = FakeDiscord::start().await.client(Duration::from_secs(1)); // plus personne n'ecoute
    let url = DiscordWebhookUrl::parse(Some(&url(SALON))).unwrap();
    let result = client.send(&url, "{}".into()).await;
    assert_eq!(result.outcome, DiscordSendOutcome::Failed);
    assert_eq!(result.reason, "connexion à Discord impossible (sortie réseau du serveur ?)");
}

#[tokio::test]
async fn a_full_signal_queue_drops_the_oldest_without_blocking_nor_throwing() {
    let b = Bench::new().await;
    b.webhook("salon", |w| w.events = "fichier".into()).await;
    let options = AlertHubOptions {
        signal_capacity: 8,
        tick: 20 * MS,
        min_spacing: Duration::ZERO,
        ..Default::default()
    };
    let hub = AlertHub::new(&b.base.db, b.discord.client(Duration::from_secs(1)), options);
    for i in 0..100 {
        hub.raise(file("RADIO", &format!("fichier {i}")));
    }
    assert_eq!(hub.dropped_signals(), 92);
    hub.start().await;
    b.received(1).await;
    let body = b.discord.requests()[0].body.clone();
    assert!(
        body.contains("fichier 92") && !body.contains("fichier 91"),
        "le plus ancien part d'abord"
    );
    b.logged("écarté").await;
}

#[tokio::test]
async fn a_full_send_queue_drops_the_oldest_and_says_so() {
    let b = Bench::answering(|_, _| Reply::Later(Duration::from_secs(30), Response::status(204))).await;
    let id = b.webhook("salon encombré", |_| {}).await;
    let options = AlertHubOptions {
        queue_capacity: 2,
        max_embeds_per_message: 1,
        ..Bench::options()
    };
    let hub = b.hub_with(Duration::from_secs(30), options).await;
    for event in occurrences() {
        for station in ["RADIO", "AUTRE", "A", "B", "C"] {
            hub.raise(AlertSignal::occurred(event, Some(station), Some("détail")));
        }
    }
    eventually("file pleine", || hub.status_of(id).is_some_and(|s| s.abandoned > 0)).await;
    let lines = b.matching("salon encombré");
    assert!(lines.iter().any(|l| l.contains("file pleine")), "{lines:?}");
}

#[tokio::test]
async fn long_messages_stay_under_the_discord_size_limit_when_several_go_together() {
    let b = Bench::answering(|n, _| match n {
        1 => Reply::Later(300 * MS, Response::status(204)), // laisse la file se remplir
        _ => no_content(),
    })
    .await;
    b.webhook("salon", |_| {}).await;
    let hub = b.hub().await;
    let long = "x".repeat(900);
    for event in occurrences() {
        for station in ["RADIO", "AUTRE", "A", "B", "C", "D"] {
            hub.raise(AlertSignal::occurred(event, Some(station), Some(&long)));
        }
    }
    eventually("tout est arrivé", || {
        b.discord.requests().iter().map(|r| r.embeds().len()).sum::<usize>() >= 12
    })
    .await;
    for r in b.discord.requests() {
        let embeds = r.embeds();
        let size: usize = embeds
            .iter()
            .map(|e| e["description"].as_str().unwrap_or_default().len() + 300)
            .sum();
        assert!(size < 6000 && embeds.len() <= 5);
    }
}

#[tokio::test]
async fn a_database_outage_keeps_the_known_webhooks_and_says_it_once() {
    let b = Bench::new().await;
    b.webhook("salon", |w| w.events = "base,fichier".into()).await;
    let clock = Clock::at(DateTime::utc_now());
    let options = AlertHubOptions {
        utc_now: clock.reader(),
        ..Bench::options()
    };
    let hub = b.hub_with(Duration::from_secs(1), options).await;
    hub.raise(fact());
    b.received(1).await;

    sql(&b.base.db, "ALTER TABLE `AlertWebhooks` RENAME TO `Coupee`").await;
    b.logged("webhooks illisibles").await;
    let down = AlertSignal::problem(&alert_events::DATABASE, Some("RADIO"), Some("La base de données ne répond plus."));
    hub.raise(down.at(clock.now()));
    tokio::time::sleep(100 * MS).await;
    clock.advance(TimeDelta::seconds(31)); // confirmation de 30 s de l'evenement
    b.received(2).await;
    assert_eq!(b.discord.requests()[1].titles(), ["Base de données injoignable"]);
    let lines = b.matching("webhooks illisibles");
    assert_eq!(lines.len(), 1, "une ligne, pas une par relecture : {lines:?}");
    sql(&b.base.db, "ALTER TABLE `Coupee` RENAME TO `AlertWebhooks`").await;
    b.logged("de nouveau lisibles").await;
}

#[tokio::test]
async fn an_older_sqlite_base_receives_the_table() {
    let b = Bench::new().await;
    sql(&b.base.db, "DROP TABLE `AlertWebhooks`").await;
    b.base.db.initialize_schema().await.unwrap();
    let id = b.webhook("salon", |_| {}).await;
    let view = AlertWebhookService::new(&b.base.db).get(id).await.unwrap().unwrap();
    assert_eq!(view.name, "salon");
}

#[tokio::test]
async fn a_hub_with_no_table_yet_does_nothing_and_breaks_nothing() {
    // Migration pas encore passee : la table manque, l'antenne n'en sait rien.
    let dir = TempDir::new("alertes");
    let empty = RadioDb::open(DbProvider::Sqlite, &format!("Data Source={}", dir.join("vide.db").display())).unwrap();
    let discord = FakeDiscord::start().await;
    let options = AlertHubOptions {
        tick: 20 * MS,
        first_load_wait: Duration::from_secs(2),
        flush_on_stop: 100 * MS,
        ..Default::default()
    };
    let hub = AlertHub::new(&empty, discord.client(Duration::from_secs(1)), options);
    hub.start().await;
    hub.raise(fact());
    tokio::time::sleep(100 * MS).await;
    hub.dispose().await;
    assert_eq!(discord.count(), 0);
}

#[tokio::test]
async fn a_stored_address_that_is_not_valid_is_never_called() {
    let b = Bench::new().await;
    let port = b.discord.port();
    b.webhook("trafiqué", |w| w.url = format!("http://127.0.0.1:{port}/api/webhooks/1/{TOKEN}"))
        .await;
    let hub = b.hub().await;
    hub.raise(fact());
    b.logged("adresse enregistrée n'est pas valide").await;
    tokio::time::sleep(100 * MS).await;
    assert_eq!(
        b.discord.count(),
        0,
        "une base modifiée à la main ne fait pas appeler une adresse interne"
    );
}

#[tokio::test]
async fn changes_are_picked_up_without_a_restart() {
    let b = Bench::new().await;
    let id = b.webhook("salon", |w| w.events = "fichier".into()).await;
    let options = AlertHubOptions {
        reload_every: Duration::from_secs(3600),
        ..Bench::options()
    };
    let hub = b.hub_with(Duration::from_secs(1), options).await;
    hub.raise(fact());
    b.received(1).await;

    let changed = b
        .base
        .db
        .context()
        .query::<AlertWebhookRow>()
        .filter("`Id` = ?", params![id])
        .update("`Events` = ?, `Url` = ?", params!["demarrage", url("100000000009")])
        .await;
    assert_eq!(changed.unwrap(), 1);
    hub.refresh();
    tokio::time::sleep(200 * MS).await;
    hub.raise(started());
    b.received(2).await;
    assert!(b.discord.requests()[1].path.contains("100000000009"), "nouvelle adresse");
}

#[tokio::test]
async fn the_server_start_is_announced_once_for_a_burst_of_restarts() {
    let b = Bench::new().await;
    b.webhook("salon", |w| w.events = "demarrage".into()).await;
    let clock = Clock::at(DateTime::utc(2026, 11, 5, 12, 0, 0));
    let options = AlertHubOptions {
        utc_now: clock.reader(),
        ..Bench::options()
    };
    let hub = b.hub_with(Duration::from_secs(1), options).await;
    hub.raise_server_started(None, "1.2.3", 2).await;
    b.received(1).await;
    let body = b.discord.requests()[0].body.clone();
    assert!(body.contains("version 1.2.3") && body.contains("2 station(s)"), "{body}");

    // Un processus qui redemarre en boucle : la date est gardee en base, elle survit au processus.
    for _ in 0..2 {
        clock.advance(TimeDelta::minutes(1));
        hub.raise_server_started(None, "1.2.3", 2).await;
    }
    tokio::time::sleep(100 * MS).await;
    assert_eq!(b.discord.count(), 1);

    clock.advance(TimeDelta::minutes(10));
    hub.raise_server_started(None, "1.2.3", 2).await;
    b.received(2).await;
    let body = b.discord.requests()[1].body.clone();
    assert!(body.contains("2 autre(s) redémarrage(s)"), "{body}");
}

/// Correctif Rust : un demarrage note avec une horloge en avance faisait taire tous les suivants jusqu'a cette date.
#[tokio::test]
async fn a_last_start_in_the_future_does_not_silence_the_next_ones() {
    let b = Bench::new().await;
    b.webhook("salon", |w| w.events = "demarrage".into()).await;
    let key = ServerSettingsStore::alerts_last_start_key(None);
    let future = "2099-01-01T00:00:00.0000000Z|3";
    ServerSettingsStore::new(&b.base.db).set(&key, future).await.unwrap();
    let hub = b.hub().await;
    hub.raise_server_started(None, "1.2.3", 1).await;
    b.received(1).await;
}

#[tokio::test]
async fn what_is_still_queued_goes_out_when_the_server_stops() {
    let b = Bench::new().await;
    b.webhook("salon", |_| {}).await;
    let hub = b.hub().await;
    hub.dispose().await;
    hub.raise(fact());
    assert_eq!(b.discord.count(), 0, "plus rien n'entre après l'arrêt");

    let options = AlertHubOptions {
        tick: Duration::from_secs(30),
        flush_on_stop: Duration::from_secs(2),
        min_spacing: Duration::ZERO,
        ..Default::default()
    };
    let second = Arc::new(b.hub_with(Duration::from_secs(1), options).await);
    tokio::time::sleep(100 * MS).await; // premier tour passe : la configuration est appliquee au tour suivant, celui de l'arret
    second.raise(fact());
    second.dispose().await;
    assert_eq!(b.discord.count(), 1, "le dernier tour envoie ce qui attend");
}
