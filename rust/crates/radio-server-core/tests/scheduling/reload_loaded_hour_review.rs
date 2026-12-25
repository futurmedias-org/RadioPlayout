//! Relecture de « Recharger l'heure » (2026-11-17). B1 : une ligne figee a l'antenne (prechargee, imminente, heure fixe proche) ne se modifie plus dans le log, et si elle en
//! sort quand meme, la ligne qui la remplace arrive trop tard (jamais les deux titres) ; C2 : « Régénérer la suite » refusee sur un LOG modifie ; C3 : une ligne de l'heure
//! inconnue du log sort au rechargement ; C4 : un element supprime n'entre pas, la suppression dans la mediatheque traite les lignes non chargees d'une heure chargee ; C5 :
//! regeneration qui garde la version jouee, ecran fige en entier, garde des 20 s ; R3 : liste des lignes sorties sans borne.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::TimeDelta;
use radio_automation::{EntryStatus, PlaylistEntry};
use radio_contracts::{DateTime, ItemKind, LoadedHourReloadDto, loaded_hour_reload as rules};
use radio_server_core::DeletedItems;
use radio_server_core::scheduling::loaded_hour_reconciliation::{dropped_ids, frozen_ids};
use radio_server_core::scheduling::log_loader::{RELOAD_LOG_CHANGED, ReloadRequest};
use radio_server_core::scheduling::scheduling_service::{Author, LoadedHourEdit};
use radio_server_data::{LogEntryRow, MediaItem, params};

use super::air::AirSimulation;
use super::data::t0;
use super::loaded_hour::{
    OnAir, close, confirm_preview, confirm_reload, cut_log, default_station, edit_refused, held_by, line_ids, log_line, log_row, mins,
    preview, refused, restore_log, secs, t1,
};

async fn loaded() -> OnAir {
    OnAir::load(default_station().await, 3, 3, false).await
}

/// Une minute apres le debut de l'heure chargee.
fn now() -> DateTime {
    t0() + mins(1)
}

/// Titre absent des logs, ajoute au log de l'heure T0 a `from_end` lignes de la fin.
async fn add_near_end(s: &OnAir, from_end: i32, now: DateTime) -> i64 {
    let added = s.fresh_music(0, None).await;
    let count = s.rows(t0()).await.len() as i32;
    s.insert_row(t0(), count - from_end, added, now).await.unwrap();
    added
}

fn has_media(s: &OnAir, media_id: i64) -> bool {
    s.list().iter().any(|e| e.media_item_id == Some(media_id))
}

fn aired(sim: &AirSimulation, media_id: i64) -> bool {
    let started = sim.started();
    sim.events()
        .iter()
        .any(|e| e.entry.media_item_id == Some(media_id) && started.contains(&e.entry.id))
}

fn warned(preview: &LoadedHourReloadDto, start: &str, part: &str) {
    let found = preview.warnings.iter().any(|w| w.starts_with(start) && w.contains(part));
    assert!(found, "{:?}", preview.warnings);
}

/// « Régénérer la suite » ecrit la playlist, puis le log tombe : les identifiants des lignes tirees, sans ligne de log.
async fn regenerate_without_log(s: &OnAir, now: DateTime) -> Vec<i64> {
    let shown = s.regen_preview(t0(), now).await;
    cut_log(s.st.db()).await;
    let regen = s.regenerated(t0(), now, confirm_preview(&shown, None)).await;
    restore_log(s.st.db()).await;
    refused(&regen.message, &["n'a pas pu être enregistré"]);
    line_ids(&regen.added)
}

/// Ce que la garde empeche, fait directement en base : la ligne de log d'une ligne de playlist figee est remplacee par un autre titre (ligne retiree, identifiant de playlist
/// note comme sorti, nouvelle ligne non chargee a sa place, version augmentee).
async fn replace_behind_the_guard(s: &OnAir, old: &LogEntryRow, media_id: i64) {
    let mut db = s.st.context();
    let media = db.query::<MediaItem>().filter("`Id` = ?", params![media_id]);
    let media = media.first().await.unwrap().unwrap();
    let old_row = db.query::<LogEntryRow>().filter("`Id` = ?", params![old.id]);
    old_row.delete().await.unwrap();
    let mut row = LogEntryRow {
        station_id: old.station_id,
        log_hour_id: old.log_hour_id,
        position: old.position,
        media_item_id: Some(media.id),
        kind: media.kind,
        title: media.title,
        artist: media.artist,
        file_path: media.file_path,
        duration_ms: media.duration_ms,
        cue_out_ms: Some(media.duration_ms),
        segue_ms: Some(media.duration_ms - 4000),
        air_length_ms: media.duration_ms - 4000,
        scheduled_at_utc: old.scheduled_at_utc,
        note: Some("remplacé à la main".into()),
        ..Default::default()
    };
    db.add(&mut row).await.unwrap();
    let dropped = s.st.hour_row(t0()).await.dropped_entry_ids;
    let dropped = dropped_ids::read(dropped.as_deref()).into_iter().chain(old.playlist_entry_id);
    drop_from_log(s, dropped).await;
}

