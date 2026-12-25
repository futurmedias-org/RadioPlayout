//! Log modifiable sur une heure chargee et « Recharger l'heure » (contrat 1.34, complement ADR-0011 du 2026-11-17), avec une vraie playlist (sans moteur : voir
//! [`reload_loaded_hour_air`](super::reload_loaded_hour_air)). Le log d'une heure chargee se modifie par les routes du log seulement, la playlist ne bouge pas ; « Recharger
//! l'heure » la rapproche du log : lignes inchangees reutilisees, rien ne bouge avant ce qui joue ou est precharge, ajouts a la main gardes, retraits a la main jamais remis,
//! lignes trop tardives notees, coupure sans doublon, deux rechargements de suite = un seul. Programmation par defaut : voir
//! [`default_station`](super::loaded_hour::default_station).

use radio_automation::{EntryStatus, EntryTiming};
use radio_contracts::{ItemKind, ScheduleConflictKind, loaded_hour_reload as rules};
use radio_server_core::scheduling::loaded_hour_reconciliation::dropped_ids;
use radio_server_core::scheduling::log_loader::{LoaderPlaylist as _, ReloadRequest};
use radio_server_core::scheduling::scheduling_service::Author;

use super::data::t0;
use super::loaded_hour::{
    OnAir, add_item, confirm_reload, cut, cut_log, default_station, edit_refused, held_by, ids, index_of, line_ids, manual, mins, refused,
    restore_log, row_ids, secs, t1,
};

/// Programmation par defaut sur trois heures, l'heure T0 chargee.
async fn loaded() -> OnAir {
    OnAir::load(default_station().await, 3, 5, false).await
}

fn added_while_loaded(message: &str) -> bool {
    message == rules::EDITED_WHILE_LOADED
}

#[tokio::test]
async fn the_log_of_a_loaded_hour_is_edited_only_by_the_log_routes_and_the_playlist_does_not_move() {
    let (s, now) = (loaded().await, t0());
    let hour = s.st.hour_row(t0()).await;
    assert_eq!(hour.state, 1);
    assert_eq!(
        hour.loaded_version,
        Some(hour.version),
        "la playlist joue la version du log chargee"
    );
    assert_eq!(s.hour(t0()).await.loaded_version, Some(hour.version));
    let rows = s.rows(t0()).await;
    let before = s.list();

    // Sans les routes du log (agent, import, suppression dans la mediatheque) : refus, comme avant.
    let edit = s.svc.remove_entry(s.st.station_id, rows[5].id, Author::default(), None).await;
    edit_refused(edit, &["déjà chargée"]);

    s.remove_row(rows[5].id, now).await.unwrap();
    let dto = s.insert_row(t0(), 8, s.fresh_music(0, None).await, now).await.unwrap();
    assert_eq!(
        (dto.state, dto.version, dto.loaded_version),
        (1, hour.version + 2, Some(hour.version))
    );
    assert!(rules::changed_since_load(&dto));
    let notes = dto.conflicts.iter().filter(|c| added_while_loaded(&c.message));
    assert_eq!(notes.count(), 1, "une seule note, recalculee a chaque edition");
    assert_eq!(dto.entries[8].state, 0, "pas encore dans la playlist");
    assert_eq!(s.list(), before, "rien ne bouge a l'antenne sans « Recharger l'heure »");
    let dropped = s.st.hour_row(t0()).await.dropped_entry_ids;
    assert_eq!(dropped_ids::list(dropped.as_deref()), [rows[5].playlist_entry_id.unwrap()]);
}

#[tokio::test]
async fn a_line_already_aired_or_on_air_a_voice_or_a_free_hour_stays_read_only() {
    let s = loaded().await;
    let (now, playing) = s.air(2, secs(30));
    let rows = s.rows(t0()).await;
    edit_refused(s.move_row(rows[0].id, 6, now).await, &["déjà passée"]);
    let on_air = rows.iter().find(|r| r.playlist_entry_id == Some(playing.id)).unwrap();
    edit_refused(s.replace_row(on_air.id, None, now).await, &["à l'antenne"]);
    s.set_row(rows[9].id, "`State` = 3").await;
    edit_refused(s.remove_row(rows[9].id, now).await, &["sautée"]);
    let voice = add_item(&s.st, ItemKind::Voicetrack, None, "Voix", 5000).await;
    edit_refused(s.insert_row(t0(), 7, voice, now).await, &["voix"]);
    let hour = s.st.hour_row(t0()).await;
    assert_eq!(Some(hour.version), hour.loaded_version, "aucun refus n'a ecrit");
}

