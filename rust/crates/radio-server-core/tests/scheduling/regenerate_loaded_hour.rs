//! « Régénérer la suite » d'une heure chargee (contrat 1.26, complement ADR-0011 du 2026-11-08), en base avec une vraie playlist : l'element a l'antenne, le deja passe,
//! les ajouts et retouches a la main, les voix et l'heure suivante ne bougent pas ; la suite est tiree a nouveau a partir de l'instant ou l'antenne laissera la place,
//! calee sur les reperes de l'horloge ; refus clairs, apercu sans ecriture. Programmation par defaut : voir [`default_station`](super::loaded_hour::default_station).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use radio_automation::{DateTimeSpans as _, EntryOrigin, EntryStatus, EntryTiming, PlaylistEntry};
use radio_contracts::{
    CategoryRuleDto, GridAssignmentDto, ItemKind, ScheduleConflictKind, VoiceOverlayDto, loaded_hour_regeneration as rules,
};
use radio_server_core::scheduling::log_loader::{LoaderPlaylist as _, RegenerateRequest};
use radio_server_core::scheduling::scheduling_service::GenerationOptions;
use radio_server_core::scheduling::{LogLoader, SchedulingError, generation_lock};
use radio_server_encoders::UtcNow;

use super::data::{t0, with};
use super::loaded_hour::{OnAir, confirm, ids, index_of, line_ids, manual, mins, preview, refused, row_ids, secs, t1};

fn from_studio(request: RegenerateRequest) -> RegenerateRequest {
    RegenerateRequest {
        requested_by: Some("steven".into()),
        requested_from: Some("10.0.0.12".into()),
        ..request
    }
}