/// Le log retient ces identifiants de playlist comme sortis, sa version augmente.
async fn drop_from_log(s: &OnAir, dropped: impl IntoIterator<Item = i64>) {
    let dropped = dropped_ids::write(dropped).unwrap();
    let set = format!("`DroppedEntryIds` = '{dropped}', `LoadedVersion` = COALESCE(`LoadedVersion`, `Version`), `Version` = `Version` + 1");
    s.set_hour(t0(), &set).await;
}

#[tokio::test]
async fn on_air_a_preloaded_line_is_read_only_in_the_log_and_replaced_behind_the_guard_only_the_old_title_airs() {
    for which in [0, 1] {
        let s = loaded().await.and_next(10).await;
        let mut sim = s.simulation();
        sim.run_until(t0() + mins(12));
        let mut preloaded = s.of(t0());
        preloaded.retain(|e| e.status == EntryStatus::Loaded);
        assert!(preloaded.len() > which, "le moteur precharge la ou les lignes suivantes");
        let line = &preloaded[which];
        let rows = s.rows(t0()).await;
        let row = rows.iter().find(|r| r.playlist_entry_id == Some(line.id)).unwrap();

        // B1 / C1 : la garde refuse remplacer, retirer et deplacer une ligne figee, et le dit.
        let other = s.fresh_music(0, None).await;
        edit_refused(
            s.replace_row(row.id, Some(other), sim.now()).await,
            &["déjà préparée à l'antenne", "playlist"],
        );
        edit_refused(s.remove_row(row.id, sim.now()).await, &["déjà préparée"]);
        edit_refused(s.move_row(row.id, row.position + 3, sim.now()).await, &["déjà préparée"]);

        // Defense : remplacee quand meme (course, ancien poste), la nouvelle ligne arrive trop tard ; l'apercu dit que l'ancienne passe quand meme.
        let other = s.fresh_music(0, Some(row.duration_ms)).await;
        replace_behind_the_guard(&s, row, other).await;
        let shown = s.reload_preview(t0(), sim.now()).await;
        assert_eq!(shown.added.len(), 0, "le remplaçant d'une ligne figée n'entre jamais");
        let title = s.row_of(t0(), other).await.title;
        assert_eq!(shown.too_late.iter().filter(|t| t.title == title).count(), 1);
        let warning = |w: &String| w.contains("déjà préparé à l'antenne") && w.contains(&line.title);
        assert!(shown.warnings.iter().any(warning), "{:?}", shown.warnings);
        refused(&shown.confirm_detail, &["passe quand même"]);
        s.reloaded(t0(), sim.now(), confirm_reload(&shown)).await;
        sim.run_until(t1() + secs(30));
        assert!(sim.started().contains(&line.id), "{which} : l'ancien titre, déjà préparé, passe");
        assert!(!aired(&sim, other), "{which} : jamais les deux titres");
        assert_eq!(s.row_of(t0(), other).await.state, 3);
        assert_eq!(sim.silent_blocks, []);
    }
}

#[tokio::test]
async fn regenerating_the_rest_is_refused_while_the_log_is_modified_and_keeps_the_played_version_otherwise() {
    let s = loaded().await;
    // C5 : la regeneration d'une heure qui suivait son log la laisse « à jour ».
    let shown = s.regen_preview(t0(), now()).await;
    s.regenerated(t0(), now(), confirm_preview(&shown, None)).await;
    let after = s.st.hour_row(t0()).await;
    assert_eq!(after.loaded_version, Some(after.version), "la playlist suit la suite régénérée");
    assert!(!rules::changed_since_load(&s.hour(t0()).await));

    // C2 : LOG modifie depuis : « Régénérer la suite » refuse, la retouche n'est pas perdue.
    let added = add_near_end(&s, 2, now()).await;
    let res = s.regen(t0(), now(), preview()).await;
    assert_eq!(res.refusal.as_deref(), Some(rules::REGENERATE_AFTER_EDIT));
    assert_eq!(
        s.row_of(t0(), added).await.state,
        0,
        "l'ajout attend toujours « Recharger l'heure »"
    );
}

