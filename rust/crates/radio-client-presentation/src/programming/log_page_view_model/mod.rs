//! Programmation › LOG : la journee en une seule liste (en-tetes d'heure repliables, en-tetes d'ecran pub, lignes), sa selection, et le volet de droite (conflits de
//! l'heure ou mediatheque). La journee et ses gestes sont dans [`LogEditorViewModel`].

mod rows;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
};

use radio_client_core::media_store::MediaStore;
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, Subscription},
};
pub use rows::{LogHourRow, LogLineRow, LogRow, LogScreenRow};

use super::LogAddPickerViewModel;
use crate::{
    abstractions::{LocalEvent, start},
    view_models::{
        ConflictHelpRowViewModel, LogConflictViewModel, LogEditorViewModel, LogEntryViewModel, LogHourViewModel, LogMediaInsertOutcome,
        LogMediaPlace, MediaBrowserViewModel,
    },
};

pub struct LogPageViewModel {
    this: Weak<Self>,
    pub log: Rc<LogEditorViewModel>,
    /// Volet de la mediatheque ; `None` : il n'est pas propose.
    pub media: Option<Rc<MediaBrowserViewModel>>,
    /// Recherche de « Ajouter des éléments ».
    media_store: Option<Arc<dyn MediaStore>>,
    media_asked: Cell<bool>,

    pub rows: ObservableList<LogRow>,
    pub selected_row: Observable<Option<LogRow>>,
    /// La liste a ete refaite : la vue ramene la rangee choisie a l'ecran.
    pub rows_rebuilt: LocalEvent<()>,
    /// Une ligne et une heure gardent leur rangee d'une reconstruction a l'autre.
    line_rows: RefCell<HashMap<*const LogEntryViewModel, Rc<LogLineRow>>>,
    hour_rows: RefCell<HashMap<*const LogHourViewModel, Rc<LogHourRow>>>,
    /// La liste et le LOG s'accordent : un changement de l'un ne revient pas a l'autre.
    syncing: Cell<bool>,
    selected_line: RefCell<Option<Rc<LogLineRow>>>,
    subscriptions: RefCell<Vec<Subscription>>,

    pub help_rows: Vec<Rc<ConflictHelpRowViewModel>>,
    pub show_conflict_help: Observable<bool>,
    /// Entree de l'aide a amener a l'ecran.
    pub focused_help: Observable<Option<Rc<ConflictHelpRowViewModel>>>,

    pub add_picker: Observable<Option<Rc<LogAddPickerViewModel>>>,
    /// Ou est le clavier, pose par la vue : les touches du volet et de la fenetre d'ajout passent avant celles de la liste.
    pub focus_in_media: Cell<bool>,
    pub focus_in_picker: Cell<bool>,
    pub focus_media_search_requested: LocalEvent<()>,
    pub focus_picker_search_requested: LocalEvent<()>,
    /// La vue rend le clavier a la liste du jour.
    pub focus_day_list_requested: LocalEvent<()>,

    pub toggle_hour_command: Command,
    pub show_conflicts_command: Command,
    pub show_media_command: Command,
    pub open_conflict_help_command: Command,
    pub close_conflict_help_command: Command,
    pub go_to_conflict_command: Command,
    pub open_add_picker_command: Command,
}

bindable!(LogPageViewModel {
    log,
    media,
    rows,
    selected_row,
    fn show_loading,
    fn is_day_empty,
    fn show_error,
    fn has_selected_line,
    fn selected_line_text,
    fn hour_audit_text,
    fn insert_target_text,
    fn can_insert_here,
    fn show_media_pane,
    fn show_conflicts_pane,
    fn conflicts_title,
    help_rows,
    show_conflict_help,
    focused_help,
    add_picker,
    fn is_add_picker_open,
    toggle_hour_command,
    show_conflicts_command,
    show_media_command,
    open_conflict_help_command,
    close_conflict_help_command,
    go_to_conflict_command,
    open_add_picker_command
});

