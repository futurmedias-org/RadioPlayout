//! Porte de `BulkRemovalServiceTests.cs` : retrait groupe de lignes du log cote service (contrat 1.32, complement ADR-0011 du 2026-11-17), sur SQLite. Une ecriture par
//! heure ; l'heure fixe d'une ligne retiree passe a la premiere ligne restante ; chaque ligne protegee reste avec sa raison ; une heure dont rien ne part n'est pas ecrite.

use std::sync::{Arc, Mutex};

use radio_contracts::log_bulk_removal::{self, LogEntryRemovalLineDto};
use radio_contracts::{DateTime, ItemKind, LogEntryDto, LogHourDto};
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::scheduling_service::{Author, BulkHook};
use radio_server_data::{DbError, LogEntryRow, params};

use super::data::t0;
use super::library_station::{LibraryStation, MAIN, hours, ids, once, seeded};
use crate::common::invalid;

async fn station() -> LibraryStation {
    let st = LibraryStation::with_screens().await;
    st.generate(t0(), 3, &seeded(7)).await;
    st
}

fn before() -> DateTime {
    t0() - hours(1)
}

fn prog() -> Author<'static> {
    Author::new("prog", None)
}

async fn set_line(st: &LibraryStation, id: i64, set: &str) {
    let mut db = st.context();
    let line = db.query::<LogEntryRow>().filter("`Id` = ?", params![id]);
    assert_eq!(line.update(set, params![]).await.unwrap(), 1);
}

fn line_ids(lines: &[LogEntryRemovalLineDto]) -> Vec<i64> {
    lines.iter().map(|l| l.entry_id).collect()
}

fn reasons(lines: &[LogEntryRemovalLineDto]) -> Vec<(i64, &str)> {
    lines
        .iter()
        .map(|l| (l.entry_id, l.reason.as_deref().unwrap_or_default()))
        .collect()
}

fn hour_starts(all: &[LogHourDto]) -> Vec<DateTime> {
    all.iter().map(|h| h.hour_start_utc).collect()
}

/// La ligne gardee attendue pour `entry`.
fn kept(entry: &LogEntryDto, hour: DateTime, reason: &str) -> LogEntryRemovalLineDto {
    LogEntryRemovalLineDto {
        entry_id: entry.id,
        hour_start_utc: Some(hour),
        artist: entry.artist.clone(),
        title: entry.title.clone(),
        reason: Some(reason.into()),
    }
}

/// Panne de base simulee.
fn failure() -> DbError {
    DbError::InvalidOperation("base verrouillée".into())
}

#[tokio::test(flavor = "multi_thread")]
async fn lines_of_two_hours_leave_in_one_write_per_hour_and_a_fixed_time_moves_to_the_first_remaining_line() {
    let st = station().await;
    let (h0, h1, h2) = (t0(), t0() + hours(1), t0() + hours(2));
    let (a, b, c) = (st.hour(h0).await, st.hour(h1).await, st.hour(h2).await);
    let n = a.entries.len();
    assert!(n > 8);
    let top = &a.entries[0];
    assert_ne!(top.timing, 0, "la première ligne de l'heure porte le top");
    assert_eq!((a.entries[1].timing, a.entries[2].timing), (0, 0));
    let mut asked = vec![a.entries[0].id, a.entries[1].id];
    asked.extend(ids(&a.entries[n - 3..]));
    asked.extend([b.entries[2].id, b.entries[3].id]);

    let by = Author::new("prog", Some("studio-1"));
    let done = st.service().remove_entries(st.id, &asked, before(), by).await.unwrap();

    assert_eq!(line_ids(&done.removed), asked, "tout part, dans l'ordre de la demande");
    assert!(done.kept.is_empty());
    assert_eq!(hour_starts(&done.hours), [h0, h1]);
    assert!(done.removed.iter().all(|r| !r.title.is_empty() && r.hour_start_utc.is_some()));
    let (a2, b2) = (st.hour(h0).await, st.hour(h1).await);
    assert_eq!(
        a2.version,
        a.version + 1,
        "une seule écriture pour l'heure, quel que soit le nombre de lignes"
    );
    assert_eq!(b2.version, b.version + 1);
    assert_eq!(
        (a2.edited_by.as_deref(), a2.edited_from.as_deref()),
        (Some("prog"), Some("studio-1"))
    );
    assert_eq!((a2.entries.len(), b2.entries.len()), (n - 5, b.entries.len() - 2));
    assert!(ids(&a2.entries).iter().all(|id| !asked.contains(id)));
    assert_eq!(a2.entries[0].id, a.entries[2].id);
    assert_eq!(
        (a2.entries[0].timing, a2.entries[0].fixed_time_utc),
        (top.timing, top.fixed_time_utc),
        "le top passe à la première ligne qui reste, par-dessus la ligne retirée avec lui"
    );
    assert!(a2.entries.iter().map(|e| e.position).eq(0..a2.entries.len() as i32));
    assert_eq!(st.hour(h2).await.version, c.version, "les autres heures ne bougent pas");
}

