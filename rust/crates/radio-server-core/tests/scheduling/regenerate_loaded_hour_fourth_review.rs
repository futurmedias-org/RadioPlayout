//! « Régénérer la suite » : cas de la quatrieme relecture, vrai moteur. Un spot fixe que la nouvelle horloge ne prevoit plus n'est jamais retire en silence ; la suite ne
//! s'elargit jamais devant celle de l'apercu (insertion devant elle, ecran par evenement entre l'apercu et la confirmation) ; une ligne gardee par un geste qui se precharge
//! ne rend pas l'apercu perime ; les diagnostics d'heure sans ligne sont recalcules ; duree de l'heure avec les ecrans a venir (projection).

use radio_automation::{EntryStatus, EntryTiming, PlaylistEntry};
use radio_contracts::{
    ConflictSeverity, DateTime, ItemKind, LoadedHourRegenerationDto, ScheduleConflictDto, ScheduleConflictKind,
    loaded_hour_regeneration as rules,
};
use radio_server_core::scheduling::log_loader::project_hour;
use radio_server_core::scheduling::scheduling_mapping as mapping;
use radio_server_core::scheduling::screen_reservation::{ScreenBreak, ScreenPlacement};
use radio_server_data::{LogHourRow, params};

use super::data::t0;
use super::loaded_hour::{
    OnAir, confirm, confirm_preview, fill, index_of, item, line_ids, log_line, manual, marker, mins, refused, secs, use_clock,
};
use super::regenerate_loaded_hour_third_review::{Mode, Played, programmed};
use super::station::FreeHourStation;

// ---------------------------------------------------------------- 1 : spot fixe de l'ancienne horloge absent de la nouvelle

/// Horloge avec un element fixe avant :30.
async fn sponsor_clock(st: &FreeHourStation, code: &str, sponsor: i64) {
    let slots = vec![
        marker(0, 1),
        item("Jingle", st.top_id),
        fill(st.music, Some(25 * 60_000)),
        item("Sponsor", sponsor),
        marker(30, 2),
        item("Jingle", st.top_id),
        fill(st.music, None),
    ];
    use_clock(st, code, 0, slots).await;
}

/// Un sponsor fixe de l'horloge A ; la grille passe sur l'horloge B, sans lui. La suite qui le contenait n'est pas remplacee en silence : refus qui dit quoi faire, avec ou
/// sans ligne d'arret ; le sponsor reste a venir.
#[tokio::test]
async fn a_fixed_spot_the_new_clock_no_longer_schedules_is_never_removed_silently() {
    for with_stop in [false, true] {
        let (st, spots, _) = programmed(Mode::DefaultNoScreens).await;
        let mut db = st.context();
        let spot = db
            .query::<radio_server_data::MediaItem>()
            .filter("`CategoryId` = ?", params![spots])
            .order_by("`Id`");
        let spot = spot.column::<i64>("`Id`").await.unwrap().unwrap();
        drop(db);
        sponsor_clock(&st, "AVEC", spot).await;
        let mut p = Played::on(st, 2).await;
        p.run_until(t0() + mins(7)).await;
        let (s, now) = (&p.s, p.now());
        if with_stop {
            let pending = s.pending(t0());
            let late = pending.iter().find(|e| s.start_of(e.id, now) >= t0() + mins(40)).unwrap();
            s.insert(index_of(&s.list(), late.id), manual("Annonce main", 30));
        }
        sponsor_clock(&s.st, "SANS", s.st.top_id).await;
        let shown = s.regen_preview(t0(), now).await;
        assert!(
            shown.replaced.iter().any(|r| r.kind == ItemKind::Ad),
            "le sponsor est dans la suite"
        );
        let before = s.ids();

        let res = s.regen(t0(), now, confirm_preview(&shown, Some(4))).await;
        assert!(
            !res.applied,
            "ligne d'arrêt {with_stop} : un spot fixe que la nouvelle horloge ne prévoit plus n'est jamais retiré en silence"
        );
        refused(
            &res.refusal,
            &[
                "la nouvelle horloge ne le prévoit plus",
                "rien n'a été remplacé",
                "retirez de la playlist d'antenne",
            ],
        );
        assert_eq!(s.ids(), before);
        assert!(s.pending(t0()).iter().any(|e| e.media_item_id == Some(spot)));
    }
}

// ---------------------------------------------------------------- 2 : la suite ne s'elargit jamais devant l'apercu

/// Lignes gardees a l'apercu et remplacees a la confirmation.
fn widened(shown: &LoadedHourRegenerationDto, res: &LoadedHourRegenerationDto) -> Vec<i64> {
    let kept = line_ids(&shown.kept);
    line_ids(&res.replaced).into_iter().filter(|id| kept.contains(id)).collect()
}

