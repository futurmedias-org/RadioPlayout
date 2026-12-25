//! Porte de `ClockLockMariaDbTests.cs` : deux postes sur la meme horloge, ou un enregistrement et la suppression d'une liste d'ecran, sur MariaDB. Les deux prennent la ligne
//! de l'horloge d'abord : l'un attend l'autre, jamais d'interblocage, et la condition du poste n'est pas ecrasee. Le C# arretait un poste sur une commande ; ici sa
//! transaction est tenue ouverte ([`while_held`]).

use radio_contracts::clock_conditions::{self, TOO_OLD_POSTE};
use radio_contracts::{ClockDto, ClockSlotDto, ClockSlotKind, ItemKind, LogListDto, contract_version};
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::scheduling_service::save_clock;
use radio_server_data::{RadioDb, RadioDbContext};

use super::library_station::{add_category_of, add_station_named, clock, fill, marker, slot, source, while_held};
use crate::common::{item, maria, refused};

struct Station {
    id: i32,
    music: i32,
    svc: SchedulingService,
}

impl Station {
    async fn new(db: &RadioDb) -> Self {
        let id = add_station_named(db, "RADIO", "Verrous").await;
        let music = add_category_of(db, id, "MUS", ItemKind::Music).await;
        let svc = SchedulingService::new(db.clone());
        Station { id, music, svc }
    }

    fn fill(&self, position: i32) -> ClockSlotDto {
        fill(position, "Musique", source(self.music))
    }

    /// JOUR, « Journée » : un repere et un remplissage.
    async fn day_clock(&self) -> ClockDto {
        let slots = vec![marker(0, 0, 1), self.fill(1)];
        self.svc.save_clock(&clock(self.id, "JOUR", "Journée", slots), None).await.unwrap()
    }
}

/// L'enregistrement d'un poste a jour, dans la transaction tenue.
async fn renamed(held: &mut RadioDbContext, clock: &ClockDto, slots: Vec<ClockSlotDto>) -> ClockDto {
    let dto = ClockDto {
        name: "Renommée".into(),
        slots,
        ..clock.clone()
    };
    save_clock(held, &dto, Some(&contract_version::full())).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn two_postes_saving_the_same_clock_wait_for_each_other_without_deadlock_on_mariadb() {
    let Some(base) = maria().await else { return };
    let st = Station::new(&base.db).await;
    let mut jingle = item(st.id, "", "Jingle", "/lk/jingle.wav");
    jingle.kind = ItemKind::Jingle;
    base.db.context().add(&mut jingle).await.unwrap();
    let plain = st.day_clock().await;

    // Le poste (contrat a jour) renomme JOUR et lui ajoute une condition ; un poste ancien reecrit JOUR (par son code) avant qu'il ait valide.
    let always = clock_conditions::otherwise(Some(ClockSlotKind::Item), Some(jingle.id), None, None);
    let condition = ClockSlotDto {
        branches: Some(vec![always]),
        ..slot(2, ClockSlotKind::Condition, "Selon l'heure")
    };
    let slots = vec![marker(0, 0, 1), st.fill(1), condition];
    let rewritten = clock(st.id, "JOUR", "Réécrite", vec![st.fill(0)]);
    let svc = st.svc.clone();
    let old = async move { svc.save_clock(&rewritten, Some("1.29")).await };
    let (saved, old) = while_held(&base.db, async |held: &mut RadioDbContext| renamed(held, &plain, slots).await, old).await;

    assert_eq!(saved.name, "Renommée");
    assert_eq!(refused(old), TOO_OLD_POSTE);
    let kept = st.svc.clocks(st.id).await.unwrap();
    assert_eq!(kept, [saved], "la condition du poste n'est pas écrasée");
    assert_eq!(kept[0].slots[2].kind, ClockSlotKind::Condition);
    base.drop().await;
}

/// La suppression d'une liste d'ecran efface des creneaux de toutes les horloges de la station puis met a jour leur ligne (liste ramenee a la principale) : elle prend les
/// lignes des horloges d'abord et attend l'enregistrement en cours au lieu de s'interbloquer avec lui.
#[tokio::test(flavor = "multi_thread")]
async fn saving_a_clock_and_deleting_a_screen_list_wait_for_each_other_without_deadlock_on_mariadb() {
    let Some(base) = maria().await else { return };
    let st = Station::new(&base.db).await;
    let list = LogListDto {
        station_id: st.id,
        code: "ECR".into(),
        name: "Écran".into(),
        target_ms: Some(180_000),
        ..Default::default()
    };
    let list = st.svc.save_list(&list).await.unwrap().id;
    let plain = st.day_clock().await;
    let screen = ClockDto {
        log_list_id: list,
        ..clock(st.id, "ECRAN", "Écran", vec![st.fill(0)])
    };
    st.svc.save_clock(&screen, None).await.unwrap();

    // Un poste enregistre JOUR (creneaux dans l'autre ordre) ; pendant ce temps, la liste d'ecran est supprimee.
    let slots = vec![st.fill(0), marker(1, 0, 1)];
    let (svc, id) = (st.svc.clone(), st.id);
    let delete = async move { svc.delete_list(id, list).await };
    let (saved, deleted) = while_held(
        &base.db,
        async |held: &mut RadioDbContext| renamed(held, &plain, slots).await,
        delete,
    )
    .await;

    assert_eq!(saved.name, "Renommée");
    assert!(deleted.unwrap());
    let mut clocks = st.svc.clocks(st.id).await.unwrap();
    clocks.sort_by(|a, b| b.code.cmp(&a.code));
    let kept: Vec<_> = clocks.iter().map(|c| (c.code.as_str(), c.name.as_str(), c.log_list_id)).collect();
    assert_eq!(kept, [("JOUR", "Renommée", 0), ("ECRAN", "Écran", 0)]);
    let kinds: Vec<_> = clocks[0].slots.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [ClockSlotKind::Fill, ClockSlotKind::Marker]);
    base.drop().await;
}
