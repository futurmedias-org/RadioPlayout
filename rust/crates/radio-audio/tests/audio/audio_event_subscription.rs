//! Chaque moteur a sa file d'evenements : ce que l'un lit, l'autre le recoit quand meme.

use std::time::{Duration, Instant};

use radio_audio::{AudioApi, AudioEngine, AudioEngineOptions, AudioEventKind, AudioEventReader, AudioOutputSettings};

use crate::common::{self, FMT};

fn engine() -> AudioEngine {
    common::engine(AudioEngineOptions::default())
}

fn open_output(engine: &AudioEngine) {
    let bus = engine.create_bus("b").unwrap();
    engine
        .open_output(&bus, &AudioOutputSettings::new(AudioApi::Null, None, FMT, 20))
        .unwrap();
}

fn wait_for(reader: &AudioEventReader, kind: AudioEventKind, ms: u64) -> bool {
    let limit = Instant::now() + Duration::from_millis(ms);
    while let Some(e) = reader.read_timeout(limit.saturating_duration_since(Instant::now())) {
        if e.kind == kind {
            return true;
        }
    }
    false
}

#[test]
fn every_subscriber_receives_every_event_whatever_the_others_read() {
    let engine = engine();
    let first = engine.subscribe_events();
    let second = engine.subscribe_events();
    open_output(&engine);

    assert!(wait_for(first.reader(), AudioEventKind::OutputStarted, 2000));
    assert!(
        wait_for(second.reader(), AudioEventKind::OutputStarted, 2000),
        "le premier abonne l'a deja lu, le second le recoit quand meme"
    );
}

#[test]
fn a_subscriber_only_sees_what_is_published_after_it_subscribed() {
    let engine = engine();
    open_output(&engine);
    let late = engine.subscribe_events();

    assert!(
        !wait_for(late.reader(), AudioEventKind::OutputStarted, 200),
        "un moteur neuf ne doit pas recevoir les evenements d'avant lui : les players se reutilisent"
    );
}

#[test]
fn disposing_a_subscription_ends_its_queue_and_leaves_the_others() {
    let engine = engine();
    let gone = engine.subscribe_events();
    let kept = engine.subscribe_events();
    gone.dispose();
    gone.dispose();

    open_output(&engine);

    assert!(wait_for(kept.reader(), AudioEventKind::OutputStarted, 2000));
    assert!(gone.reader().try_read().is_none());
    assert!(gone.reader().is_completed());
}

#[test]
fn the_shared_stream_still_works_beside_subscribers() {
    let engine = engine();
    let subscription = engine.subscribe_events();
    open_output(&engine);

    assert!(wait_for(subscription.reader(), AudioEventKind::OutputStarted, 2000));
    assert!(wait_for(engine.events(), AudioEventKind::OutputStarted, 1000));
}

/// Propre a Rust : le meme flux se lit depuis tokio, qui se reveille a l'evenement puis a la fermeture du moteur.
#[test]
fn a_subscription_is_readable_from_tokio_until_the_engine_closes() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    let engine = engine();
    let subscription = engine.subscribe_events();
    let kinds = runtime.block_on(async {
        let reading = tokio::spawn(async move {
            let mut kinds = Vec::new();
            while let Some(event) = subscription.reader().next().await {
                kinds.push(event.kind);
            }
            kinds
        });
        tokio::time::sleep(Duration::from_millis(20)).await; // la tache attend deja
        open_output(&engine);
        tokio::time::sleep(Duration::from_millis(20)).await;
        engine.dispose();
        tokio::time::timeout(Duration::from_secs(5), reading)
            .await
            .expect("la fermeture reveille le lecteur")
            .unwrap()
    });
    assert!(kinds.contains(&AudioEventKind::OutputStarted));
}
