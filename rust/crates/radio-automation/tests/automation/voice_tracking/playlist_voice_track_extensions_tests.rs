use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use radio_audio::AudioError;
use radio_automation::voice_tracking::*;
use radio_automation::*;
use radio_contracts::{DateTime, ItemKind};

use super::fakes::*;
use crate::common::{assert_contains, ids, titles};

/// A (jouee), B dans l'etat donne, C, D.
fn build(previous_status: EntryStatus) -> Playlist {
    let p = Playlist::new();
    let with_status = |e: PlaylistEntry, status| PlaylistEntry { status, ..e };
    p.append_range([
        with_status(entry(0, "A", 180_000, 177_000), EntryStatus::Played),
        with_status(entry(0, "B", 180_000, 177_000), previous_status),
        with_intro(entry(0, "C", 200_000, 197_000), 12_000),
        entry(0, "D", 120_000, 118_000),
    ]);
    p
}

fn plan_for(p: &Playlist) -> VoiceTrackPlanResult {
    let list = p.snapshot();
    let take = recording(8000, 200, 400);
    let options = VoiceTrackOptions::default();
    voice_track_planner::build(Some(&list[1]), Some(&list[2]), &take, timeline(170_000, 4000, 8000), &options).unwrap()
}

fn count_changes(p: &Playlist) -> Arc<AtomicU32> {
    let changed = Arc::new(AtomicU32::new(0));
    let into = changed.clone();
    p.changed.subscribe(move |_| {
        into.fetch_add(1, Ordering::Relaxed);
    });
    changed
}

fn instance(p: &Playlist, index: usize) -> EntryRef {
    p.with(|list| list[index].clone())
}

#[track_caller]
fn assert_order(p: &Playlist, voice_track: &EntryRef) {
    assert_eq!(titles(p), ["A", "B", &voice_track.title(), "C", "D"]);
    assert_eq!(p.snapshot()[2].id, voice_track.id());
}

#[test]
fn inserts_the_voice_track_right_after_the_previous_and_revises_its_cues() {
    let p = build(EntryStatus::Queued);
    let plan = plan_for(&p);
    let before = p.snapshot()[1].clone();
    let changed = count_changes(&p);
    let version = p.version();

    let vt = insert_voice_track(&p, before.id, &plan).unwrap();

    assert!(vt.id() > 0);
    assert_eq!(
        (vt.kind(), vt.status(), vt.note()),
        (ItemKind::Voicetrack, EntryStatus::Queued, None)
    );
    assert_eq!(changed.load(Ordering::Relaxed), 1);
    assert_eq!(p.version(), version + 1);

    assert_order(&p, &vt);
    let list = p.snapshot();
    assert_eq!(list[2].cues, plan.voice_track.cues);
    assert_eq!(
        list[2].fade_out_ms, 0,
        "le VT ne fond jamais : la voix continue sous l'intro du suivant"
    );

    let previous = &list[1];
    assert_eq!(previous.next_start_ms(), 170_050);
    // Tout le reste du precedent est conserve.
    let expected = PlaylistEntry {
        cues: plan.previous_cues.clone().unwrap(),
        fade_out_ms: 2000,
        ..before
    };
    assert_eq!(*previous, expected);
    assert_eq!(previous.cues.segue_ms, Some(170_050));
}

#[test]
fn previous_not_pending_is_left_untouched_but_the_voice_track_is_still_inserted() {
    for status in [EntryStatus::Playing, EntryStatus::Played] {
        let p = build(status);
        let plan = plan_for(&p);
        let before = p.snapshot()[1].clone();

        let vt = insert_voice_track(&p, before.id, &plan).unwrap();

        assert_order(&p, &vt);
        let list = p.snapshot();
        assert_eq!(list[1], before);
        assert!(vt.note().is_some_and(|n| !n.is_empty()));
        assert_eq!(list[2].note, vt.note());
    }
}