#[tokio::test]
async fn a_line_of_the_hour_the_log_does_not_know_stays_unless_the_log_dropped_its_id() {
    let s = loaded().await;
    // Une ligne de l'heure venue du log, sans ligne de log (playlist ecrite avant le log : « Régénérer la suite », redemarrage) : elle reste.
    let lost = s.rows(t0()).await.swap_remove(8);
    let line = lost.playlist_entry_id.unwrap();
    let mut db = s.st.context();
    let row = db.query::<LogEntryRow>().filter("`Id` = ?", params![lost.id]);
    assert_eq!(row.delete().await.unwrap(), 1);
    s.set_hour(t0(), "`Version` = `Version` + 1").await;
    let shown = s.reload_preview(t0(), now()).await;
    assert_eq!(shown.removed.len(), 0, "une ligne légitime n'est jamais retirée");
    let kept: Vec<_> = shown.kept.iter().map(|k| (k.playlist_entry_id, k.reason.as_deref())).collect();
    assert!(kept.contains(&(Some(line), Some(rules::KEPT_UNKNOWN))), "{kept:?}");

    // Le log a retenu son identifiant (ligne retiree, lien en attente compris) : elle sort, et elle seule.
    drop_from_log(&s, [line]).await;
    let shown = s.reload_preview(t0(), now()).await;
    assert_eq!(line_ids(&shown.removed), [line]);
    s.reloaded(t0(), now(), confirm_reload(&shown)).await;
    assert!(!s.ids().contains(&line));
    assert_eq!(
        s.st.hour_row(t0()).await.dropped_entry_ids,
        None,
        "la playlist est écrite en base : ce qui est retiré s'oublie"
    );
}

#[tokio::test]
async fn on_air_a_rest_regenerated_without_its_log_survives_a_reload_and_the_air_never_falls_silent() {
    let s = loaded().await.and_next(10).await;
    let top = s.of(t1())[0].id;
    let mut sim = s.simulation();
    sim.run_until(t0() + mins(12));
    let drawn = regenerate_without_log(&s, sim.now()).await;
    assert!(!drawn.is_empty());

    // L'operateur ajoute un titre au log, puis recharge : rien de ce qui a ete tire ne sort.
    add_near_end(&s, 1, sim.now()).await;
    let shown = s.reload_preview(t0(), sim.now()).await;
    assert_eq!(shown.removed.len(), 0);
    s.reloaded(t0(), sim.now(), confirm_reload(&shown)).await;
    let list = s.ids();
    assert!(drawn.iter().all(|id| list.contains(id)));
    sim.run_until(t1() + secs(30));
    assert_eq!(sim.silent_blocks, [], "la fin de l'heure n'est jamais vidée");
    close(
        sim.start_of(top).unwrap(),
        t1(),
        TimeDelta::milliseconds(50),
        "le top suivant part a l'heure",
    );
}

#[tokio::test]
async fn on_air_after_a_cut_a_line_removed_from_the_log_still_never_airs() {
    let s = loaded().await.and_next(10).await;
    let mut sim = s.simulation();
    sim.run_until(t0() + mins(8));
    let added = add_near_end(&s, 3, sim.now()).await;
    let shown = s.reload_preview(t0(), sim.now()).await;
    // Coupure apres le dernier controle : la playlist recoit la ligne, le log ne la lie pas.
    cut_log(s.st.db()).await;
    s.reloaded(t0(), sim.now(), confirm_reload(&shown)).await;
    restore_log(s.st.db()).await;
    let row = s.row_of(t0(), added).await;
    assert_eq!(row.state, 0);
    // L'operateur retire la ligne du log : son empreinte est retenue, la ligne orpheline sort au rechargement suivant.
    s.remove_row(row.id, sim.now()).await.unwrap();
    let again = s.reload_preview(t0(), sim.now()).await;
    assert_eq!(again.removed.iter().filter(|r| r.title == row.title).count(), 1);
    s.reloaded(t0(), sim.now(), confirm_reload(&again)).await;
    sim.run_until(t1() + secs(30));
    assert!(!aired(&sim, added), "la ligne retirée du LOG ne passe pas");
}

