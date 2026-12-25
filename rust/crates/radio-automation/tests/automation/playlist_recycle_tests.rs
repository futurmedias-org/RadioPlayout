//! Recycler : un element deja passe revient en suivant sous la forme d'une copie ; l'original garde son historique.

use radio_automation::*;
use radio_contracts::{CuePointsDto, ItemKind};

use crate::common::{cues, ids, titles};

fn entry(title: &str, status: EntryStatus) -> PlaylistEntry {
    PlaylistEntry {
        kind: ItemKind::Music,
        title: title.to_owned(),
        artist: "A".to_owned(),
        file_path: format!("/m/{title}.wav"),
        duration_ms: 180_000,
        cues: CuePointsDto {
            intro_end_ms: Some(12_000),
            ..cues(0, 180_000, 177_000)
        },
        status,
        note: (status == EntryStatus::Played).then(|| "log".to_owned()),
        ..Default::default()
    }
}

#[test]
fn recycle_inserts_a_pending_copy_right_after_the_current_item() {
    let pl = Playlist::new();
    let played = pl.append(entry("A", EntryStatus::Played)).snapshot();
    let playing = pl.append(entry("B", EntryStatus::Playing)).id();
    let next = pl.append(entry("C", EntryStatus::Queued)).id();
    let version = pl.version();

    let copy = pl.recycle(played.id).expect("une copie").snapshot();

    assert_ne!(copy.id, played.id);
    assert_ne!(copy.id, 0);
    assert_eq!(
        (copy.status, copy.title.as_str(), &copy.cues),
        (EntryStatus::Queued, "A", &played.cues)
    );
    assert_eq!(copy.note.as_deref(), Some("log · recyclé"));
    assert_eq!(ids(&pl), [played.id, playing, copy.id, next]);
    assert_eq!(pl.snapshot()[0].status, EntryStatus::Played, "l'original reste dans l'historique");
    assert!(pl.version() > version);
}

#[test]
fn recycle_refuses_pending_playing_or_unknown_items() {
    let pl = Playlist::new();
    let playing = pl.append(entry("B", EntryStatus::Playing)).id();
    let queued = pl.append(entry("C", EntryStatus::Queued)).id();
    assert!(pl.recycle(queued).is_none(), "un element en attente n'a pas a etre recycle");
    assert!(pl.recycle(playing).is_none(), "l'element a l'antenne n'est pas termine");
    assert!(pl.recycle(999).is_none());
    assert_eq!(pl.snapshot().len(), 2);
}

#[test]
fn recycle_appends_when_nothing_is_pending_and_accepts_skipped_or_failed_items() {
    let pl = Playlist::new();
    let skipped = pl.append(entry("S", EntryStatus::Skipped)).id();
    let failed = pl.append(entry("E", EntryStatus::Error)).id();
    assert!(pl.recycle(skipped).is_some());
    assert!(pl.recycle(failed).is_some());
    // Chaque recyclage se place en suivant : le second passe devant la copie du premier.
    assert_eq!(titles(&pl), ["S", "E", "E", "S"]);
    for e in &pl.snapshot()[2..] {
        assert_eq!((e.status, e.timing), (EntryStatus::Queued, EntryTiming::Normal));
    }
}
