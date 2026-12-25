//! Les ecrans pub dans l'heure : l'en-tete d'un ecran se choisit, une ligne se retire de son ecran, une ligne ordinaire le saute en entier, un depot le prend
//! comme un bloc, un geste refuse dit pourquoi.

use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering::SeqCst},
    },
};

use async_trait::async_trait;
use radio_client_core::{Error, Result, log_edit_outcome, log_store::LogStore};
use radio_client_presentation::{
    abstractions::Answer,
    programming::{LogPageViewModel, LogRow},
    services::{ConfirmRequest, ConfirmSeverity, DialogService, answered},
    view_models::{LogEditorViewModel, LogEntryViewModel},
};
use radio_contracts::{
    DateTime, GenerationReportDto, ItemKind, LogEntryDto, LogHourDto, ScreenMovePreviewDto, ScreenMoveTiming, TimeZone, screen_blocks,
    screen_in_hour_rules::TOO_OLD,
};

use super::support::{at_time, can, done, entry, find, hour, run};

type Entry = Rc<LogEntryViewModel>;

const PUB15: i32 = 1;
const PUB45: i32 = 2;

fn line(id: i64, position: i32, kind: ItemKind, title: &str, screen: Option<i32>) -> LogEntryDto {
    let ten = at_time(10, 0);
    LogEntryDto {
        kind,
        duration_ms: 30_000,
        air_length_ms: 30_000,
        scheduled_at_utc: ten.add_ms(30_000 * i64::from(position)),
        source_label: None,
        screen_list_id: screen,
        screen_name: screen.map(|list| if list == PUB15 { "Écran pub H15" } else { "Écran pub H45" }.to_owned()),
        ..entry(id, ten, position, "Artiste", title)
    }
}

/// 10:00 : A, B, [H15 : ouverture (heure fixe 10:15), Garage (campagne), Festival, fermeture], C, [H45 : ouverture, Soldes, fermeture], D.
fn ten_hour() -> LogHourDto {
    use ItemKind::{Ad, Jingle, Music};
    let mut lines = vec![
        line(1, 0, Music, "A", None),
        line(2, 1, Music, "B", None),
        line(3, 2, Jingle, "Ouverture", Some(PUB15)),
        line(4, 3, Ad, "Garage", Some(PUB15)),
        line(5, 4, Ad, "Festival", Some(PUB15)),
        line(6, 5, Jingle, "Fermeture", Some(PUB15)),
        line(7, 6, Music, "C", None),
        line(8, 7, Jingle, "Ouverture", Some(PUB45)),
        line(9, 8, Ad, "Soldes", Some(PUB45)),
        line(10, 9, Jingle, "Fermeture", Some(PUB45)),
        line(11, 10, Music, "D", None),
    ];
    lines[2].timing = 1;
    lines[2].fixed_time_utc = Some(at_time(10, 15));
    lines[3].source_label = Some("PUB · Garage".to_owned());
    LogHourDto {
        version: 4,
        ..hour(at_time(10, 0), 0, lines)
    }
}

/// Faux serveur : memes regles que le vrai, chaque appel note.
struct ScreenStore {
    hours: Mutex<BTreeMap<DateTime, LogHourDto>>,
    calls: Mutex<Vec<String>>,
    screen_edits: AtomicBool,
    fail: Mutex<Option<&'static str>>,
    reads: AtomicUsize,
    cut_ms: AtomicI32,
}

impl ScreenStore {
    fn new() -> Self {
        let eleven = at_time(11, 0);
        let hours = [ten_hour(), hour(eleven, 0, vec![entry(50, eleven, 0, "Artiste", "E")])];
        Self {
            hours: Mutex::new(hours.into_iter().map(|hour| (hour.hour_start_utc, hour)).collect()),
            calls: Mutex::default(),
            screen_edits: true.into(),
            fail: Mutex::default(),
            reads: 0.into(),
            cut_ms: 0.into(),
        }
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    #[track_caller]
    fn last_call(&self) -> String {
        self.calls().pop().expect("aucun appel")
    }

    fn change(&self, at: DateTime, change: impl FnOnce(&mut Vec<LogEntryDto>)) -> Result<LogHourDto> {
        if let Some(why) = *self.fail.lock().unwrap() {
            return Err(Error::LogEditOutcomeUnknown(why.to_owned()));
        }
        let mut hours = self.hours.lock().unwrap();
        let hour = hours.get_mut(&at).unwrap();
        change(&mut hour.entries);
        for (position, entry) in hour.entries.iter_mut().enumerate() {
            entry.position = position as i32;
        }
        hour.version += 1;
        Ok(hour.clone())
    }

    fn note(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }
}

#[async_trait]
impl LogStore for ScreenStore {
    async fn get_hours(&self, _station_id: i32, from_utc: DateTime, to_utc: DateTime) -> Result<Vec<LogHourDto>> {
        self.reads.fetch_add(1, SeqCst);
        Ok(self
            .hours
            .lock()
            .unwrap()
            .range(from_utc..to_utc)
            .map(|(_, hour)| hour.clone())
            .collect())
    }