#[tokio::test]
async fn the_rest_of_the_hour_on_air_is_drawn_again_from_the_handover_and_nothing_else_moves() {
    let s = OnAir::two_hours(1).await;
    let (now, playing) = s.air(4, secs(30));
    // Une annonce ajoutee a la main en fin d'heure, juste avant le top suivant : la suite s'arrete devant elle, elle garde sa place et son heure.
    let next_hour = s.of(t1());
    let announce = s.insert(index_of(&s.list(), next_hour[0].id), manual("Annonce concert", 30));
    let before = s.list();
    let played = ids(&s.of(t0())[..4]);
    let old_pending = ids(&s.pending(t0()));
    let version = s.hour(t0()).await.version;

    // Apercu : rien ne bouge, mais tout est dit.
    let shown = s.regen(t0(), now, from_studio(preview())).await;
    assert_eq!(shown.refusal, None);
    assert!(!shown.applied);
    assert_eq!(shown.done, 5, "quatre lignes jouees et celle a l'antenne");
    assert_eq!(
        line_ids(&shown.replaced),
        old_pending,
        "toutes les lignes a venir de l'heure, du log, non retouchees"
    );
    let kept: Vec<_> = shown.kept.iter().map(|k| (k.playlist_entry_id, k.reason.as_deref())).collect();
    assert_eq!(kept, [(Some(announce.id), Some(rules::KEPT_MANUAL))]);
    let handover = playing.started_at_utc.unwrap().plus(playing.air_length());
    assert_eq!(
        shown.from_utc,
        Some(handover),
        "la suite part quand l'element a l'antenne laisse la place"
    );
    assert!(shown.clock_name.as_ref().is_some_and(|c| !c.is_empty()));
    assert_eq!(shown.confirm_question.as_deref(), Some("Régénérer la suite de l'heure 12:00 ?"));
    refused(
        &shown.confirm_detail,
        &[
            "À partir de",
            "Annonce concert",
            "ajouté à la main",
            "Les heures suivantes ne bougent pas",
        ],
    );
    assert_eq!(s.ids(), ids(&before), "l'apercu ne touche a rien");
    assert_eq!(s.hour(t0()).await.version, version);

    let res = s.regenerated(t0(), now, from_studio(confirm(None))).await;
    assert_eq!(res.replaced.len(), old_pending.len());
    let after = s.list();
    assert_eq!(
        s.entry(playing.id).status,
        EntryStatus::Playing,
        "l'element a l'antenne n'est jamais touche"
    );
    let done = after.iter().filter(|e| e.status == EntryStatus::Played);
    assert_eq!(ids(done), played, "le deja joue reste");
    assert_eq!(ids(&s.of(t1())), ids(&next_hour), "l'heure suivante n'est pas touchee");
    assert!(
        after.iter().all(|e| !old_pending.contains(&e.id)),
        "les lignes a venir de l'heure sont remplacees"
    );
    let fresh = s.pending(t0());
    assert_eq!(ids(&fresh), line_ids(&res.added));
    assert!(fresh.iter().all(|e| e.origin == EntryOrigin::Log));
    // A sa place : apres l'element a l'antenne, la suite de l'heure, puis l'annonce ajoutee a la main, puis l'heure suivante.
    let at = index_of(&after, announce.id);
    assert_eq!(
        after.iter().rposition(|e| e.log_hour_utc == Some(t0())),
        Some(at - 1),
        "la suite s'arrête juste devant l'annonce"
    );
    assert_eq!(after.iter().position(|e| e.log_hour_utc == Some(t1())), Some(at + 1));
    // Calee sur l'horloge : la premiere ligne tiree part a la reprise, les reperes souples de :20 et :40 sont la, l'heure tient ses 60 minutes.
    assert_eq!(res.added[0].start_utc, res.from_utc);
    for minute in [20, 40] {
        let soft = (EntryTiming::Soft, Some(t0() + mins(minute)));
        assert!(fresh.iter().any(|e| (e.timing, e.fixed_time_utc) == soft), "repère de :{minute}");
    }
    // Les separations tiennent compte de ce qui est deja passe : aucun titre joue ou a l'antenne ne revient dans la suite.
    let aired: HashSet<_> = before
        .iter()
        .filter(|e| e.is_done() || e.status == EntryStatus::Playing)
        .map(|e| e.media_item_id)
        .collect();
    let mut music = fresh.iter().filter(|e| e.kind == ItemKind::Music);
    assert!(music.all(|e| !aired.contains(&e.media_item_id)));

    // Le log suit : passe garde, lignes remplacees retirees, suite chargee et reliee a la playlist, audit, duree.
    let hour = s.hour(t0()).await;
    assert_eq!((hour.state, hour.version), (1, version + 1));
    assert_eq!(
        (hour.edited_by.as_deref(), hour.edited_from.as_deref()),
        (Some("steven"), Some("10.0.0.12"))
    );
    assert!(hour.entries.iter().map(|e| e.position).eq(0..hour.entries.len() as i32));
    assert!(
        hour.conflicts
            .iter()
            .any(|c| c.kind == ScheduleConflictKind::ManualEdit && c.message.starts_with("Suite de l'heure régénérée"))
    );
    assert!(
        (-30_000..=60_000).contains(&hour.delta_ms),
        "la suite finit l'heure dans la fenetre du top : {}",
        hour.delta_ms
    );
    let rows = s.rows(t0()).await;
    let linked = row_ids(&rows);
    assert_eq!(
        linked,
        [played, vec![playing.id], ids(&fresh)].concat(),
        "les lignes jouees restent dans le log"
    );
    let loaded = rows
        .iter()
        .filter(|r| r.state == 1 && r.playlist_entry_id.is_some_and(|p| ids(&fresh).contains(&p)));
    assert_eq!(loaded.count(), fresh.len());
    assert_eq!(
        row_ids(&s.rows(t1()).await).len(),
        next_hour.len(),
        "le log de l'heure suivante ne bouge pas"
    );

    // Une seconde fois : la suite d'avant est reconnue comme venant du log, elle se remplace a son tour.
    let again = s.regenerated(t0(), now + secs(5), confirm(None)).await;
    assert_eq!(line_ids(&again.replaced), ids(&fresh));
}

