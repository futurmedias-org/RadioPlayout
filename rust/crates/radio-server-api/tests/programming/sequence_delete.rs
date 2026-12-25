//! `DELETE S/templates/{id}` et ce qui bloque une suppression (contrat 1.28) : portage de `Api/SequenceDeleteApiTests.cs`.

use radio_contracts::{
    ClockDto, ClockSlotDto, ClockSlotKind, DateTime, GenerationReportDto, GridAssignmentDto, GridExceptionDto, LogHourDto,
    MusicTemplateDto, SyncVersionsDto, perm, sync_domains,
};
use radio_server_core::scheduling::scheduling_service::unknown_sequence_in_slot;
use serde_json::{Value, json};
use tokio::sync::Barrier;

use crate::common::wire::Answer;
use crate::common::{Http, audit};
use crate::library_station::{LibraryStation, add_station_named, block, cell, clock, hours, sequence, slot};
use crate::{Desk, S, at, body};

struct World {
    st: LibraryStation,
    desk: Desk,
}

impl World {
    async fn new() -> Self {
        let st = LibraryStation::with_screens().await;
        add_station_named(st.db(), "AUTRE", "Autre radio").await;
        World {
            desk: Desk::start(st.db()).await,
            st,
        }
    }

    fn sequence(&self, code: &str) -> MusicTemplateDto {
        self.named(code, &format!("Séquence {code}"))
    }

    fn named(&self, code: &str, name: &str) -> MusicTemplateDto {
        sequence(0, code, name, self.st.music)
    }

    async fn audited(&self) -> Vec<bool> {
        let rows = audit(self.st.db(), "sequence.delete").await;
        rows.iter().map(|r| r.success).collect()
    }
}

async fn save(http: &Http, sequence: &MusicTemplateDto) -> Answer {
    http.put(&format!("{S}/templates"), body(sequence)).await
}

async fn delete(http: &Http, id: i32) -> Answer {
    http.delete(&format!("{S}/templates/{id}")).await
}

async fn list(http: &Http) -> Vec<MusicTemplateDto> {
    http.get(&format!("{S}/templates")).await.dto()
}

async fn codes(http: &Http) -> Vec<String> {
    list(http).await.into_iter().map(|t| t.code).collect()
}

async fn blockers(http: &Http, id: i32) -> Vec<String> {
    let found = list(http).await.into_iter().find(|t| t.id == id).expect("sequence absente");
    found.delete_blockers.expect("ce qui bloque est toujours dit")
}

async fn grid(http: &Http, cells: &[GridAssignmentDto]) {
    let answer = http.put(&format!("{S}/grid"), body(&cells)).await;
    assert_eq!(answer.status, 200, "{}", answer.text());
}

