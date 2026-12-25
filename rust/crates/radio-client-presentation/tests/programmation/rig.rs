//! Un poste de demonstration ouvert sur la Programmation, a une heure fixe.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use chrono::{NaiveDate, NaiveDateTime};
use radio_client_core::log_store::LogStore as _;
use radio_client_presentation::{
    local_time::{machine_zone, zone_to_utc},
    programming::{LogLineRow, LogRow, LogScreenRow, ProgrammingOptions, ProgrammingScreenViewModel, ProgrammingTab},
    services::{ConfirmRequest, demo_log_store::DemoLogStore},
    shell::{ScreenModules, shortcut_map},
    shortcuts::shortcut_catalog,
    view_models::{LogEditorViewModel, LogEntryViewModel, LogHourViewModel},
};
use radio_contracts::{AccountAccess, DateTime, GenerationRequestDto, GridAssignmentDto, PermissionRuleDto, UserRole};
use radio_ui::{model::Command, value::Value};

use super::fake_page::FakePages;
use super::support::{done, find, plus_hours, run};
use crate::harness::{DemoPost, PostOptions, settle, wait, wait_until};

/// Mercredi 18 novembre 2026, 14:20 au poste.
pub fn opening() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 11, 18).unwrap().and_hms_opt(14, 20, 0).unwrap()
}

pub fn utc(local: NaiveDateTime) -> DateTime {
    zone_to_utc(local, machine_zone())
}

/// L'heure en cours.
pub fn this_hour() -> DateTime {
    utc(opening().date().and_hms_opt(14, 0, 0).unwrap())
}

/// Demain 10:00 : planifiee, avec un ecran pub.
pub fn planned_hour() -> DateTime {
    utc(opening().date().succ_opt().unwrap().and_hms_opt(10, 0, 0).unwrap())
}

/// Un compte qui n'a que ces droits.
pub fn only(rights: &[&str]) -> AccountAccess {
    let rule = |code: &&str| PermissionRuleDto {
        pattern: (*code).to_owned(),
        ..PermissionRuleDto::default()
    };
    AccountAccess::new(true, false, rights.iter().map(rule).collect())
}

#[derive(Default)]
pub struct RigOptions {
    pub role: Option<UserRole>,
    pub access: Option<AccountAccess>,
    pub programming: Option<Rc<dyn Fn() -> ProgrammingOptions>>,
}

pub struct Rig {
    pub post: DemoPost,
    pub prog: Rc<ProgrammingScreenViewModel>,
    pub log: Rc<LogEditorViewModel>,
    pub demo: Arc<DemoLogStore>,
    /// Temps passe depuis l'ouverture, pour l'ecran.
    elapsed_ms: Rc<Cell<i64>>,
}

impl Rig {
    pub fn new() -> Self {
        Self::with(RigOptions::default(), |_| ())
    }

    /// `setup` regle le LOG de la demonstration avant que l'ecran ne le lise.
    pub fn with(options: RigOptions, setup: impl FnOnce(&Arc<DemoLogStore>)) -> Self {
        let demo = Rc::new(RefCell::new(None));
        let (receive, build) = (demo.clone(), options.programming);
        let elapsed_ms = Rc::new(Cell::new(0));
        let elapsed = elapsed_ms.clone();
        let screens = ScreenModules::default().with("programmation", move |site| {
            let (at, elapsed) = (utc(opening()), elapsed.clone());
            let base = build.as_ref().map(|build| build()).unwrap_or_default();
            let options = ProgrammingOptions {
                utc_now: Rc::new(move || at.add_ms(elapsed.get())),
                ..base
            };
            ProgrammingScreenViewModel::with(site, options)
        });
        let post = DemoPost::open(PostOptions {
            role: options.role,
            access: options.access,
            now: Some(opening()),
            log: Some(Rc::new(move |log: &Arc<DemoLogStore>| {
                receive.replace(Some(log.clone()));
            })),
            screens,
            ..PostOptions::default()
        });
        let demo = demo.take().unwrap();
        setup(&demo);
        let prog: Rc<ProgrammingScreenViewModel> = post.shell.screen("programmation").unwrap();
        let rig = Self {
            log: prog.log.clone(),
            post,
            prog,
            demo,
            elapsed_ms,
        };
        rig.post.shell.navigate("programmation");
        rig.rest();
        rig
    }