#[tokio::test]
async fn adding_then_removing_in_the_log_a_title_already_drawn_without_its_log_never_takes_the_drawn_one_out() {
    let mut s = loaded().await;
    let incidents = Arc::new(Mutex::new(Vec::new()));
    let raised = incidents.clone();
    s.loader =
        s.st.loader()
            .with_incidents(Arc::new(move |i| raised.lock().unwrap().push(i.message)));
    let drawn = regenerate_without_log(&s, now()).await;
    // Remarque 2 : l'exploitation est prevenue que le LOG ne dit plus ce qui passe.
    let raised = std::mem::take(&mut *incidents.lock().unwrap());
    let unwritten = raised.iter().filter(|m| m.contains("son LOG n'a pas pu être enregistré"));
    assert_eq!(unwritten.count(), 1, "{raised:?}");

    // C8 : l'operateur ajoute au LOG un titre que la regeneration a deja tire, puis retire son ajout : le titre tire reste.
    let drawn = s.entry(drawn[3]);
    let media = drawn.media_item_id.unwrap();
    let count = s.rows(t0()).await.len() as i32;
    s.insert_row(t0(), count - 1, media, now()).await.unwrap();
    let rows = s.rows(t0()).await;
    let mine: Vec<_> = rows.iter().filter(|r| r.media_item_id == Some(media) && r.state == 0).collect();
    assert_eq!(mine.len(), 1);
    s.remove_row(mine[0].id, now()).await.unwrap();
    let res = s.reload(t0(), now(), ReloadRequest::default()).await;
    assert_eq!(
        res.removed.len(),
        0,
        "seul l'identifiant d'une ligne de playlist la fait sortir, jamais son élément"
    );
    if res.refusal.is_none() {
        s.reloaded(t0(), now(), confirm_reload(&res)).await;
    }
    assert!(s.ids().contains(&drawn.id));
}

#[tokio::test]
async fn a_playlist_not_yet_written_in_the_database_keeps_the_hour_modified_and_the_links_pending() {
    let mut s = OnAir::generate(default_station().await, 3, 3, false).await;
    // Ecriture differee de la playlist qui n'aboutit pas (base injoignable pour elle).
    s.store.cut_writes();
    s.loader = s.st.loader().with_persist_timeout(Duration::from_millis(200));
    s.load_due(t0(), mins(5)).await;
    let rows = s.rows(t0()).await;
    s.remove_row(rows[9].id, now()).await.unwrap();
    let added = add_near_end(&s, 1, now()).await;
    let before = s.st.hour_row(t0()).await;
    let shown = s.reload_preview(t0(), now()).await;
    let res = s.reloaded(t0(), now(), confirm_reload(&shown)).await;
    refused(&res.message, &["pas encore écrite en base"]);
    let after = s.st.hour_row(t0()).await;
    assert_eq!(after.loaded_version, before.loaded_version, "l'heure reste « LOG modifié »");
    assert_eq!(after.dropped_entry_ids, before.dropped_entry_ids, "les retraits ne s'oublient pas");
    let row = s.row_of(t0(), added).await;
    assert_eq!(row.state, 0, "la ligne n'est pas liée tant que la playlist n'est pas écrite");
    let list = s.list();
    let entered: Vec<_> = list.iter().filter(|e| e.media_item_id == Some(added)).map(|e| Some(e.id)).collect();
    assert_eq!(entered, [row.playlist_entry_id], "son lien attend : jamais de doublon");
    // Sans redemarrage, le rechargement suivant l'adopte par cet identifiant : rien n'entre une seconde fois.
    let again = s.reload(t0(), now(), ReloadRequest::default()).await;
    assert_eq!(again.added.len(), 0);
}