#[test]
fn loaded_previous_keeps_its_instance_and_cues_because_a_player_slot_references_it() {
    // Un element charge est reference par un player de l'automation (fichier deja charge, statut ecrit sur cette instance) : le remplacer par une copie ferait diverger playlist et player (la
    // copie resterait chargee apres diffusion et serait rejouee). On garde l'instance, marqueurs intacts, et on le dit sur le VT.
    let p = build(EntryStatus::Loaded);
    let scheduled = Some(DateTime::utc(2026, 9, 21, 12, 0, 0));
    p.mutate(|list| list[1].update(|e| (e.scheduled_at_utc, e.note) = (scheduled, Some("note".to_owned()))));
    let plan = plan_for(&p);
    let held = instance(&p, 1);
    let before = held.snapshot();

    let vt = insert_voice_track(&p, held.id(), &plan).unwrap();

    assert!(instance(&p, 1).same(&held));
    assert_eq!(p.snapshot()[1], before, "etat, heure, note et marqueurs intacts");
    assert_eq!(p.snapshot()[2].id, vt.id());
    assert_contains(vt.note().as_deref(), "déjà chargé");
}

#[test]
fn queued_previous_is_replaced_by_a_copy_with_the_same_id() {
    let p = build(EntryStatus::Queued);
    let plan = plan_for(&p);
    let old = instance(&p, 1);

    insert_voice_track(&p, old.id(), &plan).unwrap();

    let replaced = instance(&p, 1);
    assert!(!replaced.same(&old));
    assert_eq!(replaced.id(), old.id());
    assert_eq!(replaced.cues().segue_ms, Some(170_050));
}

#[test]
fn keeps_a_preassigned_voice_track_id() {
    let p = build(EntryStatus::Queued);
    let mut plan = plan_for(&p);
    plan.voice_track.id = 4242;
    let vt = insert_voice_track(&p, p.snapshot()[1].id, &plan).unwrap();
    assert_eq!(vt.id(), 4242);
    assert_eq!(p.snapshot()[2].id, 4242);
}

#[test]
fn unknown_previous_throws_and_leaves_the_playlist_unchanged() {
    let p = build(EntryStatus::Queued);
    let plan = plan_for(&p);
    let before = ids(&p);
    assert!(matches!(insert_voice_track(&p, 9999, &plan), Err(AudioError::InvalidOperation(_))));
    assert_eq!(ids(&p), before);
}

// ------------------------------------------------------------------ voix sur un seul element (2026-09-23)

fn plan_before(p: &Playlist) -> VoiceTrackPlanResult {
    let take = recording(6000, 200, 300);
    let options = VoiceTrackOptions::default();
    voice_track_planner::build(None, Some(&p.snapshot()[2]), &take, timeline(None, 3000, 6000), &options).unwrap()
}

#[test]
fn a_plan_without_previous_anchored_after_any_line_leaves_that_line_untouched_and_adds_no_note() {
    // Voix « avant C » ancree sur B (l'element qui precede C), B deja a l'antenne : B n'est pas retouche, pas de note « déjà lancé ».
    let p = build(EntryStatus::Playing);
    let anchor = p.snapshot()[1].clone();

    let vt = insert_voice_track(&p, anchor.id, &plan_before(&p)).unwrap();

    assert_order(&p, &vt);
    let list = p.snapshot();
    assert_eq!(list[1], anchor);
    assert_eq!((vt.note(), vt.title()), (None, "VT : avant C".to_owned()));
    assert_eq!(list[2].cues.segue_ms, Some(3000));
}

#[test]
fn inserts_before_the_next_when_there_is_no_previous() {
    let p = build(EntryStatus::Queued);
    let next = p.snapshot()[2].clone();
    let changed = count_changes(&p);

    let vt = insert_voice_track_before(&p, next.id, &plan_before(&p)).unwrap();

    assert_eq!(changed.load(Ordering::Relaxed), 1);
    assert_order(&p, &vt);
    let why = "le suivant garde ses marqueurs : c'est le segue du VT qui le lance sous la voix";
    assert_eq!(p.snapshot()[3], next, "{why}");
    assert_eq!(vt.status(), EntryStatus::Queued);
}

#[test]
fn cannot_insert_before_a_next_that_a_player_already_holds() {
    for status in [EntryStatus::Loaded, EntryStatus::Playing] {
        let p = build(EntryStatus::Queued);
        p.mutate(|list| list[2].set_status(status));
        let plan = plan_before(&p);
        let before = ids(&p);
        let refused = insert_voice_track_before(&p, before[2], &plan).unwrap_err().to_string();
        assert!(
            refused.contains('C') && refused.contains("ne peut plus passer avant lui"),
            "{refused}"
        );
        assert_eq!(ids(&p), before);
        assert!(insert_voice_track_before(&p, 9999, &plan).is_err());
    }
}
