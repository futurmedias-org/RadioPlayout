//! Editeur de la grille jour × heure : selection (clic, Ctrl, Maj, glisser, clavier), pinceau, horloge et sequence par case, copier-coller d'une journee,
//! rotations (une couche chacune, « toutes les semaines » en filigrane), exceptions de date, une grille par liste, palette des horloges.

mod cells;
mod clipboard;
mod exceptions;
mod selection;

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    rc::{Rc, Weak},
    sync::Arc,
};

pub use cells::{
    ClockLegendItem, DISPLAY_DAYS, GridCellViewModel, GridExceptionRowViewModel, GridRowViewModel, RotationChoice, day_name, day_short,
    hour_label, is_light_on,
};
use cells::{cases, plural};
use radio_client_core::{Result, log_store::LogStore};
use radio_contracts::{ClockDto, GridAssignmentDto, GridExceptionDto, LogListDto, MusicTemplateDto, grid_rotation, text};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList},
};

use super::{
    ClockItem, DayValue, LogListItem, SequenceChoice,
    clock_planner::{self, NoFacts},
};
use crate::{
    abstractions::{LocalEvent, background, start},
    services::{ConfirmRequest, DialogService, local_now},
    shortcuts::shortcut_catalog,
    text_order::TextKey,
};

/// Valeur d'une case : horloge et sequence. Horloge 0 : case effacee.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct CellValue {
    clock_id: i32,
    sequence_id: Option<i32>,
}

impl CellValue {
    const EMPTY: Self = Self {
        clock_id: 0,
        sequence_id: None,
    };
}

/// Jour (0 : dimanche), heure, rang de la rotation. La premiere rotation est « toutes les semaines ».
type CellKey = (i32, i32, usize);
type Cells = BTreeMap<CellKey, CellValue>;

/// La grille d'une liste, telle que le serveur la rend.
struct Loaded {
    clocks: Vec<ClockDto>,
    templates: Vec<MusicTemplateDto>,
    grid: Vec<GridAssignmentDto>,
    exceptions: Vec<GridExceptionDto>,
}

/// Ce qu'une horloge occupe sur la couche affichee.
#[derive(Debug, Clone, Copy, Default)]
struct Use {
    cells: usize,
    /// Sequence qu'elle recoit le plus souvent.
    usual: Option<i32>,
}

pub struct GridEditorViewModel {
    this: Weak<Self>,
    store: Arc<dyn LogStore>,
    dialogs: Rc<dyn DialogService>,
    station_id: i32,

    loaded: RefCell<Cells>,
    edited: RefCell<Cells>,
    /// Journee copiee, par heure et rotation.
    copied: RefCell<Option<BTreeMap<(i32, usize), CellValue>>>,
    summaries: RefCell<HashMap<i32, String>>,
    uses: RefCell<HashMap<i32, Use>>,
    /// Point de depart du prochain rectangle.
    anchor: RefCell<Option<Rc<GridCellViewModel>>>,
    /// Les choix changent parce que le programme les pose, pas l'operateur.
    is_setting: Cell<bool>,
    /// Liste dont la grille est affichee : la liste choisie, sauf le temps de lire ou de demander.
    shown_list: RefCell<Option<Rc<LogListItem>>>,

    /// Le programmateur veut modifier une horloge ; 0 : ouvrir l'onglet, sans horloge precise.
    pub edit_clock_requested: LocalEvent<i32>,
    /// Des cases ou une exception viennent d'etre ecrites sur le serveur.
    pub written: LocalEvent<()>,
    /// Les cases affichees ont ete recalculees.
    pub rendered: LocalEvent<()>,

    pub rows: Vec<Rc<GridRowViewModel>>,
    pub rotations: Vec<Rc<RotationChoice>>,
    pub clocks: ObservableList<Rc<ClockItem>>,
    /// Palette : les horloges de la liste affichee, et toute horloge deja posee sur la couche.
    pub clock_legend: ObservableList<Rc<ClockLegendItem>>,
    /// Precedees de « Aucune séquence ».
    pub sequences: ObservableList<Rc<SequenceChoice>>,
    pub lists: ObservableList<Rc<LogListItem>>,
    pub exceptions: ObservableList<Rc<GridExceptionRowViewModel>>,

    pub selected_list: Observable<Option<Rc<LogListItem>>>,
    rotation: Observable<Rc<RotationChoice>>,
    pub selected_clock: Observable<Option<Rc<ClockItem>>>,
    sequence: Observable<Rc<SequenceChoice>>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    pub is_busy: Observable<bool>,
    pub dirty_count: Observable<usize>,
    pub selected_count: Observable<usize>,
    pub copy_from_day: Observable<i32>,
    pub copy_to_day: Observable<i32>,
    /// Un clic ou un glisser sur les cases pose directement l'horloge et la sequence choisies.
    pub is_paint_mode: Observable<bool>,
    /// Case courante du clavier.
    pub cursor_cell: Observable<Option<Rc<GridCellViewModel>>>,
    /// Case sous le clic droit : le menu la nomme.
    pub context_cell: Observable<Option<Rc<GridCellViewModel>>>,
    /// Jour copie, en lettres.
    pub clipboard_text: Observable<String>,
    /// Aucune case affectee sur la couche affichee.
    pub is_grid_empty: Observable<bool>,
    /// « 168 cases sur 168 affectées · 168 avec séquence ».
    pub coverage_text: Observable<String>,