    async fn replace_entry(&self, _station_id: i32, _entry_id: i64) -> Result<LogHourDto> {
        unreachable!()
    }

    async fn remove_entry(&self, _station_id: i32, _entry_id: i64) -> Result<LogHourDto> {
        unreachable!()
    }

    /// Un serveur 1.30 prend la position telle quelle : le poste l'envoie deja au bord de l'ecran.
    async fn move_entry(&self, _station_id: i32, entry_id: i64, new_position: i32) -> Result<LogHourDto> {
        self.note(format!("move:{entry_id}:{new_position}"));
        self.change(at_time(10, 0), |lines| {
            let at = lines.iter().position(|line| line.id == entry_id).unwrap();
            let line = lines.remove(at);
            lines.insert(new_position as usize, line);
        })
    }

    async fn generate(&self, _station_id: i32, _from: DateTime, _to: DateTime, _overwrite: bool) -> Result<GenerationReportDto> {
        unreachable!()
    }

    async fn regenerate_hour(&self, _station_id: i32, _hour_start_utc: DateTime) -> Result<GenerationReportDto> {
        unreachable!()
    }

    async fn insert_entry(&self, _station_id: i32, _hour: DateTime, _position: i32, _media_item_id: i64) -> Result<LogHourDto> {
        unreachable!()
    }

    fn supports_free_hours(&self) -> bool {
        true
    }

    fn supports_screen_edits_in_hour(&self) -> bool {
        self.screen_edits.load(SeqCst)
    }

    async fn remove_screen_from_hour(&self, _station_id: i32, hour_start_utc: DateTime, list_id: i32) -> Result<LogHourDto> {
        self.note(format!("screen:{list_id}"));
        self.change(hour_start_utc, |lines| lines.retain(|line| line.screen_list_id != Some(list_id)))
    }

    /// Les copies de l'ecran sont recreees : nouveaux identifiants.
    async fn remove_screen_line_from_hour(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        entry_id: i64,
    ) -> Result<LogHourDto> {
        self.note(format!("line:{list_id}:{entry_id}"));
        self.change(hour_start_utc, |lines| {
            lines.retain(|line| line.id != entry_id);
            for line in lines.iter_mut().filter(|line| line.screen_list_id == Some(list_id)) {
                line.id += 1000;
            }
        })
    }

    async fn preview_screen_move(&self, _station_id: i32, _hour: DateTime, _list_id: i32, position: i32) -> Result<ScreenMovePreviewDto> {
        let cut_ms = self.cut_ms.load(SeqCst);
        Ok(ScreenMovePreviewDto {
            position,
            fixed_time_utc: Some(at_time(10, 15)),
            heir: Some("Artiste — C".to_owned()),
            cut_title: (cut_ms > 0).then(|| "Artiste — B".to_owned()),
            cut_ms,
        })
    }

