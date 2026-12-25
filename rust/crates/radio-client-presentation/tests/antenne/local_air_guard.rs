//! Studio local : la regle partagee s'applique au moteur d'automation reel du poste. Le titre a l'antenne enchaine dans moins de 20 s : son suivant ne se
//! retire ni ne se deplace plus ; une ligne qui part dans plus de 20 s se retire.

use std::sync::{Arc, MutexGuard};

use async_trait::async_trait;
use radio_audio::{AudioFormat, testing::SyntheticDecoderFactory};
use radio_automation::{EntryStatus, PlaylistEntry, PlayoutMode};
use radio_client_core::Result;
use radio_client_presentation::services::{AirController, EntryFactory, LocalAirController};

use super::{
    harness::{Scratch, seconds, wait, wait_until},
    support::StudioLocal,
};

fn entry(title: &str, seconds: i32) -> PlaylistEntry {
    PlaylistEntry {
        title: title.to_owned(),
        file_path: format!("silence:{}", seconds * 8000),
        duration_ms: seconds * 1000,
        ..PlaylistEntry::default()
    }
}

fn studio(scratch: &Scratch) -> StudioLocal {
    let studio = StudioLocal::new(scratch, Arc::new(SyntheticDecoderFactory), AudioFormat::new(8000, 2));
    assert_eq!(studio.engine.mode(), PlayoutMode::Auto);
    studio
}

/// Le premier titre part, et enchaine dans moins de 18 s ; le son s'arrete la. Rend le rang du titre a l'antenne. Un geste direct sur le moteur : le verrou de transport n'est pas le sujet ici.
fn play_until_the_next_is_leaving(studio: &StudioLocal) -> (MutexGuard<'_, ()>, usize) {
    let engine = &studio.engine;
    engine.play_next();
    let mut frozen = None;
    wait_until("moins de 18 s avant l'enchainement", || {
        // Juge son arrete : un reste lu trop pres de la fin laisserait partir le suivant.
        frozen = None;
        let guard = studio.freeze();
        let left = engine.current_remaining();
        let leaving = engine.current().is_some() && left > seconds(5) && left < seconds(18);
        frozen = leaving.then_some(guard);
        leaving
    });
    let current = engine.current().unwrap().id();
    let at = engine.playlist().snapshot().iter().position(|e| e.id == current).unwrap();
    (frozen.unwrap(), at)
}

fn titles(studio: &StudioLocal) -> Vec<String> {
    studio.engine.playlist().snapshot().into_iter().map(|e| e.title).collect()
}

fn ids(studio: &StudioLocal) -> Vec<i64> {
    studio.engine.playlist().snapshot().iter().map(|e| e.id).collect()
}

struct OneMinute;

#[async_trait]
impl EntryFactory for OneMinute {
    async fn entry(&self, _media_item_id: i64) -> Result<Option<PlaylistEntry>> {
        Ok(Some(entry("Insérée", 60)))
    }
}

/// Un titre de 17 s et cinq de 25 s : quel que soit celui a l'antenne (une machine chargee peut en sauter un), son suivant part dans moins de 20 s des que le
/// reste passe sous 18 s, et le suivant du suivant jamais avant 25 s.
fn six_titles() -> impl Iterator<Item = PlaylistEntry> {
    (1..=6).map(|n| entry(&format!("Titre {n}"), if n == 1 { 17 } else { 25 }))
}

#[test]
fn studio_local_refuses_to_remove_the_line_leaving_within_20_s_and_removes_one_further_away() {
    let scratch = Scratch::new();
    let studio = studio(&scratch);
    studio.engine.playlist().append_range(six_titles());
    let before = ids(&studio);
    let (_frozen, k) = play_until_the_next_is_leaving(&studio);
    assert!(k < 3, "il reste au moins trois titres apres celui a l'antenne");
    let (next, far, last) = (before[k + 1], before[k + 2], before[k + 3]);
    let next_title = format!("Titre {}", k + 2);
    let (after, third) = (k as i32 + 1, k as i32 + 3);

    let air = LocalAirController::new(studio.session.clone());
    let why = wait(air.remove(next)).unwrap();
    assert!(
        why.contains(&next_title) && why.contains("moins de 20 secondes"),
        "le suivant enchaine dans moins de 20 s : {why}"
    );
    assert!(wait(air.move_to(next, third)).unwrap().contains("moins de 20 secondes"));
    let why = wait(air.move_to(last, after)).unwrap();
    assert!(
        why.contains("plus rien ne peut passer avant lui"),
        "rien ne passe devant la ligne qui part : {why}"
    );
    assert_eq!(ids(&studio), before, "rien n'a bouge");

    assert_eq!(wait(air.remove(far)), None, "une ligne qui part dans plus de 20 s se retire");
    assert!(!ids(&studio).contains(&far) && ids(&studio).contains(&next));

    // Insertion demandee devant la ligne qui part : jamais refusee, recalee juste apres elle, et le recalage se dit.
    air.set_entry_factory(Arc::new(OneMinute));
    assert_eq!(wait(air.insert_at(42, after)), None, "une insertion n'est jamais refusee");
    let notice = air.last_notice().unwrap();
    assert!(notice.contains(&next_title) && notice.contains("moins de 20 secondes"), "{notice}");
    let titles = titles(&studio);
    let at = |title: &str| titles.iter().position(|t| t == title).unwrap();
    assert_eq!(at("Insérée"), at(&next_title) + 1, "juste apres la ligne qui part, jamais devant");
}

#[test]
fn studio_local_recycling_never_puts_the_copy_before_the_line_leaving_within_20_s() {
    let scratch = Scratch::new();
    let studio = studio(&scratch);
    let playlist = studio.engine.playlist();
    let old = playlist.append(PlaylistEntry {
        status: EntryStatus::Played,
        ..entry("Ancien", 1)
    });
    playlist.append_range(six_titles());
    let (_frozen, k) = play_until_the_next_is_leaving(&studio);
    assert!(k < 5, "il reste au moins deux titres apres celui a l'antenne");
    let before = playlist.snapshot();
    let next_title = &before[k + 1].title;

    let air = LocalAirController::new(studio.session.clone());
    assert_eq!(
        wait(air.recycle(old.id())),
        None,
        "un recyclage n'est jamais refuse pour une ligne jouee"
    );
    let notice = air.last_notice().unwrap();
    assert!(
        notice.contains(next_title) && notice.contains("moins de 20 secondes"),
        "le recalage se dit : {notice}"
    );
    let titles = titles(&studio);
    let copy = titles.iter().rposition(|t| t == "Ancien").unwrap();
    assert_eq!(
        copy,
        titles.iter().position(|t| t == next_title).unwrap() + 1,
        "la copie passe juste apres la ligne qui part, jamais devant"
    );
    assert_eq!(
        titles.iter().filter(|t| *t == "Ancien").count(),
        2,
        "l'original garde son historique"
    );

    let refused = wait(air.recycle(before[k + 2].id));
    assert_eq!(refused.as_deref(), Some("Seul un élément déjà joué peut être recyclé."));
}
