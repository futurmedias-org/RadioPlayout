//! Porte des tests de `MariaDbTests` (`MariaDbFixture.cs`) dont le sujet est la programmation : creneau « Condition » et sa protection contre un poste ancien.

use chrono::TimeDelta;
use radio_contracts::clock_conditions::{self, TOO_OLD_POSTE};
use radio_contracts::{
    ClockDto, ClockSlotBranchDto, ClockSlotDto, ClockSlotKind, ConflictSeverity, DateTime, ItemKind, MediaDeleteRequest, PickSourceDto,
};
use radio_server_core::administration::{MediaAdminService, StationAdminService};
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::voice_tracking::VoiceTrackService;
use radio_server_core::{DeletionAuthor, MediaDeletionService};
use radio_server_data::{Clock, ClockSlot, ClockSlotBranch, MediaItem, RadioDbContext, VirtualFolder, params};

use super::library_station::{
    MAIN, add_category_of, add_songs, add_station_named, clock, fill, hours, marker, slot, source, week, while_held,
};
use crate::common::{TempDir, item, maria, refused};

fn case(days_mask: i32, from_minute: i32, to_minute: i32, source: PickSourceDto) -> ClockSlotBranchDto {
    ClockSlotBranchDto {
        days_mask,
        from_minute,
        to_minute,
        kind: Some(ClockSlotKind::Pick),
        source: Some(source),
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_condition_slot_is_stored_read_unrolled_and_protected_on_mariadb() {
    let Some(base) = maria().await else { return };
    let db = &base.db;
    let id = add_station_named(db, "RADIO", "Conditions").await;
    let music = add_category_of(db, id, "MUS", ItemKind::Music).await;
    let reserve = add_category_of(db, id, "RESERVE", ItemKind::Music).await;
    add_songs(db, id, music, 300, 40, 0).await;
    let mut folder = VirtualFolder {
        station_id: id,
        name: "Sélection".into(),
        path: "/Sélection".into(),
        ..Default::default()
    };
    db.context().add(&mut folder).await.unwrap();
    let mut jingle = MediaItem {
        kind: ItemKind::Jingle,
        duration_ms: 8000,
        ..item(id, "", "Jingle matin", "/cd/jingle.wav")
    };
    db.context().add(&mut jingle).await.unwrap();

    let svc = SchedulingService::new(db.clone());
    let day = |branches| {
        let condition = ClockSlotDto {
            branches: Some(branches),
            ..slot(1, ClockSlotKind::Condition, "Selon l'heure")
        };
        let slots = vec![marker(0, 0, 1), condition, fill(2, "Musique", source(music))];
        clock(id, "JOUR", "Journée", slots)
    };
    let morning = ClockSlotBranchDto {
        kind: Some(ClockSlotKind::Item),
        media_item_id: Some(jingle.id),
        source: None,
        label: Some("Matin".into()),
        ..case(127, 0, 12 * 60, PickSourceDto::default())
    };
    let rock = PickSourceDto {
        virtual_folder_id: Some(folder.id),
        genre: Some("Rock".into()),
        ..Default::default()
    };
    let saturday = |to| case(1 << 6, 12 * 60, to, rock.clone());
    let friday = case(1 << 5, 23 * 60, 2 * 60, source(reserve));
    let saved = svc
        .save_clock(&day(vec![morning.clone(), friday, saturday(0)]), None)
        .await
        .unwrap();
    let branches = saved.slots[1].branches.as_ref().unwrap();
    assert_eq!(branches.len(), 4, "« Sinon » ajouté");
    assert_eq!(branches[2], saturday(1440));
    assert_eq!(svc.clocks(id).await.unwrap(), std::slice::from_ref(&saved), "relus dans l'ordre");

    // Generation : lundi 08:00 a Paris, le jingle du premier cas est au top ; l'apres-midi, sinon : rien, et l'heure se remplit.
    svc.set_grid(id, &week(saved.id, MAIN)).await.unwrap();
    let monday = DateTime::utc(2026, 11, 9, 7, 0, 0);
    let simulated = async |start| {
        let mut all = svc.simulate(id, start, start + hours(1), Some(4)).await.unwrap();
        assert_eq!(all.len(), 1);
        all.remove(0)
    };
    let hour = simulated(monday).await;
    assert_eq!(hour.entries - hour.music_entries, 1, "le jingle du cas « Matin »");
    assert!(hour.conflicts.iter().all(|c| c.severity != ConflictSeverity::Error));
    assert!(simulated(monday + hours(8)).await.entries > 5);

    // Controles de reference : requetes reelles sur la table des cas.
    let admin = MediaAdminService::new(db);
    let blockers = admin.category_delete_blockers(id).await.unwrap();
    assert_eq!(
        blockers[&reserve],
        ["La catégorie RESERVE sert dans les horloges JOUR : changez ces créneaux d'abord."]
    );
    assert!(refused(admin.delete_folder(id, folder.id).await).contains("sert dans les horloges JOUR"));
    let deletion = MediaDeletionService::new(db, std::sync::Arc::new(svc.clone()), [], None);
    let ask = MediaDeleteRequest {
        ids: vec![jingle.id],
        confirmed: false,
    };
    let deletion = deletion.delete(id, &ask, &DeletionAuthor::default()).await.unwrap();
    let reasons: Vec<&str> = deletion.refused.iter().map(|r| r.reason.as_str()).collect();
    assert_eq!(reasons, ["est un élément fixe de l'horloge JOUR : changez ce créneau d'abord"]);
    let mut voice = MediaItem {
        kind: ItemKind::Voicetrack,
        added_at: DateTime::utc_now() - TimeDelta::days(40),
        ..item(id, "", "Voix", "/cd/voix.wav")
    };
    db.context().add(&mut voice).await.unwrap();
    let root = TempDir::new("voix");
    let purged = VoiceTrackService::new(db.clone(), root.join(""))
        .purge(id, TimeDelta::days(30))
        .await;
    assert_eq!(purged.unwrap(), 0, "voix hors de la racine : jamais effacée");

    // Reenregistree sans ses cas : les lignes partent ; l'horloge supprimee : plus rien (cascade).
    let again = async |branches| {
        let mut dto = day(branches);
        dto.id = saved.id;
        svc.save_clock(&dto, None).await.unwrap();
    };
    let left = async || db.context().query::<ClockSlotBranch>().count().await.unwrap();
    again(vec![clock_conditions::otherwise(None, None, None, None)]).await;
    assert_eq!(left().await, 1);
    assert!(!admin.category_delete_blockers(id).await.unwrap().contains_key(&reserve));
    assert!(admin.delete_folder(id, folder.id).await.unwrap());
    again(vec![morning]).await;
    assert!(svc.delete_clock(id, saved.id).await.unwrap());
    assert_eq!(left().await, 0, "cascade de la clé étrangère");
    StationAdminService::new(db).delete("RADIO").await.unwrap();
    base.drop().await;
}

/// Un poste ancien (contrat 1.29) reecrit une horloge entiere sans savoir ecrire un cas. La garde (« l'horloge en base contient-elle une condition ? ») est faite par
/// l'ecriture, dans sa transaction et sous le verrou de la ligne de l'horloge : un poste qui pose une condition sur la meme horloge au meme moment la fait attendre, et elle
/// voit la condition une fois validee.
#[tokio::test(flavor = "multi_thread")]
async fn a_rewrite_by_an_old_poste_waits_for_a_concurrent_condition_and_refuses_it_on_mariadb() {
    let Some(base) = maria().await else { return };
    let id = add_station_named(&base.db, "RADIO", "Conditions").await;
    let music = add_category_of(&base.db, id, "MUS", ItemKind::Music).await;
    let svc = SchedulingService::new(base.db.clone());
    let slots = vec![marker(0, 0, 1), fill(1, "Musique", source(music))];
    let plain = svc.save_clock(&clock(id, "JOUR", "Journée", slots), None).await.unwrap().id;

    // Le poste : sa transaction ajoute un creneau Condition a JOUR et touche la ligne de l'horloge, sans valider encore.
    let poste = async |held: &mut RadioDbContext| {
        let row = held.query::<Clock>().filter("`Id` = ?", params![plain]);
        row.update("`Name` = 'Journée (poste)'", params![]).await.unwrap();
        let mut condition = ClockSlot {
            clock_id: plain,
            position: 2,
            kind: ClockSlotKind::Condition,
            label: Some("Selon l'heure".into()),
            branches: vec![ClockSlotBranch {
                days_mask: 127,
                to_minute: 1440,
                ..Default::default()
            }],
            ..Default::default()
        };
        held.add(&mut condition).await.unwrap();
    };
    // Le poste ancien reecrit JOUR (par son code) : il attend le verrou de la ligne.
    let old = svc.clone();
    let rewritten = clock(id, "JOUR", "Réécrite", vec![fill(0, "Musique", source(music))]);
    let rewrite = async move { old.save_clock(&rewritten, Some("1.29")).await };
    let ((), rewrite) = while_held(&base.db, poste, rewrite).await;
    assert_eq!(refused(rewrite), TOO_OLD_POSTE);
    let kept = svc.clocks(id).await.unwrap();
    let [day] = &kept[..] else { panic!("une seule horloge attendue") };
    assert_eq!((day.name.as_str(), day.slots.len()), ("Journée (poste)", 3), "rien n'a été écrasé");
    assert_eq!(day.slots[2].kind, ClockSlotKind::Condition);
    // Sans condition en base, la meme reecriture passe ; le serveur lui-meme (aucune garde) aussi.
    let alone = |id_clock, name| ClockDto {
        id: id_clock,
        ..clock(id, "JOUR", name, vec![fill(0, "Musique", source(music))])
    };
    svc.save_clock(&alone(day.id, "Serveur"), None).await.unwrap();
    let saved = svc.save_clock(&alone(0, "Réécrite"), Some("1.29")).await.unwrap();
    assert_eq!(saved.name, "Réécrite");
    base.drop().await;
}