    /// Avec de faux onglets d'edition.
    pub fn with_pages(pages: &FakePages) -> Self {
        let options = RigOptions {
            programming: Some(pages.options()),
            ..RigOptions::default()
        };
        Self::with(options, |_| ())
    }

    pub fn pass(&self, seconds: i64) {
        self.elapsed_ms.set(self.elapsed_ms.get() + seconds * 1000);
    }

    /// Un message « sync » : ces donnees ont change ailleurs.
    pub fn changed_elsewhere(&self, domains: &[&str]) {
        self.post.session.sync.notify(domains);
        self.rest();
    }

    /// Ouvert sur cette heure.
    pub fn at(hour: DateTime, setup: impl FnOnce(&Arc<DemoLogStore>)) -> Self {
        let rig = Self::with(RigOptions::default(), setup);
        rig.go(hour);
        rig
    }

    /// Toutes les lectures sont finies.
    #[track_caller]
    pub fn rest(&self) {
        for _ in 0..2 {
            self.post.tick(2);
            settle();
            wait_until("la fin d'une lecture", || !self.log.is_busy.get());
        }
        self.post.tick(1);
    }

    #[track_caller]
    pub fn go(&self, hour: DateTime) {
        let log = self.log.clone();
        done!(log.go_to_entry(hour, -1));
        self.rest();
        assert_eq!(self.hour().hour_start_utc, hour);
    }

    /// L'heure choisie.
    #[track_caller]
    pub fn hour(&self) -> Rc<LogHourViewModel> {
        self.log.selected_hour.get().expect("aucune heure choisie")
    }

    #[track_caller]
    pub fn hour_at(&self, start: DateTime) -> Rc<LogHourViewModel> {
        find(&self.log.hours, |hour| hour.hour_start_utc == start)
    }

    #[track_caller]
    pub fn next_hour(&self) -> Rc<LogHourViewModel> {
        self.hour_at(plus_hours(self.hour().hour_start_utc, 1))
    }

    #[track_caller]
    pub fn selected(&self) -> Rc<LogEntryViewModel> {
        self.log.selected_entry.get().expect("aucune ligne choisie")
    }

    pub fn select(&self, entry: &Rc<LogEntryViewModel>) {
        self.log.selected_entry.set(Some(entry.clone()));
    }

    /// Clic simple sur une ligne : la liste la choisit, puis la page le dit au LOG.
    #[track_caller]
    pub fn click(&self, entry: &Rc<LogEntryViewModel>) {
        self.log.plain_click(entry);
        let rows = self.line_rows();
        let row = rows.into_iter().find(|row| row.entry.id() == entry.id()).expect("ligne repliee");
        self.prog.log_page.selected_row.set(Some(LogRow::Line(row)));
        self.rest();
    }

    pub fn status(&self) -> String {
        self.log.status.get()
    }

