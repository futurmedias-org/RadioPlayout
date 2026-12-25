//! Porte des tests de `Api/SyncVersionsTests.cs` dont le sujet est la programmation (les autres sont avec les donnees) : ce que ses operations incrementent.

use std::time::Duration;

use indexmap::IndexMap;
use radio_contracts::{CategoryRuleDto, DateTime, sync_domains};
use radio_server_core::scheduling::generation_lock;
use radio_server_core::scheduling::scheduling_service::GenerationOptions;
use radio_server_data::{ServerSettingsStore, sync_versions};

use super::library_station::{LibraryStation, all_lists, cell, clock, fill, marker, sequence, source};

async fn versions(st: &LibraryStation) -> IndexMap<String, i64> {
    sync_versions::read(&mut st.context(), st.id).await.unwrap()
}

/// Ce que `work` ajoute a chaque version qui bouge.
async fn moved(st: &LibraryStation, work: impl Future) -> Vec<(String, i64)> {
    let before = versions(st).await;
    work.await;
    let after = versions(st).await;
    let mut moved: Vec<(String, i64)> = after.into_iter().map(|(domain, v)| (domain.clone(), v - before[&domain])).collect();
    moved.retain(|(_, by)| *by != 0);
    moved.sort();
    moved
}

fn sorted(mut expected: Vec<(&str, i64)>) -> Vec<(String, i64)> {
    expected.sort_unstable();
    expected.into_iter().map(|(domain, by)| (domain.to_owned(), by)).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn each_programming_domain_is_incremented_by_what_touches_it_and_child_rows_find_their_station() {
    use sync_domains::{CLOCKS, GRID, LISTS, LOG, RULES, SEQUENCES};
    let st = LibraryStation::new().await;
    let svc = st.service();
    let mut day = clock(st.id, "MATIN", "Matin", vec![fill(0, "Musique", source(st.music))]);
    let save = async { day = svc.save_clock(&day, None).await.unwrap() };
    assert_eq!(moved(&st, save).await, sorted(vec![(CLOCKS, 1)]));

    // Creneaux seuls (l'horloge elle-meme ne change pas) : la station est retrouvee par l'horloge.
    day.slots.push(marker(1, 1_800_000, 0));
    let save = async { svc.save_clock(&day, None).await.unwrap() };
    assert_eq!(moved(&st, save).await, sorted(vec![(CLOCKS, 1)]));

    // Regles de la station, puis surcharge d'une categorie retrouvee par la categorie ; rien d'autre ne bouge.
    let mut screen = 0;
    let several = async {
        svc.set_grid(st.id, &[cell(1, 8, day.id)]).await.unwrap();
        svc.save_template(&sequence(st.id, "SEQ", "Séquence", st.music)).await.unwrap();
        let mut rules = svc.rules(st.id).await.unwrap();
        rules.artist_separation_min = 75;
        svc.save_rules(st.id, &rules).await.unwrap();
        let rule = CategoryRuleDto {
            category_id: st.music,
            artist_separation_min: Some(90),
            ..Default::default()
        };
        svc.save_category_rule(&rule).await.unwrap();
        let list = st.list("PUB15", "Écran pub H15", 15, Some(95_000));
        screen = svc.save_list(&list).await.unwrap().id;
    };
    let expected = sorted(vec![(GRID, 1), (SEQUENCES, 1), (RULES, 2), (LISTS, 1)]);
    assert_eq!(moved(&st, several).await, expected);

    // Suppression d'une liste : ses cases de grille, creneaux et heures partent par des requetes directes, signalees dans la transaction.
    let delete = async { svc.delete_list(st.id, screen).await.unwrap() };
    let changes = moved(&st, delete).await;
    let expected = sorted(vec![(LISTS, 1), (GRID, 1), (CLOCKS, 1), (LOG, 1)]);
    assert!(expected.iter().all(|e| changes.contains(e)), "{changes:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn station_settings_count_but_the_generation_lock_and_the_measured_latency_do_not() {
    let st = LibraryStation::empty().await;
    let store = ServerSettingsStore::new(st.db());
    let key = ServerSettingsStore::filler_short_key("RADIO");
    let setting = async { store.set(&key, "COMBLAGES").await.unwrap() };
    assert_eq!(moved(&st, setting).await, sorted(vec![(sync_domains::SETTINGS, 1)]));
    let lock = async {
        let lease = generation_lock::acquire(st.db(), st.id, "essai", Duration::from_secs(1)).await;
        lease.unwrap().release().await;
    };
    assert_eq!(moved(&st, lock).await, []);
}

#[tokio::test(flavor = "multi_thread")]
async fn regenerating_a_period_increments_log_and_voice_once() {
    let st = LibraryStation::programmed().await;
    let from = DateTime::utc(2026, 11, 9, 0, 0, 0);
    let generate = async |options: GenerationOptions| assert_eq!(st.generate(from, 48, &options).await.hours_generated, 48);
    let once = sorted(vec![(sync_domains::LOG, 1), (sync_domains::VOICE, 1)]);
    assert_eq!(
        moved(&st, generate(all_lists(3))).await,
        once,
        "48 heures generees, un seul increment"
    );
    // Regeneration (heures existantes remplacees heure par heure) : toujours un seul increment.
    assert_eq!(moved(&st, generate(all_lists(4))).await, once);
}