    pub new_exception_date: Observable<DayValue>,
    /// Aucune : toute la journee.
    pub new_exception_hour: Observable<Option<i32>>,
    pub new_exception_clock: Observable<Option<Rc<ClockItem>>>,
    exception_sequence: Observable<Rc<SequenceChoice>>,
    pub new_exception_note: Observable<String>,

    pub toggle_cell_command: Command,
    pub select_only_command: Command,
    pub select_range_command: Command,
    pub select_day_command: Command,
    pub select_hour_command: Command,
    pub select_all_command: Command,
    pub clear_selection_command: Command,
    pub move_cursor_command: Command,
    pub extend_cursor_command: Command,
    pub assign_command: Command,
    pub assign_clock_command: Command,
    pub pick_brush_command: Command,
    pub toggle_paint_mode_command: Command,
    pub paint_command: Command,
    pub assign_sequence_command: Command,
    pub clear_cells_command: Command,
    pub copy_day_command: Command,
    pub copy_cursor_day_command: Command,
    pub paste_cursor_day_command: Command,
    pub copy_context_day_command: Command,
    pub paste_context_day_command: Command,
    pub edit_context_clock_command: Command,
    pub edit_selected_clock_command: Command,
    pub open_clocks_command: Command,
    pub save_command: Command,
    pub revert_command: Command,
    pub reload_command: Command,
    pub add_exception_command: Command,
    pub remove_exception_command: Command,
}

bindable!(GridEditorViewModel {
    fn day_headers,
    rows,
    rotations,
    clocks,
    clock_legend,
    sequences,
    lists,
    exceptions,
    selected_list,
    fn selected_rotation = set_selected_rotation,
    selected_clock,
    fn selected_sequence = set_selected_sequence,
    status,
    has_error,
    is_busy,
    dirty_count,
    selected_count,
    copy_from_day,
    copy_to_day,
    is_paint_mode,
    cursor_cell,
    context_cell,
    clipboard_text,
    is_grid_empty,
    coverage_text,
    new_exception_date,
    new_exception_hour,
    new_exception_clock,
    fn new_exception_sequence = set_new_exception_sequence,
    new_exception_note,
    fn shows_list_choice,
    fn is_dirty,
    fn dirty_text,
    fn selection_text,
    fn has_legend,
    fn has_exceptions,
    fn exceptions_header,
    fn brush_text,
    fn paint_text,
    fn has_clipboard,
    fn has_context_clock,
    fn context_assign_text,
    fn context_sequence_text,
    fn context_copy_text,
    fn context_paste_text,
    fn context_edit_clock_text,
    toggle_cell_command,
    select_only_command,
    select_range_command,
    select_day_command,
    select_hour_command,
    select_all_command,
    clear_selection_command,
    move_cursor_command,
    extend_cursor_command,
    assign_command,
    assign_clock_command,
    pick_brush_command,
    toggle_paint_mode_command,
    paint_command,
    assign_sequence_command,
    clear_cells_command,
    copy_day_command,
    copy_cursor_day_command,
    paste_cursor_day_command,
    copy_context_day_command,
    paste_context_day_command,
    edit_context_clock_command,
    edit_selected_clock_command,
    open_clocks_command,
    save_command,
    revert_command,
    reload_command,
    add_exception_command,
    remove_exception_command
});

type ChosenCell = Option<Rc<GridCellViewModel>>;