#[tokio::test]
async fn reload_applies_the_log_reusing_unchanged_lines_and_a_second_reload_changes_nothing() {
    let s = loaded().await;
    let (now, playing) = s.air(2, secs(30));
    let rows = s.rows(t0()).await;
    let line_of = |k: usize| rows[k].playlist_entry_id.unwrap();
    s.remove_row(rows[6].id, now).await.unwrap();
    let added = s.fresh_music(0, None).await;
    s.insert_row(t0(), 9, added, now).await.unwrap();
    s.move_row(rows[11].id, 7, now).await.unwrap();
    let before = s.ids();
    let version = s.st.hour_row(t0()).await.version;

    let shown = s.reload_preview(t0(), now).await;
    assert!(!shown.applied);
    let titles: Vec<_> = shown.added.iter().map(|a| a.title.as_str()).collect();
    assert_eq!(titles, [s.row_of(t0(), added).await.title]);
    assert_eq!(line_ids(&shown.removed), [line_of(6)]);
    assert!(line_ids(&shown.moved).contains(&line_of(11)));
    assert_eq!(
        shown.frozen, 3,
        "deux lignes passees et celle a l'antenne (la suivante n'est ni prechargee ni imminente)"
    );
    assert_eq!(shown.confirm_question.as_deref(), Some("Recharger l'heure 12:00 ?"));
    refused(&shown.confirm_detail, &["Entre", "Sort", "Change"]);
    assert!(shown.preview_token.as_ref().is_some_and(|t| !t.is_empty()));
    assert_eq!(s.ids(), before, "l'apercu n'ecrit rien");
    assert_eq!(s.st.hour_row(t0()).await.version, version);

    let res = s.reloaded(t0(), now, confirm_reload(&shown)).await;
    assert!(res.message.as_ref().unwrap().contains("rechargée"));
    let after = s.st.hour_row(t0()).await;
    assert_eq!(after.loaded_version, Some(after.version), "la playlist suit le log");
    assert_eq!(after.dropped_entry_ids, None);
    let row = s.row_of(t0(), added).await;
    assert_eq!(row.state, 1);
    assert_eq!(line_ids(&res.added), [row.playlist_entry_id.unwrap()]);
    let conflicts = s.conflicts(t0()).await;
    assert!(!conflicts.iter().any(|c| added_while_loaded(&c.message)));
    assert!(
        conflicts
            .iter()
            .any(|c| c.kind == ScheduleConflictKind::ManualEdit && c.message.starts_with("Heure rechargée"))
    );

    // La playlist suit l'ordre du log ; les lignes inchangees gardent leur identifiant ; la ligne retiree est sortie.
    let lines = ids(&s.of(t0()));
    let rows_now = s.rows(t0()).await;
    assert_eq!(
        lines,
        row_ids(rows_now.iter().filter(|r| r.state == 1)),
        "l'ordre du log, lignes inchangees reutilisees"
    );
    assert!(!lines.contains(&line_of(6)));
    assert_eq!(s.entry(playing.id).status, EntryStatus::Playing);

    // Recharger une seconde fois : rien a faire.
    let again = s.reload(t0(), now, ReloadRequest::default()).await;
    assert!(again.refusal.unwrap().starts_with("rien à recharger"));
    assert_eq!(ids(&s.of(t0())), lines);
}

#[tokio::test]
async fn the_preview_says_when_the_reload_leaves_a_silence_before_a_soft_marker() {
    let s = loaded().await;
    let (now, _) = s.air(2, secs(30));
    let rows = s.rows(t0()).await;
    let soft = rows.iter().position(|r| r.timing == EntryTiming::Soft.value()).unwrap();
    let before_soft = rows[..soft].iter().rfind(|r| r.kind == ItemKind::Music).unwrap();
    s.remove_row(before_soft.id, now).await.unwrap();
    let shown = s.reload_preview(t0(), now).await;
    let silence = |w: &&String| w.starts_with("Silence d'environ") && w.contains("repère souple de 12:20:00");
    assert_eq!(shown.warnings.iter().filter(silence).count(), 1, "{:?}", shown.warnings);
    refused(&shown.confirm_detail, &["Silence d'environ"]);
}

#[tokio::test]
async fn a_line_added_to_the_log_before_what_is_frozen_does_not_air_and_the_log_says_so() {
    let s = loaded().await;
    let (now, _) = s.air(3, secs(30));
    let added = s.fresh_music(1, None).await;
    s.insert_row(t0(), 1, added, now).await.unwrap();
    let before = s.ids();
    let shown = s.reload_preview(t0(), now).await;
    assert_eq!((shown.too_late.len(), shown.added.len()), (1, 0));
    refused(&shown.confirm_detail, &["Ne passe pas"]);
    s.reloaded(t0(), now, confirm_reload(&shown)).await;
    assert_eq!(s.ids(), before, "rien n'entre devant ce qui est deja parti");
    let row = s.row_of(t0(), added).await;
    assert_eq!(row.state, 3);
    assert!(row.note.unwrap().starts_with(rules::TOO_LATE_NOTE));
    assert!(!rules::changed_since_load(&s.hour(t0()).await));
}

