//! « Régénérer la suite » : cas trouves a la relecture. Fin d'heure de la PLAYLIST apres remplacement (lignes gardees comprises), heure fixe gardee, top d'une heure a
//! venir, meme element a deux creneaux, demande abandonnee apres le remplacement.

use std::sync::Arc;
use std::time::Duration;

use radio_automation::{EntryOrigin, EntryStatus, EntryTiming, PlaylistEntry};
use radio_contracts::{DateTime, ItemKind, VoiceOverlayDto};
use radio_server_core::scheduling::loaded_hour_tail::LoadedHourTail;
use radio_server_core::scheduling::log_loader::LoaderPlaylist as _;
use tokio::sync::Notify;

use super::data::{t0, with};
use super::loaded_hour::{
    OnAir, add_item, close, confirm, fill, ids, item, item_at, log_line, log_row, marker, mins, row_ids, secs, t1, use_clock,
};
use super::station::FreeHourStation;

/// Horloge FLASH : flash d'info a :00 (heure fixe), musique jusqu'a :30, le meme flash a :30 (heure fixe), musique jusqu'a la fin. Rend l'identifiant du flash.
async fn with_flash() -> (OnAir, i64) {
    let st = FreeHourStation::new().await;
    let flash = add_item(&st, ItemKind::News, None, "Flash info", 60_000).await;
    let slots = vec![
        marker(0, 1),
        item("Flash", flash),
        fill(st.music, None),
        item_at(30, "Flash", flash),
        fill(st.music, None),
    ];
    use_clock(&st, "FLASH", 0, slots).await;
    (OnAir::load(st, 2, 1, false).await.and_next(10).await, flash)
}

fn hard_at(e: &PlaylistEntry, at: DateTime) -> bool {
    e.timing == EntryTiming::Hard && e.fixed_time_utc == Some(at)
}

#[tokio::test]
async fn lines_kept_after_the_resume_point_keep_their_time_and_the_hour_still_ends_at_its_top() {
    let s = OnAir::two_hours(1).await;
    s.air_at(t0() + mins(7), secs(0));
    let now = t0() + mins(7) + secs(5);
    let soft = |e: &&PlaylistEntry| e.timing == EntryTiming::Soft && e.fixed_time_utc == Some(t0() + mins(40));
    let pending = s.pending(t0());
    let soft40 = pending.iter().find(soft).unwrap();
    s.retouch(&pending[6]);
    s.retouch(soft40);
    s.retouch(&pending[pending.len() - 2]);
    let end = s.projected_end(t0(), now);

    s.regenerated(t0(), now, confirm(None)).await;
    let after = s.pending(t0());
    assert_eq!(
        ids(after.iter().filter(soft)),
        [soft40.id],
        "un seul jingle de :40, celui qu'on a garde"
    );
    close(
        s.projected_end(t0(), now),
        end,
        secs(30),
        "la fin d'heure de la playlist ne bouge pas",
    );
}

#[tokio::test]
async fn a_kept_fixed_time_line_is_not_drawn_a_second_time() {
    let (s, _) = with_flash().await;
    s.air_at(t0() + mins(10), secs(0));
    let half = t0() + mins(30);
    let flash30 = s.pending(t0()).into_iter().find(|e| hard_at(e, half)).unwrap();
    s.retouch(&flash30);

    s.regenerated(t0(), t0() + mins(10) + secs(5), confirm(None)).await;
    let at_half = s.pending(t0()).into_iter().filter(|e| hard_at(e, half));
    assert_eq!(at_half.count(), 1, "jamais deux départs à heure fixe à :30");
}

#[tokio::test]
async fn an_upcoming_hour_keeps_its_fixed_top() {
    let (s, _) = with_flash().await;
    s.air_at(t0() + mins(10), secs(0));
    s.regenerated(t1(), t0() + mins(10) + secs(5), confirm(None)).await;
    assert!(hard_at(&s.of(t1())[0], t1()), "le top de l'heure suivante reste à heure fixe");
}

#[tokio::test]
async fn a_fixed_time_first_in_the_rest_keeps_its_time() {
    let (s, flash) = with_flash().await;
    // Le flash de :30 est la premiere ligne a remplacer, a plus de 45 s : il reste a heure fixe.
    s.air_at(t0() + mins(29), secs(0));
    s.regenerated(t0(), t0() + mins(29), confirm(None)).await;
    let first = &s.pending(t0())[0];
    assert_eq!(first.media_item_id, Some(flash));
    assert!(hard_at(first, t0() + mins(30)));
}

