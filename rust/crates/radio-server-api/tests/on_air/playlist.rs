//! Commandes qui vident ou chargent la playlist, et le verrou de transport en AUTO.

use chrono::TimeDelta;
use radio_automation::{EntryStatus, PlaylistEntry, PlayoutMode, auto_transport_lock};
use radio_contracts::DateTime;
use serde_json::{Value, json};

use super::{MODES, World, accepted, assert_audited, command, message, send_command, song};
use crate::station_link::state;

fn past(title: &str, status: EntryStatus) -> PlaylistEntry {
    PlaylistEntry {
        status,
        ended_at_utc: Some(DateTime::utc_now() - TimeDelta::minutes(1)),
        ..song(title)
    }
}

fn hour(from_now: i64) -> DateTime {
    let now = DateTime::utc_now().naive().and_utc().timestamp();
    let floor = chrono::DateTime::from_timestamp(now - now % 3600, 0).unwrap();
    DateTime::from(floor + TimeDelta::hours(from_now))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clearing_what_is_played_or_to_come_follows_the_rights_and_is_audited() {
    let world = World::new().await;
    world.playlist().append(past("Passé 1", EntryStatus::Played));
    world.playlist().append(past("Passé 2", EntryStatus::Skipped));
    world.playlist().append(song("À venir"));

    let julie = world.login("julie").await;
    let cleared = command(&julie, json!({ "kind": "ClearPlayed" })).await;
    accepted(&cleared);
    assert!(message(&cleared).contains("2 élément(s) joué(s) retiré(s)"));
    let left = cleared.state.unwrap().playlist;
    assert!(left.iter().all(|e| e.status < 3), "seules les lignes passees partent");
    assert_eq!(left.iter().filter(|e| e.title == "À venir").count(), 1);

    // Vider la playlist engage la grille : reserve au programmateur, et le refus est trace.
    send_command(&julie, json!({ "kind": "ClearPending" })).await.refusal(403);
    let prog = world.login("prog").await;
    let emptied = command(&prog, json!({ "kind": "ClearPending" })).await;
    accepted(&emptied);
    assert!(
        message(&emptied).contains("catégorie de secours"),
        "en AUTO, l'anti-silence prendra le relais"
    );
    assert!(emptied.state.unwrap().playlist.iter().all(|e| e.status >= 3));
    let again = command(&prog, json!({ "kind": "ClearPending" })).await;
    assert!(message(&again).contains("plus rien à venir"));

    assert_audited(&world.audit("air.ClearPlayed").await, "julie", true, |_| true);
    let pending = world.audit("air.ClearPending").await;
    assert_audited(&pending, "julie", false, |_| true);
    assert_audited(&pending, "prog", true, |_| true);
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_an_hour_takes_only_its_lines_to_come_is_for_the_programmer_and_is_audited() {
    let world = World::new().await;
    let hour = DateTime::utc(2026, 11, 5, 22, 0, 0);
    let of = |title: &str, log_hour_utc: Option<DateTime>| PlaylistEntry {
        log_hour_utc,
        ..song(title)
    };
    let list = world.playlist();
    list.append(PlaylistEntry {
        status: EntryStatus::Played,
        ..of("Déjà jouée", Some(hour))
    });
    list.append(of("Heure 1", Some(hour)));
    list.append(of("À la main", None));
    list.append(of("Heure 2", Some(hour)));
    list.append(of("Heure suivante", Some(hour + TimeDelta::hours(1))));

    let remove = json!({ "kind": "RemoveHour", "hourUtc": "2026-11-05T22:00:00Z" });
    let julie = world.login("julie").await;
    send_command(&julie, remove.clone()).await.refusal(403);

    let prog = world.login("prog").await;
    assert_eq!(message(&command(&prog, json!({ "kind": "RemoveHour" })).await), "heure manquante");
    let removed = command(&prog, remove.clone()).await;
    accepted(&removed);
    assert!(message(&removed).contains("2 élément(s)") && message(&removed).contains("ne reviendra pas d'elle-même"));
    let titles = world.titles();
    for kept in ["Déjà jouée", "À la main", "Heure suivante"] {
        assert!(
            titles.iter().any(|t| t == kept),
            "l'historique et les autres lignes restent : {titles:?}"
        );
    }
    assert!(!titles.iter().any(|t| t == "Heure 1" || t == "Heure 2"));
    let again = command(&prog, remove).await;
    assert!(!again.accepted && message(&again).contains("aucune ligne à venir"));

    let audit = world.audit("air.RemoveHour").await;
    assert_audited(&audit, "julie", false, |_| true);
    assert_audited(&audit, "prog", true, |_| true);
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loading_an_hour_is_for_the_programmer_needs_an_hour_and_says_why_it_is_refused() {
    let world = World::new().await;
    let hour: Value = serde_json::from_str(&radio_contracts::json::to_string(&hour(72)).unwrap()).unwrap();
    let julie = world.login("julie").await;
    let refused = send_command(&julie, json!({ "kind": "LoadHour", "hourUtc": hour })).await;
    refused.refusal(403);

    let prog = world.login("prog").await;
    assert_eq!(message(&command(&prog, json!({ "kind": "LoadHour" })).await), "heure manquante");
    // Station sans chargement automatique : refus explique (les cas du chargeur sont avec la programmation).
    let refused = command(&prog, json!({ "kind": "LoadHour", "hourUtc": hour, "atCurrentTime": true })).await;
    assert!(!refused.accepted && message(&refused).contains("chargement automatique désactivé"));

    let audit = world.audit("air.LoadHour").await;
    assert_audited(&audit, "julie", false, |_| true);
    assert_audited(&audit, "prog", false, |_| true);
    world.stop().await;
}

/// Verrou de transport en AUTO : un poste d'une ancienne version ou un appel direct a l'API est protege aussi. L'automation etant arretee, les commandes acceptees sont
/// mises en file et la playlist ne bouge pas.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transport_is_refused_in_auto_accepted_in_assist_or_live_and_every_refusal_is_audited() {
    let world = World::new().await;
    let list = world.playlist();
    let on_air = list.append(PlaylistEntry {
        status: EntryStatus::Playing,
        started_at_utc: Some(DateTime::utc_now() - TimeDelta::minutes(1)),
        ..song("À l'antenne")
    });
    let queued = list.append(song("Suivant")).id();
    let later = list.append(song("Après")).id();
    let on_air = on_air.id();

    let julie = world.login("julie").await;
    assert_eq!(state(&julie).await.mode, PlayoutMode::Auto.value());
    let transport = [
        json!({ "kind": "PlayNext" }),
        json!({ "kind": "Fade" }),
        json!({ "kind": "Stop" }),
        json!({ "kind": "StopEntry", "entryId": on_air }),
        json!({ "kind": "FadeEntry", "entryId": on_air }),
        json!({ "kind": "Pause" }),
        json!({ "kind": "Unpause" }),
        json!({ "kind": "Resume" }),
        json!({ "kind": "PlayNow", "entryId": later }),
    ];
    for body in &transport {
        let refused = command(&julie, body.clone()).await;
        assert_eq!(
            (refused.accepted, message(&refused)),
            (false, auto_transport_lock::REFUSAL),
            "{body}"
        );
    }
    let place = list.snapshot().iter().position(|e| e.id == later);
    assert_eq!(place, Some(2), "refuse : la ligne n'est pas passee en suivant");

    // En AUTO, l'edition de playlist et le changement de mode passent.
    accepted(&command(&julie, json!({ "kind": "MakeNext", "entryId": later })).await);
    accepted(&command(&julie, json!({ "kind": "MakeNext", "entryId": queued })).await);
    accepted(&command(&julie, json!({ "kind": "ClearPlayed" })).await);
    for mode in MODES {
        accepted(&command(&julie, json!({ "kind": "SetMode", "mode": mode.value() })).await);
        for body in &transport {
            let answer = command(&julie, body.clone()).await;
            assert!(answer.accepted, "{body} en {mode:?} : {:?}", answer.message);
        }
    }

    for kind in auto_transport_lock::COMMANDS {
        assert_audited(&world.audit(&format!("air.{kind}")).await, "julie", false, |_| true);
    }
    let play_next = world.audit("air.PlayNext").await;
    assert_eq!(play_next.len(), 1, "accepte, trop frequent pour le journal ; refuse, il y est");
    assert!(!play_next[0].success);
    assert_audited(&world.audit("air.Stop").await, "julie", true, |_| true);
    world.stop().await;
}
