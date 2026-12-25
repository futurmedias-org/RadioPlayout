//! Porte de `ClockConditionServiceTests.cs` : creneau d'horloge « Condition » (contrat 1.30, complement ADR-0011 du 2026-11-11) cote referentiel, sur SQLite. Les cas
//! s'enregistrent et se relisent dans l'ordre, « Sinon » est ajoute s'il manque, une condition invalide est refusee sans rien ecrire, un appelant de moins de 1.30 ne peut
//! pas ecraser une horloge qui en contient une, et la table des cas existe sur une base d'avant.

use radio_contracts::clock_conditions::{self, TOO_OLD_POSTE};
use radio_contracts::{ClockDto, ClockSlotBranchDto, ClockSlotDto, ClockSlotKind, ItemKind, PickSourceDto, sync_domains};
use radio_server_core::administration::StationAdminService;
use radio_server_core::scheduling::SchedulingService;
use radio_server_data::{Clock, ClockSlot, ClockSlotBranch, params, sync_versions};

use super::library_station::{add_category_of, add_station_named, clock, fill, marker, slot, source};
use crate::common::{TestDatabase, invalid, item, refused, sql};

const WEEK_DAYS: i32 = 0b0111110;
const FRIDAY: i32 = 1 << 5;

struct Station {
    base: TestDatabase,
    svc: SchedulingService,
    id: i32,
    music: i32,
    jingle: i64,
}

impl Station {
    async fn new() -> Self {
        let base = TestDatabase::new().await;
        let id = add_station_named(&base.db, "RADIO", "Ma radio").await;
        let music = add_category_of(&base.db, id, "MUS", ItemKind::Music).await;
        let jingles = add_category_of(&base.db, id, "JIN", ItemKind::Jingle).await;
        let mut jingle = item(id, "", "Jingle matin", "/j/0.wav");
        (jingle.category_id, jingle.kind, jingle.duration_ms) = (Some(jingles), ItemKind::Jingle, 8000);
        base.db.context().add(&mut jingle).await.unwrap();
        Station {
            svc: SchedulingService::new(base.db.clone()),
            base,
            id,
            music,
            jingle: jingle.id,
        }
    }

    fn morning(&self) -> ClockSlotBranchDto {
        ClockSlotBranchDto {
            kind: Some(ClockSlotKind::Item),
            media_item_id: Some(self.jingle),
            label: Some("Matin".into()),
            ..case(WEEK_DAYS, 6 * 60 + 30, 9 * 60 + 15)
        }
    }

    fn friday_night(&self) -> ClockSlotBranchDto {
        ClockSlotBranchDto {
            kind: Some(ClockSlotKind::Pick),
            source: Some(source(self.music)),
            ..case(FRIDAY, 23 * 60, 2 * 60)
        }
    }

    fn music(&self, position: i32) -> ClockSlotDto {
        fill(position, "Musique", source(self.music))
    }

    fn clock(&self, code: &str, slots: Vec<ClockSlotDto>) -> ClockDto {
        clock(self.id, code, &format!("Horloge {code}"), slots)
    }

    async fn save(&self, dto: &ClockDto) -> ClockDto {
        self.svc.save_clock(dto, None).await.unwrap()
    }

    async fn clocks(&self) -> Vec<ClockDto> {
        self.svc.clocks(self.id).await.unwrap()
    }

    async fn branch_rows(&self) -> i64 {
        self.base.db.context().query::<ClockSlotBranch>().count().await.unwrap()
    }

    async fn clocks_version(&self) -> i64 {
        sync_versions::read(&mut self.base.db.context(), self.id).await.unwrap()[sync_domains::CLOCKS]
    }
}

fn case(days_mask: i32, from_minute: i32, to_minute: i32) -> ClockSlotBranchDto {
    ClockSlotBranchDto {
        days_mask,
        from_minute,
        to_minute,
        ..Default::default()
    }
}

fn otherwise() -> ClockSlotBranchDto {
    clock_conditions::otherwise(None, None, None, None)
}