/// Entre l'apercu et la confirmation, l'animateur insere un titre juste apres ce qui joue : le moteur rend le player de la ligne prechargee, qui redevient remplacable. La
/// suite relue commencerait avant celle de l'apercu : refus, rien ne bouge.
#[tokio::test]
async fn a_line_inserted_in_front_of_the_rest_between_preview_and_confirmation_makes_the_preview_stale() {
    for minute in [7, 22] {
        let mut p = Played::new(Mode::DefaultNoScreens, 1).await;
        p.run_until(t0() + mins(minute)).await;
        let shown = p.s.regen_preview(t0(), p.now()).await;
        let next = p.s.list().iter().position(PlaylistEntry::is_pending).unwrap();
        p.s.insert(next, manual("Ajout main", 240));
        p.run_until(p.now() + secs(2)).await;
        let before = p.s.ids();

        let res = p.s.regen(t0(), p.now(), confirm_preview(&shown, Some(5))).await;
        assert_eq!(
            res.refusal.as_deref(),
            Some(rules::PREVIEW_CHANGED),
            ":{minute} la suite relue commence avant celle de l'aperçu"
        );
        assert_eq!(p.s.ids(), before);
    }
}

/// Sans geste : l'ecran PUB15 tire entre l'apercu (10:14:45) et la confirmation (10:15:05) et rend la ligne prechargee. Une ligne affichee « gardee » a l'apercu n'est jamais
/// remplacee a la confirmation.
#[tokio::test]
async fn an_event_screen_firing_between_preview_and_confirmation_never_widens_the_rest() {
    let mut p = Played::new(Mode::EventScreens, 3).await;
    p.run_until(t0() + mins(14) + secs(45)).await;
    let shown = p.s.regen_preview(t0(), p.now()).await;
    p.run_until(t0() + mins(15) + secs(5)).await;
    assert!(p.s.list().iter().any(|e| e.screen.is_some()), "l'écran a tiré");
    let res = p.s.regen(t0(), p.now(), confirm_preview(&shown, Some(5))).await;
    assert_eq!(
        widened(&shown, &res),
        [0; 0],
        "une ligne gardée à l'aperçu n'est jamais remplacée à la confirmation"
    );
}

// ---------------------------------------------------------------- 3 : ligne gardee par un geste qui se precharge

/// Marqueurs retouches sur une ligne devant la suite ; l'antenne enchaine jusqu'a ce qu'elle soit prechargee : un simple enchainement ne rend pas l'apercu perime, la
/// confirmation remplace.
#[tokio::test]
async fn a_line_kept_by_a_gesture_that_gets_preloaded_does_not_make_the_preview_stale() {
    let mut p = Played::new(Mode::DefaultNoScreens, 1).await;
    p.run_until(t0() + mins(7)).await;
    let queued = |e: &PlaylistEntry| e.status == EntryStatus::Queued;
    let target = p.s.of(t0()).into_iter().find(|e| queued(e) && e.kind == ItemKind::Music).unwrap();
    p.s.change_cues(&target, |c| c.cue_out_ms = c.cue_out_ms.map(|ms| ms - 5000));
    let shown = p.s.regen_preview(t0(), p.now()).await;
    assert!(
        shown
            .kept
            .iter()
            .any(|k| k.playlist_entry_id == Some(target.id) && k.reason.as_deref() == Some(rules::KEPT_CUES))
    );
    let until = p.now() + mins(8);
    while p.now() < until && queued(&p.s.entry(target.id)) {
        p.run_until(p.now() + secs(5)).await;
    }
    assert!(!queued(&p.s.entry(target.id)), "la ligne retouchée est préchargée");
    p.s.regenerated(t0(), p.now(), confirm_preview(&shown, Some(5))).await;
}

// ---------------------------------------------------------------- 5 : conflits sans ligne de la generation d'origine

async fn write_conflicts(s: &OnAir, conflicts: &[ScheduleConflictDto]) {
    let mut db = s.st.context();
    let hour = db.query::<LogHourRow>().filter("`Id` = ?", params![s.st.hour_row(t0()).await.id]);
    let json = mapping::conflicts_to_json(conflicts);
    hour.update("`ConflictsJson` = ?", params![json]).await.unwrap();
}