#[tokio::test]
async fn lines_added_by_hand_stay_after_their_line_and_lines_removed_by_hand_never_come_back() {
    let s = loaded().await;
    let (now, _) = s.air(2, secs(30));
    let rows = s.rows(t0()).await;
    let (p5, p8) = (rows[5].playlist_entry_id.unwrap(), rows[8].playlist_entry_id.unwrap());
    let announce = s.insert(index_of(&s.list(), p5) + 1, manual("Annonce", 20)).id;
    assert!(s.store.playlist().remove(p8));
    s.move_row(rows[5].id, 12, now).await.unwrap();

    let shown = s.reload_preview(t0(), now).await;
    let kept: Vec<_> = shown.kept.iter().map(|k| (k.playlist_entry_id, k.reason.as_deref())).collect();
    assert_eq!(kept, [(Some(announce), Some(rules::KEPT_MANUAL))]);
    assert_eq!(shown.added.len(), 0, "une ligne retiree a la main ne revient pas");
    s.reloaded(t0(), now, confirm_reload(&shown)).await;
    let list = s.list();
    assert!(!ids(&list).contains(&p8));
    assert_eq!(
        index_of(&list, announce),
        index_of(&list, p5) + 1,
        "l'ajout a la main suit sa ligne"
    );

    // Sans « garder les ajouts » : l'ajout a la main sort avec le reste.
    s.move_row(rows[5].id, 6, now).await.unwrap();
    let strict = |request| ReloadRequest {
        keep_manual: false,
        ..request
    };
    let shown = s.reload(t0(), now, strict(ReloadRequest::default())).await;
    assert!(line_ids(&shown.removed).contains(&announce));
    s.reloaded(t0(), now, strict(confirm_reload(&shown))).await;
    assert!(!s.ids().contains(&announce));
}

#[tokio::test]
async fn a_stale_preview_a_studio_holding_the_air_or_a_free_hour_change_nothing() {
    let s = loaded().await;
    let (now, _) = s.air(2, secs(30));
    let rows = s.rows(t0()).await;
    s.remove_row(rows[7].id, now).await.unwrap();
    let shown = s.reload_preview(t0(), now).await;
    s.remove_row(rows[9].id, now).await.unwrap();
    let before = s.ids();
    let stale = s.reload(t0(), now, confirm_reload(&shown)).await;
    assert_eq!(stale.refusal.as_deref(), Some(rules::PREVIEW_CHANGED));
    let held = ReloadRequest {
        air_held_by: held_by(async || Some("Studio 1")),
        ..confirm_reload(&s.reload_preview(t0(), now).await)
    };
    refused(&s.reload(t0(), now, held).await.refusal, &["Studio 1"]);
    assert_eq!(s.ids(), before);
    let hour = s.st.hour_row(t0()).await;
    assert!(hour.loaded_version < Some(hour.version));

    // Une heure libre chargee : ni edition du log ni rechargement.
    s.set_hour(t0(), "`IsFree` = 1").await;
    edit_refused(s.remove_row(rows[10].id, now).await, &["heure libre"]);
    refused(&s.reload(t0(), now, ReloadRequest::default()).await.refusal, &["heure libre"]);
}

#[tokio::test]
async fn a_cut_between_the_playlist_and_the_log_never_duplicates_a_line_the_next_reload_adopts_it() {
    let s = loaded().await;
    let (now, _) = s.air(2, secs(30));
    let added = s.fresh_music(2, None).await;
    s.insert_row(t0(), 10, added, now).await.unwrap();
    let shown = s.reload_preview(t0(), now).await;
    // Coupure de la base apres le dernier controle : pendant l'ecriture du log.
    cut_log(s.st.db()).await;
    let res = s.reloaded(t0(), now, confirm_reload(&shown)).await;
    restore_log(s.st.db()).await;
    assert!(res.message.unwrap().contains("n'a pas pu être enregistré"));
    let lines = || ids(s.list().iter().filter(|e| e.media_item_id == Some(added)));
    let entered = lines();
    assert_eq!(entered.len(), 1);
    assert_eq!(s.row_of(t0(), added).await.state, 0, "le log n'a pas suivi");

    let again = s.reload_preview(t0(), now).await;
    assert_eq!(
        again.added.len(),
        0,
        "la ligne deja dans la playlist est adoptee, pas ajoutee une seconde fois"
    );
    assert!(again.confirm_detail.as_ref().unwrap().starts_with("Rien ne change"));
    s.reloaded(t0(), now, confirm_reload(&again)).await;
    assert_eq!(lines(), entered, "jamais de doublon");
    let row = s.row_of(t0(), added).await;
    assert_eq!((row.state, row.playlist_entry_id), (1, Some(entered[0])));
    let hour = s.st.hour_row(t0()).await;
    assert_eq!(hour.loaded_version, Some(hour.version));
}

