//! Elements de la mediatheque ajoutes a la playlist de l'antenne : masque de diffusion, depot a une position.

use std::{rc::Rc, sync::Arc};

use chrono::{Duration, NaiveDate};
use radio_client_core::media_store::MediaStore;
use radio_client_presentation::{
    services::demo_media_store::DemoMediaStore,
    view_models::{ItemStatus, MediaInsertTarget, PlaylistInsertTarget, PlayoutMode},
};
use radio_contracts::{MediaUpdateRequest, week_masks};

use super::{harness::wait, support::Bench};

fn demo_store() -> Arc<DemoMediaStore> {
    Arc::new(DemoMediaStore::new(&[], None))
}

#[test]
fn playlist_target_warns_when_the_item_is_outside_its_broadcast_mask() {
    let main = Bench::demo(PlayoutMode::Auto).vm;
    let store = demo_store();
    let read = store.clone();
    let detail = wait(async move { read.detail(1).await }).unwrap().unwrap();
    // Element 1 : diffusable seulement le lundi 12 h
    let request = MediaUpdateRequest {
        title: detail.title,
        artist: detail.artist,
        kind: detail.kind,
        category_id: detail.category_id,
        is_enabled: detail.is_enabled,
        daypart_hours_mask: detail.daypart_hours_mask,
        daypart_days_mask: detail.daypart_days_mask,
        week_mask: Some(week_masks::set(Some(&"0".repeat(168)), 1, 12, true)),
        ..MediaUpdateRequest::default()
    };
    let write = store.clone();
    wait(async move { write.update(1, &request).await }).unwrap();
    let monday12 = NaiveDate::from_ymd_opt(2026, 9, 21).unwrap().and_hms_opt(12, 30, 0).unwrap();
    let monday = PlaylistInsertTarget::with_clock(main.clone(), store.clone(), move || monday12);
    assert_eq!(wait(monday.insert(1, true)), None);
    assert_eq!(monday.last_warning(), None, "lundi 12 h : dans le masque");
    let tuesday = PlaylistInsertTarget::with_clock(main, store, move || monday12 + Duration::days(1));
    assert_eq!(wait(tuesday.insert(1, true)), None, "l'insertion n'est jamais refusee");
    let warning = tuesday.last_warning().unwrap();
    assert!(warning.contains("hors masque") && warning.contains("1/168"), "{warning}");
    assert_eq!(wait(tuesday.insert(2, true)), None);
    assert_eq!(tuesday.last_warning(), None, "l'element 2 n'a pas de restriction");
}

#[test]
fn dropping_a_library_item_inserts_at_the_requested_position_locally_and_through_the_controller() {
    let bench = Bench::demo(PlayoutMode::Auto);
    let main = bench.vm.clone();
    let target = PlaylistInsertTarget::new(main.clone(), demo_store());
    main.set_media_drop_handler(Some(Rc::new(move |id, index| {
        let answer = target.insert_at(id, index);
        Box::pin(async move { Ok(answer.await) })
    })));
    let count = main.playlist.len() as i32;
    let first = main
        .playlist
        .with(|lines| lines.iter().position(|line| line.status.get() == ItemStatus::Queued))
        .unwrap() as i32;
    assert_eq!(main.drop_index_for_media(0), -1, "pas d'insertion avant la zone en attente");
    assert_eq!(main.drop_index_for_media(first + 2), first + 2);
    assert_eq!(main.drop_index_for_media(999), count, "au-dela de la fin : en fin");
    let drop_media = |id: i64, index: i32| {
        let on = main.clone();
        wait(async move { on.drop_media_range(&[id], index).await })
    };

    assert_eq!(drop_media(1, first + 2), 1);
    assert_eq!(main.playlist.len() as i32, count + 1);
    assert_eq!(main.playlist.get(first as usize + 2).unwrap().media_item_id, Some(1));
    assert!(bench.last_info().contains("position"));

    let air = bench.record();
    drop_media(7, first + 1);
    assert_eq!(air.calls(), [format!("InsertAt:{}", first + 1)]);
}