#[tokio::test(flavor = "multi_thread")]
async fn protected_lines_stay_with_their_reason_and_the_others_leave() {
    const UNKNOWN: i64 = 987_654_321;
    let st = station().await;
    let (h0, h1) = (t0(), t0() + hours(1));
    let (a, b) = (ids(&st.hour(h0).await.entries), st.hour(h1).await);
    let voice = ItemKind::Voicetrack.value();
    // Voix enregistree inseree, voix posee, puis un emplacement vide : lui part.
    set_line(&st, a[2], &format!("`Kind` = {voice}, `Title` = 'Voix de l''animateur'")).await;
    let laid = "`OverlayFilePath` = '/vt/voix.wav', `OverlayTitle` = 'Voix posée', `OverlayDurationMs` = 5000, `OverlayCueOutMs` = 5000";
    set_line(&st, a[3], laid).await;
    let empty = format!("`VoiceSlotMs` = 20000, `MediaItemId` = NULL, `Kind` = {voice}, `Title` = 'Voix à enregistrer'");
    set_line(&st, a[4], &empty).await;
    st.set_hour(MAIN, h1, "`State` = 1").await; // chargee
    let now = st.hour(h0).await.entries[1].scheduled_at_utc; // les deux premieres lignes sont passees ou commencees
    let mut asked = a[..6].to_vec();
    asked.extend([b.entries[0].id, UNKNOWN]);

    let done = st.service().remove_entries(st.id, &asked, now, prog()).await.unwrap();

    assert_eq!(line_ids(&done.removed), a[4..6]);
    let expected = [
        (a[0], log_bulk_removal::KEPT_PAST),
        (a[1], log_bulk_removal::KEPT_PAST),
        (a[2], log_bulk_removal::KEPT_VOICE),
        (a[3], log_bulk_removal::KEPT_VOICE),
        (b.entries[0].id, log_bulk_removal::KEPT_LOADED),
        (UNKNOWN, log_bulk_removal::KEPT_UNKNOWN),
    ];
    assert_eq!(reasons(&done.kept), expected);
    assert_eq!((done.kept[4].hour_start_utc, done.kept[5].hour_start_utc), (Some(h1), None));
    assert_eq!(hour_starts(&done.hours), [h0]);
    assert_eq!(
        st.hour(h1).await.entries.len(),
        b.entries.len(),
        "l'heure chargée n'est pas touchée"
    );
    let after = ids(&st.hour(h0).await.entries);
    assert_eq!(after.len(), a.len() - 2);
    assert!(a[..4].iter().all(|id| after.contains(id)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_line_of_an_integrated_screen_stays() {
    let st = station().await;
    let a = st.hour(t0()).await.entries;
    set_line(&st, a[3].id, "`ScreenListId` = 4242, `ScreenName` = 'Écran test'").await;
    let asked = [a[3].id, a[6].id];
    let done = st
        .service()
        .remove_entries(st.id, &asked, before(), Author::default())
        .await
        .unwrap();
    assert_eq!(done.kept, [kept(&a[3], t0(), log_bulk_removal::KEPT_SCREEN)]);
    assert_eq!(line_ids(&done.removed), [a[6].id]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_hour_where_nothing_can_leave_is_not_written() {
    let st = station().await;
    let a = st.hour(t0()).await;
    let (asked, now) = ([a.entries[0].id, a.entries[2].id], a.entries[3].scheduled_at_utc);
    let done = st.service().remove_entries(st.id, &asked, now, prog()).await.unwrap();
    assert!(done.removed.is_empty() && done.hours.is_empty());
    assert_eq!(reasons(&done.kept), asked.map(|id| (id, log_bulk_removal::KEPT_PAST)));
    let a2 = st.hour(t0()).await;
    assert_eq!(
        (a2.version, a2.edited_by, a2.entries.len()),
        (a.version, a.edited_by, a.entries.len()),
        "ni version, ni auteur, ni ligne"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_on_the_second_hour_keeps_its_lines_with_the_reason_and_the_first_hour_stays_removed() {
    let st = station().await;
    let (h0, h1) = (t0(), t0() + hours(1));
    let (a, b) = (st.hour(h0).await, st.hour(h1).await);
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let seen = attempts.clone();
    let hook: BulkHook = Arc::new(move |hour, attempt, sorted| {
        if sorted {
            seen.lock().unwrap().push((hour, attempt));
        }
        let failed = sorted && hour == h1;
        Box::pin(async move { if failed { Err(failure()) } else { Ok(()) } })
    });
    let asked = [a.entries[3].id, a.entries[4].id, b.entries[3].id];

    let svc = st.service().with_before_bulk_hour(hook);
    let done = svc.remove_entries(st.id, &asked, before(), prog()).await.unwrap();

    assert_eq!(line_ids(&done.removed), asked[..2]);
    assert_eq!(done.kept, [kept(&b.entries[3], h1, log_bulk_removal::KEPT_SERVER_ERROR)]);
    assert_eq!(hour_starts(&done.hours), [h0]);
    assert_eq!(
        *attempts.lock().unwrap(),
        [(h0, 1), (h1, 1), (h1, 2)],
        "l'heure en panne est rejouée une fois, pas plus"
    );
    assert_eq!(st.hour(h0).await.entries.len(), a.entries.len() - 2);
    let b2 = st.hour(h1).await;
    assert_eq!(
        (b2.version, b2.entries.len()),
        (b.version, b.entries.len()),
        "rien n'est écrit dans l'heure en panne"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_before_the_write_is_read_again_and_replayed_once() {
    let st = station().await;
    let a = st.hour(t0()).await;
    // Un autre poste ecrit l'heure juste avant la prise (avec la prise d'heure, plus personne ne l'ecrit pendant l'edition), puis le premier essai echoue : l'heure est
    // relue et rejouee une fois.
    let (db, station_id, moved) = (st.db().clone(), st.id, a.entries[8].id);
    let other = once(move || async move {
        let julie = Author::new("julie", None);
        SchedulingService::new(db)
            .move_entry(station_id, moved, 9, julie, None)
            .await
            .unwrap();
    });
    let hook: BulkHook = Arc::new(|_, attempt, sorted| {
        let failed = attempt <= 1 && sorted;
        Box::pin(async move { if failed { Err(DbError::Concurrency) } else { Ok(()) } })
    });
    let svc = st.service().with_before_write(other).with_before_bulk_hour(hook);
    let asked = [a.entries[3].id, a.entries[4].id];
    let done = svc.remove_entries(st.id, &asked, before(), prog()).await.unwrap();
    assert_eq!((done.removed.len(), done.kept.len()), (2, 0));
    let a2 = st.hour(t0()).await;
    assert_eq!(a2.version, a.version + 2, "l'écriture de l'autre poste, puis le retrait rejoué");
    assert_eq!(a2.entries.len(), a.entries.len() - 2);
    assert_eq!(a2.edited_by.as_deref(), Some("prog"));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_post_removing_one_of_our_lines_meanwhile_is_not_counted_as_ours_and_the_other_line_is_replayed() {
    let st = station().await;
    let a = st.hour(t0()).await;
    let (x, y) = (a.entries[3].id, a.entries[5].id);
    // Aucune panne simulee : un autre poste retire X entre la lecture de l'heure et son ecriture par ce retrait (juste avant la prise de l'heure) ; l'edition, qui
    // relit l'heure une fois prise, ne trouve plus X.
    let (db, station_id) = (st.db().clone(), st.id);
    let other = once(move || async move {
        let julie = Author::new("julie", None);
        SchedulingService::new(db).remove_entry(station_id, x, julie, None).await.unwrap();
    });
    let svc = st.service().with_before_write(other);
    let done = svc.remove_entries(st.id, &[x, y], before(), prog()).await.unwrap();

    assert_eq!(
        line_ids(&done.removed),
        [y],
        "seule Y est partie par ce retrait, rejoué après relecture"
    );
    assert_eq!(reasons(&done.kept), [(x, log_bulk_removal::KEPT_UNKNOWN)]);
    let a2 = st.hour(t0()).await;
    assert!(ids(&a2.entries).iter().all(|id| ![x, y].contains(id)));
    assert_eq!((a2.version, a2.edited_by.as_deref()), (a.version + 2, Some("prog")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_before_the_lines_are_sorted_still_classifies_every_line() {
    let st = station().await;
    let a = st.hour(t0()).await;
    let hook: BulkHook = Arc::new(|_, _, sorted| Box::pin(async move { if sorted { Ok(()) } else { Err(failure()) } }));
    let (x, y, unknown) = (a.entries[3].id, a.entries[4].id, 987_654_320);
    let svc = st.service().with_before_bulk_hour(hook);
    let done = svc.remove_entries(st.id, &[x, y, unknown], before(), prog()).await.unwrap();
    assert!(done.removed.is_empty());
    let expected = [
        (x, log_bulk_removal::KEPT_SERVER_ERROR),
        (y, log_bulk_removal::KEPT_SERVER_ERROR),
        (unknown, log_bulk_removal::KEPT_UNKNOWN),
    ];
    assert_eq!(reasons(&done.kept), expected);
    assert_eq!(st.hour(t0()).await.version, a.version);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_or_oversized_request_is_refused() {
    let st = LibraryStation::new().await;
    let svc = st.service();
    invalid(svc.remove_entries(st.id, &[], before(), Author::default()).await);
    let many: Vec<i64> = (1..=log_bulk_removal::MAX_LINES as i64 + 1).collect();
    let refusal = invalid(svc.remove_entries(st.id, &many, before(), Author::default()).await);
    assert!(refusal.contains("au plus"), "{refusal}");
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_one_line_alone_keeps_carrying_its_fixed_time() {
    // Regle commune extraite de « Retirer » : le retrait d'une ligne seule n'a pas change.
    let st = station().await;
    let a = st.hour(t0()).await.entries;
    let after = st.service().remove_entry(st.id, a[0].id, Author::default(), None).await.unwrap();
    assert_eq!((after.entries[0].id, after.entries[0].timing), (a[1].id, a[0].timing));
}