/// La seconde moitie du test C# (un identifiant pre-attribue n'est jamais redonne apres un redemarrage) est du ressort de `PlaylistStore`.
#[tokio::test]
async fn a_stale_pending_link_never_adopts_a_line_of_another_hour_and_new_ids_skip_pending_links() {
    let s = loaded().await.and_next(10).await;
    let added = add_near_end(&s, 2, now()).await;
    // Lien en attente perime : l'identifiant pre-attribue a ete redonne apres un redemarrage, a une ligne de l'heure suivante.
    let next_hour = s.of(t1());
    let other = next_hour.iter().find(|e| e.kind == ItemKind::Music).unwrap().id;
    let row = s.row_of(t0(), added).await;
    s.set_row(row.id, &format!("`PlaylistEntryId` = {other}")).await;
    let shown = s.reload_preview(t0(), now()).await;
    assert_eq!(shown.added.len(), 1, "le lien périmé est ignoré : l'ajout entre");
    s.reloaded(t0(), now(), confirm_reload(&shown)).await;
    assert!(s.of(t0()).iter().any(|e| e.media_item_id == Some(added)));
    assert_eq!(
        s.entry(other).log_hour_utc,
        Some(t1()),
        "la ligne de l'heure suivante n'est pas touchée"
    );
}

#[tokio::test]
async fn a_line_removed_from_the_log_between_the_reading_and_its_pending_link_never_enters() {
    let mut s = loaded().await;
    let added = add_near_end(&s, 2, now()).await;
    let row = s.row_of(t0(), added).await;
    let shown = s.reload_preview(t0(), now()).await;
    assert_eq!(shown.added.len(), 1);
    let before = s.ids();
    // L'operateur retire la ligne du LOG apres la relecture de la version, juste avant l'ecriture du lien en attente.
    let remove = remove_during(&s, row.id);
    s.loader = s.st.loader().with_before_links(Arc::new(remove));
    let res = s.reload(t0(), now(), confirm_reload(&shown)).await;
    s.loader = s.st.loader();
    assert!(!res.applied);
    assert_eq!(res.refusal.as_deref(), Some(RELOAD_LOG_CHANGED));
    assert_eq!(s.ids(), before, "rien n'a bougé à l'antenne");
    assert!(!has_media(&s, added));
    let again = s.reload(t0(), now(), ReloadRequest::default()).await;
    assert_eq!(again.added.len(), 0, "la ligne retirée du LOG ne passe pas");
}

/// L'operateur retire cette ligne du log pendant le rechargement.
fn remove_during(s: &OnAir, row_id: i64) -> impl Fn() -> radio_server_encoders::BoxFuture<'static, ()> + Send + Sync + 'static {
    let (svc, store, station) = (s.svc.clone(), s.store.clone(), s.st.station_id);
    move || {
        let (svc, live) = (svc.clone(), LoadedHourEdit::new(Some(store.list()), now()));
        Box::pin(async move {
            svc.remove_entry(station, row_id, Author::default(), Some(&live)).await.unwrap();
        })
    }
}

/// Le log perd son dernier titre de musique : l'apercu du rechargement.
async fn without_the_last_title(s: &OnAir) -> LoadedHourReloadDto {
    let rows = s.rows(t0()).await;
    let last = rows.iter().rfind(|r| r.kind == ItemKind::Music).unwrap();
    s.remove_row(last.id, now()).await.unwrap();
    s.reload_preview(t0(), now()).await
}

#[tokio::test]
async fn the_preview_warns_of_a_hole_before_a_hard_time() {
    let shown = without_the_last_title(&loaded().await.and_next(10).await).await;
    warned(&shown, "Trou d'environ", "heure fixe de 13:00:00");
    refused(&shown.confirm_detail, &["Trou d'environ"]);
}

#[tokio::test]
async fn the_preview_warns_when_the_hour_ends_before_the_top_and_nothing_follows() {
    let shown = without_the_last_title(&loaded().await).await;
    warned(&shown, "L'heure finit vers", "avant le top de 13:00:00");
}

#[tokio::test]
async fn a_log_edited_between_the_reading_and_the_playlist_stops_the_reload() {
    let s = loaded().await;
    let rows = s.rows(t0()).await;
    s.remove_row(rows[9].id, now()).await.unwrap();
    let shown = s.reload_preview(t0(), now()).await;
    let before = s.ids();
    // L'edition arrive pendant le rechargement, apres sa lecture (ici : quand il demande qui tient l'antenne).
    let remove = remove_during(&s, rows[11].id);
    let request = ReloadRequest {
        air_held_by: held_by(move || {
            let removed = remove();
            async {
                removed.await;
                None
            }
        }),
        ..confirm_reload(&shown)
    };
    let res = s.reload(t0(), now(), request).await;
    assert!(!res.applied);
    refused(&res.refusal, &["a changé pendant le rechargement"]);
    assert_eq!(s.ids(), before);
}