    async fn move_screen_in_hour(
        &self,
        _station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        position: i32,
        expected_version: Option<i32>,
        timing: ScreenMoveTiming,
    ) -> Result<LogHourDto> {
        let asked = match timing {
            ScreenMoveTiming::Ask => String::new(),
            timing => format!(":{timing:?}"),
        };
        self.note(format!("movescreen:{list_id}:{position}:v{}{asked}", expected_version.unwrap()));
        self.change(hour_start_utc, |lines| {
            let of = |line: &LogEntryDto| line.screen_list_id;
            let start = lines.iter().position(|line| of(line) == Some(list_id)).unwrap();
            let end = lines.iter().rposition(|line| of(line) == Some(list_id)).unwrap() + 1;
            let mut block: Vec<_> = lines.drain(start..end).collect();
            let to = screen_blocks::snap(lines, position as usize, of, position as usize <= start);
            // La ligne qui suivait herite de l'heure fixe.
            if block[0].timing != 0
                && let Some(heir) = lines.get_mut(start).filter(|heir| heir.timing == 0)
            {
                heir.timing = if timing == ScreenMoveTiming::MakeSoft { 2 } else { block[0].timing };
                heir.fixed_time_utc = block[0].fixed_time_utc.take();
                block[0].timing = 0;
            }
            lines.splice(to..to, block);
        })
    }
}

/// Reponses donnees une a une (la derniere se repete), chaque demande notee.
struct Answers {
    answers: RefCell<VecDeque<bool>>,
    asked: RefCell<Vec<ConfirmRequest>>,
}

impl DialogService for Answers {
    fn confirm(&self, request: ConfirmRequest) -> Answer<bool> {
        self.asked.borrow_mut().push(request);
        let mut answers = self.answers.borrow_mut();
        answered(if answers.len() > 1 {
            answers.pop_front().unwrap()
        } else {
            answers[0]
        })
    }

    fn info(&self, _title: &str, _message: &str) -> Answer<()> {
        answered(())
    }

    fn pick_file(&self, _filter: &str, _initial_directory: Option<&str>) -> Answer<Option<String>> {
        answered(None)
    }
}

struct Bench {
    vm: Rc<LogEditorViewModel>,
    page: Rc<LogPageViewModel>,
    store: Arc<ScreenStore>,
    dialogs: Rc<Answers>,
}

/// L'heure 10:00 ouverte ; il est 08:00.
fn open(store: ScreenStore, answers: &[bool]) -> Bench {
    let store = Arc::new(store);
    let dialogs = Rc::new(Answers {
        answers: RefCell::new(answers.iter().copied().collect()),
        asked: RefCell::default(),
    });
    let vm = LogEditorViewModel::new(store.clone(), dialogs.clone(), 1, "", TimeZone::UTC, Rc::new(|| at_time(8, 0)));
    let page = LogPageViewModel::new(vm.clone(), None, None);
    done!(vm.load(Some(at_time(10, 0))));
    assert_eq!(vm.selected_hour.get().unwrap().hour_start_utc, at_time(10, 0));
    Bench { vm, page, store, dialogs }
}

/// Un serveur 1.30 : pas de geste sur un ecran depuis l'heure.
fn old_server() -> ScreenStore {
    let store = ScreenStore::new();
    store.screen_edits.store(false, SeqCst);
    store
}

impl Bench {
    #[track_caller]
    fn line(&self, title: &str) -> Entry {
        find(&self.vm.entries, |line| line.title() == title)
    }

    #[track_caller]
    fn in_screen(&self, title: &str, screen: i32) -> Entry {
        find(&self.vm.entries, |line| {
            line.title() == title && line.dto.screen_list_id == Some(screen)
        })
    }

    fn choose(&self, line: &Entry) {
        self.vm.selected_entry.set(Some(line.clone()));
    }

    fn choose_header(&self, screen: i32) {
        let first = self.in_screen("Ouverture", screen);
        self.choose(&first);
        self.vm.selected_screen.set(Some(first));
    }

    fn rows(&self) -> Vec<LogRow> {
        self.page.rows.to_vec()
    }

    #[track_caller]
    fn header_row(&self, screen: i32) -> LogRow {
        let of = |row: &LogRow| row.as_screen().is_some_and(|row| row.first.dto.screen_list_id == Some(screen));
        self.rows().into_iter().find(of).expect("pas d'en-tete")
    }

    fn titles(&self) -> String {
        let title = |line: &Entry| match line.dto.screen_list_id {
            Some(PUB15) => format!("{}/15", line.title()),
            Some(_) => format!("{}/45", line.title()),
            None => line.title().to_owned(),
        };
        self.vm.entries.with(|lines| lines.iter().map(title).collect::<Vec<_>>().join(" "))
    }

    fn status(&self) -> String {
        self.vm.status.get()
    }

