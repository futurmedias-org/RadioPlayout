//! Creneau « Condition » par l'API (contrat 1.30), et les postes d'avant : portage de `Api/ClockConditionApiTests.cs`.

use radio_contracts::{
    ClockDto, ClockSlotBranchDto, ClockSlotDto, ClockSlotKind, DateTime, clock_conditions as conditions, contract_version,
};
use radio_server_data::{ClockSlotBranch, LogList};
use serde_json::{Value, json};

use crate::common::Http;
use crate::common::wire::Answer;
use crate::library_station::{LibraryStation, clock, fill, hours, marker, slot, source};
use crate::{Desk, MAIN, S, at, body};

const WEEK_DAYS: i32 = 0b011_1110;
const FRIDAY: i32 = 5;

struct World {
    st: LibraryStation,
    desk: Desk,
    prog: Http,
}

impl World {
    async fn new() -> Self {
        let st = LibraryStation::with_screens().await;
        let desk = Desk::start(st.db()).await;
        let prog = desk.login("prog").await;
        World { st, desk, prog }
    }

    /// Un poste d'un contrat anterieur : memes droits, autre en-tete, JSON ecrit a la main comme il l'enverrait.
    fn old(&self) -> Http {
        self.prog.with("X-Radio-Contract", "1.29")
    }

    fn morning(&self) -> ClockSlotBranchDto {
        ClockSlotBranchDto {
            days_mask: WEEK_DAYS,
            from_minute: 6 * 60 + 30,
            to_minute: 9 * 60 + 15,
            kind: Some(ClockSlotKind::Item),
            media_item_id: Some(self.st.jingle),
            label: Some("Matin".into()),
            ..Default::default()
        }
    }

    fn clock(&self, code: &str, branches: Vec<ClockSlotBranchDto>) -> ClockDto {
        let condition = ClockSlotDto {
            offset_ms: 30 * 60_000,
            timing: 2,
            branches: Some(branches),
            ..slot(1, ClockSlotKind::Condition, "Selon l'heure")
        };
        let slots = vec![marker(0, 0, 1), condition, fill(2, "Musique", source(self.st.music))];
        clock(0, code, &format!("Horloge {code}"), slots)
    }

    async fn save(&self, clock: &ClockDto) -> Answer {
        self.prog.put(&format!("{S}/clocks"), body(clock)).await
    }

    async fn clocks(&self) -> Vec<ClockDto> {
        self.prog.get(&format!("{S}/clocks")).await.dto()
    }

    async fn named(&self, code: &str) -> ClockDto {
        self.clocks().await.into_iter().find(|c| c.code == code).expect("horloge absente")
    }

    async fn branch_rows(&self) -> i64 {
        self.st.context().query::<ClockSlotBranch>().count().await.unwrap()
    }
}

/// Un creneau comme l'ecrit un poste 1.29.
fn old_slot(position: i32, kind: i32, offset_ms: i32, timing: i32, category: Option<i32>) -> Value {
    json!({ "id": 0, "position": position, "kind": kind, "label": null, "offsetMs": offset_ms, "timing": timing, "mediaItemId": null,
        "musicTemplateId": null, "source": { "categoryId": category }, "fillUntilMs": null, "maxItems": null, "block": 1 })
}

