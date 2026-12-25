//! Porte du test de `MediaDeletionTests.cs` dont le sujet est la programmation (les autres sont avec la mediatheque) : lignes des heures a venir d'un element supprime.

use std::collections::HashSet;
use std::sync::Arc;

use radio_contracts::{ItemKind, LogHourDto, MediaDeleteRequest};
use radio_server_core::scheduling::scheduling_service::Author;
use radio_server_core::{DeletionAuthor, MediaDeletionService};
use radio_server_data::{MediaItem, ScanRoot, hash_path};

use super::data::t0;
use super::library_station::{LibraryStation, MAIN, hours, media_ids, minutes, seeded};
use crate::common::{Clock, TempDir, item};

/// Les titres d'une heure, dans l'ordre.
fn songs(hour: &LogHourDto) -> Vec<i64> {
    let songs = hour.entries.iter().filter(|e| e.kind == ItemKind::Music);
    songs.filter_map(|e| e.media_item_id).collect()
}

fn has(hour: &LogHourDto, id: i64) -> bool {
    hour.entries.iter().any(|e| e.media_item_id == Some(id))
}

#[tokio::test(flavor = "multi_thread")]
async fn future_hours_get_a_new_draw_or_lose_the_line_and_loaded_hours_never_change() {
    let st = LibraryStation::empty().await;
    let root = TempDir::new("delete");
    let mut scanned = ScanRoot {
        station_id: st.id,
        path: root.text(),
        ..Default::default()
    };
    st.context().add(&mut scanned).await.unwrap();
    let one = |i: i32| {
        let path = root.write(&format!("t{i:03}.mp3"), [1]);
        let path = path.to_str().unwrap();
        MediaItem {
            category_id: Some(st.music),
            kind: ItemKind::Music,
            file_path_hash: hash_path(path),
            duration_ms: 200_000,
            auto_cue_out_ms: Some(200_000),
            auto_segue_ms: Some(196_000),
            ..item(st.id, &format!("Artiste {:02}", i % 30), &format!("Titre {i:03}"), path)
        }
    };
    let mut library: Vec<MediaItem> = (0..120).map(one).collect();
    st.context().add_range(&mut library).await.unwrap();
    st.default_programming().await;
    assert_eq!(st.generate(t0(), 4, &seeded(3)).await.hours_generated, 4);
    // L'heure en cours est chargee dans la playlist : elle ne change plus.
    st.set_hour(MAIN, t0(), "`State` = 1").await;
    let before = st.hours_of(MAIN, t0(), 4).await;
    // Un titre tire dans l'heure chargee et dans une heure a venir (sinon, dans la suivante), un autre ajoute a la main dans une heure a venir.
    let loaded: HashSet<i64> = songs(&before[0]).into_iter().collect();
    let later: Vec<i64> = before[1..].iter().flat_map(songs).collect();
    let drawn = *later.iter().find(|id| loaded.contains(id)).unwrap_or(&later[0]);
    let manual = before.iter().flat_map(songs).find(|id| *id != drawn).unwrap();
    let svc = st.service();
    let inserted = svc.insert_entry(st.id, t0() + hours(3), 1, manual, MAIN, Author::default(), None);
    inserted.await.unwrap();
    let lines = later.iter().filter(|id| **id == drawn).count() as i32;

    let clock = Clock::at(t0() + minutes(20));
    let deletion = MediaDeletionService::new(st.db(), Arc::new(svc), [], None).with_clock(clock.reader());
    let author = DeletionAuthor {
        user: "prog".into(),
        from: Some("STUDIO-1".into()),
        ..Default::default()
    };
    let delete = async |ids: &[i64], confirmed| {
        let request = MediaDeleteRequest {
            ids: ids.to_vec(),
            confirmed,
        };
        deletion.delete(st.id, &request, &author).await.unwrap()
    };
    let preview = delete(&[drawn], false).await;
    assert_eq!(preview.future_lines, lines);
    let said = match lines {
        1 => "1 ligne des heures à venir".to_owned(),
        n => format!("{n} lignes des heures à venir"),
    };
    assert!(preview.confirm_detail.unwrap().contains(&said));

    let done = delete(&[drawn, manual], true).await;
    assert_eq!(done.deleted.len(), 2, "{:?}", done.refused);
    assert!(
        done.lines_replaced > 0,
        "une ligne tiree par un creneau de l'horloge est retiree au sort a nouveau"
    );
    assert!(
        done.lines_removed > 0,
        "une ligne ajoutee a la main n'a pas de tirage : elle est retiree"
    );
    let after = st.hours_of(MAIN, t0(), 4).await;
    assert!(!after[1..].iter().any(|h| has(h, drawn) || has(h, manual)));
    let replaced = Some("remplacé : élément supprimé de la médiathèque");
    assert!(after[1..].iter().flat_map(|h| &h.entries).any(|e| e.note.as_deref() == replaced));
    assert_eq!(
        media_ids(&after[0].entries),
        media_ids(&before[0].entries),
        "une heure chargee ne change jamais"
    );
    for (before, after) in before[1..].iter().zip(&after[1..]).filter(|(before, _)| has(before, drawn)) {
        assert_eq!(before.hour_start_utc, after.hour_start_utc);
        assert!(after.edited_by.as_deref() == Some("prog") && after.version > 1, "audit de l'heure");
    }
}