    /// L'ecran affiche.
    pub fn screen_key(&self) -> &'static str {
        self.post.shell.current_screen().unwrap().base().key
    }

    /// Une touche dans la fenetre : l'ecran d'abord, puis les raccourcis globaux. Faux si rien ne l'a prise.
    pub fn press(&self, gesture: &str) -> bool {
        self.type_key(gesture, false)
    }

    /// La meme, le clavier dans un champ.
    pub fn type_key(&self, gesture: &str, in_text_input: bool) -> bool {
        let chord = shortcut_catalog::parse_keys(gesture).unwrap();
        let screen = self.post.shell.current_screen().unwrap();
        let taken = screen.handle_key(&chord, in_text_input) || {
            let shortcuts = self.post.shell.shortcuts();
            shortcut_map::find(&shortcuts, &chord).is_some_and(|binding| binding.is_global && binding.execute())
        };
        self.rest();
        taken
    }

    pub fn show(&self, tab: ProgrammingTab) {
        self.prog.selected_tab.set(tab);
        self.rest();
    }

    /// La question affichee.
    #[track_caller]
    pub fn question(&self) -> ConfirmRequest {
        wait_until("une question", || self.post.dialogs.current.get().is_some());
        self.post.dialogs.current.get().unwrap().request.clone()
    }

    pub fn has_question(&self) -> bool {
        self.post.dialogs.current.get().is_some()
    }

    #[track_caller]
    pub fn answer(&self, confirm: bool) {
        self.post.answer(confirm);
        self.rest();
    }

    /// Fait l'action, qui pose une question.
    #[track_caller]
    pub fn ask(&self, command: &Command) -> ConfirmRequest {
        assert!(command.execute(&Value::Null), "action grisée");
        self.question()
    }

    #[track_caller]
    pub fn run_and_answer(&self, command: &Command, confirm: bool) {
        self.ask(command);
        self.answer(confirm);
    }

    #[track_caller]
    pub fn run(&self, command: &Command) {
        assert!(run(command), "action grisée");
        self.rest();
    }

    // ---- liste du jour

    pub fn line_rows(&self) -> Vec<Rc<LogLineRow>> {
        let rows = self.prog.log_page.rows.to_vec();
        rows.iter().filter_map(|row| row.as_line().cloned()).collect()
    }

    pub fn screen_rows(&self) -> Vec<Rc<LogScreenRow>> {
        let rows = self.prog.log_page.rows.to_vec();
        rows.iter().filter_map(|row| row.as_screen().cloned()).collect()
    }

    /// Premier ecran pub de l'heure choisie.
    #[track_caller]
    pub fn first_screen(&self) -> Rc<LogScreenRow> {
        let hour = self.hour();
        let rows = self.screen_rows().into_iter();
        let mut of_hour = rows.filter(|row| row.first.hour().is_some_and(|of| Rc::ptr_eq(&of, &hour)));
        of_hour.next().expect("pas d'ecran dans l'heure")
    }

    /// Lignes de musique de l'heure choisie, hors ecran pub et sans voix posee.
    pub fn music(&self) -> Vec<Rc<LogEntryViewModel>> {
        let lines = self.log.entries.to_vec().into_iter();
        lines
            .filter(|line| line.dto.kind == radio_contracts::ItemKind::Music && !line.is_in_screen() && !line.has_overlay())
            .collect()
    }
}

/// L'ecran PUB15 a chaque heure de la grille, puis huit heures generees depuis demain 10:00 : la principale, et l'ecran la ou il passe.
pub fn generate_screens(demo: &Arc<DemoLogStore>) -> Vec<DateTime> {
    let (from, demo) = (planned_hour(), demo.clone());
    let to = plus_hours(from, 8);
    done!(demo.get_hours(1, from, to)).unwrap();
    let cell = |day, hour| GridAssignmentDto {
        day_of_week: day,
        hour,
        clock_id: 5,
        log_list_id: 1,
        ..GridAssignmentDto::default()
    };
    let cells: Vec<_> = (0..7).flat_map(|day| (0..24).map(move |hour| cell(day, hour))).collect();
    wait({
        let demo = demo.clone();
        async move { demo.set_grid(1, &cells).await }
    })
    .unwrap();
    let request = GenerationRequestDto {
        from_utc: from,
        to_utc: to,
        overwrite: true,
        log_list_id: 1,
        ..GenerationRequestDto::default()
    };
    wait({
        let demo = demo.clone();
        async move { demo.generate_with(1, &request).await }
    })
    .unwrap();
    let hours = done!(demo.get_hours_of(1, from, to, 1)).unwrap();
    hours.iter().map(|hour| hour.hour_start_utc).collect()
}
