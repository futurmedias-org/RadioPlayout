//! Porte de `SequenceDeletionTests.cs` : suppression d'une sequence musicale (contrat 1.28), sur SQLite. Chaque usage est nomme et le refus est la premiere raison ; les
//! heures deja generees gardent leurs lignes ; aucune ecriture simultanee ne laisse une reference vers une sequence supprimee. L'interception de commandes du C# est
//! remplacee par une premiere ecriture tenue ouverte ([`while_held`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::NaiveDate;
use radio_contracts::{
    ClockDto, ClockSlotDto, ClockSlotKind, ConflictSeverity, DateTime, GridAssignmentDto, GridExceptionDto, LogListDto, MusicTemplateDto,
    PickSourceDto,
};
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::scheduling_service::{self, GenerationOptions, unknown_sequence_in_slot};
use radio_server_core::{CoreError, Result};
use radio_server_data::{LogHourRow, MusicTemplate, RadioDb, RadioDbContext, ReadOnlyCommandGuard, params};

use super::library_station::{
    LibraryStation, MAIN, add_station_named, assert_no_dangling_reference, block, cell, clock, fill, hours, marker, sequence, week,
    while_held,
};
use crate::common::{invalid, refused};

/// Une ecriture qui cite une sequence.
#[derive(Debug, Clone, Copy)]
pub enum Writer {
    Grid,
    Exception,
    Clock,
}

impl Writer {
    pub const ALL: [Writer; 3] = [Writer::Grid, Writer::Exception, Writer::Clock];

    /// Ce que dit le refus de la suppression quand cette ecriture vient de passer.
    fn reason(self) -> &'static str {
        match self {
            Writer::Grid => "case(s) de grille",
            Writer::Exception => "exception(s) de date",
            Writer::Clock => "horloges CITE",
        }
    }

    async fn write(self, db: &mut RadioDbContext, station_id: i32, clock_id: i32, sequence_id: i32) -> Result<()> {
        match self {
            Writer::Grid => scheduling_service::set_grid(db, station_id, &[citing(cell(1, 2, clock_id), sequence_id)]).await,
            Writer::Exception => {
                let day = exception(date(2099, 12, 25), clock_id, sequence_id);
                scheduling_service::add_exception(db, station_id, &day).await.map(drop)
            }
            Writer::Clock => {
                let citing = clock(station_id, "CITE", "Cite la séquence", vec![block(0, sequence_id)]);
                scheduling_service::save_clock(db, &citing, None).await.map(drop)
            }
        }
    }
}

/// Une ecriture qui cite la sequence arrive pendant que la suppression tient la sequence : elle attend, puis est refusee parce qu'elle n'existe plus.
pub async fn write_during_deletion(db: &RadioDb, station_id: i32, clock_id: i32, sequence_id: i32, writer: Writer) {
    let mut other = db.context();
    let write = async move { writer.write(&mut other, station_id, clock_id, sequence_id).await };
    let delete = async |held: &mut RadioDbContext| {
        let row = held.query::<MusicTemplate>().filter("`Id` = ?", params![sequence_id]);
        row.delete().await.unwrap()
    };
    let (deleted, written) = while_held(db, delete, write).await;
    assert_eq!(deleted, 1);
    let refusal = invalid(written);
    let expected = match writer {
        Writer::Clock => "n'existe pas (ou plus)".to_owned(),
        _ => format!("Séquence musicale #{sequence_id} inconnue"),
    };
    assert!(refusal.contains(&expected), "{writer:?} : {refusal}");
    assert_no_dangling_reference(db, sequence_id).await;
}

