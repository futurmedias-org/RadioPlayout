//! `POST S/log/entries/remove` : portage de `Api/BulkRemovalApiTests.cs`.

use radio_contracts::{DateTime, ItemKind, LogEntriesRemovalDto, LogEntryRemovalLineDto, LogHourDto, log_bulk_removal, media_delete_rules};
use radio_server_data::{LogEntryRow, LogHourRow, params};
use serde_json::{Value, json};

use crate::common::{Http, audit, sql};
use crate::library_station::{LibraryStation, hours, seeded};
use crate::{Desk, S, ahead};

struct World {
    st: LibraryStation,
    desk: Desk,
    hour: DateTime,
    first: LogHourDto,
    second: LogHourDto,
}

impl World {
    async fn new() -> Self {
        let st = LibraryStation::with_screens().await;
        let hour = ahead(24);
        st.generate(hour, 2, &seeded(3)).await;
        World {
            desk: Desk::start(st.db()).await,
            first: st.hour(hour).await,
            second: st.hour(hour + hours(1)).await,
            hour,
            st,
        }
    }
}

async fn remove(http: &Http, ids: &[i64]) -> crate::common::wire::Answer {
    http.post(&format!("{S}/log/entries/remove"), json!({ "entryIds": ids })).await
}

fn ids(lines: &[LogEntryRemovalLineDto]) -> Vec<i64> {
    lines.iter().map(|l| l.entry_id).collect()
}

fn starts(done: &LogEntriesRemovalDto) -> Vec<DateTime> {
    done.hours.iter().map(|h| h.hour_start_utc).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn lines_of_two_hours_leave_in_one_call_and_one_audit_line_names_them() {
    let w = World::new().await;
    let (a, b) = (&w.first.entries, &w.second.entries);
    let mut db = w.st.context();
    let voice = db.query::<LogEntryRow>().filter("`Id` = ?", params![a[2].id]);
    let set = "`Kind` = ?, `Title` = ?";
    let set = voice.update(set, params![ItemKind::Voicetrack.value(), "Voix de l'animateur"]);
    assert_eq!(set.await.unwrap(), 1);
    let prog = w.desk.login("prog").await;

    let done: LogEntriesRemovalDto = remove(&prog, &[a[1].id, a[2].id, a[3].id, b[4].id]).await.dto();

    assert_eq!(ids(&done.removed), [a[1].id, a[3].id, b[4].id]);
    let kept = LogEntryRemovalLineDto {
        entry_id: a[2].id,
        hour_start_utc: Some(w.hour),
        artist: a[2].artist.clone(),
        title: "Voix de l'animateur".into(),
        reason: Some(log_bulk_removal::KEPT_VOICE.into()),
    };
    assert_eq!(done.kept, [kept]);
    assert_eq!(starts(&done), [w.hour, w.hour + hours(1)]);
    assert_eq!(done.hours[0].entries.len(), a.len() - 2);
    assert_eq!(done.hours[0].edited_by.as_deref(), Some("prog"));
    assert_eq!(w.st.hour(w.hour).await.version, w.first.version + 1);

    let rows = audit(w.st.db(), "log.entries.remove").await;
    assert_eq!(rows.len(), 1, "une seule ligne d'audit pour toute la demande");
    assert!(rows[0].success);
    let label = |artist: &str, title: &str| media_delete_rules::label(Some(artist), Some(title));
    let line = |e: &radio_contracts::LogEntryDto| format!("« {} »", label(&e.artist, &e.title));
    let details = rows[0].details.as_deref().unwrap();
    assert!(details.starts_with("3 retirée(s), 1 gardée(s) · retirées : "), "{details}");
    assert!(details.contains(&line(&a[1])) && details.contains(&line(&b[4])), "{details}");
    let voice = label(&a[2].artist, "Voix de l'animateur");
    let end = format!(" · gardées : « {voice} » ({})", log_bulk_removal::KEPT_VOICE);
    assert!(details.ends_with(&end), "{details}");
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_failure_on_the_second_hour_answers_what_left_and_what_stayed_and_writes_the_audit() {
    let w = World::new().await;
    let mut db = w.st.context();
    let second = db
        .query::<LogHourRow>()
        .filter("`LogListId` = 0 AND `HourStartUtc` = ?", params![w.hour + hours(1)]);
    let second = second.first().await.unwrap().unwrap().id;
    drop(db);
    // Panne reelle de la base sur la seconde heure : toute ecriture de sa ligne d'heure est refusee.
    let trigger = format!(
        "CREATE TRIGGER panne_heure BEFORE UPDATE ON LogHours WHEN OLD.Id = {second} BEGIN SELECT RAISE(ABORT, 'panne simulée'); END;"
    );
    sql(w.st.db(), &trigger).await;
    let prog = w.desk.login("prog").await;

    let (left, stayed) = (w.first.entries[1].id, w.second.entries[2].id);
    let done: LogEntriesRemovalDto = remove(&prog, &[left, stayed]).await.dto();

    assert_eq!((ids(&done.removed), ids(&done.kept)), (vec![left], vec![stayed]));
    assert_eq!(done.kept[0].reason.as_deref(), Some(log_bulk_removal::KEPT_SERVER_ERROR));
    assert_eq!(starts(&done), [w.hour]);
    assert_eq!(w.st.hour(w.hour + hours(1)).await.entries.len(), w.second.entries.len());
    let rows = audit(w.st.db(), "log.entries.remove").await;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].success, "une ligne est partie");
    let details = rows[0].details.as_deref().unwrap();
    assert!(details.starts_with("1 retirée(s), 1 gardée(s) · retirées : "), "{details}");
    assert!(
        details.ends_with(&format!("({})", log_bulk_removal::KEPT_SERVER_ERROR)),
        "{details}"
    );
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_without_the_log_right_is_refused_and_an_empty_request_is_a_400() {
    let w = World::new().await;
    let julie = w.desk.login("julie").await;
    remove(&julie, &[w.first.entries[1].id]).await.refusal(403);
    assert_eq!(w.st.hour(w.hour).await.entries.len(), w.first.entries.len());

    let prog = w.desk.login("prog").await;
    let empty = remove(&prog, &[]).await.refusal(400);
    assert_eq!(empty.detail.as_deref(), Some("Aucune ligne à retirer."));
    let rows = audit(w.st.db(), "log.entries.remove").await;
    assert_eq!(rows.iter().map(|r| r.success).collect::<Vec<_>>(), [false]);
    // Un corps sans liste : le refus de la liaison, comme en C#.
    let nothing = prog.post(&format!("{S}/log/entries/remove"), Value::Null).await;
    assert_eq!(nothing.status, 400);
    w.desk.stop().await;
}
