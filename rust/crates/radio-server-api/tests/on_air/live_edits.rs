//! Gardes du direct : ce qui part ne se touche plus, un ecran ne se coupe pas, l'audit nomme les lignes.

use std::time::{Duration, Instant};

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::{EntryStatus, EntryTiming, PlaylistEntry, PlayoutMode};
use radio_contracts::{DateTime, ItemKind};
use serde_json::json;

use super::common::station::{eventually, tone};
use super::{World, accepted, assert_audited, command, message, song, spot, take, upload_voice, wav};

const SNAPPED: &str = "un écran ne se coupe pas";

fn fixed(entry: PlaylistEntry) -> PlaylistEntry {
    PlaylistEntry {
        timing: EntryTiming::Hard,
        fixed_time_utc: Some(DateTime::utc_now() + TimeDelta::hours(2)),
        ..entry
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edits_of_the_air_playlist_are_guarded_and_audited_by_name() {
    let world = World::new().await;
    let list = world.playlist();
    list.append(song("Titre A"));
    list.append(fixed(song("Top horaire")));
    let first = list
        .append(PlaylistEntry {
            note: Some("PUB · Campagne Exemple".into()),
            ..spot("Spot Un")
        })
        .id();
    list.append(PlaylistEntry {
        note: Some("PUB · Autre campagne".into()),
        ..spot("Spot Deux")
    });
    let b = list.append(song("Titre B")).id();
    let far = list.append(song("Titre lointain")).id();
    // Automation arretee : les heures fixes ne sont pas tirees, la place du top n'est pas gardee ici.
    let order = ["Titre A", "Top horaire", "Spot Un", "Spot Deux", "Titre B", "Titre lointain"];
    assert_eq!(world.titles(), order);

    let julie = world.login("julie").await;
    // B remonte entre les deux spots : ramene avant l'ecran, jamais au milieu.
    let snapped = command(&julie, json!({ "kind": "Move", "entryId": b, "index": 3 })).await;
    accepted(&snapped);
    let edge = format!("ramené au bord de l'écran « Écran pub H15 » : {SNAPPED}");
    assert_eq!(message(&snapped), edge);
    let order = ["Titre A", "Top horaire", "Titre B", "Spot Un", "Spot Deux", "Titre lointain"];
    assert_eq!(world.titles(), order);

    accepted(&command(&julie, json!({ "kind": "Remove", "entryId": far })).await);
    accepted(&command(&julie, json!({ "kind": "Remove", "entryId": first })).await);
    accepted(&command(&julie, json!({ "kind": "Insert", "index": 1, "mediaItemId": world.media_id })).await);
    assert_eq!(world.titles(), ["Titre A", "Titre", "Top horaire", "Titre B", "Spot Deux"]);

    let removed = world.audit("air.Remove").await;
    let screen =
        format!("Retrait de « Spot Un » de Artiste (spot) · écran « Écran pub H15 » · campagne « Campagne Exemple » · ligne n° {first}");
    assert_audited(&removed, "julie", true, |d| d == screen);
    let plain = format!("Retrait de « Titre lointain » de Artiste (musique) · ligne n° {far}");
    assert_audited(&removed, "julie", true, |d| d == plain);
    let moved = format!("Déplacement de « Titre B » de Artiste (musique) · ligne n° {b}, avant « Spot Un » — {edge}");
    assert_audited(&world.audit("air.Move").await, "julie", true, |d| d == moved);
    assert_audited(&world.audit("air.Insert").await, "julie", true, |d| {
        d.starts_with("Insertion de « Titre » de Artiste (musique) · ligne n° ") && d.ends_with(", avant « Top horaire »")
    });
    world.stop().await;
}

/// Recycler insere au premier rang a venir : Spot Un joue, Spot Deux attend, la copie passe apres l'ecran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recycling_never_drops_the_copy_between_two_spots_of_a_started_screen() {
    let world = World::new().await;
    let list = world.playlist();
    let with = |status, entry| PlaylistEntry { status, ..entry };
    let old = list.append(with(EntryStatus::Played, song("Ancien"))).id();
    list.append(with(EntryStatus::Playing, spot("Spot Un")));
    let waiting = list.append(spot("Spot Deux")).id();
    list.append(song("Titre B"));

    let julie = world.login("julie").await;
    let recycled = command(&julie, json!({ "kind": "Recycle", "entryId": old })).await;
    accepted(&recycled);
    let after = format!("placé après l'écran « Écran pub H15 » : {SNAPPED}");
    assert_eq!(message(&recycled), after);
    assert_eq!(world.titles(), ["Ancien", "Spot Un", "Spot Deux", "Ancien", "Titre B"]);
    let copy = list.snapshot()[3].id;
    let refused = command(&julie, json!({ "kind": "Recycle", "entryId": waiting })).await;
    assert_eq!(message(&refused), "seul un élément déjà joué peut être recyclé");

    let audit = world.audit("air.Recycle").await;
    let done = format!("Recyclage de « Ancien » de Artiste (musique) · ligne n° {old}, copie ligne n° {copy}, avant « Titre B » — {after}");
    assert_audited(&audit, "julie", true, |d| d == done);
    assert_audited(&audit, "julie", false, |d| {
        d.starts_with("Recyclage de « Spot Deux »") && d.ends_with("— refusé : seul un élément déjà joué peut être recyclé")
    });
    world.stop().await;
}

/// Une voix est liee a sa voisine : elle n'est pas recalee. Au milieu d'un ecran, refus avec sa raison et rien d'insere ; devant l'ecran, posee.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_voice_track_is_refused_in_the_middle_of_a_screen_and_posed_in_front_of_it() {
    let world = World::new().await;
    let list = world.playlist();
    list.append(song("Titre A"));
    let first = list.append(spot("Spot Un")).id();
    let second = list.append(spot("Spot Deux")).id();
    let julie = world.login("julie").await;
    let voice = wav(world.dir().join("voix.wav"), 2, 0.2);

    let mut before = take("VT : avant Spot Deux");
    before["playlistEntryIdAfter"] = second.into();
    let detail = format!("Le voice track tomberait au milieu de l'écran « Écran pub H15 » : {SNAPPED}.");
    let refused = upload_voice(&julie, before, &voice).await.refusal(409);
    assert_eq!(refused.detail.as_deref(), Some(&*detail));
    let mut after = take("VT : après Spot Un");
    after["playlistEntryIdBefore"] = first.into();
    upload_voice(&julie, after, &voice).await.refusal(409);
    assert_eq!(world.titles(), ["Titre A", "Spot Un", "Spot Deux"]);

    let mut front = take("VT : avant l'écran");
    front["playlistEntryIdAfter"] = first.into();
    let posed = upload_voice(&julie, front, &voice).await;
    assert_eq!(posed.status, 200, "{}", posed.text());
    assert_eq!(world.titles(), ["Titre A", "VT : avant l'écran", "Spot Un", "Spot Deux"]);

    let refused = format!("VT : avant Spot Deux — refusé : {detail}");
    assert_audited(&world.audit("vt.register").await, "julie", false, |d| d == refused);
    world.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_insertion_never_splits_a_screen_and_the_audit_says_where_it_went() {
    let world = World::new().await;
    for entry in [song("Titre A"), spot("Spot Un"), spot("Spot Deux"), song("Titre B")] {
        world.playlist().append(entry);
    }
    let julie = world.login("julie").await;
    let insert = async |index: i32| {
        let done = command(&julie, json!({ "kind": "Insert", "index": index, "mediaItemId": world.media_id })).await;
        accepted(&done);
        done.message
    };
    let after = format!("placé après l'écran « Écran pub H15 » : {SNAPPED}");
    assert_eq!(insert(2).await.as_deref(), Some(&*after));
    assert_eq!(world.titles(), ["Titre A", "Spot Un", "Spot Deux", "Titre", "Titre B"]);
    assert_eq!(insert(1).await, None, "devant l'ecran, la place demandee est libre");
    assert_eq!(insert(6).await, None, "une insertion lointaine ne bouge pas");
    let order = ["Titre A", "Titre", "Spot Un", "Spot Deux", "Titre", "Titre B", "Titre"];
    assert_eq!(world.titles(), order);

    let end = format!(", avant « Titre B » — {after}");
    assert_audited(&world.audit("air.Insert").await, "julie", true, |d| {
        d.starts_with("Insertion de « Titre » de Artiste (musique) · ligne n° ") && d.ends_with(&end)
    });
    world.stop().await;
}

/// Gardes de temps sur la vraie automation, en temps reel : le suivant qui part dans moins de 20 s ne se retire, ne se saute ni ne se laisse doubler ; engage (arme
/// derriere un fondu), non plus ; une ligne lointaine se retire.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn edits_are_refused_on_a_line_that_leaves_within_twenty_seconds_or_is_committed() {
    let world = World::new().await;
    let list = world.playlist();
    let engine = world.bench.host.service().engine();
    let sound = |title: &str| PlaylistEntry {
        artist: "Artiste".into(),
        ..tone(title, 16)
    };
    for i in 1..=6 {
        list.append(sound(&format!("Titre {i}")));
    }
    let top = list.append(fixed(sound("Top horaire"))).id();

    engine.set_mode(PlayoutMode::Auto);
    engine.start().unwrap();
    let started = Instant::now();
    let mut kicked = false;
    eventually("une ligne doit partir", 10, async || {
        if !kicked && started.elapsed() > Duration::from_secs(2) {
            engine.play_next();
            kicked = true;
        }
        engine.current().is_some()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let current = engine.current().unwrap().id();
    let pending: Vec<PlaylistEntry> = list.snapshot().into_iter().filter(PlaylistEntry::is_pending).collect();
    assert!(engine.current_remaining() < TimeSpan::from_secs(17));
    // Le suivant part dans moins de 16 s, le lointain dans plus de 32 s.
    let (next, far, later) = (&pending[0], &pending[2], pending[3].id);

    let julie = world.login("julie").await;
    let leaving = format!("« {} » part dans moins de 20 secondes", next.title);
    let refused = async |body, reason: String| {
        let answer = command(&julie, body).await;
        assert_eq!((answer.accepted, message(&answer)), (false, &*reason));
    };
    refused(
        json!({ "kind": "Remove", "entryId": next.id }),
        format!("{leaving} : il ne peut plus être retiré."),
    )
    .await;
    refused(json!({ "kind": "SkipNext" }), format!("{leaving} : il ne peut plus être sauté.")).await;
    refused(
        json!({ "kind": "MakeNext", "entryId": later }),
        format!("{leaving} : plus rien ne peut passer avant lui."),
    )
    .await;
    accepted(&command(&julie, json!({ "kind": "Remove", "entryId": far.id })).await);
    let hard = "« Top horaire » est calé à heure fixe : c'est son heure qui décide de sa place, il ne se déplace pas.";
    refused(json!({ "kind": "Move", "entryId": top, "index": 0 }), hard.into()).await;

    // Insertion au premier rang a venir : jamais devant le suivant qui part, recalee juste apres lui.
    let place = |id: i64| list.snapshot().iter().position(|e| e.id == id);
    let index = place(next.id).unwrap();
    let insert = command(&julie, json!({ "kind": "Insert", "index": index, "mediaItemId": world.media_id })).await;
    accepted(&insert);
    let after = format!("placé après « {} », qui part dans moins de 20 secondes", next.title);
    assert_eq!(message(&insert), after);
    let inserted = &list.snapshot()[place(next.id).unwrap() + 1];
    assert_eq!(inserted.media_item_id, Some(world.media_id));

    let voice = wav(world.dir().join("voix.wav"), 2, 0.2);
    let mut before = take("VT : avant le suivant");
    before["playlistEntryIdAfter"] = next.id.into();
    let detail = upload_voice(&julie, before, &voice).await.refusal(409).detail;
    let reason = format!("{leaving} : plus rien ne peut passer avant lui, le voice track n'est pas posé.");
    assert_eq!(detail, Some(reason));
    assert!(list.snapshot().iter().all(|e| e.kind != ItemKind::Voicetrack));

    // La ligne a l'antenne en fondu, le suivant arme derriere elle : engage.
    engine.fade_entry(current, Some(TimeSpan::from_secs(12)));
    eventually("le suivant doit etre arme derriere le fondu", 5, async || {
        engine.is_committed(next.id)
    })
    .await;
    let committed = format!("« {} » est déjà en train de partir à l'antenne", next.title);
    refused(
        json!({ "kind": "Remove", "entryId": next.id }),
        format!("{committed} : il ne peut plus être retiré."),
    )
    .await;
    refused(
        json!({ "kind": "MakeNext", "entryId": later }),
        format!("{committed} : plus rien ne peut passer avant lui."),
    )
    .await;
    assert_eq!(place(far.id), None);
    assert!(place(later) > place(next.id), "rien n'est passe devant le suivant");
    engine.stop();

    let removed = world.audit("air.Remove").await;
    let line = |e: &PlaylistEntry| format!("Retrait de « {} » de Artiste (musique) · ligne n° {}", e.title, e.id);
    let kept = format!("{} — refusé : {leaving} : il ne peut plus être retiré.", line(next));
    assert_audited(&removed, "julie", false, |d| d == kept);
    assert_audited(&removed, "julie", true, |d| d == line(far));
    let skipped = format!("Saut du suivant : « {} »", next.title);
    assert_audited(&world.audit("air.SkipNext").await, "julie", false, |d| d.starts_with(&skipped));
    assert_audited(&world.audit("air.MakeNext").await, "julie", false, |d| {
        d.contains("est déjà en train de partir")
    });
    let moved = format!("Déplacement de « Top horaire » de Artiste (musique) · ligne n° {top}, vers la position 1 — refusé : {hard}");
    assert_audited(&world.audit("air.Move").await, "julie", false, |d| d == moved);
    world.stop().await;
}