/// L'inverse : la suppression arrive pendant qu'une ecriture pose la sequence ; elle attend, puis voit la nouvelle reference et refuse.
pub async fn deletion_during_write(db: &RadioDb, station_id: i32, clock_id: i32, sequence_id: i32, writer: Writer) {
    let svc = SchedulingService::new(db.clone());
    let other = svc.clone();
    let delete = async move { other.delete_template(station_id, sequence_id).await };
    let write = async |held: &mut RadioDbContext| writer.write(held, station_id, clock_id, sequence_id).await;
    let (written, deleted) = while_held(db, write, delete).await;
    written.unwrap();
    let refusal = refused(deleted);
    assert!(refusal.contains(writer.reason()), "{writer:?} : {refusal}");
    let left = svc.templates(station_id).await.unwrap();
    assert!(left.iter().any(|t| t.id == sequence_id), "elle sert : elle reste");
}

pub fn citing(cell: GridAssignmentDto, sequence_id: i32) -> GridAssignmentDto {
    GridAssignmentDto {
        music_template_id: Some(sequence_id),
        ..cell
    }
}

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn exception(date: NaiveDate, clock_id: i32, sequence_id: i32) -> GridExceptionDto {
    GridExceptionDto {
        date,
        clock_id,
        music_template_id: Some(sequence_id),
        ..Default::default()
    }
}

struct Station {
    st: LibraryStation,
    svc: SchedulingService,
}

impl Station {
    async fn new() -> Self {
        let st = LibraryStation::with_screens().await;
        Station { svc: st.service(), st }
    }

    async fn sequence_of(&self, station_id: i32, code: &str) -> MusicTemplateDto {
        let dto = sequence(station_id, code, &format!("Séquence {code}"), self.st.music);
        self.svc.save_template(&dto).await.unwrap()
    }

    async fn sequence(&self, code: &str) -> MusicTemplateDto {
        self.sequence_of(self.st.id, code).await
    }

    /// Horloge dont un creneau « Bloc de séquence » cite la sequence.
    async fn clock_citing(&self, code: &str, sequence_id: i32) -> ClockDto {
        let dto = clock(self.st.id, code, &format!("Horloge {code}"), vec![block(0, sequence_id)]);
        self.svc.save_clock(&dto, None).await.unwrap()
    }

    /// L'horloge de la programmation par defaut.
    async fn standard(&self) -> i32 {
        self.svc.grid(self.st.id, Some(MAIN)).await.unwrap()[0].clock_id
    }

    async fn set_grid(&self, cells: &[GridAssignmentDto]) {
        self.svc.set_grid(self.st.id, cells).await.unwrap();
    }

    async fn except(&self, dto: &GridExceptionDto) -> i32 {
        self.svc.add_exception(self.st.id, dto).await.unwrap().id
    }

    async fn blockers(&self, sequence_id: i32) -> Vec<String> {
        let mut all = self.svc.template_delete_blockers(self.st.id).await.unwrap();
        all.remove(&sequence_id).unwrap_or_default()
    }

    async fn delete(&self, sequence_id: i32) -> Result<bool> {
        self.svc.delete_template(self.st.id, sequence_id).await
    }

    async fn codes(&self) -> Vec<String> {
        let mut codes: Vec<String> = self.templates().await.into_iter().map(|t| t.code).collect();
        codes.sort();
        codes
    }