fn with(sequence: Option<i32>, cell: GridAssignmentDto) -> GridAssignmentDto {
    GridAssignmentDto {
        music_template_id: sequence,
        ..cell
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unused_sequence_is_deleted_and_returned_then_unknown() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let saved: MusicTemplateDto = save(&prog, &w.named("LIBRE", "Jamais posée")).await.dto();
    assert_eq!(saved.delete_blockers, Some(vec![]), "l'enregistrement dit deja qu'elle peut partir");
    save(&prog, &w.sequence("AUTRE")).await.dto::<MusicTemplateDto>();
    let all = list(&prog).await;
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|t| t.delete_blockers == Some(vec![])));
    let version = async || {
        let sync: SyncVersionsDto = prog.get(&format!("{S}/sync")).await.dto();
        sync.versions[sync_domains::SEQUENCES]
    };
    let before = version().await;

    let deleted: MusicTemplateDto = delete(&prog, saved.id).await.dto();
    assert_eq!((deleted.id, &*deleted.code, &*deleted.name), (saved.id, "LIBRE", "Jamais posée"));
    assert_eq!(deleted.slots.len(), 1, "la sequence supprimee est rendue entiere");
    assert_eq!(codes(&prog).await, ["AUTRE"]);
    assert!(version().await > before, "les autres postes relisent leurs sequences");

    // Inconnue : deja supprimee, jamais existe, ou d'une autre station ; 404 ecrit par le serveur, avec son corps d'erreur.
    assert_eq!(delete(&prog, saved.id).await.refusal(404).error, "séquence inconnue");
    delete(&prog, 987_654).await.refusal(404);
    let mut db = w.st.context();
    let stations = db
        .query::<radio_server_data::Station>()
        .filter("`Code` = 'AUTRE'", radio_server_data::params![]);
    let other = stations.first().await.unwrap().unwrap().id;
    let foreign = MusicTemplateDto {
        station_id: other,
        ..w.sequence("AILLEURS")
    };
    let foreign = w.st.service().save_template(&foreign).await.unwrap();
    assert_eq!(
        delete(&prog, foreign.id).await.status,
        404,
        "la sequence d'une autre station n'est pas de celle-ci"
    );
    assert_eq!(w.st.service().templates(other).await.unwrap().len(), 1, "elle n'a pas bouge");

    let rows = audit(w.st.db(), "sequence.delete").await;
    assert_eq!(rows.len(), 1, "une suppression auditee ; une sequence inconnue n'a rien a auditer");
    assert!(rows[0].success);
    assert_eq!((rows[0].user.as_str(), rows[0].station_id), ("prog", Some(w.st.id)));
    let details = rows[0].details.as_deref().unwrap();
    assert!(details.contains("LIBRE") && details.contains("Jamais posée"), "{details}");
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sequence_still_in_use_is_refused_with_the_reason_for_each_kind_of_use() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let jour: MusicTemplateDto = save(&prog, &w.sequence("JOUR")).await.dto();
    let cells: Vec<GridAssignmentDto> = prog.get(&format!("{S}/grid?list=0")).await.dto();
    let std = cells[0].clock_id;
    // La raison du refus est celle que la liste affichait deja a cote du bouton grise.
    let refused = async |reason: &str| {
        let refused = delete(&prog, jour.id).await.refusal(409);
        assert_eq!(
            (refused.error.as_str(), refused.detail.as_deref()),
            ("opération refusée", Some(reason))
        );
        assert_eq!(blockers(&prog, jour.id).await, [reason]);
    };

    // 1. Un creneau d'horloge la cite : les codes des horloges sont nommes.
    let route = format!("{S}/clocks");
    let quoted = clock(0, "MATIN", "Matinale", vec![block(0, jour.id)]);
    let mut quoted: ClockDto = prog.put(&route, body(&quoted)).await.dto();
    refused("La séquence JOUR sert dans les horloges MATIN : changez ces créneaux d'abord.").await;
    quoted.slots[0].music_template_id = None;
    prog.put(&route, body(&quoted)).await.dto::<ClockDto>();
    assert!(blockers(&prog, jour.id).await.is_empty());

    // 2. Des cases de grille l'affectent : leur nombre est dit.
    let three = |sequence| [(1, 8), (1, 9), (3, 20)].map(|(day, hour)| with(sequence, cell(day, hour, std)));
    grid(&prog, &three(Some(jour.id))).await;
    refused("La séquence JOUR est affectée à 3 case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord.").await;
    grid(&prog, &three(None)).await;

    // 3. Des exceptions de date l'affectent : leur nombre est dit.
    let holiday = json!({ "id": 0, "date": "2099-12-25", "hour": null, "clockId": std, "note": "Jour férié", "logListId": 0,
        "musicTemplateId": jour.id });
    let holiday: GridExceptionDto = prog.post(&format!("{S}/grid/exceptions"), holiday).await.dto();
    refused("La séquence JOUR sert dans 1 exception(s) de date : supprimez-les ou changez-les d'abord.").await;
    assert_eq!(codes(&prog).await, ["JOUR"], "un refus ne supprime rien");
    assert!(prog.delete(&format!("{S}/grid/exceptions/{}", holiday.id)).await.dto::<bool>());

    // Plus rien ne la cite : elle part.
    assert_eq!(delete(&prog, jour.id).await.dto::<MusicTemplateDto>().code, "JOUR");
    assert!(list(&prog).await.is_empty());
    assert_eq!(w.audited().await, [false, false, false, true]);
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_needs_the_same_right_as_saving_a_sequence() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let first: MusicTemplateDto = save(&prog, &w.sequence("JOUR")).await.dto();
    let second: MusicTemplateDto = save(&prog, &w.sequence("NUIT")).await.dto();

    // Animateur, observateur, compte qui tient la grille sans les horloges : ni enregistrer, ni supprimer.
    for user in ["julie", "visiteur", "grille"] {
        let http = w.desk.login(user).await;
        if user != "julie" {
            assert_eq!(list(&http).await.len(), 2, "{user} voit la programmation");
        }
        let saving = save(&http, &w.sequence("INTERDITE")).await.refusal(403);
        let deleting = delete(&http, first.id).await.refusal(403);
        assert_eq!(deleting.permission.as_deref(), Some(perm::PROGRAMMATION_HORLOGES), "{user}");
        assert_eq!(deleting.permission, saving.permission);
    }
    assert_eq!(list(&prog).await.len(), 2, "aucun refus de droit ne supprime");
    assert!(w.audited().await.is_empty(), "un refus de droit s'arrete avant la route");

    // Le droit programmation.horloges seul suffit, comme pour enregistrer.
    let clocks = w.desk.login("horloger").await;
    let renamed = MusicTemplateDto {
        name: "Nuit douce".into(),
        ..second.clone()
    };
    assert_eq!(save(&clocks, &renamed).await.dto::<MusicTemplateDto>().name, "Nuit douce");
    assert_eq!(delete(&clocks, second.id).await.dto::<MusicTemplateDto>().code, "NUIT");

    // Sans session : 401, rien n'est supprime.
    let anonymous = Http::new(&w.desk.api);
    assert_eq!(delete(&anonymous, first.id).await.status, 401);
    assert_eq!(codes(&prog).await, ["JOUR"]);
    w.desk.stop().await;
}