#[tokio::test]
async fn lines_moved_retouched_or_tied_to_a_voice_stay_where_the_host_left_them() {
    let s = OnAir::two_hours(1).await;
    let (now, _) = s.air(2, secs(20));
    let hour = s.pending(t0());
    assert!(hour.len() > 12);
    let playlist = s.store.playlist();
    // Deplacee : la neuvieme ligne a venir passe juste apres la deuxieme.
    let moved = &hour[8];
    assert!(playlist.move_to(moved.id, index_of(&s.list(), hour[1].id) + 1));
    // Marqueurs retouches dans l'editeur de mix.
    let retouched = &hour[5];
    let segue = retouched.cues.segue_ms.unwrap_or(200_000) - 2000;
    s.change_cues(retouched, |c| c.segue_ms = Some(segue));
    // Voix posee pendant une ligne.
    let with_voice = &hour[6];
    let voice = VoiceOverlayDto {
        file_path: "/vt/a.wav".into(),
        title: "Voix".into(),
        duration_ms: 8000,
        cue_out_ms: 8000,
        offset_ms: 5000,
        ..Default::default()
    };
    assert!(playlist.set_overlay(with_voice.id, Some(&voice)));
    // Voice track pose a la main entre deux lignes : il est garde, ses deux voisines aussi.
    let (vt_before, vt_after) = (&hour[10], &hour[11]);
    let vt = PlaylistEntry {
        kind: ItemKind::Voicetrack,
        ..manual("VT", 12)
    };
    let vt = s.insert(index_of(&s.list(), vt_after.id), vt);
    let kept = [moved.id, retouched.id, with_voice.id, vt_before.id, vt.id, vt_after.id];
    let kept_order = || with(s.ids(), |ids| ids.retain(|id| kept.contains(id)));
    let order = kept_order();

    let shown = s.regen_preview(t0(), now).await;
    for (id, why) in [
        (moved.id, rules::KEPT_MOVED),
        (retouched.id, rules::KEPT_CUES),
        (with_voice.id, rules::KEPT_VOICE),
        (vt_before.id, rules::KEPT_NEXT_TO_VOICE),
        (vt_after.id, rules::KEPT_NEXT_TO_VOICE),
    ] {
        assert!(
            shown
                .kept
                .iter()
                .any(|k| k.playlist_entry_id == Some(id) && k.reason.as_deref() == Some(why)),
            "{why}"
        );
    }
    assert!(line_ids(&shown.replaced).iter().all(|id| !order.contains(id)));

    s.regenerated(t0(), now, confirm(None)).await;
    assert_eq!(kept_order(), order, "les lignes gardees restent, dans le meme ordre");
    assert_eq!(s.entry(retouched.id).cues.segue_ms, Some(segue));
    assert!(s.entry(with_voice.id).overlay.is_some());
    // Le voice track reste entre ses deux voisines.
    let list = s.list();
    assert_eq!(index_of(&list, vt.id) + 1, index_of(&list, vt_after.id));
    assert!(index_of(&list, vt_before.id) < index_of(&list, vt.id));
}

#[tokio::test]
async fn a_line_about_to_start_is_never_replaced_and_the_rest_resumes_after_it() {
    let s = OnAir::two_hours(1).await;
    let (started, playing) = s.air(3, secs(0));
    // L'element a l'antenne laisse la place dans 8 s : la ligne suivante, deja prechargee, part.
    let handover = started.plus(playing.air_length());
    let next = s.pending(t0()).remove(0);
    let res = s.regenerated(t0(), handover - secs(8), confirm(None)).await;
    let kept: Vec<_> = res.kept.iter().map(|k| (k.playlist_entry_id, k.reason.as_deref())).collect();
    assert_eq!(kept, [(Some(next.id), Some(rules::KEPT_IMMINENT))]);
    assert_eq!(res.from_utc, Some(handover.plus(next.air_length())), "la suite part apres elle");
    assert_eq!(s.pending(t0())[0].id, next.id);
}