    async fn templates(&self) -> Vec<MusicTemplateDto> {
        self.svc.templates(self.st.id).await.unwrap()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_use_is_named_and_the_refusal_is_the_first_of_the_reasons() {
    let s = Station::new().await;
    let id = s.st.id;
    let free = s.sequence("LIBRE").await;
    let clocks = s.sequence("HORLOGE").await.id;
    let grid = s.sequence("GRILLE").await.id;
    let dates = s.sequence("EXCEPTION").await.id;
    let all = s.sequence("TOUT").await.id;
    assert_eq!(
        free.delete_blockers,
        Some(vec![]),
        "l'enregistrement rend déjà ce qui bloque : rien pour une séquence neuve"
    );

    // Deux horloges citent HORLOGE (codes rendus tries), une cite TOUT.
    s.clock_citing("SOIR", clocks).await;
    s.clock_citing("MATIN", clocks).await;
    let special = s.clock_citing("SPECIALE", all).await;
    // Grille : deux cases de la liste principale, une case d'une autre rotation, une case d'un ecran ; toutes comptent.
    let std = s.standard().await;
    let every = s.svc.grid(id, None).await.unwrap();
    let screen = every.into_iter().find(|g| g.log_list_id != LogListDto::MAIN_ID).unwrap();
    let odd_weeks = GridAssignmentDto {
        rotation: "w1of2".into(),
        ..cell(1, 8, std)
    };
    let cells = [cell(1, 8, std), cell(1, 9, std), odd_weeks, screen].map(|c| citing(c, grid));
    s.set_grid(&cells).await;
    s.set_grid(&[citing(cell(2, 10, std), all)]).await;
    // Exceptions de date : une passee et une a venir comptent toutes les deux.
    s.except(&exception(date(2020, 1, 1), std, dates)).await;
    let future = GridExceptionDto {
        hour: Some(9),
        ..exception(date(2099, 12, 25), std, dates)
    };
    let future = s.except(&future).await;
    let all_exception = s.except(&exception(date(2099, 7, 14), std, all)).await;

    let blockers = s.svc.template_delete_blockers(id).await.unwrap();
    let mut blocked: Vec<i32> = blockers.keys().copied().collect();
    blocked.sort_unstable();
    assert_eq!(blocked, [clocks, grid, dates, all]);
    assert_eq!(
        blockers[&clocks],
        ["La séquence HORLOGE sert dans les horloges MATIN, SOIR : changez ces créneaux d'abord."]
    );
    assert_eq!(
        blockers[&grid],
        ["La séquence GRILLE est affectée à 4 case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord."]
    );
    assert_eq!(
        blockers[&dates],
        ["La séquence EXCEPTION sert dans 2 exception(s) de date : supprimez-les ou changez-les d'abord."]
    );
    let expected = ["horloges SPECIALE", "1 case(s) de grille", "1 exception(s) de date"];
    assert_eq!(
        blockers[&all].len(),
        3,
        "chaque usage est dit, dans l'ordre où la suppression le vérifie"
    );
    assert!(blockers[&all].iter().zip(expected).all(|(reason, text)| reason.contains(text)));

    // La liste des sequences porte les memes raisons ; vide (jamais absente) pour celle qui peut partir.
    for t in s.templates().await {
        assert_eq!(
            t.delete_blockers,
            Some(blockers.get(&t.id).cloned().unwrap_or_default()),
            "{}",
            t.code
        );
    }
    // Une seule regle : le refus de la suppression est la premiere raison affichee, et rien n'est supprime.
    for (id, reasons) in &blockers {
        assert_eq!(refused(s.delete(*id).await), reasons[0]);
    }
    assert_eq!(s.codes().await, ["EXCEPTION", "GRILLE", "HORLOGE", "LIBRE", "TOUT"]);

    // TOUT se libere usage par usage : la raison suivante prend la tete, puis la sequence part.
    let released = ClockSlotDto {
        music_template_id: None,
        ..special.slots[0].clone()
    };
    let released = ClockDto {
        slots: vec![released],
        ..special
    };
    s.svc.save_clock(&released, None).await.unwrap();
    let left = s.blockers(all).await;
    assert!(left.len() == 2 && left.iter().all(|r| !r.contains("horloges")), "{left:?}");
    assert!(refused(s.delete(all).await).contains("1 case(s) de grille"));
    s.set_grid(&[cell(2, 10, std)]).await;
    assert!(refused(s.delete(all).await).contains("1 exception(s) de date"));
    assert!(s.svc.delete_exception(id, all_exception).await.unwrap());
    assert!(s.blockers(all).await.is_empty());
    assert!(s.delete(all).await.unwrap());

    // Une exception retiree sur deux : EXCEPTION reste bloquee par celle du passe.
    assert!(s.svc.delete_exception(id, future).await.unwrap());
    let left = s.blockers(dates).await;
    assert!(left.len() == 1 && left[0].contains("1 exception(s) de date"), "{left:?}");

    let elsewhere = s.svc.delete_template(id + 1000, free.id).await.unwrap();
    assert!(!elsewhere, "une autre station ne voit pas la séquence");
    assert!(s.delete(free.id).await.unwrap());
    assert!(!s.delete(free.id).await.unwrap(), "déjà supprimée");
    assert_eq!(s.codes().await, ["EXCEPTION", "GRILLE", "HORLOGE"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_another_station_does_with_its_own_sequences_never_blocks_this_one() {
    let s = Station::new().await;
    let other = add_station_named(s.st.db(), "AUTRE", "Autre radio").await;
    let mine = s.sequence("COMMUNE").await;
    let theirs = s.sequence_of(other, "COMMUNE").await;
    let their_clock = clock(other, "STD", "Standard", vec![block(0, theirs.id)]);
    let their_clock = s.svc.save_clock(&their_clock, None).await.unwrap();
    let their_cell = citing(cell(1, 8, their_clock.id), theirs.id);
    s.svc.set_grid(other, &[their_cell]).await.unwrap();

    assert!(s.svc.template_delete_blockers(s.st.id).await.unwrap().is_empty());
    assert_eq!(s.svc.template_delete_blockers(other).await.unwrap()[&theirs.id].len(), 2);
    assert!(
        !s.delete(theirs.id).await.unwrap(),
        "la séquence d'une autre station est inconnue ici"
    );
    assert!(s.delete(mine.id).await.unwrap());
    let left = s.svc.templates(other).await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].delete_blockers.as_ref().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reasons_of_every_sequence_are_read_in_grouped_queries() {
    let s = Station::new().await;
    let first = s.sequence("S00").await;
    s.clock_citing("CITE", first.id).await;
    let reads = Arc::new(AtomicUsize::new(0));
    let seen = reads.clone();
    let guard = ReadOnlyCommandGuard::with_observer(move |sql| {
        if sql.trim_start().starts_with("SELECT") {
            seen.fetch_add(1, Ordering::SeqCst);
        }
    });
    let counted = SchedulingService::new(s.st.db().guarded(guard));

    assert_eq!(counted.templates(s.st.id).await.unwrap().len(), 1);
    let with_one = reads.swap(0, Ordering::SeqCst);
    assert!(with_one > 0);

    let grid = s.svc.grid(s.st.id, Some(MAIN)).await.unwrap();
    for i in 1..=12 {
        let id = s.sequence(&format!("S{i:02}")).await.id;
        s.clock_citing(&format!("C{i:02}"), id).await;
        s.set_grid(&[citing(grid[i].clone(), id)]).await;
        s.except(&exception(date(2099, 1, i as u32), grid[0].clock_id, id)).await;
    }
    let all = counted.templates(s.st.id).await.unwrap();
    assert_eq!(all.len(), 13);
    let blocked = |t: &MusicTemplateDto| t.delete_blockers.as_ref().map(Vec::len);
    assert!(all.iter().filter(|t| t.code != "S00").all(|t| blocked(t) == Some(3)));
    assert_eq!(
        reads.swap(0, Ordering::SeqCst),
        with_one,
        "treize séquences se lisent avec autant de requêtes qu'une seule"
    );

    assert_eq!(counted.template_delete_blockers(s.st.id).await.unwrap().len(), 13);
    assert_eq!(
        reads.load(Ordering::SeqCst),
        4,
        "les séquences, puis une requête par nature d'usage : horloges, cases de grille, exceptions de date"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn hours_already_generated_keep_their_lines_and_the_name_of_the_deleted_sequence() {
    let s = Station::new().await;
    let id = s.st.id;
    // Horloge « structure » : un remplissage sans source, qui tire dans la sequence de la case de grille.
    let structure = clock(id, "STRUCT", "Structure", vec![fill(0, "Musique", PickSourceDto::default())]);
    let structure = s.svc.save_clock(&structure, None).await.unwrap().id;
    let day_seq = sequence(id, "JOURNEE", "Journée", s.st.music);
    let day_seq = s.svc.save_template(&day_seq).await.unwrap().id;
    let evening = sequence(id, "SOIREE", "Soirée", s.st.music);
    let evening = s.svc.save_template(&evening).await.unwrap().id;
    let cells = |sequence_id| -> Vec<GridAssignmentDto> { week(structure, MAIN).into_iter().map(|c| citing(c, sequence_id)).collect() };
    s.set_grid(&cells(day_seq)).await;

    let day = DateTime::utc(2026, 10, 5, 0, 0, 0);
    let options = GenerationOptions {
        overwrite: true,
        seed: Some(1),
        ..Default::default()
    };
    assert_eq!(s.st.generate(day, 2, &options).await.hours_generated, 2);
    let before = s.st.hours_of(MAIN, day, 2).await;
    assert_eq!(before.len(), 2);
    let named = Some("Journée");
    assert!(
        before
            .iter()
            .all(|h| h.music_template_name.as_deref() == named && !h.entries.is_empty())
    );

    // Tant que la grille la cite, elle ne part pas ; la grille passe a une autre sequence, elle part.
    assert!(refused(s.delete(day_seq).await).contains("168 case(s) de grille"));
    s.set_grid(&cells(evening)).await;
    assert!(s.delete(day_seq).await.unwrap());

    // L'heure garde ses lignes et le nom de la sequence qui l'a produite.
    assert_eq!(s.st.hours_of(MAIN, day, 2).await, before);
    let mut db = s.st.context();
    let rows = db.query::<LogHourRow>().filter(
        "`LogListId` = 0 AND `HourStartUtc` >= ? AND `HourStartUtc` < ?",
        params![day, day + hours(2)],
    );
    let traces = rows.columns::<Option<i32>>("`MusicTemplateId`").await.unwrap();
    assert_eq!(traces, [Some(day_seq); 2], "la trace de la séquence reste telle quelle");

    // Une heure generee ensuite suit la grille du moment ; les deux premieres ne bougent toujours pas.
    let next = s.st.generate(day + hours(2), 1, &options).await;
    assert!(next.conflicts.iter().all(|c| c.severity != ConflictSeverity::Error));
    let name = async |hour| s.st.hour(hour).await.music_template_name;
    assert_eq!(name(day + hours(2)).await.as_deref(), Some("Soirée"));
    assert_eq!(name(day).await.as_deref(), named);
}

// ------------------------------------------------------------------ references pendantes et demandes simultanees

#[tokio::test(flavor = "multi_thread")]
async fn a_clock_slot_citing_a_sequence_that_no_longer_exists_is_refused_and_nothing_is_written() {
    let s = Station::new().await;
    let id = s.st.id;
    let gone = s.sequence("PARTIE").await.id;
    assert!(s.delete(gone).await.unwrap());
    let other = add_station_named(s.st.db(), "AUTRE", "Autre radio").await;
    let foreign = s.sequence_of(other, "AILLEURS").await.id;
    let before = s.svc.clocks(id).await.unwrap();

    // Le cas du poste qui gardait l'horloge a l'ecran : un creneau « Bloc de séquence » puis un remplissage citent la sequence supprimee.
    for (kind, cited) in [
        (ClockSlotKind::Template, gone),
        (ClockSlotKind::Fill, gone),
        (ClockSlotKind::Template, foreign),
    ] {
        let bad = ClockSlotDto { kind, ..block(1, cited) };
        let orphan = clock(id, "ORPHELINE", "Orpheline", vec![marker(0, 0, 1), bad]);
        let refusal = invalid(s.svc.save_clock(&orphan, None).await);
        assert_eq!(refusal, unknown_sequence_in_slot(2, cited), "{kind:?}, séquence n° {cited}");
    }
    assert_eq!(s.svc.clocks(id).await.unwrap(), before, "rien n'est écrit");

    // Une horloge existante qu'on retouche pour lui faire citer la sequence supprimee : refusee, elle reste telle quelle.
    let mut touched = before.iter().find(|c| c.code == "STD").unwrap().clone();
    for slot in touched.slots.iter_mut().filter(|s| s.kind == ClockSlotKind::Fill) {
        slot.source = PickSourceDto::default();
        slot.music_template_id = Some(gone);
    }
    let refusal = invalid(s.svc.save_clock(&touched, None).await);
    assert!(refusal.contains("n'existe pas (ou plus) dans cette station"), "{refusal}");
    assert_eq!(s.svc.clocks(id).await.unwrap(), before);
    // Une sequence qui existe passe toujours.
    let kept = s.sequence("GARDEE").await.id;
    assert_eq!(s.clock_citing("CITE", kept).await.slots[0].music_template_id, Some(kept));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_citing_the_sequence_during_its_deletion_waits_and_is_then_refused() {
    let s = Station::new().await;
    let std = s.standard().await;
    for writer in Writer::ALL {
        let id = s.sequence("COURSE").await.id;
        write_during_deletion(s.st.db(), s.st.id, std, id, writer).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_during_a_write_citing_the_sequence_waits_and_is_then_refused() {
    for writer in Writer::ALL {
        let s = Station::new().await;
        let (std, id) = (s.standard().await, s.sequence("COURSE").await.id);
        deletion_during_write(s.st.db(), s.st.id, std, id, writer).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn writes_and_deletions_racing_freely_never_leave_a_reference_to_a_deleted_sequence() {
    let s = Station::new().await;
    let (std, station_id) = (s.standard().await, s.st.id);
    for i in 0..40 {
        let id = s.sequence(&format!("R{i:02}")).await.id;
        let (writer, deleter) = (s.svc.clone(), s.svc.clone());
        let place = tokio::spawn(async move { writer.set_grid(station_id, &[citing(cell(2, 5, std), id)]).await });
        let delete = tokio::spawn(async move { deleter.delete_template(station_id, id).await });
        // L'une des deux passe, l'autre est refusee avec sa phrase ; jamais les deux, jamais une erreur interne.
        match (place.await.unwrap(), delete.await.unwrap()) {
            (Ok(()), Err(CoreError::InvalidOperation(_))) | (Err(CoreError::Argument(_)), Ok(true)) => {}
            outcomes => panic!("tour {i} : {outcomes:?}"),
        }
        assert_no_dangling_reference(s.st.db(), id).await;
        s.set_grid(&[cell(2, 5, std)]).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn two_deletions_of_the_same_sequence_at_once_give_one_deletion_and_one_already_gone() {
    let s = Station::new().await;
    let station_id = s.st.id;
    for i in 0..30 {
        let id = s.sequence(&format!("D{i:02}")).await.id;
        let delete = || {
            let svc = s.svc.clone();
            tokio::spawn(async move { svc.delete_template(station_id, id).await })
        };
        let (a, b) = (delete(), delete());
        let outcomes = [a.await.unwrap().unwrap(), b.await.unwrap().unwrap()];
        assert_ne!(outcomes[0], outcomes[1], "la seconde la trouve partie, sans erreur");
    }
    assert!(s.templates().await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn saving_a_sequence_deleted_meanwhile_is_refused_instead_of_bringing_it_back_under_another_number() {
    let s = Station::new().await;
    let gone = s.sequence("FANTOME").await;
    assert!(s.delete(gone.id).await.unwrap());
    let back = MusicTemplateDto {
        name: "Revenue".into(),
        ..gone.clone()
    };
    let refusal = refused(s.svc.save_template(&back).await);
    assert!(
        ["FANTOME", "n'existe plus", "Dupliquer"].iter().all(|t| refusal.contains(t)),
        "{refusal}"
    );
    assert!(s.templates().await.is_empty(), "rien n'est recréé");
    let new = MusicTemplateDto { id: 0, ..gone };
    let new = s.svc.save_template(&new).await.unwrap();
    assert_eq!(new.code, "FANTOME", "comme une nouvelle séquence, elle revient");
}