/// Un poste qui gardait a l'ecran une horloge citant la sequence l'enregistre apres la suppression : refus avec la phrase, rien n'est ecrit. De meme, la
/// sequence supprimee renvoyee telle quelle n'est pas recreee.
#[tokio::test(flavor = "multi_thread")]
async fn after_the_deletion_a_clock_or_a_save_still_citing_the_sequence_is_refused_with_a_readable_reason() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let gone: MusicTemplateDto = save(&prog, &w.sequence("PARTIE")).await.dto();
    delete(&prog, gone.id).await.dto::<MusicTemplateDto>();
    let route = format!("{S}/clocks");
    let clocks = prog.get(&route).await.dto::<Vec<ClockDto>>().len();

    let next = ClockSlotDto {
        kind: ClockSlotKind::Fill,
        ..block(1, gone.id)
    };
    let orphan = clock(0, "ORPHELINE", "Orpheline", vec![block(0, gone.id), next]);
    let refused = prog.put(&route, body(&orphan)).await.refusal(400);
    assert_eq!(refused.detail, Some(unknown_sequence_in_slot(1, gone.id)));
    assert_eq!(prog.get(&route).await.dto::<Vec<ClockDto>>().len(), clocks, "rien n'est ecrit");

    let back = MusicTemplateDto {
        name: "Revenue".into(),
        ..gone
    };
    let refused = save(&prog, &back).await.refusal(409).detail.unwrap();
    assert!(refused.contains("n'existe plus") && refused.contains("Dupliquer"), "{refused}");
    assert!(
        list(&prog).await.is_empty(),
        "la sequence supprimee ne revient pas sous un autre numero"
    );
    w.desk.stop().await;
}