#[tokio::test]
async fn the_same_item_at_two_slots_is_told_apart_by_its_slot_the_flash_already_aired_does_not_come_back() {
    let (s, flash) = with_flash().await;
    s.air_at(t0() + mins(22), secs(0));
    s.regenerated(t0(), t0() + mins(22) + secs(5), confirm(None)).await;
    let flashes = s.of(t0()).into_iter().filter(|e| e.media_item_id == Some(flash));
    assert_eq!(
        flashes.count(),
        2,
        "le flash de :00 déjà passé et celui de :30, jamais un troisième"
    );
    assert_ne!(
        s.pending(t0())[0].media_item_id,
        Some(flash),
        "le flash de :00 ne rouvre pas la suite"
    );
}

// ------------------------------------------------------------------ lecture et remplacement, sans base

fn now() -> DateTime {
    t0() + mins(12)
}

fn on_air(id: i64) -> PlaylistEntry {
    PlaylistEntry {
        status: EntryStatus::Playing,
        started_at_utc: Some(now() - secs(60)),
        ..line(id)
    }
}

fn line(id: i64) -> PlaylistEntry {
    log_line(id, t0(), 180)
}

fn classify(list: &[PlaylistEntry]) -> LoadedHourTail {
    let rows: Vec<_> = (0..).zip(list).map(|(position, e)| log_row(position, e.id, 180)).collect();
    LoadedHourTail::classify(list, t0(), &rows, now(), secs(20), 0, None)
}

#[test]
fn a_skipped_line_never_counts_as_aired() {
    let skipped = PlaylistEntry {
        status: EntryStatus::Skipped,
        started_at_utc: Some(now() - mins(5)),
        ..line(1)
    };
    let tail = classify(&[skipped, on_air(2), line(3), line(4)]);
    let aired: Vec<i64> = tail.aired.iter().map(|a| a.0).collect();
    assert!(
        aired.contains(&2) && !aired.contains(&1),
        "une ligne sautée n'a pas été diffusée : {aired:?}"
    );
}

#[test]
fn nothing_is_replaced_when_a_line_was_retouched_or_something_was_slipped_in_front_during_the_draw() {
    let list = vec![on_air(2), line(3), line(4)];
    let tail = classify(&list);
    assert_eq!(ids(&tail.replaceable), [3, 4]);

    let mut retouched = list.clone();
    retouched[2].overlay = Some(VoiceOverlayDto {
        file_path: "/vt/a.wav".into(),
        title: "Voix".into(),
        duration_ms: 8000,
        cue_out_ms: 8000,
        offset_ms: 5000,
        ..Default::default()
    });
    assert!(
        !tail.splice(&mut retouched, vec![line(101)], now()),
        "une voix posée pendant le tirage ne se perd pas"
    );

    let by_hand = PlaylistEntry {
        origin: EntryOrigin::Manual,
        log_hour_utc: None,
        ..line(77)
    };
    let mut slipped = with(list, |l| l.insert(1, by_hand));
    assert!(
        !tail.splice(&mut slipped, vec![line(101)], now()),
        "une insertion « en suivant » devant la suite la décale"
    );
}

/// En Rust, annuler une demande, c'est abandonner son futur : le remplacement va au bout sans elle.
#[tokio::test]
async fn once_the_playlist_is_replaced_a_cancelled_request_still_writes_the_log() {
    let s = OnAir::two_hours(1).await;
    s.air_at(t0() + mins(7), secs(0));
    let replaced = Arc::new(Notify::new());
    let left = replaced.clone();
    s.store.playlist().changed.subscribe(move |()| left.notify_one()); // le poste ferme juste apres le remplacement
    let version = s.hour(t0()).await.version;
    tokio::select! {
        biased;
        () = replaced.notified() => {}
        res = s.regen(t0(), t0() + mins(7) + secs(5), confirm(None)) => assert!(res.applied, "{:?}", res.refusal),
    }
    let written = async {
        while s.hour(t0()).await.version != version + 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), written)
        .await
        .expect("le log suit la playlist, annulation ou pas");
    let linked = row_ids(&s.rows(t0()).await);
    assert!(s.pending(t0()).iter().all(|e| linked.contains(&e.id)));
}