fn otherwise_item(media_item_id: Option<i64>) -> ClockSlotBranchDto {
    clock_conditions::otherwise(Some(ClockSlotKind::Item), media_item_id, None, None)
}

fn condition(position: i32, branches: Vec<ClockSlotBranchDto>) -> ClockSlotDto {
    ClockSlotDto {
        offset_ms: 30 * 60_000,
        timing: 2,
        branches: Some(branches),
        ..slot(position, ClockSlotKind::Condition, "Selon l'heure")
    }
}

fn hard_marker() -> ClockSlotDto {
    marker(0, 0, 1)
}

/// L'horloge avec d'autres creneaux.
fn with_slots(clock: &ClockDto, slots: Vec<ClockSlotDto>) -> ClockDto {
    ClockDto { slots, ..clock.clone() }
}

fn with_branches(slot: &ClockSlotDto, branches: Option<Vec<ClockSlotBranchDto>>) -> ClockSlotDto {
    ClockSlotDto { branches, ..slot.clone() }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_condition_slot_is_saved_and_read_back_with_its_cases_in_order_and_otherwise_added() {
    let st = Station::new().await;
    // Envoye sans « Sinon », la fin du premier cas saisie 00:00, et des champs du creneau qui ne le concernent pas.
    let late = |to_minute| ClockSlotBranchDto {
        from_minute: 22 * 60,
        to_minute,
        ..st.morning()
    };
    let sent = ClockSlotDto {
        media_item_id: Some(987_654),
        music_template_id: Some(12),
        source: source(st.music),
        fill_until_ms: Some(60_000),
        max_items: Some(3),
        block: 4,
        log_list_id: Some(7),
        duration_ms: Some(5000),
        ..condition(1, vec![late(0), st.friday_night()])
    };
    let saved = st.save(&st.clock("JOUR", vec![hard_marker(), sent, st.music(2)])).await;

    let slot = &saved.slots[1];
    let expected = ClockSlotDto {
        id: slot.id,
        block: 1,
        ..condition(1, vec![late(1440), st.friday_night(), otherwise()])
    };
    // Le creneau garde sa place, son heure et son libelle ; le contenu est dans les cas, jamais sur le creneau.
    assert_eq!(slot, &expected);
    assert!(
        saved.slots[0].branches.is_none() && saved.slots[2].branches.is_none(),
        "seul un créneau Condition porte des cas"
    );

    // Relu par la lecture des horloges (celle de l'API) : memes cas, meme ordre.
    let read = st.clocks().await;
    assert_eq!(read.len(), 1);
    let kinds: Vec<_> = read[0].slots.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [ClockSlotKind::Marker, ClockSlotKind::Condition, ClockSlotKind::Fill]);
    assert_eq!(&read[0].slots[1], slot);

    let mut db = st.base.db.context();
    let rows = db.query::<ClockSlotBranch>().order_by("`Position`").to_list().await.unwrap();
    let stored: Vec<_> = rows
        .iter()
        .map(|b| (b.clock_slot_id, b.position, b.days_mask, b.from_minute, b.to_minute, b.kind))
        .collect();
    let expected = [
        (slot.id, 0, WEEK_DAYS, 22 * 60, 1440, Some(ClockSlotKind::Item)),
        (slot.id, 1, FRIDAY, 23 * 60, 2 * 60, Some(ClockSlotKind::Pick)),
        (slot.id, 2, 127, 0, 1440, None),
    ];
    assert_eq!(stored, expected);
    let contents: Vec<_> = rows.iter().map(|b| (b.media_item_id, b.source.category_id)).collect();
    assert_eq!(contents, [(Some(st.jingle), None), (None, Some(st.music)), (None, None)]);
    let row = db
        .query::<ClockSlot>()
        .filter("`Id` = ?", params![slot.id])
        .first()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        row.media_item_id, None,
        "un contrôle de référence ne doit rien trouver sur le créneau lui-même"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slot_read_through_any_query_comes_with_its_cases() {
    let st = Station::new().await;
    let saved = st
        .save(&st.clock("JOUR", vec![condition(0, vec![st.morning(), st.friday_night()])]))
        .await;
    let mut db = st.base.db.context();
    // Aucune demande des cas dans ces requetes : c'est le modele qui les charge.
    let row = db.query::<ClockSlot>().filter("`Id` = ?", params![saved.slots[0].id]);
    let row = row.first().await.unwrap().unwrap();
    let mut positions: Vec<i32> = row.branches.iter().map(|b| b.position).collect();
    positions.sort_unstable();
    assert_eq!(positions, [0, 1, 2]);
    let clock = db.query::<Clock>().include().filter("`StationId` = ?", params![st.id]);
    let clock = clock.first().await.unwrap().unwrap();
    assert_eq!(clock.slots.len(), 1);
    let mut branches = clock.slots[0].branches.clone();
    branches.sort_by_key(|b| b.position);
    let empty: Vec<bool> = branches.iter().map(|b| b.source.is_empty()).collect();
    assert_eq!(empty, [true, false, true], "la source d'un cas sans source se lit vide");
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_again_replaces_the_cases_and_deleting_the_clock_leaves_no_row() {
    let st = Station::new().await;
    let cases = condition(1, vec![st.morning(), st.friday_night()]);
    let first = st.save(&st.clock("JOUR", vec![hard_marker(), cases, st.music(2)])).await;
    assert_eq!(st.branch_rows().await, 3);

    // Un cas retire, « Sinon » change de contenu : les anciennes lignes partent, aucune ne reste orpheline.
    let [marker, cases, music] = <[ClockSlotDto; 3]>::try_from(first.slots.clone()).unwrap();
    let fewer = vec![st.friday_night(), otherwise_item(Some(st.jingle))];
    let slots = vec![marker, with_branches(&cases, Some(fewer.clone())), music];
    let second = st.save(&with_slots(&first, slots)).await;
    assert_eq!(second.id, first.id);
    assert_eq!(second.slots[1].branches, Some(fewer));
    assert_eq!(st.branch_rows().await, 2);

    // Le creneau change de nature : ses cas partent avec lui.
    let slots = vec![second.slots[0].clone(), second.slots[2].clone()];
    let third = st.save(&with_slots(&second, slots)).await;
    assert_eq!(third.slots.len(), 2);
    assert_eq!(st.branch_rows().await, 0);

    let slots = vec![third.slots[0].clone(), condition(1, vec![st.morning()]), third.slots[1].clone()];
    st.save(&with_slots(&third, slots)).await;
    assert_eq!(st.branch_rows().await, 2);
    assert!(st.svc.delete_clock(st.id, first.id).await.unwrap());
    assert_eq!(st.branch_rows().await, 0, "les cas suivent leur créneau, qui suit son horloge");
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_the_station_removes_the_cases_of_its_clocks() {
    let st = Station::new().await;
    st.save(&st.clock("JOUR", vec![condition(0, vec![st.morning(), st.friday_night()])]))
        .await;
    assert_eq!(st.branch_rows().await, 3);
    StationAdminService::new(&st.base.db).delete("RADIO").await.unwrap();
    assert_eq!(st.branch_rows().await, 0);
    assert_eq!(st.base.db.context().query::<ClockSlot>().count().await.unwrap(), 0);
}

/// Un cas correct, sans contenu, de 01:00 a 02:00 en semaine.
fn valid() -> ClockSlotBranchDto {
    case(WEEK_DAYS, 60, 120)
}

fn with_kind(kind: ClockSlotKind) -> ClockSlotBranchDto {
    ClockSlotBranchDto {
        kind: Some(kind),
        ..valid()
    }
}

fn invalid_cases() -> Vec<(&'static str, Vec<ClockSlotBranchDto>, &'static str)> {
    let bounds = "cas 1 : les heures vont de 00:00 à minuit";
    let empty_pick = ClockSlotBranchDto {
        source: Some(PickSourceDto::default()),
        ..with_kind(ClockSlotKind::Pick)
    };
    vec![
        ("sans cas", vec![], "aucun cas"),
        ("aucun jour", vec![case(0, 60, 120)], "cas 1 : cochez au moins un jour"),
        ("jours hors bornes", vec![case(128, 60, 120)], "cas 1 : jours invalides"),
        (
            "fin egale au debut",
            vec![valid(), case(WEEK_DAYS, 300, 300)],
            "cas 2 : la fin doit différer du début",
        ),
        ("debut negatif", vec![case(WEEK_DAYS, -1, 120)], bounds),
        ("debut a minuit du soir", vec![case(WEEK_DAYS, 1440, 120)], bounds),
        ("fin apres minuit", vec![case(WEEK_DAYS, 60, 1441)], bounds),
        (
            "toujours vrai ailleurs qu'en dernier",
            vec![otherwise(), valid()],
            "cas 1 : un cas valable tous les jours, toute la journée",
        ),
        (
            "element fixe sans element",
            vec![with_kind(ClockSlotKind::Item)],
            "cas 1 : choisissez un élément",
        ),
        ("titre tire sans source", vec![empty_pick], "cas 1 : choisissez une catégorie"),
        (
            "contenu d'une autre nature",
            vec![with_kind(ClockSlotKind::Fill)],
            "cas 1 : contenu non pris en charge",
        ),
        (
            "sinon sans element",
            vec![valid(), otherwise_item(None)],
            "cas « Sinon » : choisissez un élément",
        ),
        (
            "trop de cas",
            (0..12).map(|i| case(WEEK_DAYS, i * 60, i * 60 + 30)).collect(),
            "12 cas au plus",
        ),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_condition_is_refused_with_its_slot_and_case_and_nothing_is_written() {
    for (what, branches, reason) in invalid_cases() {
        let st = Station::new().await;
        let bad = condition(1, branches);
        let refusal = st
            .svc
            .save_clock(&st.clock("JOUR", vec![hard_marker(), bad.clone(), st.music(2)]), None)
            .await;
        let refusal = invalid(refusal);
        assert!(
            refusal.starts_with("Créneau 2 (condition), ") && refusal.contains(reason),
            "{what} : {refusal}"
        );
        assert!(st.clocks().await.is_empty(), "un refus n'enregistre rien");
        assert_eq!(st.branch_rows().await, 0);

        // Sur une horloge qui existe : elle reste telle qu'elle etait.
        let good = condition(1, vec![st.morning()]);
        let existing = st.save(&st.clock("JOUR", vec![hard_marker(), good, st.music(2)])).await;
        let renamed = ClockDto {
            name: "Renommée".into(),
            ..with_slots(&existing, vec![existing.slots[0].clone(), bad, existing.slots[2].clone()])
        };
        invalid(st.svc.save_clock(&renamed, None).await);
        let kept = st.clocks().await.remove(0);
        assert_eq!(kept.name, existing.name, "{what}");
        assert_eq!(kept.slots[1].branches, existing.slots[1].branches, "{what}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_caller_below_1_30_can_neither_overwrite_nor_create_a_clock_with_a_condition() {
    let st = Station::new().await;
    let cases = condition(1, vec![st.morning(), st.friday_night()]);
    let with_condition = st.save(&st.clock("JOUR", vec![hard_marker(), cases, st.music(2)])).await;
    let plain = st.save(&st.clock("NUIT", vec![hard_marker(), st.music(1)])).await;
    let renamed = |clock: &ClockDto, name: &str| ClockDto {
        name: name.into(),
        ..clock.clone()
    };

    // Ce qu'un poste 1.29 renvoie apres une retouche : le creneau sans ses cas, ou change en une nature qu'il connait.
    let [marker, cases, music] = <[ClockSlotDto; 3]>::try_from(with_condition.slots.clone()).unwrap();
    let touched = |slots| renamed(&with_slots(&with_condition, slots), "Retouchée");
    let without_cases = touched(vec![marker.clone(), with_branches(&cases, None), music.clone()]);
    let pick = ClockSlotDto {
        kind: ClockSlotKind::Pick,
        source: source(st.music),
        ..with_branches(&cases, None)
    };
    let as_pick = touched(vec![marker.clone(), pick, music.clone()]);
    let removed = touched(vec![marker, music]);
    let duplicate = ClockDto {
        id: 0,
        code: "COPIE".into(),
        ..without_cases.clone()
    };
    let by_code = ClockDto { id: 0, ..removed.clone() }; // le meme code : la meme horloge
    let attempts = [
        (without_cases, "sans ses cas"),
        (as_pick, "changé en titre tiré"),
        (removed, "créneau retiré"),
        (duplicate, "dupliquée"),
        (by_code, "retrouvée par son code"),
    ];
    for (attempt, why) in &attempts {
        for contract in ["1.29", "1.28", "1.0", "", "illisible"] {
            let refusal = refused(st.svc.save_clock(attempt, Some(contract)).await);
            assert_eq!(refusal, TOO_OLD_POSTE, "{why}, contrat « {contract} »");
        }
    }
    let clocks = st.clocks().await;
    let names: Vec<_> = clocks.iter().map(|c| (c.code.as_str(), &c.name)).collect();
    assert_eq!(names, [("JOUR", &with_condition.name), ("NUIT", &plain.name)]);
    assert_eq!(clocks[0].slots[1].branches, with_condition.slots[1].branches, "rien n'a été écrit");
    assert_eq!(st.branch_rows().await, 3);

    // Le meme poste enregistre toujours une horloge sans condition, et peut supprimer celle qui en a une.
    let soft = st.svc.save_clock(&renamed(&plain, "Nuit douce"), Some("1.29")).await.unwrap();
    assert_eq!(soft.name, "Nuit douce");
    let evening = st.clock("SOIR", vec![hard_marker(), st.music(1)]);
    assert!(st.svc.save_clock(&evening, Some("1.29")).await.unwrap().id > 0);
    // Un poste a jour, et le serveur lui-meme (aucun contrat annonce), ecrivent la condition.
    let current = st.svc.save_clock(&renamed(&with_condition, "À jour"), Some("1.30")).await.unwrap();
    assert_eq!(current.name, "À jour");
    let server = st.save(&renamed(&with_condition, "Serveur")).await;
    assert_eq!(server.slots[1].branches.as_ref().unwrap().len(), 3);
    assert!(st.svc.delete_clock(st.id, with_condition.id).await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_only_a_case_tells_the_posts_to_read_their_clocks_again() {
    let st = Station::new().await;
    let saved = st.save(&st.clock("JOUR", vec![condition(0, vec![st.morning()])])).await;
    let before = st.clocks_version().await;
    let later = ClockSlotBranchDto {
        to_minute: 10 * 60,
        ..st.morning()
    };
    st.save(&with_slots(&saved, vec![with_branches(&saved.slots[0], Some(vec![later]))]))
        .await;
    assert!(st.clocks_version().await > before);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_sqlite_database_from_before_1_30_gets_the_table_of_cases() {
    let st = Station::new().await;
    // Une base SQLite d'avant : sans la table. `initialize_schema` la complete, autant de fois qu'on l'appelle.
    sql(&st.base.db, "DROP TABLE \"ClockSlotBranches\"").await;
    st.base.db.initialize_schema().await.unwrap();
    st.base.db.initialize_schema().await.unwrap();
    let saved = st
        .save(&st.clock("JOUR", vec![condition(0, vec![st.morning(), st.friday_night()])]))
        .await;
    let read = st.clocks().await;
    assert_eq!(read[0].slots[0].branches, saved.slots[0].branches);
    assert_eq!(read[0].slots[0].branches.as_ref().unwrap().len(), 3);
    assert!(st.svc.delete_clock(st.id, saved.id).await.unwrap());
    assert_eq!(st.branch_rows().await, 0, "la clé étrangère en cascade est là aussi");
}