#[tokio::test]
async fn an_item_deleted_from_the_library_never_enters_and_the_deletion_handles_the_lines_added_to_a_loaded_hour() {
    let s = loaded().await;
    let gone = add_near_end(&s, 2, now()).await;
    let mut db = s.st.context();
    let media = db.query::<MediaItem>().filter("`Id` = ?", params![gone]);
    assert_eq!(media.update("`IsMissing` = 1", params![]).await.unwrap(), 1);
    let shown = s.reload_preview(t0(), now()).await;
    assert_eq!(shown.added.len(), 0);
    let missing = shown.too_late.iter().filter(|t| t.reason.as_deref() == Some(rules::MISSING_REASON));
    assert_eq!(missing.count(), 1);
    refused(&shown.confirm_detail, &["N'entre pas (élément absent de la médiathèque)"]);
    s.reloaded(t0(), now(), confirm_reload(&shown)).await;
    let row = s.row_of(t0(), gone).await;
    assert_eq!(row.state, 3);
    assert!(row.note.unwrap().starts_with(rules::MISSING_NOTE));
    assert!(!has_media(&s, gone));

    // Suppression dans la mediatheque : la ligne ajoutee au log d'une heure chargee (etat 0) suit ; ce que la playlist joue deja ne bouge pas.
    let kept = add_near_end(&s, 3, now()).await;
    let loaded_rows = async || {
        let rows = s.rows(t0()).await;
        let loaded = rows.iter().filter(|r| r.state == 1).map(|r| (r.id, r.media_item_id));
        loaded.collect::<Vec<_>>()
    };
    let before = loaded_rows().await;
    let music = Some(s.st.music);
    let deleted = DeletedItems {
        station_id: s.st.station_id,
        items: HashMap::from([(kept, music), (before[5].1.unwrap(), music)]),
        now_utc: now(),
        edited_by: None,
        edited_from: None,
    };
    let report = s.svc.replace_deleted_items(&deleted).await.unwrap();
    assert_eq!(report.problems, [""; 0]);
    let rows = s.rows(t0()).await;
    assert!(
        !rows.iter().any(|r| r.media_item_id == Some(kept)),
        "la ligne non chargée est remplacée ou retirée"
    );
    assert_eq!(loaded_rows().await, before, "les lignes chargées ne bougent pas");
}

// ------------------------------------------------------------------ C5 : ancre (pur)

#[test]
fn the_anchor_keeps_lines_leaving_within_20_seconds_and_a_whole_screen_once_one_of_its_lines_is_frozen() {
    let playing = PlaylistEntry {
        status: EntryStatus::Playing,
        started_at_utc: Some(t0()),
        air_anchor_utc: Some(t0()),
        ..log_line(1, t0(), 60)
    };
    let mut list = vec![playing];
    list.extend((2..=5).map(|id| log_line(id, t0(), 30)));
    let frozen = |list: &[PlaylistEntry], rows: &[LogEntryRow], s| frozen_ids(list, t0(), rows, t0() + secs(s));
    // Le titre a l'antenne finit a H+60 s : la ligne 2 part a +60 s.
    assert_eq!(frozen(&list, &[], 45), HashSet::from([1, 2]), "la ligne 2 part dans 15 s");
    assert_eq!(frozen(&list, &[], 35), HashSet::from([1]), "la ligne 2 part dans 25 s");

    // Un ecran integre (lignes 3 et 4) dont la premiere ligne est prechargee : il reste entier.
    list[2].status = EntryStatus::Loaded;
    let screen = |position, id| LogEntryRow {
        screen_list_id: Some(7),
        ..log_row(position, id, 30)
    };
    assert_eq!(
        frozen(&list, &[screen(2, 3), screen(3, 4)], 5),
        HashSet::from([1, 2, 3, 4]),
        "l'écran commencé ou préchargé ne se coupe pas"
    );
}

#[test]
fn the_list_of_dropped_lines_has_no_bound() {
    let ids: HashSet<i64> = (1..=2000).map(|i| 1_000_000_000 + i).collect();
    let text = dropped_ids::write(ids.iter().copied()).unwrap();
    assert!(text.len() > 2048);
    assert_eq!(dropped_ids::read(Some(&text)), ids);
}