#[tokio::test]
async fn refusals_say_why_and_leave_everything_as_it_was() {
    let s = OnAir::two_hours(1).await;
    let (now, _) = s.air(2, secs(10));
    let (before, station) = (s.ids(), s.st.station_id);
    let refusal = async |hour, now| s.regen(hour, now, confirm(None)).await.refusal;

    refused(&refusal(t0() + mins(300), now).await, &["pas encore générée"]);
    let options = GenerationOptions {
        seed: Some(3),
        ..Default::default()
    };
    let third = t0() + mins(120);
    s.svc.generate(station, third, third + mins(60), &options).await.unwrap();
    refused(&refusal(third, now).await, &["pas chargée", "Régénérer l'heure"]);
    refused(&refusal(t0(), t1() + secs(1)).await, &["heure passée"]);
    let without = LogLoader::new(s.st.db().clone());
    let clock: UtcNow = Arc::new(move || now);
    let res = without
        .regenerate_loaded_hour(station, &s.live_store(), t0(), &clock, &confirm(None))
        .await;
    refused(&res.unwrap().refusal, &["indisponible"]);

    // Grille videe : plus d'horloge pour cette heure, rien a tirer.
    let grid = s.svc.grid(station, Some(0)).await.unwrap();
    let empty: Vec<_> = grid.iter().map(|g| GridAssignmentDto { clock_id: 0, ..g.clone() }).collect();
    s.svc.set_grid(station, &empty).await.unwrap();
    let no_clock = s.regen(t0(), now, confirm(None)).await;
    refused(&no_clock.refusal, &["pas d'horloge"]);
    assert!(!no_clock.applied);
    assert_eq!(s.ids(), before, "un refus ne retire rien");
    s.svc.set_grid(station, &grid).await.unwrap();

    // Une generation tient deja le verrou : refus net, rien ne bouge.
    let lease = generation_lock::acquire(s.st.db(), station, "génération de la nuit", Duration::from_secs(1))
        .await
        .unwrap();
    let busy = s.try_regen(t0(), now, confirm(None)).await;
    assert!(matches!(busy, Err(SchedulingError::GenerationBusy(_))), "{busy:?}");
    lease.release().await;
    assert_eq!(s.ids(), before);

    // Tout ce qui reste a venir est retouche : rien a regenerer.
    for e in s.pending(t0()) {
        s.retouch(&e);
    }
    let nothing = s.regen(t0(), now, preview()).await;
    assert!(nothing.refusal.as_ref().unwrap().starts_with("rien à régénérer"));
    refused(&nothing.refusal, &["gardé tel quel"]);
    assert!(!nothing.kept.is_empty());
    assert!(nothing.kept.iter().all(|k| k.reason.as_deref() == Some(rules::KEPT_CUES)));

    // Plus rien de l'heure a venir dans la playlist.
    s.store.playlist().remove_pending(|e| e.log_hour_utc() == Some(t0()));
    let gone = s.regen(t0(), now, confirm(None)).await;
    refused(&gone.refusal, &["plus aucune ligne", "Charger une heure"]);
}

#[tokio::test]
async fn an_upcoming_hour_already_loaded_is_drawn_again_from_its_top_and_the_hour_on_air_is_untouched() {
    let s = OnAir::two_hours(1).await;
    let (now, _) = s.air(6, secs(10));
    let current = ids(&s.of(t0()));
    let res = s.regenerated(t1(), now, confirm(None)).await;
    assert_eq!(res.done, 0);
    assert_eq!(ids(&s.of(t0())), current, "l'heure a l'antenne ne bouge pas");
    let next = s.of(t1());
    assert_eq!(ids(&next), line_ids(&res.added));
    assert_eq!(next[0].kind, ItemKind::Jingle, "l'heure repart de son top");
    assert_eq!(res.added[0].start_utc, Some(t1()));
}

#[tokio::test]
async fn the_tail_respects_the_category_cap_counting_what_already_aired_in_the_hour() {
    let s = OnAir::two_hours(1).await;
    let (now, _) = s.air(6, secs(10));
    let aired = s.of(t0()).iter().filter(|e| !e.is_pending() && e.kind == ItemKind::Music).count();
    assert!(aired > 3);
    // Plafond deja atteint par ce qui est passe : chaque titre de la suite le depasse (il passe quand meme, au dernier palier, et c'est ecrit).
    let cap = CategoryRuleDto {
        category_id: s.st.music,
        max_per_hour: Some(aired as i32),
        ..Default::default()
    };
    s.svc.save_category_rule(&cap).await.unwrap();
    let res = s.regenerated(t0(), now, confirm(None)).await;
    let music = res.added.iter().filter(|a| a.kind == ItemKind::Music).count();
    assert!(music > 0);
    let text = format!("plafond de {aired} par heure");
    let relaxed = res
        .conflicts
        .iter()
        .filter(|c| c.kind == ScheduleConflictKind::RuleRelaxed && c.message.contains(&text));
    assert_eq!(
        relaxed.count(),
        music,
        "le plafond de l'heure compte ce qui est deja passe, pas seulement la suite"
    );
}