impl GridEditorViewModel {
    pub fn new(store: Arc<dyn LogStore>, dialogs: Rc<dyn DialogService>, station_id: i32) -> Rc<Self> {
        let rotations: Vec<_> = grid_rotation::all()
            .iter()
            .map(|key| {
                Rc::new(RotationChoice {
                    key: key.clone(),
                    label: grid_rotation::label(key),
                })
            })
            .collect();
        let tomorrow = local_now().date().succ_opt().unwrap_or_default();
        let on_cell = |this: &Weak<Self>, action: fn(&Self, &Rc<GridCellViewModel>)| {
            Command::with(this, move |grid: &Self, cell: ChosenCell| {
                if let Some(cell) = cell {
                    action(grid, &cell);
                }
            })
        };
        let has_selection = |grid: &Self| grid.selected_count.get() > 0 && !grid.is_busy.get();
        let can_save = |grid: &Self| grid.dirty_count.get() > 0 && !grid.is_busy.get();
        let grid = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            store,
            dialogs,
            station_id,
            loaded: RefCell::default(),
            edited: RefCell::default(),
            copied: RefCell::default(),
            summaries: RefCell::default(),
            uses: RefCell::default(),
            anchor: RefCell::default(),
            is_setting: Cell::default(),
            shown_list: RefCell::default(),
            edit_clock_requested: LocalEvent::new(),
            written: LocalEvent::new(),
            rendered: LocalEvent::new(),
            rows: (0..24).map(GridRowViewModel::new).collect(),
            clocks: ObservableList::new(),
            clock_legend: ObservableList::new(),
            sequences: ObservableList::new(),
            lists: ObservableList::new(),
            exceptions: ObservableList::new(),
            selected_list: Observable::default(),
            rotation: Observable::new(rotations[0].clone()),
            rotations,
            selected_clock: Observable::default(),
            sequence: Observable::new(SequenceChoice::none()),
            status: Observable::default(),
            has_error: Observable::default(),
            is_busy: Observable::default(),
            dirty_count: Observable::default(),
            selected_count: Observable::default(),
            copy_from_day: Observable::new(1),
            copy_to_day: Observable::new(2),
            is_paint_mode: Observable::default(),
            cursor_cell: Observable::default(),
            context_cell: Observable::default(),
            clipboard_text: Observable::default(),
            is_grid_empty: Observable::default(),
            coverage_text: Observable::default(),
            new_exception_date: Observable::new(DayValue(tomorrow)),
            new_exception_hour: Observable::default(),
            new_exception_clock: Observable::default(),
            exception_sequence: Observable::new(SequenceChoice::none()),
            new_exception_note: Observable::default(),
            toggle_cell_command: on_cell(this, Self::toggle_cell),
            select_only_command: on_cell(this, Self::select_only),
            select_range_command: on_cell(this, |grid, cell| grid.select_range(cell, false)),
            select_day_command: Command::with(this, |grid: &Self, day: i32| grid.toggle_cells(|cell| cell.day_of_week == day)),
            select_hour_command: Command::with(this, |grid: &Self, hour: i32| grid.toggle_cells(|cell| cell.hour == hour)),
            select_all_command: Command::new(this, |grid: &Self| grid.toggle_cells(|_| true)),
            clear_selection_command: Command::new(this, Self::clear_selection),
            move_cursor_command: Command::with(this, |grid: &Self, direction: String| grid.step(&direction, false)),
            extend_cursor_command: Command::with(this, |grid: &Self, direction: String| grid.step(&direction, true)),
            assign_command: Command::new(this, Self::assign)
                .when(this, move |grid| grid.selected_clock.with(Option::is_some) && has_selection(grid)),
            assign_clock_command: Command::with(this, |grid: &Self, clock: Option<Rc<ClockItem>>| {
                if let Some(clock) = clock {
                    grid.assign_clock(&clock);
                }
            }),
            pick_brush_command: Command::with(this, |grid: &Self, item: Option<Rc<ClockLegendItem>>| {
                if let Some(item) = item {
                    grid.pick_brush(&item.clock);
                }
            }),
            toggle_paint_mode_command: Command::new(this, |grid: &Self| {
                grid.is_paint_mode.set(!grid.is_paint_mode.get());
            }),
            paint_command: on_cell(this, Self::paint),
            assign_sequence_command: Command::new(this, Self::assign_sequence).when(this, has_selection),
            clear_cells_command: Command::new(this, |grid: &Self| {
                grid.set_cells(&grid.selected_cells(), |_| Some(CellValue::EMPTY), "effacée{s}");
            })
            .when(this, has_selection),
            copy_day_command: Command::new(this, |grid: &Self| grid.copy_day(grid.copy_from_day.get(), grid.copy_to_day.get()))
                .when(this, |grid| {
                    !grid.is_busy.get() && grid.copy_from_day.get() != grid.copy_to_day.get()
                }),
            copy_cursor_day_command: Command::new(this, Self::copy_cursor_day),
            paste_cursor_day_command: Command::new(this, Self::paste_cursor_day).when(this, Self::has_clipboard),
            copy_context_day_command: Command::new(this, |grid: &Self| {
                if let Some(cell) = grid.context_cell.get() {
                    grid.copy_day_of(cell.day_of_week);
                }
            }),
            paste_context_day_command: Command::new(this, |grid: &Self| {
                if let Some(cell) = grid.context_cell.get() {
                    grid.paste_day_to(cell.day_of_week);
                }
            })
            .when(this, |grid| grid.has_clipboard() && grid.context_cell.with(Option::is_some)),
            edit_context_clock_command: Command::new(this, |grid: &Self| {
                if let Some(cell) = grid.context_cell.get().filter(|cell| cell.has_clock()) {
                    grid.edit_clock_requested.raise(&cell.clock_id.get());
                }
            })
            .when(this, Self::has_context_clock),
            edit_selected_clock_command: Command::new(this, |grid: &Self| {
                if let Some(clock) = grid.selected_clock.get() {
                    grid.edit_clock_requested.raise(&clock.id());
                }
            })
            .when(this, |grid| grid.selected_clock.with(Option::is_some)),
            open_clocks_command: Command::new(this, |grid: &Self| grid.edit_clock_requested.raise(&0)),
            save_command: Command::future(this, |grid: Rc<Self>| async move { grid.save().await }).when(this, can_save),
            revert_command: Command::new(this, Self::revert).when(this, can_save),
            reload_command: Command::future(this, |grid: Rc<Self>| async move { grid.load().await }),
            add_exception_command: Command::future(this, |grid: Rc<Self>| async move { grid.add_exception().await }),
            remove_exception_command: Command::future_with(this, |grid: Rc<Self>, row: Option<Rc<GridExceptionRowViewModel>>| async move {
                if let Some(row) = row {
                    grid.remove_exception(row).await;
                }
            }),
        });
        grid.sequences.push(SequenceChoice::none());
        grid.follow();
        grid
    }

    fn follow(&self) {
        let this = &self.this;
        self.selected_list.changed(this, |grid, list| {
            if list.is_some()
                && !grid.is_setting.get()
                && let Some(grid) = grid.this.upgrade()
            {
                start(async move { grid.load().await });
            }
        });
        self.rotation.changed(this, |grid, _| grid.render());
        self.selected_clock.changed(this, |grid, _| {
            if !grid.is_setting.get() {
                grid.render_legend();
            }
        });
        let before = RefCell::new(None::<Rc<GridCellViewModel>>);
        self.cursor_cell.changed(this, move |_, cell| {
            if let Some(cell) = cell {
                cell.is_cursor.set(true);
            }
            if let Some(left) = before.replace(cell.clone()).filter(|left| Some(left) != cell.as_ref()) {
                left.is_cursor.set(false);
            }
        });
    }

    /// Pose des choix sans que la grille les prenne pour ceux de l'operateur.
    fn quietly(&self, set: impl FnOnce()) {
        self.is_setting.set(true);
        set();
        self.is_setting.set(false);
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text);
        self.has_error.set(is_error);
    }

    // ------------------------------------------------------------------ choix et textes

    pub fn day_headers(&self) -> Vec<String> {
        DISPLAY_DAYS.map(day_short).to_vec()
    }

    pub fn selected_rotation(&self) -> Rc<RotationChoice> {
        self.rotation.get()
    }

    /// Un null venu de la liste est ignore, comme pour les sequences.
    pub fn set_selected_rotation(&self, value: Option<Rc<RotationChoice>>) {
        if let Some(value) = value {
            self.rotation.set(value);
        }
    }

    pub fn selected_sequence(&self) -> Rc<SequenceChoice> {
        self.sequence.get()
    }

    pub fn set_selected_sequence(&self, value: Option<Rc<SequenceChoice>>) {
        if let Some(value) = value {
            self.sequence.set(value);
        }
    }

    pub fn new_exception_sequence(&self) -> Rc<SequenceChoice> {
        self.exception_sequence.get()
    }

    pub fn set_new_exception_sequence(&self, value: Option<Rc<SequenceChoice>>) {
        if let Some(value) = value {
            self.exception_sequence.set(value);
        }
    }

    pub fn list_id(&self) -> i32 {
        self.selected_list
            .with(|list| list.as_ref().map_or(LogListDto::MAIN_ID, |list| list.0.id))
    }

    /// Une seule liste : rien a choisir.
    pub fn shows_list_choice(&self) -> bool {
        self.lists.len() > 1
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty_count.get() > 0
    }

    pub fn dirty_text(&self) -> String {
        match self.dirty_count.get() {
            0 => String::new(),
            count => {
                let s = plural(count);
                format!("{count} case{s} modifiée{s}, non enregistrée{s}")
            }
        }
    }

    pub fn selection_text(&self) -> String {
        match self.selected_count.get() {
            0 => "aucune case sélectionnée".to_owned(),
            count => format!("{} sélectionnée{}", cases(count), plural(count)),
        }
    }

    pub fn has_legend(&self) -> bool {
        !self.clock_legend.is_empty()
    }

    pub fn has_exceptions(&self) -> bool {
        !self.exceptions.is_empty()
    }

    pub fn exceptions_header(&self) -> String {
        match self.exceptions.len() {
            0 => "Exceptions de date".to_owned(),
            count => format!("Exceptions de date ({count})"),
        }
    }

    /// « MATIN + JOURNEE » : ce que posent le pinceau, Entrée et « Affecter ».
    pub fn brush_text(&self) -> String {
        self.selected_clock.with(|clock| match clock {
            None => "aucune horloge choisie".to_owned(),
            Some(clock) => self.with_sequence(clock.code()),
        })
    }

    fn with_sequence(&self, clock_code: &str) -> String {
        self.sequence.with(|sequence| match sequence.id {
            None => clock_code.to_owned(),
            Some(_) => format!("{clock_code} + {}", sequence.code),
        })
    }

    pub fn paint_text(&self) -> String {
        if !self.is_paint_mode.get() {
            return String::new();
        }
        format!(
            "PINCEAU : {} · cliquez ou glissez sur les cases ({} ou {} pour arrêter)",
            self.brush_text(),
            shortcut_catalog::display("Escape"),
            shortcut_catalog::display("Ctrl+B")
        )
    }

    pub fn has_context_clock(&self) -> bool {
        self.context_cell.with(|cell| cell.as_ref().is_some_and(|cell| cell.has_clock()))
    }

    pub fn context_assign_text(&self) -> String {
        format!("Affecter : {}", self.brush_text())
    }

    pub fn context_sequence_text(&self) -> String {
        self.sequence.with(|sequence| match sequence.id {
            None => "Retirer la séquence (horloge gardée)".to_owned(),
            Some(_) => format!("Séquence seule : {} (horloge gardée)", sequence.code),
        })
    }

    pub fn context_edit_clock_text(&self) -> String {
        match self.context_cell.get().filter(|cell| cell.has_clock()) {
            Some(cell) => format!("Modifier l'horloge {}…", cell.clock_code.get()),
            None => "Modifier l'horloge… (case vide)".to_owned(),
        }
    }

    // ------------------------------------------------------------------ chargement

    /// Lit la grille de la liste choisie. Avec des cases modifiees, on demande d'abord ; un refus garde la grille et sa liste.
    pub async fn load(&self) {
        let count = self.dirty_count.get();
        if count > 0 {
            let kept = if count > 1 {
                "ne sont pas enregistrées"
            } else {
                "n'est pas enregistrée"
            };
            let question = ConfirmRequest::destructive(
                "Abandonner les cases modifiées ?",
                format!("{} de la grille {kept} : elles reprendront leur valeur enregistrée.", cases(count)),
                "Abandonner les modifications",
            );
            if !self.dialogs.confirm(question.or_else("Continuer l'édition")).await {
                self.quietly(|| {
                    self.selected_list.set(self.shown_list.borrow().clone());
                });
                return;
            }
        }
        self.is_busy.set(true);
        if let Err(error) = self.read_all().await {
            self.set_status(format!("Grille indisponible : {error}"), true);
        }
        self.is_busy.set(false);
    }

    /// Tout est lu avant de toucher a l'affichage : une lecture qui echoue en route laisse la grille telle quelle.
    async fn read_all(&self) -> Result<()> {
        if self.lists.is_empty() {
            let lists = self.read_lists().await?;
            if self.lists.is_empty() {
                self.quietly(|| self.take_lists(lists));
            }
        }
        let (store, station, list_id) = (self.store.clone(), self.station_id, self.list_id());
        let read = background(async move {
            Ok(Loaded {
                clocks: store.get_clocks(station).await?,
                templates: store.get_templates(station).await?,
                grid: store.get_grid(station, list_id).await?,
                exceptions: store.get_exceptions(station, list_id).await?,
            })
        })
        .await?;
        // Une autre liste a ete choisie entre-temps : sa propre lecture suit.
        if self.list_id() == list_id {
            self.show(read);
        }
        Ok(())
    }

    async fn read_lists(&self) -> Result<Vec<LogListDto>> {
        let (store, station) = (self.store.clone(), self.station_id);
        background(async move { store.get_lists(station).await }).await
    }

    /// La liste choisie est gardee ; la premiere sinon.
    fn take_lists(&self, lists: Vec<LogListDto>) {
        let keep = self.selected_list.with(|list| list.as_ref().map(|list| list.0.id));
        self.lists.replace_all(lists.into_iter().map(|list| Rc::new(LogListItem(list))));
        let kept = self
            .lists
            .with(|lists| lists.iter().find(|list| Some(list.0.id) == keep).or(lists.first()).cloned());
        self.selected_list.set(kept);
    }

    fn show(&self, read: Loaded) {
        self.shown_list.replace(self.selected_list.get());
        let known = |rotation: &str| self.rotations.iter().position(|known| known.key == rotation.to_ascii_lowercase());
        let grid = read.grid.iter().filter_map(|cell| {
            let value = CellValue {
                clock_id: cell.clock_id,
                sequence_id: cell.music_template_id,
            };
            Some(((cell.day_of_week, cell.hour, known(&cell.rotation)?), value))
        });
        self.loaded.replace(grid.collect());
        self.edited.borrow_mut().clear();
        self.quietly(|| {
            self.take_clocks(read.clocks);
            self.take_sequences(read.templates);
            self.take_exceptions(read.exceptions);
            self.dirty_count.set(0usize);
            self.render();
            // Peindre avec « Aucune séquence » retirerait sans le dire celle des cases.
            if let Some(brush) = self.selected_clock.get()
                && self.sequence.with(|sequence| sequence.id.is_none())
            {
                self.use_usual_sequence(brush.id());
            }
            self.set_status("", false);
        });
    }

    fn take_clocks(&self, clocks: Vec<ClockDto>) {
        let id = |clock: &Option<Rc<ClockItem>>| clock.as_ref().map(|clock| clock.id());
        let (keep, keep_exception) = (self.selected_clock.with(id), self.new_exception_clock.with(id));
        let summary = |clock: &ClockDto| {
            self.lists.with(|lists| {
                let list = lists.iter().find(|list| list.0.id == clock.log_list_id);
                clock_planner::summary(clock, list.map(|list| &list.0), &NoFacts)
            })
        };
        self.summaries
            .replace(clocks.iter().map(|clock| (clock.id, summary(clock))).collect());
        let clocks: Vec<_> = clocks.into_iter().map(ClockItem::new).collect();
        self.clocks.replace_all(clocks.clone());
        let list_id = self.list_id();
        let of_list = clocks.iter().find(|clock| clock.log_list_id == list_id);
        let find = |id: Option<i32>| clocks.iter().find(|clock| Some(clock.id()) == id);
        let brush = find(keep).filter(|clock| clock.log_list_id == list_id).or(of_list).or(find(keep));
        self.selected_clock.set(brush.cloned());
        self.new_exception_clock
            .set(find(keep_exception).or(of_list).or(clocks.first()).cloned());
    }

    fn take_sequences(&self, mut templates: Vec<MusicTemplateDto>) {
        templates.sort_by_cached_key(|template| TextKey::new(&template.code));
        let (keep, keep_exception) = (self.sequence.with(|s| s.id), self.exception_sequence.with(|s| s.id));
        let choices = std::iter::once(SequenceChoice::none()).chain(templates.iter().map(SequenceChoice::new));
        let choices: Vec<_> = choices.collect();
        let find = |id: Option<i32>| choices.iter().find(|choice| choice.id == id).unwrap_or(&choices[0]).clone();
        let (sequence, exception_sequence) = (find(keep), find(keep_exception));
        self.sequences.replace_all(choices);
        self.sequence.set(sequence);
        self.exception_sequence.set(exception_sequence);
    }

    /// Les modifications sont abandonnees sans redemander : l'ecran l'a fait.
    pub fn discard_edits(&self) {
        self.edited.borrow_mut().clear();
        self.dirty_count.set(0usize);
    }

    /// La grille, ses horloges ou ses sequences ont change ailleurs : tout est relu, curseur et cases choisies gardes. `with_lists` : les listes aussi.
    pub async fn reload_from_server(&self, with_lists: bool) {
        if with_lists
            && !self.lists.is_empty()
            && let Ok(lists) = self.read_lists().await
            && self.lists.with(|own| !own.iter().map(|list| &list.0).eq(lists.iter()))
        {
            self.quietly(|| self.take_lists(lists));
        }
        self.load().await;
    }

    /// Une horloge vient d'etre enregistree : noms, codes, couleurs et resumes sont relus, le pinceau garde.
    pub async fn refresh_clocks(&self) {
        let (store, station) = (self.store.clone(), self.station_id);
        match background(async move { store.get_clocks(station).await }).await {
            Err(error) => self.set_status(format!("Horloges non rechargées : {error}"), true),
            Ok(clocks) => {
                self.quietly(|| self.take_clocks(clocks));
                for (index, row) in self.exceptions.to_vec().into_iter().enumerate() {
                    let clock = self.clock_name(row.dto.clock_id);
                    let row = self.exception_row(row.dto.clone(), &clock, &row.sequence_name);
                    self.exceptions.set(index, row);
                }
                self.render();
            }
        }
    }

    /// Relit les sequences en gardant le choix courant. Sans reponse, la liste reste telle quelle et la barre d'etat le dit.
    pub async fn refresh_sequences(&self) {
        let (store, station) = (self.store.clone(), self.station_id);
        match background(async move { store.get_templates(station).await }).await {
            Err(error) => self.set_status(format!("Séquences non rechargées : {error}"), true),
            Ok(templates) => {
                self.take_sequences(templates);
                self.render();
            }
        }
    }

    /// Cases modifiees, pas encore enregistrees, qui posent cette sequence.
    pub fn unsaved_cells_with(&self, sequence_id: i32) -> usize {
        let edited = self.edited.borrow();
        edited
            .values()
            .filter(|value| value.clock_id != 0 && value.sequence_id == Some(sequence_id))
            .count()
    }

    // ------------------------------------------------------------------ affichage

    fn clock(&self, id: i32) -> Option<Rc<ClockItem>> {
        self.clocks.with(|clocks| clocks.iter().find(|clock| clock.id() == id).cloned())
    }

    fn clock_name(&self, id: i32) -> String {
        self.clock(id)
            .map_or_else(|| format!("horloge #{id}"), |clock| clock.name().to_owned())
    }

    /// Une sequence inconnue de la liste, supprimee depuis, se dit telle.
    fn sequence_code(&self, id: Option<i32>) -> String {
        self.known_sequence(id, "supprimée", |sequence| &sequence.code)
    }

    fn sequence_name(&self, id: Option<i32>) -> String {
        self.known_sequence(id, SequenceChoice::DELETED_CODE, |sequence| &sequence.name)
    }

    fn known_sequence(&self, id: Option<i32>, deleted: &str, read: impl Fn(&SequenceChoice) -> &String) -> String {
        if id.is_none() {
            return String::new();
        }
        self.sequences.with(|sequences| {
            let known = sequences.iter().find(|sequence| sequence.id == id);
            known.map_or_else(|| deleted.to_owned(), |sequence| read(sequence).clone())
        })
    }

    fn shown_rotation(&self) -> usize {
        self.rotation
            .with(|shown| self.rotations.iter().position(|rotation| rotation == shown))
            .unwrap_or(0)
    }

    /// Valeur propre a la rotation, modifications comprises ; une case effacee n'en a plus.
    fn value(&self, key: CellKey) -> Option<CellValue> {
        let edited = self.edited.borrow().get(&key).copied();
        edited
            .map(|value| Some(value).filter(|value| value.clock_id != 0))
            .unwrap_or_else(|| self.loaded.borrow().get(&key).copied())
    }

    /// Recalcule les 168 cases pour la rotation choisie, la sequence habituelle de chaque horloge et la palette.
    fn render(&self) {
        let rotation = self.shown_rotation();
        let shown: Vec<_> = self
            .all_cells()
            .map(|cell| {
                let own = self.value((cell.day_of_week, cell.hour, rotation));
                (cell, own, own.or_else(|| self.value((cell.day_of_week, cell.hour, 0))))
            })
            .collect();
        let values = || shown.iter().filter_map(|(_, _, value)| *value);
        self.uses.replace(uses(values()));
        for (cell, own, value) in &shown {
            self.show_cell(cell, own.is_none() && value.is_some(), value.unwrap_or_default());
            let is_dirty = self.edited.borrow().contains_key(&(cell.day_of_week, cell.hour, rotation));
            cell.is_dirty.set(is_dirty);
        }
        let covered = values().count();
        let with_sequence = values().filter(|value| value.sequence_id.is_some()).count();
        self.coverage_text.set(format!(
            "{} sur 168 affectée{} · {with_sequence} avec séquence",
            cases(covered),
            plural(covered)
        ));
        self.is_grid_empty.set(covered == 0);
        self.render_legend();
        self.rendered.raise(&());
    }

    fn show_cell(&self, cell: &GridCellViewModel, is_inherited: bool, value: CellValue) {
        let clock = self.clock(value.clock_id);
        let has_clock = value.clock_id != 0;
        let unknown = |prefix: &str| {
            if has_clock {
                format!("{prefix}#{}", value.clock_id)
            } else {
                String::new()
            }
        };
        let code = match &clock {
            Some(clock) => clock.code().to_owned(),
            None if has_clock => unknown(""),
            None => "—".to_owned(),
        };
        let name = clock.as_ref().map_or_else(|| unknown("horloge "), |clock| clock.name().to_owned());
        let color = clock.and_then(|clock| clock.color().map(str::to_owned));
        let usual = self.uses.borrow().get(&value.clock_id).and_then(|used| used.usual);
        let sequence_code = self.sequence_code(value.sequence_id);
        cell.is_inherited.set(is_inherited);
        cell.clock_id.set(value.clock_id);
        cell.clock_name.set(name);
        cell.clock_code.set(code);
        cell.is_light_text.set(is_light_on(color.as_deref()));
        cell.clock_color.set(color);
        cell.clock_summary
            .set(self.summaries.borrow().get(&value.clock_id).cloned().unwrap_or_default());
        cell.sequence_id.set(value.sequence_id);
        cell.sequence_badge.set(match value.sequence_id {
            _ if !has_clock || value.sequence_id == usual => String::new(),
            None => "sans séq.".to_owned(),
            Some(_) => sequence_code.clone(),
        });
        cell.sequence_code.set(sequence_code);
    }

    /// Ordre stable par code : un tri par nombre de cases deplacerait les entrees sous la souris pendant la peinture.
    fn render_legend(&self) {
        let (list_id, brush) = (self.list_id(), self.selected_clock.with(|clock| clock.as_ref().map(|c| c.id())));
        let uses = self.uses.borrow();
        let mut clocks = self.clocks.to_vec();
        clocks.retain(|clock| clock.log_list_id == list_id || uses.contains_key(&clock.id()));
        clocks.sort_by(|a, b| text::cmp_ordinal(&text::upper(a.code()), &text::upper(b.code())));
        let items = clocks.into_iter().map(|clock| {
            let used = uses.get(&clock.id()).copied().unwrap_or_default();
            Rc::new(ClockLegendItem {
                cell_count: used.cells,
                summary: self.summaries.borrow().get(&clock.id()).cloned().unwrap_or_default(),
                is_brush: Some(clock.id()) == brush,
                usual_sequence: self.sequence_code(used.usual),
                is_light_text: is_light_on(clock.color()),
                clock,
            })
        });
        let items: Vec<_> = items.collect();
        drop(uses);
        self.clock_legend.replace_all(items);
    }

    // ------------------------------------------------------------------ edition

    /// Affecte l'horloge et la sequence choisies aux cases selectionnees.
    fn assign(&self) {
        if let Some(clock) = self.selected_clock.get() {
            let what = format!("→ {}", self.with_sequence(clock.code()));
            self.set_cells(&self.selected_cells(), |_| Some(self.brush(&clock)), &what);
        }
    }

    fn brush(&self, clock: &ClockItem) -> CellValue {
        CellValue {
            clock_id: clock.id(),
            sequence_id: self.sequence.with(|sequence| sequence.id),
        }
    }

    fn assign_clock(&self, clock: &Rc<ClockItem>) {
        self.selected_clock.set(Some(clock.clone()));
        if self.selected_count.get() > 0 {
            self.assign();
        }
    }

    /// L'horloge devient le pinceau, avec sa sequence habituelle ; les cases selectionnees la recoivent tout de suite.
    fn pick_brush(&self, clock: &Rc<ClockItem>) {
        self.use_usual_sequence(clock.id());
        self.assign_clock(clock);
    }

    /// Rien ne change pour une horloge absente de la couche affichee.
    fn use_usual_sequence(&self, clock_id: i32) {
        let Some(used) = self.uses.borrow().get(&clock_id).copied() else {
            return;
        };
        let usual = self
            .sequences
            .with(|sequences| sequences.iter().find(|sequence| sequence.id == used.usual).cloned());
        self.set_selected_sequence(usual);
    }

    /// Pinceau : cette seule case, sans toucher la selection.
    fn paint(&self, cell: &Rc<GridCellViewModel>) {
        let Some(clock) = self.selected_clock.get().filter(|_| !self.is_busy.get()) else {
            return;
        };
        self.cursor_cell.set(Some(cell.clone()));
        let what = format!("peinte{{s}} → {}", clock.code());
        self.set_cells(std::slice::from_ref(cell), |_| Some(self.brush(&clock)), &what);
    }

    /// Change seulement la sequence des cases selectionnees qui ont une horloge.
    fn assign_sequence(&self) {
        let sequence = self.sequence.get();
        let what = match sequence.id {
            None => "sans séquence".to_owned(),
            Some(_) => format!("→ séquence {}", sequence.code),
        };
        let next = |current: Option<CellValue>| {
            current.map(|value| CellValue {
                sequence_id: sequence.id,
                ..value
            })
        };
        self.set_cells(&self.selected_cells(), next, &what);
    }

    /// `next` rend la nouvelle valeur d'une case, ou rien pour la laisser telle quelle. « {s} » dans `what` : le pluriel.
    fn set_cells(&self, cells: &[Rc<GridCellViewModel>], next: impl Fn(Option<CellValue>) -> Option<CellValue>, what: &str) {
        let rotation = self.shown_rotation();
        let mut touched = 0;
        for cell in cells {
            let key = (cell.day_of_week, cell.hour, rotation);
            if let Some(value) = next(self.value(key)) {
                touched += 1;
                self.put(key, value);
            }
        }
        self.show_edits();
        self.set_status(format!("{} {}", cases(touched), what.replace("{s}", plural(touched))), false);
    }

    /// Ne garde en edition que les vrais changements.
    fn put(&self, key: CellKey, value: CellValue) {
        let loaded = self.loaded.borrow().get(&key).copied().unwrap_or(CellValue::EMPTY);
        let mut edited = self.edited.borrow_mut();
        if loaded == value {
            edited.remove(&key);
        } else {
            edited.insert(key, value);
        }
    }

    fn show_edits(&self) {
        let count = self.edited.borrow().len();
        self.dirty_count.set(count);
        self.render();
    }

    fn revert(&self) {
        self.edited.borrow_mut().clear();
        self.show_edits();
        self.set_status("Modifications abandonnées", false);
    }

    async fn save(&self) {
        let sent = self.edited.borrow().clone();
        // La liste dont les cases sont affichees : une autre peut etre en cours de lecture.
        let list_id = self.shown_list.borrow().as_ref().map_or(LogListDto::MAIN_ID, |list| list.0.id);
        let cells: Vec<_> = sent
            .iter()
            .map(|((day_of_week, hour, rotation), value)| GridAssignmentDto {
                day_of_week: *day_of_week,
                hour: *hour,
                clock_id: value.clock_id,
                rotation: self.rotations[*rotation].key.clone(),
                log_list_id: list_id,
                music_template_id: value.sequence_id.filter(|_| value.clock_id != 0),
            })
            .collect();
        self.is_busy.set(true);
        let (store, station) = (self.store.clone(), self.station_id);
        match background(async move { store.set_grid(station, &cells).await }).await {
            Err(error) => self.set_status(format!("Enregistrement refusé : {error}"), true),
            Ok(()) => {
                self.keep_saved(&sent);
                self.show_edits();
                self.set_status(format!("{} enregistrée{}", cases(sent.len()), plural(sent.len())), false);
                self.written.raise(&());
            }
        }
        self.is_busy.set(false);
    }

    /// Une case retouchee pendant l'envoi reste modifiee.
    fn keep_saved(&self, sent: &Cells) {
        let (mut loaded, mut edited) = (self.loaded.borrow_mut(), self.edited.borrow_mut());
        for (key, value) in sent {
            if value.clock_id == 0 {
                loaded.remove(key);
            } else {
                loaded.insert(*key, *value);
            }
            if edited.get(key) == Some(value) {
                edited.remove(key);
            }
        }
    }
}

/// Cases et sequence habituelle de chaque horloge ; a egalite, « aucune » puis la plus ancienne.
fn uses(values: impl Iterator<Item = CellValue>) -> HashMap<i32, Use> {
    let mut counts: BTreeMap<(i32, Option<i32>), usize> = BTreeMap::new();
    for value in values {
        *counts.entry((value.clock_id, value.sequence_id)).or_default() += 1;
    }
    let mut uses: HashMap<i32, (Use, usize)> = HashMap::new();
    for ((clock_id, sequence_id), count) in counts {
        let (used, best) = uses.entry(clock_id).or_default();
        used.cells += count;
        if count > *best {
            *best = count;
            used.usual = sequence_id;
        }
    }
    uses.into_iter().map(|(clock_id, (used, _))| (clock_id, used)).collect()
}
