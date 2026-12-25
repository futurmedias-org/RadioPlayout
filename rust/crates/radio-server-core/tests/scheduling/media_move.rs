//! Porte du test de `MediaMoveTests.cs` dont le sujet est la programmation (les autres sont avec la mediatheque).

use radio_contracts::{ClockSlotDto, ClockSlotKind, ItemKind, MediaMoveRequest};
use radio_server_core::MediaLibraryService;
use radio_server_data::{MediaItem, params};

use super::data::t0;
use super::library_station::{LibraryStation, MAIN, add_category_of, clock, hours, media_ids, seeded, slot, source, week};

#[tokio::test(flavor = "multi_thread")]
async fn hours_already_generated_keep_their_lines_and_the_next_generation_draws_from_the_new_category() {
    let st = LibraryStation::new().await;
    let svc = st.service();
    // Une horloge qui tire seulement dans la categorie de musique, sur toute la grille.
    let pick = |position| ClockSlotDto {
        source: source(st.music),
        ..slot(position, ClockSlotKind::Pick, "Musique")
    };
    let club = svc
        .save_clock(&clock(st.id, "CLUB", "Club", (0..20).map(pick).collect()), None)
        .await;
    svc.set_grid(st.id, &week(club.unwrap().id, MAIN)).await.unwrap();
    assert_eq!(st.generate(t0(), 1, &seeded(3)).await.hours_generated, 1);
    let planned = st.hour(t0()).await.entries;
    assert!(planned.iter().any(|e| e.media_item_id.is_some()));

    let gold = add_category_of(st.db(), st.id, "GOLD", ItemKind::Music).await;
    let mut db = st.context();
    let songs = db.query::<MediaItem>().filter("`CategoryId` = ?", params![st.music]);
    let ids: Vec<i64> = songs.columns("`Id`").await.unwrap();
    let count = ids.len();
    let request = MediaMoveRequest {
        ids,
        category_id: Some(gold),
        confirmed: true,
        ..Default::default()
    };
    let moved = MediaLibraryService::new(st.db()).move_items(st.id, &request).await.unwrap();
    assert_eq!(moved.moved as usize, count);

    assert_eq!(
        st.hour(t0()).await.entries,
        planned,
        "la generation d'une heure deja planifiee n'est pas modifiee"
    );
    let next = t0() + hours(1);
    assert_eq!(st.generate(next, 1, &seeded(3)).await.hours_generated, 1);
    assert!(
        media_ids(&st.hour(next).await.entries).iter().all(Option::is_none),
        "la categorie est vide : la prochaine generation n'y trouve plus rien"
    );
}