impl fmt::Debug for LogPageViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LogPageViewModel({} rangées)", self.rows.len())
    }
}

impl LogPageViewModel {
    pub fn new(
        log: Rc<LogEditorViewModel>,
        media: Option<Rc<MediaBrowserViewModel>>,
        media_store: Option<Arc<dyn MediaStore>>,
    ) -> Rc<Self> {
        let page = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            media,
            media_store,
            media_asked: Cell::default(),
            rows: ObservableList::new(),
            selected_row: Observable::default(),
            rows_rebuilt: LocalEvent::new(),
            line_rows: RefCell::default(),
            hour_rows: RefCell::default(),
            syncing: Cell::default(),
            selected_line: RefCell::default(),
            subscriptions: RefCell::default(),
            help_rows: ConflictHelpRowViewModel::all(),
            show_conflict_help: Observable::default(),
            focused_help: Observable::default(),
            add_picker: Observable::default(),
            focus_in_media: Cell::default(),
            focus_in_picker: Cell::default(),
            focus_media_search_requested: LocalEvent::new(),
            focus_picker_search_requested: LocalEvent::new(),
            focus_day_list_requested: LocalEvent::new(),
            toggle_hour_command: Command::with(this, |page: &Self, row: Option<Rc<LogHourRow>>| {
                if let Some(row) = row {
                    page.log.toggle_hour(&row.hour);
                }
            }),
            show_conflicts_command: Command::new(this, |page: &Self| {
                page.log.is_media_open.set(false);
            }),
            show_media_command: Command::new(this, |page: &Self| {
                if page.media.is_some() {
                    page.log.is_media_open.set(true);
                }
            }),
            open_conflict_help_command: Command::with(this, |page: &Self, conflict: Option<Rc<LogConflictViewModel>>| {
                page.open_conflict_help(conflict.as_deref());
            }),
            close_conflict_help_command: Command::new(this, |page: &Self| {
                page.show_conflict_help.set(false);
            }),
            go_to_conflict_command: Command::with(this, |page: &Self, conflict: Option<Rc<LogConflictViewModel>>| {
                if conflict.is_some() {
                    page.log.selected_conflict.set(conflict);
                }
            }),
            open_add_picker_command: Command::new(this, Self::open_add_picker),
            log,
        });
        page.follow();
        page
    }

    fn follow(&self) {
        let (this, log) = (&self.this, &self.log);
        self.selected_row.changed(this, |page, row| page.on_row_selected(row.as_ref()));
        log.is_busy.changed(this, |page, is_busy| {
            if !is_busy {
                page.rebuild_if_consistent();
            }
        });
        log.selected_entry.changed(this, |page, _| page.follow_selection());
        log.selected_screen.changed(this, |page, _| page.follow_selection());
        log.selected_hour.changed(this, |page, _| page.follow_selection());
        log.marks_changed.on(this, |page, ()| page.sync_marks());
        log.is_media_open.changed(this, |page, is_open| {
            if *is_open {
                page.ensure_media();
            }
        });
        let page = this.clone();
        let followed = log.day_entries.subscribe(move |_| {
            if let Some(page) = page.upgrade() {
                page.rebuild_if_consistent();
            }
        });
        self.subscriptions.borrow_mut().push(followed);
    }

    // ---- liste du jour

    /// Pas pendant une lecture ou une operation, dont la fin refait la liste, ni au milieu du remplacement d'une heure : les nouvelles lignes entrent avant que
    /// les anciennes sortent.
    fn rebuild_if_consistent(&self) {
        let log = &self.log;
        let in_hours = log.hours.with(|hours| hours.iter().map(|hour| hour.line_count()).sum::<usize>());
        if !log.is_busy.get() && log.day_entries.len() == in_hours {
            self.rebuild();
        }
    }

    fn hour_row(&self, hour: &Rc<LogHourViewModel>) -> Rc<LogHourRow> {
        if let Some(row) = self.hour_rows.borrow().get(&Rc::as_ptr(hour)) {
            return row.clone();
        }
        hour.is_expanded.changed(&self.this, |page, _| page.rebuild_if_consistent());
        let row = Rc::new(LogHourRow { hour: hour.clone() });
        self.hour_rows.borrow_mut().insert(Rc::as_ptr(hour), row.clone());
        row
    }

    /// Refait la liste en un seul changement, et y remet la rangee choisie.
    pub fn rebuild(&self) {
        let (hours, log) = (self.log.hours.to_vec(), &self.log);
        let mut rows = Vec::with_capacity(log.day_entries.len() + hours.len() + 8);
        for hour in &hours {
            rows.push(LogRow::Hour(self.hour_row(hour)));
            if !hour.is_expanded.get() {
                continue;
            }
            for line in hour.lines() {
                if let Some(text) = &line.screen_header_text {
                    rows.push(LogRow::Screen(Rc::new(LogScreenRow {
                        text: text.clone(),
                        first: line.clone(),
                        remove_hint: log.screen_remove_hint(&line),
                    })));
                }
                let mut known = self.line_rows.borrow_mut();
                let row = known.entry(Rc::as_ptr(&line)).or_insert_with(|| LogLineRow::new(line.clone()));
                rows.push(LogRow::Line(row.clone()));
            }
        }
        let lines: HashSet<_> = log.day_entries.with(|entries| entries.iter().map(Rc::as_ptr).collect());
        self.line_rows.borrow_mut().retain(|line, _| lines.contains(line));
        self.hour_rows
            .borrow_mut()
            .retain(|hour, _| hours.iter().any(|known| Rc::as_ptr(known) == *hour));
        self.syncing.set(true);
        self.rows.replace_all(rows);
        self.sync_selection();
        self.sync_marks();
        self.syncing.set(false);
        self.rows_rebuilt.raise(&());
    }

    fn row_of(&self, is: impl Fn(&LogRow) -> bool) -> Option<LogRow> {
        self.rows.with(|rows| rows.iter().find(|row| is(row)).cloned())
    }

    /// Coche la ligne choisie du LOG. L'en-tete d'un ecran choisi n'en coche aucune.
    fn mark_selected_line(&self) {
        let entry = self
            .log
            .selected_entry
            .get()
            .filter(|_| self.log.selected_screen.with(Option::is_none));
        let row = entry.and_then(|entry| self.row_of(|row| row.is_line_of(&entry)));
        let row = row.as_ref().and_then(LogRow::as_line).cloned();
        if *self.selected_line.borrow() == row {
            return;
        }
        if let Some(before) = self.selected_line.replace(row.clone()) {
            before.is_selected.set(false);
        }
        if let Some(row) = row {
            row.is_selected.set(true);
        }
    }

    /// Choisit dans la liste ce qui l'est dans le LOG : un ecran par son en-tete, une ligne, a defaut l'heure.
    fn sync_selection(&self) {
        self.mark_selected_line();
        let row = if let Some(first) = self.log.selected_screen.get() {
            self.row_of(|row| row.as_screen().is_some_and(|screen| screen.first == first))
        } else {
            None
        };
        let line = || self.selected_line.borrow().clone().map(LogRow::Line);
        let hour = || {
            let hour = self.log.selected_hour.get()?;
            self.hour_rows.borrow().get(&Rc::as_ptr(&hour)).cloned().map(LogRow::Hour)
        };
        self.selected_row.set(row.or_else(line).or_else(hour));
    }

    fn follow_selection(&self) {
        if self.syncing.get() {
            self.mark_selected_line();
            return;
        }
        self.syncing.set(true);
        self.sync_selection();
        self.syncing.set(false);
    }

    fn on_row_selected(&self, row: Option<&LogRow>) {
        if self.syncing.get() {
            return;
        }
        self.syncing.set(true);
        let log = &self.log;
        match row {
            Some(LogRow::Line(line)) => {
                log.selected_entry.set(Some(line.entry.clone()));
                log.selected_screen.set(None);
            }
            Some(LogRow::Hour(row)) => {
                log.selected_hour.set(Some(row.hour.clone()));
                log.selected_screen.set(None);
            }
            // Une selection a part entiere : Suppr retire l'ecran, Ctrl+↑ / ↓ le deplace.
            Some(LogRow::Screen(screen)) => {
                log.selected_entry.set(Some(screen.first.clone()));
                log.selected_screen.set(Some(screen.first.clone()));
            }
            None => {}
        }
        self.syncing.set(false);
        self.mark_selected_line();
    }

    /// Une ligne seule garde la selection ordinaire.
    fn sync_marks(&self) {
        let is_multiple = self.log.has_multi_selection();
        for row in self.rows.to_vec() {
            if let LogRow::Line(line) = row {
                line.is_marked.set(is_multiple && self.log.is_marked(&line.entry));
            }
        }
    }

    // ---- etats de la journee

    fn has_no_hour(&self) -> bool {
        self.log.hours.is_empty()
    }

    /// Premiere lecture : un squelette a la place de la liste.
    pub fn show_loading(&self) -> bool {
        self.log.is_busy.get() && self.has_no_hour()
    }

    pub fn is_day_empty(&self) -> bool {
        !self.log.is_busy.get() && !self.has_no_hour() && self.log.has_no_generated_hour.get()
    }

    /// Le LOG n'a pas pu etre lu.
    pub fn show_error(&self) -> bool {
        self.log.has_error.get() && self.has_no_hour()
    }

    // ---- ligne choisie, cible d'insertion

    pub fn has_selected_line(&self) -> bool {
        self.log.selected_entry.with(Option::is_some)
    }

    /// « 12:04:34 · Daft Punk — Get Lucky ».
    pub fn selected_line_text(&self) -> String {
        let Some(entry) = self.log.selected_entry.get() else {
            return "Aucune ligne choisie".to_owned();
        };
        if self.log.has_multi_selection() {
            self.log.marked_text()
        } else if !entry.is_empty_voice_slot() {
            format!("{} · {}", entry.time_text, entry.label())
        } else if entry.slot_label().is_empty() {
            format!("{} · voix à enregistrer", entry.time_text)
        } else {
            format!("{} · voix à enregistrer · {}", entry.time_text, entry.slot_label())
        }
    }

    pub fn hour_audit_text(&self) -> String {
        self.log.selected_hour.get().map(|hour| hour.audit_text.get()).unwrap_or_default()
    }

    /// « Insérer dans : heure 12:00 · après la ligne 5 », ou pourquoi l'heure n'accepte rien.
    pub fn insert_target_text(&self) -> String {
        match self.log.selected_hour.get() {
            None => "Choisissez une heure dans la colonne des heures.".to_owned(),
            Some(h) if h.is_loaded() && !h.loaded_editable.get() => {
                format!("Heure {} chargée dans la playlist : elle se modifie à l'antenne.", h.label)
            }
            Some(h) if !h.is_generated() => format!("Heure {} non générée : régénérez-la avant d'y insérer.", h.label),
            Some(_) => format!("Insérer dans : {}", self.log.hour_insert_target().label()),
        }
    }

    pub fn can_insert_here(&self) -> bool {
        self.log.hour_insert_target().can_insert()
    }

    // ---- volet de droite

    pub fn show_media_pane(&self) -> bool {
        self.log.is_media_open.get()
    }

    pub fn show_conflicts_pane(&self) -> bool {
        !self.log.is_media_open.get()
    }

    /// Arbre et premiere page, une fois.
    pub fn ensure_media(&self) {
        if let Some(media) = self.media.clone()
            && !self.media_asked.replace(true)
        {
            start(async move { media.initialize().await });
        }
    }

    pub fn is_media_loaded(&self) -> bool {
        self.media_asked.get()
    }

    /// Le clavier va a la recherche du volet.
    pub fn request_media_search(&self) {
        self.focus_media_search_requested.raise(&());
    }

    /// « Conflits de 12:00 (3) ».
    pub fn conflicts_title(&self) -> String {
        match (self.log.selected_hour.get(), self.log.conflicts.len()) {
            (None, _) => "Conflits".to_owned(),
            (Some(hour), 0) => format!("Conflits de {}", hour.label),
            (Some(hour), count) => format!("Conflits de {} ({count})", hour.label),
        }
    }

    /// Sur la nature de ce conflit ; sans conflit, sur tout le vocabulaire.
    fn open_conflict_help(&self, conflict: Option<&LogConflictViewModel>) {
        let help = conflict.and_then(|conflict| {
            let dto = &conflict.row.dto;
            ConflictHelpRowViewModel::find(&self.help_rows, dto.kind, dto.severity)
        });
        for row in &self.help_rows {
            row.is_focused.set(Some(row) == help.as_ref());
        }
        self.focused_help.set(help);
        self.show_conflict_help.set(true);
    }

    // ---- composer une heure depuis la mediatheque

    pub fn is_add_picker_open(&self) -> bool {
        self.add_picker.with(Option::is_some)
    }

    /// Ouvre « Ajouter des éléments », ou y ramene le clavier. Elle n'est pas modale : la liste du jour reste utilisable.
    pub fn open_add_picker(&self) {
        let Some(store) = &self.media_store else {
            self.log.status.set("Médiathèque indisponible sur ce poste : ajout impossible.");
            return;
        };
        if !self.is_add_picker_open() {
            let page = self.this.clone();
            let close = move || {
                if let Some(page) = page.upgrade() {
                    page.close_add_picker();
                }
            };
            self.add_picker
                .set(Some(LogAddPickerViewModel::new(self.log.clone(), store.clone(), close)));
        }
        self.focus_picker_search_requested.raise(&());
    }

    pub fn close_add_picker(&self) {
        if self.add_picker.set(None) {
            self.focus_in_picker.set(false);
            self.focus_day_list_requested.raise(&());
        }
    }

    /// Ou vont des titres glisses sur une rangee : avant ou apres une ligne, avant un ecran, au debut d'une heure depliee ou en fin d'une heure repliee.
    pub fn drop_place(&self, target: Option<&LogRow>, after: bool) -> Option<LogMediaPlace> {
        match target? {
            LogRow::Line(line) => LogEditorViewModel::place_at(&line.entry, after),
            LogRow::Screen(screen) => LogEditorViewModel::place_at(&screen.first, false),
            LogRow::Hour(row) => {
                let index = if row.hour.is_expanded.get() { 0 } else { row.hour.line_count() };
                Some(LogEditorViewModel::place_in(&row.hour, index))
            }
        }
    }

    /// Pourquoi ce depot est refuse.
    pub fn drop_refusal(&self, target: Option<&LogRow>, after: bool) -> Option<String> {
        match self.drop_place(target, after) {
            Some(place) => self.log.media_insert_refusal(Some(&place.hour)),
            None => Some("posez les titres sur une ligne d'une heure".to_owned()),
        }
    }

    /// Insere les titres dans leur ordre. Un refus s'ecrit dans la barre d'etat.
    pub async fn drop_media(&self, media_ids: &[i64], target: Option<&LogRow>, after: bool) -> LogMediaInsertOutcome {
        if media_ids.is_empty() {
            return LogMediaInsertOutcome::default();
        }
        if let Some(refusal) = self.drop_refusal(target, after) {
            self.log.say_drop_refusal(&refusal);
            return LogMediaInsertOutcome {
                inserted: 0,
                refusal: Some(refusal),
            };
        }
        match self.drop_place(target, after) {
            Some(place) => self.log.insert_media_range(&place, media_ids, &[]).await,
            None => LogMediaInsertOutcome::default(),
        }
    }
}