/// Propre au Rust : en C#, la version jouee etait ecrite avant les lignes, hors transaction. Une coupure entre les deux laissait l'heure « à jour » avec des lignes entrees
/// jamais liees, et les retraits oublies. Ici tout le LOG suit, ou rien.
#[tokio::test]
async fn a_log_that_fails_halfway_through_a_reload_is_not_half_written() {
    for second_write in ["UPDATE OF `ConflictsJson` ON `LogHours`", "UPDATE OF `State` ON `LogEntries`"] {
        let s = loaded().await;
        let (now, _) = s.air(2, secs(30));
        let rows = s.rows(t0()).await;
        let added = s.fresh_music(0, None).await;
        s.remove_row(rows[6].id, now).await.unwrap();
        s.insert_row(t0(), 10, added, now).await.unwrap();
        let before = s.st.hour_row(t0()).await;
        let shown = s.reload_preview(t0(), now).await;
        cut(s.st.db(), second_write).await;
        let res = s.reloaded(t0(), now, confirm_reload(&shown)).await;
        restore_log(s.st.db()).await;
        assert!(res.message.unwrap().contains("n'a pas pu être enregistré"), "{second_write}");

        let after = s.st.hour_row(t0()).await;
        assert_eq!(
            after.loaded_version, before.loaded_version,
            "{second_write} : l'heure reste « LOG modifié »"
        );
        assert!(after.dropped_entry_ids.is_some(), "{second_write} : les retraits ne s'oublient pas");
        assert_eq!(after.dropped_entry_ids, before.dropped_entry_ids, "{second_write}");
        assert_eq!(after.conflicts_json, before.conflicts_json, "{second_write}");
        assert_eq!(s.row_of(t0(), added).await.state, 0, "{second_write}");

        let again = s.reload_preview(t0(), now).await;
        s.reloaded(t0(), now, confirm_reload(&again)).await;
        assert_eq!(
            s.row_of(t0(), added).await.state,
            1,
            "{second_write} : le rechargement suivant rattrape le LOG"
        );
    }
}

/// Propre au Rust : un abonne de la playlist qui panique n'empeche pas le LOG de suivre (en C#, l'exception etait deja retenue).
#[tokio::test]
async fn a_playlist_subscriber_that_panics_does_not_stop_the_log_of_a_reload() {
    let s = loaded().await;
    let (now, _) = s.air(2, secs(30));
    let rows = s.rows(t0()).await;
    s.remove_row(rows[6].id, now).await.unwrap();
    let shown = s.reload_preview(t0(), now).await;
    s.store.playlist().changed.subscribe(|()| panic!("abonné en panne"));
    s.reloaded(t0(), now, confirm_reload(&shown)).await;
    let hour = s.st.hour_row(t0()).await;
    assert_eq!(hour.loaded_version, Some(hour.version));
}

#[tokio::test]
async fn an_hour_loaded_before_the_tracking_starts_tracking_at_its_first_edit_and_a_released_hour_forgets_it() {
    let s = loaded().await.and_next(50).await;
    for hour in [t0(), t1()] {
        s.set_hour(hour, "`LoadedVersion` = NULL").await;
    }
    let rows = s.rows(t1()).await;
    let version = s.st.hour_row(t1()).await.version;
    let dto = s.remove_row(rows[4].id, t0()).await.unwrap();
    assert_eq!(
        dto.loaded_version,
        Some(version),
        "la version jouee est celle d'avant la premiere edition"
    );
    assert!(rules::changed_since_load(&dto));

    // L'heure suivante retiree de la playlist : rendue au chargement, plus rien a suivre.
    s.store.playlist().remove_pending(|e| e.log_hour_utc() == Some(t1()));
    let store = s.live_store();
    let release = s.loader.release_removed_hours(s.st.station_id, &store, vec![t1()], t0() + mins(50));
    release.await.unwrap();
    let released = s.st.hour_row(t1()).await;
    assert_eq!(
        (released.state, released.loaded_version, released.dropped_entry_ids),
        (0, None, None)
    );
}