    #[track_caller]
    fn asked(&self, index: usize) -> ConfirmRequest {
        self.dialogs.asked.borrow().get(index).cloned().expect("aucune question")
    }
}

// ---- en-tete d'ecran

#[test]
fn the_header_of_a_screen_is_a_selection_of_its_own_and_delete_removes_the_screen_from_the_hour() {
    let desk = open(ScreenStore::new(), &[true]);
    let vm = &desk.vm;
    let header = desk.header_row(PUB15);
    desk.page.selected_row.set(Some(header.clone()));
    let first = &header.as_screen().unwrap().first;
    let chosen = desk.page.selected_row.get().unwrap();
    assert!(Rc::ptr_eq(&chosen.as_screen().unwrap().first, first), "l'en-tete reste choisi");
    assert!(Rc::ptr_eq(&vm.selected_screen.get().unwrap(), first));
    assert!(
        desk.rows().iter().filter_map(LogRow::as_line).all(|row| !row.is_selected.get()),
        "aucune ligne n'est cochee"
    );
    assert_eq!(vm.remove_label(), "Retirer l'écran de cette heure…");
    assert_eq!(vm.move_up_label(), "Monter l'écran");
    assert!(
        vm.selected_screen_hint()
            .starts_with("Écran « Écran pub H15 » : Suppr le retire de cette heure")
    );
    assert!(
        vm.screen_remove_hint(first)
            .starts_with("Retirer l'écran de cette heure (Suppr sur l'en-tête)")
    );

    assert!(run(&vm.remove_selected_command));
    assert_eq!(desk.dialogs.asked.borrow().len(), 1);
    assert_eq!(desk.asked(0).question, "Retirer l'écran « Écran pub H15 » de l'heure 10:00 ?");
    assert_eq!(desk.store.calls(), ["screen:1"]);
    assert!(!desk.titles().contains("/15"));
    assert_eq!(desk.status(), "Écran « Écran pub H15 » retiré de l'heure 10:00");

    // Choisir une ligne ordinaire : plus d'en-tete choisi.
    let of_a = |row: &LogRow| row.as_line().is_some_and(|row| row.entry.title() == "A");
    let row = desk.rows().into_iter().find(of_a);
    desk.page.selected_row.set(row);
    assert!(vm.selected_screen.get().is_none());
    assert_eq!(vm.remove_label(), "Retirer", "le libelle d'une ligne ordinaire");
}

// ---- ligne d'ecran

#[test]
fn delete_on_a_screen_line_removes_it_from_the_screen_for_this_hour_and_names_the_campaign() {
    let desk = open(ScreenStore::new(), &[true]);
    let vm = &desk.vm;
    desk.choose(&desk.line("Garage"));
    assert_eq!(vm.remove_label(), "Retirer de l'écran (cette heure)…");
    assert!(!can(&vm.replace_selected_command), "remplacer se fait dans la liste de l'ecran");
    let hint = vm.selected_screen_hint();
    assert!(hint.contains("Suppr la retire de l'écran pour cette heure"), "{hint}");
    assert!(hint.contains("Remplacer se fait dans la liste de l'écran"), "{hint}");

    assert!(run(&vm.remove_selected_command));
    assert_eq!(desk.dialogs.asked.borrow().len(), 1);
    let ask = desk.asked(0);
    assert_eq!(ask.question, "Retirer « Artiste — Garage » de l'écran « Écran pub H15 » à 10:00 ?");
    assert!(ask.detail.contains("La campagne « Garage » garde sa réservation"), "{}", ask.detail);
    assert_eq!(ask.severity, ConfirmSeverity::Destructive);
    assert_eq!(desk.store.calls(), ["line:1:4"]);
    assert_eq!(
        desk.titles(),
        "A B Ouverture/15 Festival/15 Fermeture/15 C Ouverture/45 Soldes/45 Fermeture/45 D"
    );
    let selected = vm.selected_entry.get().unwrap();
    assert_eq!(
        selected.position(),
        3,
        "les copies ont de nouveaux identifiants : la selection suit la position"
    );
    assert_eq!(
        desk.status(),
        "« Artiste — Garage » retiré de l'écran « Écran pub H15 » de 10:00 (la campagne « Garage » garde sa réservation)"
    );
}

#[test]
fn removing_the_last_spot_offers_the_whole_screen_first_then_the_spot_alone() {
    let cases: [(&[bool], &[&str]); 3] = [
        (&[true], &["screen:2"]),
        (&[false, true], &["line:2:9"]),
        // Ni l'un ni l'autre.
        (&[false, false], &[]),
    ];
    for (answers, calls) in cases {
        let desk = open(ScreenStore::new(), answers);
        desk.choose(&desk.line("Soldes"));
        run(&desk.vm.remove_selected_command);
        let ask = desk.asked(0);
        assert_eq!(ask.question, "Retirer l'écran « Écran pub H45 » entier de l'heure 10:00 ?");
        assert_eq!(ask.verb, "Retirer l'écran entier");
        assert_eq!(ask.safe_choice, "Autre choix…");
        assert!(
            ask.detail.contains("est le dernier élément de l'écran hors habillage"),
            "{}",
            ask.detail
        );
        assert!(ask.detail.contains("« Artiste — Ouverture »"), "{}", ask.detail);
        if answers.len() > 1 {
            assert_eq!(desk.asked(1).verb, "Retirer le spot seul");
        }
        assert_eq!(
            desk.dialogs.asked.borrow().len(),
            answers.len(),
            "pas de seconde confirmation pour l'ecran entier"
        );
        assert_eq!(desk.store.calls(), calls);
    }
}

#[test]
fn the_last_line_that_is_not_dressing_counts_for_the_last_spot_question_whatever_its_kind() {
    let store = ScreenStore::new();
    {
        // H45 : ouverture, une promo (pas une pub), fermeture.
        let mut hours = store.hours.lock().unwrap();
        let promo = &mut hours.get_mut(&at_time(10, 0)).unwrap().entries[8];
        promo.kind = ItemKind::Other;
        promo.title = "Promo".to_owned();
    }
    let desk = open(store, &[true]);
    desk.choose(&desk.line("Promo"));
    run(&desk.vm.remove_selected_command);
    assert_eq!(desk.asked(0).verb, "Retirer l'écran entier");
    assert_eq!(desk.store.calls(), ["screen:2"]);
}

// ---- monter, descendre

#[test]
fn moving_up_the_line_after_a_screen_passes_the_whole_screen_even_on_a_1_30_server_and_the_status_tells_the_real_place() {
    let desk = open(old_server(), &[true]);
    let vm = &desk.vm;
    desk.choose(&desk.line("C"));
    assert_eq!(vm.move_up_label(), "Monter la ligne");
    assert!(run(&vm.move_up_command));
    assert_eq!(desk.store.calls(), ["move:7:2"], "au bord de l'ecran, pas au milieu");
    assert!(desk.titles().starts_with("A B C Ouverture/15"), "{}", desk.titles());
    assert_eq!(desk.status(), "Déplacé en position 3");

    desk.choose(&desk.line("B"));
    run(&vm.move_down_command);
    assert_eq!(desk.store.last_call(), "move:2:2", "B descend sous C");
    desk.choose(&desk.line("B"));
    run(&vm.move_down_command);
    assert_eq!(desk.store.last_call(), "move:2:6", "puis saute l'ecran entier");
    assert_eq!(
        desk.titles(),
        "A C Ouverture/15 Garage/15 Festival/15 Fermeture/15 B Ouverture/45 Soldes/45 Fermeture/45 D"
    );
}

#[test]
fn ctrl_up_on_a_screen_moves_it_whole_by_one_step_and_its_fixed_time_stays_at_the_same_instant() {
    let desk = open(ScreenStore::new(), &[true]);
    let vm = &desk.vm;
    desk.page.selected_row.set(Some(desk.header_row(PUB15)));
    assert!(run(&vm.move_up_command));
    assert_eq!(
        desk.store.calls(),
        ["movescreen:1:1:v4"],
        "un cran = la ligne B ; version lue envoyee"
    );
    assert_eq!(
        desk.titles(),
        "A Ouverture/15 Garage/15 Festival/15 Fermeture/15 B C Ouverture/45 Soldes/45 Fermeture/45 D"
    );
    let header = vm.selected_screen.get().expect("l'en-tete reste choisi");
    assert_eq!(header.title(), "Ouverture");
    // Le faux serveur ne recalcule pas les departs.
    assert_eq!(
        desk.status(),
        "Écran « Écran pub H15 » déplacé : il commence à 10:01:00 ; l'heure fixe de 10:15:00 reste au même instant : elle passe à « Artiste — C »"
    );

    // Depuis une ligne de l'ecran : l'ecran entier descend, un autre ecran compte pour un seul cran.
    desk.choose(&desk.line("Garage"));
    assert_eq!(vm.move_down_label(), "Descendre l'écran");
    run(&vm.move_down_command);
    run(&vm.move_down_command);
    desk.choose(&desk.in_screen("Ouverture", PUB15));
    run(&vm.move_down_command);
    assert_eq!(
        desk.store.calls()[1..],
        ["movescreen:1:2:v5", "movescreen:1:3:v6", "movescreen:1:6:v7"]
    );
    assert_eq!(
        desk.titles(),
        "A B C Ouverture/45 Soldes/45 Fermeture/45 Ouverture/15 Garage/15 Festival/15 Fermeture/15 D"
    );
    desk.choose(&desk.in_screen("Ouverture", PUB15));
    run(&vm.move_down_command);
    assert!(!can(&vm.move_down_command), "en bas de l'heure");
}

#[test]
fn on_a_1_30_server_screen_gestures_are_greyed_with_the_reason_and_the_whole_screen_still_goes() {
    let desk = open(old_server(), &[true]);
    let vm = &desk.vm;
    assert!(!vm.show_screen_edits_in_hour());
    let garage = desk.line("Garage");
    desk.choose(&garage);
    assert!(!can(&vm.remove_selected_command));
    assert!(!can(&vm.move_up_command));
    assert_eq!(vm.remove_hint(), TOO_OLD);
    assert_eq!(vm.move_hint(), TOO_OLD);
    assert!(vm.selected_screen_hint().ends_with(TOO_OLD));
    assert!(!vm.can_drag_row(Some(&garage), false));
    assert_eq!(vm.drag_refusal(Some(&garage), false).as_deref(), Some(TOO_OLD));

    // L'en-tete : « Retirer l'écran de cette heure » reste possible.
    desk.choose_header(PUB15);
    assert!(can(&vm.remove_selected_command));
    assert!(!can(&vm.move_up_command));
    assert!(desk.store.calls().is_empty());
}

#[test]
fn a_screen_moved_whose_fixed_time_would_cut_a_line_asks_and_defaults_to_a_soft_time() {
    let cases = [
        (
            false,
            "movescreen:1:1:v4:MakeSoft",
            "l'heure de 10:15:00 passe à « Artiste — C », en heure souple : rien n'est coupé",
        ),
        (
            true,
            "movescreen:1:1:v4:KeepFixed",
            "l'heure fixe de 10:15:00 reste au même instant : elle passe à « Artiste — C »",
        ),
    ];
    for (keep, call, status) in cases {
        let store = ScreenStore::new();
        store.cut_ms.store(89_000, SeqCst);
        let desk = open(store, &[keep]);
        desk.choose_header(PUB15);
        run(&desk.vm.move_up_command);
        assert_eq!(desk.dialogs.asked.borrow().len(), 1);
        let ask = desk.asked(0);
        assert_eq!(
            ask.question,
            "Déplacer l'écran « Écran pub H15 » : que faire de son heure fixe de 10:15:00 ?"
        );
        assert!(ask.detail.contains("elle couperait « Artiste — B » de 1:29"), "{}", ask.detail);
        assert_eq!(ask.verb, "Garder l'heure fixe 10:15:00 (coupe « Artiste — B » de 1:29)");
        assert_eq!(
            ask.safe_choice, "Rendre l'heure souple (pas de coupure)",
            "aucune coupure par defaut"
        );
        assert_eq!(desk.store.calls(), [call]);
        assert!(desk.status().ends_with(status), "{}", desk.status());
    }

    let quiet = open(ScreenStore::new(), &[true]);
    quiet.choose_header(PUB15);
    run(&quiet.vm.move_up_command);
    assert_eq!(quiet.store.calls().len(), 1);
    assert!(quiet.dialogs.asked.borrow().is_empty(), "sans coupure : aucune question");
}

// ---- glisser-deposer

#[test]
fn a_screen_dropped_on_counts_as_one_block_and_a_screen_dragged_goes_whole() {
    let desk = open(ScreenStore::new(), &[true]);
    let vm = desk.vm.clone();
    let [a, c, d] = ["A", "C", "D"].map(|title| desk.line(title));
    let [garage, festival, soldes] = ["Garage", "Festival", "Soldes"].map(|title| desk.line(title));
    let [opening, closing] = ["Ouverture", "Fermeture"].map(|title| desk.in_screen(title, PUB15));
    let place = |line: &Entry, header, target: &Entry, target_header, after| {
        vm.drop_position_for(Some(line), header, Some(target), target_header, after)
    };
    let edge = |target: &Entry, after| {
        let (line, is_after) = LogEditorViewModel::drop_edge(target, false, after).unwrap();
        (line.id(), is_after)
    };

    assert_eq!(
        place(&c, false, &garage, false, false),
        Some(2),
        "moitie haute de l'ecran : avant lui"
    );
    assert_eq!(edge(&garage, false), (opening.id(), false), "le trait se pose au bord de l'ecran");
    assert_eq!(
        place(&a, false, &festival, false, true),
        Some(5),
        "apres l'ecran : A quitte d'abord sa place"
    );
    assert_eq!(edge(&festival, true), (closing.id(), true));
    assert_eq!(place(&a, false, &opening, true, true), Some(1), "l'en-tete vaut « avant l'écran »");
    assert_eq!(place(&c, false, &closing, false, true), None, "meme place");

    // L'ecran attrape par une ligne ou par son en-tete part en entier.
    assert!(vm.can_drag_row(Some(&garage), false));
    assert_eq!(
        place(&garage, false, &d, false, true),
        Some(7),
        "fin de l'heure, sans les 4 lignes de l'ecran"
    );
    assert_eq!(place(&opening, true, &a, false, false), Some(0));
    assert_eq!(place(&opening, true, &festival, false, false), None, "sur lui-meme");
    assert_eq!(place(&opening, true, &soldes, false, true), Some(6), "apres H45 entier");

    done!(vm.drop_row(&opening, true, 6));
    assert_eq!(desk.store.calls(), ["movescreen:1:6:v4"]);
    let a = desk.line("A");
    done!(vm.drop_row(&a, false, 1));
    assert_eq!(desk.store.last_call(), "move:1:1");
}

#[test]
fn a_refused_drop_says_why() {
    let desk = open(ScreenStore::new(), &[true]);
    let vm = &desk.vm;
    let (a, garage) = (desk.line("A"), desk.line("Garage"));
    let other = find(&vm.hours, |hour| hour.hour_start_utc == at_time(11, 0)).lines()[0].clone();
    assert_eq!(vm.drop_position_for(Some(&a), false, Some(&other), false, false), None);
    assert_eq!(
        vm.drop_refusal(Some(&a), false, Some(&other)).unwrap(),
        "Une ligne ne change pas d'heure en la glissant : retirez-la ici, puis ajoutez-la à l'heure voulue depuis le volet Médiathèque (Ctrl+M)."
    );
    let refusal = vm.drop_refusal(Some(&garage), false, Some(&other)).unwrap();
    assert!(refusal.starts_with("Un écran ne change pas d'heure"), "{refusal}");
    vm.show_refusal("Heure passée.");
    assert_eq!(desk.status(), "Heure passée.");
    assert!(vm.has_error.get());
}

// ---- sans reponse

#[test]
fn without_an_answer_the_post_says_maybe_and_reads_the_hour_again() {
    let store = ScreenStore::new();
    *store.fail.lock().unwrap() = Some(log_edit_outcome::LINE_REMOVAL);
    let desk = open(store, &[true]);
    let reads = desk.store.reads.load(SeqCst);
    desk.choose(&desk.line("Garage"));
    run(&desk.vm.remove_selected_command);
    assert_eq!(desk.status(), log_edit_outcome::LINE_REMOVAL);
    assert!(!desk.vm.has_error.get(), "jamais « refusé » : le serveur n'a rien dit");
    assert!(desk.store.reads.load(SeqCst) > reads, "l'heure est relue");

    *desk.store.fail.lock().unwrap() = Some(log_edit_outcome::SCREEN_REMOVAL);
    desk.choose_header(PUB45);
    run(&desk.vm.remove_selected_command);
    assert_eq!(desk.status(), log_edit_outcome::SCREEN_REMOVAL);
}