/// Conflits deja ecrits : celui d'une ligne jouee reste (renumerote), celui d'une ligne remplacee et la duree partent ; sans ligne, seules les notes restent (un diagnostic
/// d'heure peut porter sur la suite remplacee : le nouveau tirage le recalcule).
#[tokio::test]
async fn conflicts_without_a_line_from_the_first_draw_are_recomputed_only_notes_stay() {
    let mut p = Played::new(Mode::DefaultNoScreens, 1).await;
    p.run_until(t0() + mins(9)).await;
    let s = &p.s;
    let to_replace = line_ids(&s.regen_preview(t0(), p.now()).await.replaced);
    let rows = s.rows(t0()).await;
    let linked = |id: Option<i64>, ids: &[i64]| id.is_some_and(|id| ids.contains(&id));
    let aired: Vec<i64> = s
        .of(t0())
        .iter()
        .filter(|e| e.status == EntryStatus::Played)
        .map(|e| e.id)
        .collect();
    let played = rows.iter().find(|r| linked(r.playlist_entry_id, &aired)).unwrap();
    let replaced = rows.iter().find(|r| linked(r.playlist_entry_id, &to_replace)).unwrap();
    let mut conflicts = s.conflicts(t0()).await;
    conflicts.extend(
        [
            (ScheduleConflictKind::RuleRelaxed, Some(played.position), "TEST jouée"),
            (ScheduleConflictKind::RuleRelaxed, Some(replaced.position), "TEST remplacée"),
            (ScheduleConflictKind::ScreenFull, None, "TEST diagnostic d'heure"),
            (ScheduleConflictKind::ManualEdit, None, "TEST note"),
            (ScheduleConflictKind::HourOverrun, None, "TEST durée"),
        ]
        .map(|(kind, position, message)| ScheduleConflictDto {
            kind,
            severity: ConflictSeverity::Info,
            hour_start_utc: t0(),
            position,
            message: message.into(),
            ..Default::default()
        }),
    );
    write_conflicts(s, &conflicts).await;

    s.regenerated(t0(), p.now(), confirm(Some(3))).await;
    let mut tests = s.conflicts(t0()).await;
    tests.retain(|c| c.message.starts_with("TEST"));
    tests.sort_by(|a, b| a.message.cmp(&b.message));
    let left: Vec<_> = tests.iter().map(|c| c.message.as_str()).collect();
    assert_eq!(left, ["TEST jouée", "TEST note"]);
    let rows = s.rows(t0()).await;
    let still = rows.iter().find(|r| r.playlist_entry_id == played.playlist_entry_id).unwrap();
    assert_eq!(tests[0].position, Some(still.position));
}

// ---------------------------------------------------------------- 4 : duree de l'heure avec les ecrans a venir

/// Projection de la duree de l'heure ([`project_hour`]) : a 10:40, ce qui joue finit a 10:42 ; 3 min, puis un repere souple a 10:50 (5 min), puis 4 min : l'heure finit a
/// 10:59. Un ecran de 1:30 qui tire a 10:44 passe avant le repere souple, qui l'absorbe ; un ecran de 1:15 qui tire pendant la derniere ligne passe apres elle et pousse la
/// fin a 11:00:15. Placements AfterNext et AtTime : projetes comme AfterCurrent (documente).
#[test]
fn the_hour_length_places_screens_to_come_at_their_firing_time() {
    let now = t0() + mins(40);
    let playing = PlaylistEntry {
        status: EntryStatus::Playing,
        started_at_utc: Some(t0() + mins(39)),
        ..log_line(1, t0(), 180)
    };
    let soft = PlaylistEntry {
        timing: EntryTiming::Soft,
        fixed_time_utc: Some(t0() + mins(50)),
        ..log_line(3, t0(), 300)
    };
    let list = [playing, log_line(2, t0(), 180), soft, log_line(4, t0(), 240)];
    let end = |screens: &[ScreenBreak]| -> (i32, DateTime) {
        let (_, delta, end) = project_hour(&list, t0(), now, screens);
        (delta, end)
    };
    for placement in [ScreenPlacement::AfterCurrent, ScreenPlacement::AfterNext, ScreenPlacement::AtTime] {
        let screen = |minute: i32, length_ms| ScreenBreak {
            log_list_id: minute,
            code: format!("PUB{minute}"),
            name: "Écran".into(),
            offset_ms: minute * 60_000,
            length_ms,
            placement,
            estimated: false,
        };
        assert_eq!(end(&[]).1, t0() + mins(59));
        let absorbed = screen(44, 90_000);
        assert_eq!(
            end(std::slice::from_ref(&absorbed)).1,
            t0() + mins(59),
            "{placement:?} : le repère souple de 10:50 absorbe l'écran de 10:44"
        );
        assert_eq!(
            end(&[absorbed, screen(56, 75_000)]),
            (15_000, t0() + mins(60) + secs(15)),
            "{placement:?} : l'écran de 10:56 passe après la dernière ligne"
        );
    }
}