fn raw<'a>(clocks: &'a Value, code: &str) -> &'a Value {
    clocks
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["code"] == code)
        .expect("horloge absente")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_condition_slot_is_saved_and_read_back_through_the_api() {
    let w = World::new().await;
    let night = ClockSlotBranchDto {
        days_mask: 1 << FRIDAY,
        from_minute: 23 * 60,
        to_minute: 2 * 60,
        kind: Some(ClockSlotKind::Pick),
        source: Some(source(w.st.music)),
        ..Default::default()
    };
    let saved: ClockDto = w.save(&w.clock("JOUR", vec![w.morning(), night])).await.dto();
    let branches = saved.slots[1].branches.as_ref().unwrap();
    assert_eq!(branches.len(), 3, "« Sinon » est ajoute par le serveur");
    assert_eq!(branches[2], conditions::otherwise(None, None, None, None));

    let read = w.named("JOUR").await;
    assert_eq!(read.slots[1].kind, ClockSlotKind::Condition);
    assert_eq!(read.slots[1].branches, saved.slots[1].branches);
    assert_eq!(read.slots[0].branches, None);

    // Sur le fil : la nature voyage en nombre, les cas dans « branches », jours et minutes en entiers.
    let http = w.prog.with("X-Radio-Contract", &contract_version::full());
    let all = http.get(&format!("{S}/clocks")).await.json();
    let slot = &raw(&all, "JOUR")["slots"][1];
    assert_eq!(slot["kind"], 9);
    let first = &slot["branches"][0];
    for (field, expected) in [
        ("daysMask", json!(WEEK_DAYS)),
        ("fromMinute", json!(390)),
        ("toMinute", json!(555)),
        ("kind", json!(1)),
        ("mediaItemId", json!(w.st.jingle)),
        ("label", json!("Matin")),
    ] {
        assert_eq!(first[field], expected, "{field}");
    }
    let nothing = slot["branches"][2].as_object().unwrap();
    assert_eq!(nothing.get("kind"), Some(&Value::Null), "« rien »");
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_condition_without_cases_or_with_an_invalid_case_is_refused_with_400() {
    let w = World::new().await;
    let none = w.save(&w.clock("JOUR", vec![])).await.refusal(400);
    assert_eq!(none.error, "requête invalide");
    assert!(none.detail.unwrap().starts_with("Créneau 2 (condition), aucun cas"));

    let empty = ClockSlotBranchDto {
        from_minute: 300,
        to_minute: 300,
        ..w.morning()
    };
    let no_day = ClockSlotBranchDto {
        days_mask: 0,
        ..w.morning()
    };
    for (branch, reason) in [
        (empty, "Créneau 2 (condition), cas 1 : la fin doit différer du début."),
        (no_day, "Créneau 2 (condition), cas 1 : cochez au moins un jour."),
    ] {
        let refused = w.save(&w.clock("JOUR", vec![branch])).await.refusal(400);
        assert_eq!(refused.detail.as_deref(), Some(reason));
    }
    assert!(w.clocks().await.iter().all(|c| c.code != "JOUR"), "un refus n'enregistre rien");
    assert_eq!(w.branch_rows().await, 0);
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_condition_in_the_clock_of_a_screen_is_refused_with_400() {
    let w = World::new().await;
    // L'heure d'un ecran passe a la minute d'insertion de sa liste, la condition y serait jugee au debut de l'heure.
    let mut list = LogList {
        station_id: w.st.id,
        code: "ECR45".into(),
        name: "Écran de 45".into(),
        insert_offset_min: Some(45),
        target_ms: Some(180_000),
        ..Default::default()
    };
    w.st.context().add(&mut list).await.unwrap();
    let screen = ClockDto {
        log_list_id: list.id,
        ..w.clock("ECRAN45", vec![w.morning()])
    };
    let refused = w.save(&screen).await.refusal(400);
    assert_eq!(refused.detail, Some(format!("{} (créneau 2)", conditions::MAIN_LIST_ONLY)));
    let problem = conditions::list_problem(list.id, &screen.slots);
    assert_eq!(
        problem,
        Some(conditions::MAIN_LIST_ONLY),
        "le poste dit la meme chose avant d'envoyer"
    );
    assert_eq!(conditions::list_problem(MAIN, &screen.slots), None);

    // Une horloge d'ecran deja enregistree ne recoit pas de condition non plus.
    let mut simple = screen.clone();
    simple.slots.remove(1);
    let simple: ClockDto = w.save(&simple).await.dto();
    w.save(&ClockDto { id: simple.id, ..screen }).await.refusal(400);
    assert_eq!(w.branch_rows().await, 0, "un refus n'enregistre rien");
    // La meme horloge dans la liste principale passe.
    let main: ClockDto = w.save(&w.clock("JOUR", vec![w.morning()])).await.dto();
    assert_eq!(main.slots[1].branches.as_ref().map(Vec::len), Some(2));
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_post_below_1_30_reads_the_clock_but_cannot_overwrite_it_and_nothing_is_written() {
    let w = World::new().await;
    let saved: ClockDto = w.save(&w.clock("JOUR", vec![w.morning()])).await.dto();
    let old = w.old();

    // Il lit l'horloge : le creneau est la, de nature 9 ; il ignore « branches ».
    let list = old.get(&format!("{S}/clocks")).await.json();
    assert_eq!(raw(&list, "JOUR")["slots"][1]["kind"], 9);

    // Il la renvoie comme il la connait : le creneau sans ses cas (ou change en une nature qu'il connait, ou retire).
    let music = Some(w.st.music);
    let top = old_slot(0, 3, 0, 1, None);
    let without_cases = old_slot(1, 9, 30 * 60_000, 2, None);
    let end = old_slot(2, 4, 0, 0, music);
    for (what, id, code, slots) in [
        (
            "sans ses cas",
            saved.id,
            "JOUR",
            vec![top.clone(), without_cases.clone(), end.clone()],
        ),
        (
            "changé en titre tiré",
            saved.id,
            "JOUR",
            vec![top.clone(), old_slot(1, 0, 0, 0, music), end.clone()],
        ),
        ("créneau retiré", saved.id, "JOUR", vec![top.clone(), old_slot(1, 4, 0, 0, music)]),
        ("dupliquée", 0, "COPIE", vec![top, without_cases, end]),
    ] {
        let clock = json!({ "id": id, "stationId": 0, "code": code, "name": "Retouchée par un ancien poste", "color": null, "notes": null,
            "slots": slots, "logListId": 0 });
        let refused = old.put(&format!("{S}/clocks"), clock).await;
        assert_eq!(refused.status, 409, "{what}");
        let refused = refused.refusal(409);
        let refused = (refused.error.as_str(), refused.detail.as_deref());
        assert_eq!(refused, ("opération refusée", Some(conditions::TOO_OLD_POSTE)), "{what}");
    }
    assert!(w.clocks().await.iter().all(|c| c.code != "COPIE"));
    let kept = w.named("JOUR").await;
    assert_eq!((kept.id, &kept.name), (saved.id, &saved.name));
    let kinds: Vec<ClockSlotKind> = kept.slots.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [ClockSlotKind::Marker, ClockSlotKind::Condition, ClockSlotKind::Fill]);
    assert_eq!(kept.slots[1].branches, saved.slots[1].branches, "la base n'a pas bouge");
    assert_eq!(w.branch_rows().await, 2);
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_post_below_1_30_still_does_everything_else() {
    let w = World::new().await;
    let conditional: ClockDto = w.save(&w.clock("JOUR", vec![w.morning()])).await.dto();
    let old = w.old();

    // Une horloge sans condition : il la cree et la modifie comme avant.
    let night = |id: i32, name: &str| {
        let slots = [old_slot(0, 3, 0, 1, None), old_slot(1, 4, 0, 0, Some(w.st.music))];
        json!({ "id": id, "stationId": 0, "code": "NUIT", "name": name, "slots": slots, "logListId": 0 })
    };
    let created: ClockDto = old.put(&format!("{S}/clocks"), night(0, "Nuit")).await.dto();
    let renamed: ClockDto = old.put(&format!("{S}/clocks"), night(created.id, "Nuit douce")).await.dto();
    assert_eq!(renamed.id, created.id);
    assert_eq!(w.named("NUIT").await.name, "Nuit douce");

    // La grille, la generation et le log : l'horloge a condition s'affecte et se genere, ses lignes sont des lignes ordinaires.
    let monday = DateTime::utc(2026, 11, 9, 6, 0, 0); // lundi 07:00 a Paris
    let cell = json!([{ "dayOfWeek": 1, "hour": 7, "clockId": conditional.id, "rotation": "default", "logListId": 0 }]);
    let grid = old.put(&format!("{S}/grid"), cell).await;
    assert_eq!(grid.status, 200, "{}", grid.text());
    let (from, to) = (at(monday), at(monday + hours(1)));
    let request = json!({ "fromUtc": from, "toUtc": to, "overwrite": true, "seed": 3, "logListId": 0, "allLists": false });
    let generated = old.post(&format!("{S}/log/generate"), request).await;
    assert_eq!(generated.status, 200, "{}", generated.text());
    let log = old
        .get(&format!("{S}/log/hours?from={from}&to={to}&entries=true&list=0"))
        .await
        .json();
    assert_eq!(log.as_array().unwrap().len(), 1);
    assert!(log[0]["entries"].as_array().unwrap().len() > 5);

    // Il peut supprimer l'horloge a condition : un geste explicite, pas un ecrasement.
    assert_eq!(old.delete(&format!("{S}/clocks/{}", conditional.id)).await.status, 200);
    assert_eq!(w.branch_rows().await, 0);
    w.desk.stop().await;
}