/// Deux suppressions de la meme sequence en meme temps (double clic, deux postes) : 200 et 404, jamais 500.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_simultaneous_deletions_answer_200_and_404_never_an_internal_error() {
    let w = World::new().await;
    let (one, two) = (w.desk.login("prog").await, w.desk.login("prog").await);
    let mut already = 0;
    for i in 0..25 {
        let sequence: MusicTemplateDto = save(&one, &w.sequence(&format!("D{i:02}"))).await.dto();
        let gate = Barrier::new(2);
        let attempt = async |http: &Http| {
            gate.wait().await;
            delete(http, sequence.id).await
        };
        let (a, b) = tokio::join!(attempt(&one), attempt(&two));
        let (won, lost) = if a.status == 200 { (a, b) } else { (b, a) };
        assert_eq!((won.status, lost.status), (200, 404), "{} / {}", won.text(), lost.text());
        let reason = lost.refusal(404).detail.unwrap_or_default();
        if reason.contains("déjà") {
            assert_eq!(reason, format!("La séquence D{i:02} a déjà été supprimée."));
            already += 1;
        }
    }
    assert!(list(&one).await.is_empty());
    let rows = audit(w.st.db(), "sequence.delete").await;
    let late = |text: &Option<String>| text.as_deref().unwrap().contains("déjà supprimée");
    assert_eq!(
        rows.iter().filter(|r| !late(&r.details)).count(),
        25,
        "une suppression reelle par sequence"
    );
    assert!(
        rows.iter().all(|r| r.success),
        "le perdant d'un double clic n'est pas audite comme un echec"
    );
    let end = " : déjà supprimée par une autre demande";
    let late = rows.iter().filter(|r| r.details.as_deref().unwrap().ends_with(end));
    assert_eq!(late.count(), already);
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_station_post_of_the_previous_contract_still_reads_and_saves_its_sequences() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let old = prog.with("X-Radio-Contract", "1.27");

    // Un poste 1.27 envoie une sequence sans deleteBlockers : elle s'enregistre comme avant.
    let slot = json!({ "id": 0, "position": 0, "label": "Musique", "source": { "categoryId": w.st.music }, "block": 1 });
    let sequence = json!({ "id": 0, "stationId": 0, "code": "ANCIEN", "name": "Poste ancien", "notes": null, "slots": [slot] });
    let saved = old.put(&format!("{S}/templates"), sequence).await;
    assert_eq!(saved.status, 200, "{}", saved.text());

    // Il lit la liste : le champ nouveau s'ajoute, les anciens ne changent pas.
    let all = old.get(&format!("{S}/templates")).await.json();
    let [one] = all.as_array().unwrap().as_slice() else {
        panic!("une sequence attendue : {all}")
    };
    assert_eq!((&one["code"], &one["name"]), (&json!("ANCIEN"), &json!("Poste ancien")));
    assert_eq!(one["slots"].as_array().map(Vec::len), Some(1));
    assert_eq!(one["deleteBlockers"], Value::Array(vec![]));

    // Un poste 1.28 qui renvoie la sequence telle qu'il l'a lue (deleteBlockers compris) : le champ est ignore a l'ecriture.
    let read = list(&prog).await.remove(0);
    let forged = MusicTemplateDto {
        name: "Renommée".into(),
        delete_blockers: Some(vec!["raison inventée par le poste".into()]),
        ..read.clone()
    };
    let forged: MusicTemplateDto = save(&prog, &forged).await.dto();
    assert_eq!(forged.name, "Renommée");
    let why = "ce qui bloque se calcule sur le serveur, jamais d'apres l'envoi";
    assert_eq!(forged.delete_blockers, Some(vec![]), "{why}");
    assert_eq!(delete(&prog, read.id).await.dto::<MusicTemplateDto>().code, "ANCIEN");
    w.desk.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hours_already_generated_are_untouched_by_the_deletion() {
    let w = World::new().await;
    let prog = w.desk.login("prog").await;
    let structure = clock(0, "STRUCT", "Structure", vec![slot(0, ClockSlotKind::Fill, "Musique")]);
    let structure: ClockDto = prog.put(&format!("{S}/clocks"), body(&structure)).await.dto();
    let seq: MusicTemplateDto = save(&prog, &w.named("JOURNEE", "Journée")).await.dto();
    let day = DateTime::utc(2026, 10, 5, 0, 0, 0); // lundi 02:00 a Paris
    let cells = |sequence| [2, 3].map(|hour| with(sequence, cell(1, hour, structure.id)));
    grid(&prog, &cells(Some(seq.id))).await;
    let (from, to) = (at(day), at(day + hours(2)));
    let request = json!({ "fromUtc": from, "toUtc": to, "overwrite": true, "seed": 1, "logListId": 0, "allLists": false });
    let report: GenerationReportDto = prog.post(&format!("{S}/log/generate"), request).await.dto();
    assert_eq!(report.hours_generated, 2);
    let route = format!("{S}/log/hours?from={from}&to={to}&entries=true&list=0");
    let before: Vec<LogHourDto> = prog.get(&route).await.dto();
    assert_eq!(before.len(), 2);
    let named = |h: &LogHourDto| h.music_template_name.as_deref() == Some("Journée") && !h.entries.is_empty();
    assert!(before.iter().all(named));

    delete(&prog, seq.id).await.refusal(409);
    grid(&prog, &cells(None)).await;
    assert_eq!(delete(&prog, seq.id).await.dto::<MusicTemplateDto>().code, "JOURNEE");

    let after: Vec<LogHourDto> = prog.get(&route).await.dto();
    let hour = |h: &LogHourDto| (h.music_template_name.clone(), h.version, h.generated_at_utc, h.state);
    let entries = |h: &LogHourDto| -> Vec<_> {
        let entry = |e: &radio_contracts::LogEntryDto| (e.id, e.position, e.media_item_id, e.title.clone());
        h.entries.iter().map(entry).collect()
    };
    assert_eq!(
        after.iter().map(hour).collect::<Vec<_>>(),
        before.iter().map(hour).collect::<Vec<_>>()
    );
    assert_eq!(
        after.iter().map(entries).collect::<Vec<_>>(),
        before.iter().map(entries).collect::<Vec<_>>()
    );
    w.desk.stop().await;
}
