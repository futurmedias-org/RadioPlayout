//! Onglet HORLOGES : la liste des horloges de la station, l'horloge affichee (code, nom, couleur, liste, notes), ses creneaux en lecture et le volet d'edition du
//! creneau choisi, le compteur de temps, l'apercu des conditions.
//!
//! La vue garde trois choses : elle fournit [`pending_input_committer`](ClockEditorViewModel::set_pending_input_committer), qui applique les heures tapees mais
//! pas encore validees ; elle ecrit [`has_pending_input`](ClockEditorViewModel::has_pending_input) a chaque frappe ; elle met le focus au nom quand
//! [`rename_requested`](ClockEditorViewModel::rename_requested) est leve.

mod lookups;
mod save;
mod slot;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

use chrono::Datelike;
use radio_client_core::{Result, log_store::LogStore, media_store::MediaStore};
use radio_contracts::{
    ClockDto, ClockSlotDto, ClockSlotKind, DateTime, ItemKind, LogListDto, MusicTemplateDto, PickSourceDto, clock_conditions, text,
};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList},
};
pub use save::lost_condition_cases;
pub use slot::{ClockSlotChoices, ClockSlotViewModel, SlotEdit, SlotTools};

use super::{
    ClockBranchViewModel, LogListItem, PreviewDayChoice, PreviewHourChoice, SequenceChoice,
    clock_branch_view_model::DAY_NAMES,
    clock_planner::{self, ClockFacts, ClockKindInfo, PALETTE, Plan, Segment, time},
    time_text,
};
use crate::{
    abstractions::{Answer, LocalEvent, background, start},
    services::{ConfirmRequest, DialogService, answered, dialog_service::selection_guard, local_now},
    text_order::TextKey,
};

/// Une horloge dans la liste de gauche : code, nom, couleur, liste (ecran) et resume du compteur de temps.
#[derive(Debug)]
pub struct ClockRowViewModel {
    pub dto: ClockDto,
    /// Code de la liste separee (« PUB15 ») ; vide pour la liste principale.
    pub list_code: String,
    pub summary: String,
    /// Total planifie et ecart, dans l'infobulle.
    pub detail: String,
}

bindable!(ClockRowViewModel { fn id, fn code, fn name, fn color, list_code, fn has_list, summary, detail, fn tooltip });

impl ClockRowViewModel {
    pub fn id(&self) -> i32 {
        self.dto.id
    }

    pub fn code(&self) -> &str {
        &self.dto.code
    }

    pub fn name(&self) -> &str {
        &self.dto.name
    }

    pub fn color(&self) -> Option<&str> {
        self.dto.color.as_deref()
    }

    pub fn has_list(&self) -> bool {
        !self.list_code.is_empty()
    }

    pub fn tooltip(&self) -> String {
        let mut text = format!("{} · {}", self.dto.code, self.dto.name);
        if self.has_list() {
            text += &format!(" · liste {}", self.list_code);
        }
        text += &format!("\n{}", self.summary);
        if !self.detail.is_empty() {
            text += &format!("\n{}", self.detail);
        }
        text
    }
}

type InputCommitter = Rc<dyn Fn() -> Option<String>>;

pub struct ClockEditorViewModel {
    this: Weak<Self>,
    store: Arc<dyn LogStore>,
    dialogs: Rc<dyn DialogService>,
    station_id: i32,
    media: Option<Arc<dyn MediaStore>>,
    search_delay: Duration,

    // Ce que la mediatheque a repondu : titre et temps d'antenne des elements, moyenne des categories, et ce qui a deja ete demande.
    items: RefCell<HashMap<i64, (String, i32)>>,
    category_averages: RefCell<HashMap<i32, i32>>,
    averages_asked: RefCell<HashSet<i32>>,
    items_asked: RefCell<HashSet<i64>>,
    templates: RefCell<Vec<MusicTemplateDto>>,
    /// Les choix changent parce que le programme les pose, pas l'operateur.
    is_setting: Cell<bool>,
    /// Horloge choisie avant la derniere selection.
    previous: RefCell<Option<Rc<ClockRowViewModel>>>,
    pending_input_committer: RefCell<Option<InputCommitter>>,

    /// Une horloge vient d'etre enregistree : la grille recharge ses horloges.
    pub saved: LocalEvent<ClockDto>,
    /// Une horloge vient d'etre supprimee.
    pub deleted: LocalEvent<i32>,
    /// Le programmateur veut retourner a la grille.
    pub grid_requested: LocalEvent<()>,
    /// La vue deplie les proprietes et donne le focus au champ du nom.
    pub rename_requested: LocalEvent<()>,
    /// Entrée dans la liste : la vue donne le focus au premier champ du volet du creneau.
    pub focus_slot_editor_requested: LocalEvent<()>,

    pub clocks: ObservableList<Rc<ClockRowViewModel>>,
    /// Listes de choix du volet.
    pub choices: Rc<ClockSlotChoices>,
    pub lists: ObservableList<Rc<LogListItem>>,
    pub slots: ObservableList<Rc<ClockSlotViewModel>>,

    pub selected: Observable<Option<Rc<ClockRowViewModel>>>,
    pub code: Observable<String>,
    pub name: Observable<String>,
    pub color: Observable<String>,
    pub notes: Observable<String>,
    pub selected_list: Observable<Option<Rc<LogListItem>>>,
    slot: Observable<Option<Rc<ClockSlotViewModel>>>,
    pub is_new: Observable<bool>,
    pub is_dirty: Observable<bool>,
    pub is_busy: Observable<bool>,
    /// Un champ du volet contient une saisie pas encore appliquee, que la vue signale a chaque frappe : l'onglet compte comme modifie.
    pub has_pending_input: Observable<bool>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    pub loaded: Observable<bool>,

    /// Dernier compte de l'heure ; aucun avant le premier.
    plan: Observable<Option<Rc<Plan>>>,
    segments: Observable<Vec<Rc<Segment>>>,
    pub slot_count_text: Observable<String>,
    preview_day: Observable<Rc<PreviewDayChoice>>,
    preview_hour: Observable<Rc<PreviewHourChoice>>,
    /// L'horloge affichee a au moins un creneau Condition : le cadran montre l'apercu.
    pub has_condition: Observable<bool>,
    /// Ce que l'apercu retient, un creneau Condition par ligne.
    pub preview_text: Observable<String>,

    pub new_command: Command,
    pub duplicate_command: Command,
    pub rename_command: Command,
    pub pick_color_command: Command,
    pub delete_command: Command,
    pub go_to_grid_command: Command,
    pub save_command: Command,
    pub revert_command: Command,
    /// Recoit la nature choisie dans le menu « Ajouter un créneau ».
    pub add_slot_command: Command,
    pub insert_slot_command: Command,
    pub duplicate_slot_command: Command,
    pub remove_slot_command: Command,
    pub move_slot_up_command: Command,
    pub move_slot_down_command: Command,
    /// Recoit le rang du creneau clique sur le cadran.
    pub select_slot_command: Command,
}

bindable!(ClockEditorViewModel {
    clocks,
    choices,
    lists,
    slots,
    fn sequences,
    fn screen_lists,
    fn palette,
    selected,
    code,
    name,
    color,
    notes,
    selected_list,
    fn selected_slot = set_selected_slot,
    is_new,
    is_dirty,
    is_busy,
    has_pending_input,
    status,
    has_error,
    loaded,
    fn segments,
    slot_count_text,
    fn planned_ms,
    fn planned_text,
    fn balance_text,
    fn balance_state,
    fn balance_badge,
    fn balance_tooltip,
    fn is_over,
    fn is_under,
    fn is_on_time,
    fn has_target,
    fn target_ms,
    fn target_text,
    fn title,
    fn subtitle,
    fn dirty_text,
    fn selected_slot_index,
    fn selected_slot_header,
    fn has_selected_slot,
    fn has_clocks,
    fn has_slots,
    fn preview_day = set_preview_day,
    fn preview_hour = set_preview_hour,
    has_condition,
    preview_text,
    new_command,
    duplicate_command,
    rename_command,
    pick_color_command,
    delete_command,
    go_to_grid_command,
    save_command,
    revert_command,
    add_slot_command,
    insert_slot_command,
    duplicate_slot_command,
    remove_slot_command,
    move_slot_up_command,
    move_slot_down_command,
    select_slot_command
});

impl ClockEditorViewModel {
    pub fn new(store: Arc<dyn LogStore>, dialogs: Rc<dyn DialogService>, station_id: i32, media: Option<Arc<dyn MediaStore>>) -> Rc<Self> {
        Self::with_search_delay(store, dialogs, station_id, media, Duration::from_millis(250))
    }

    pub fn with_search_delay(
        store: Arc<dyn LogStore>,
        dialogs: Rc<dyn DialogService>,
        station_id: i32,
        media: Option<Arc<dyn MediaStore>>,
        search_delay: Duration,
    ) -> Rc<Self> {
        let now = local_now();
        let (day, hour) = (now.weekday().num_days_from_sunday() as i32, chrono::Timelike::hour(&now) as i32);
        let editor = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            store,
            dialogs,
            station_id,
            media,
            search_delay,
            items: RefCell::default(),
            category_averages: RefCell::default(),
            averages_asked: RefCell::default(),
            items_asked: RefCell::default(),
            templates: RefCell::default(),
            is_setting: Cell::default(),
            previous: RefCell::default(),
            pending_input_committer: RefCell::default(),
            saved: LocalEvent::new(),
            deleted: LocalEvent::new(),
            grid_requested: LocalEvent::new(),
            rename_requested: LocalEvent::new(),
            focus_slot_editor_requested: LocalEvent::new(),
            clocks: ObservableList::new(),
            choices: Rc::default(),
            lists: ObservableList::new(),
            slots: ObservableList::new(),
            selected: Observable::default(),
            code: Observable::default(),
            name: Observable::default(),
            color: Observable::new(PALETTE[0].to_owned()),
            notes: Observable::default(),
            selected_list: Observable::default(),
            slot: Observable::default(),
            is_new: Observable::default(),
            is_dirty: Observable::default(),
            is_busy: Observable::default(),
            has_pending_input: Observable::default(),
            status: Observable::default(),
            has_error: Observable::default(),
            loaded: Observable::default(),
            plan: Observable::default(),
            segments: Observable::default(),
            slot_count_text: Observable::default(),
            preview_day: Observable::new(Self::day_choice(day)),
            preview_hour: Observable::new(Self::hour_choice(hour)),
            has_condition: Observable::default(),
            preview_text: Observable::default(),
            new_command: Command::future(this, |editor: Rc<Self>| async move {
                if editor.confirm_discard().await {
                    editor.start_new();
                }
            })
            .when(this, |editor| !editor.is_busy.get()),
            duplicate_command: Command::future(this, |editor: Rc<Self>| async move { editor.duplicate().await })
                .when(this, Self::can_duplicate),
            rename_command: Command::new(this, |editor: &Self| editor.rename_requested.raise(&())),
            pick_color_command: Command::with(this, |editor: &Self, hex: String| {
                if !hex.trim().is_empty() {
                    editor.color.set(text::upper(hex.trim()));
                }
            }),
            delete_command: Command::future(this, |editor: Rc<Self>| async move { editor.delete().await }).when(this, Self::can_duplicate),
            go_to_grid_command: Command::new(this, |editor: &Self| editor.grid_requested.raise(&()))
                .when(this, |editor| !editor.is_new.get()),
            save_command: Command::future(this, |editor: Rc<Self>| async move { editor.save().await }).when(this, Self::can_save),
            revert_command: Command::new(this, Self::revert).when(this, Self::can_save),
            add_slot_command: Command::with(this, |editor: &Self, info: Option<Rc<ClockKindInfo>>| {
                editor.add_slot(info.as_deref())
            }),
            insert_slot_command: Command::new(this, |editor: &Self| editor.add_slot(None)),
            duplicate_slot_command: Command::new(this, Self::duplicate_slot).when(this, Self::has_selected_slot),
            remove_slot_command: Command::new(this, Self::remove_slot).when(this, Self::has_selected_slot),
            move_slot_up_command: Command::new(this, |editor: &Self| editor.shift_slot(-1))
                .when(this, |editor| editor.selected_slot_index() > 0),
            move_slot_down_command: Command::new(this, |editor: &Self| editor.shift_slot(1)).when(this, |editor| {
                let index = editor.selected_slot_index();
                index >= 0 && index + 1 < editor.slots.len() as i32
            }),
            select_slot_command: Command::with(this, |editor: &Self, index: i32| {
                let slot = usize::try_from(index).ok().and_then(|index| editor.slots.get(index));
                if slot.is_some() {
                    editor.set_selected_slot(slot);
                }
            }),
        });
        editor.choices.sequences.push(SequenceChoice::none());
        editor.refresh_kinds();
        editor.follow();
        editor
    }

    fn follow(&self) {
        let this = &self.this;
        self.code.changed(this, |editor, _| editor.touch());
        self.name.changed(this, |editor, _| editor.touch());
        self.color.changed(this, |editor, _| editor.touch());
        self.notes.changed(this, |editor, _| editor.touch());
        self.selected_list.changed(this, |editor, _| {
            editor.touch();
            editor.refresh_kinds();
            if !editor.is_setting.get() {
                editor.recalculate();
            }
        });
        self.selected.changed(this, |editor, row| {
            let previous = editor.previous.replace(row.clone());
            if let Some(row) = row
                && !editor.is_setting.get()
            {
                editor.show(row.clone(), previous);
            }
        });
        self.preview_day.changed(this, |editor, _| editor.preview_changed());
        self.preview_hour.changed(this, |editor, _| editor.preview_changed());
    }

    /// Pose des valeurs sans que l'horloge compte comme modifiee.
    fn quietly(&self, set: impl FnOnce()) {
        self.is_setting.set(true);
        set();
        self.is_setting.set(false);
    }

    fn touch(&self) {
        if !self.is_setting.get() {
            self.is_dirty.set(true);
        }
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text);
        self.has_error.set(is_error);
    }

    /// Une horloge vient d'etre choisie. Avec des modifications en cours, on demande, en nommant ce qui serait perdu.
    fn show(&self, row: Rc<ClockRowViewModel>, previous: Option<Rc<ClockRowViewModel>>) {
        let stay_on = previous.filter(|_| !self.is_new.get());
        let this = self.this.clone();
        let switch_to = move || {
            if let Some(editor) = this.upgrade()
                && editor.clocks.index_of(&row).is_some()
            {
                editor.is_dirty.set(false);
                editor.edit(&row.dto, false);
            }
        };
        let answer = self.confirm_discard();
        selection_guard::apply(answer, switch_to, || {
            self.quietly(|| {
                self.selected.set(stay_on);
            });
        });
    }

    /// Une heure tapee mais pas encore appliquee compte aussi comme une modification.
    fn confirm_discard(&self) -> Answer<bool> {
        self.apply_pending_input();
        if !self.is_dirty.get() {
            return answered(true);
        }
        let question = if self.is_new.get() {
            "Abandonner la nouvelle horloge ?".to_owned()
        } else {
            format!("Abandonner les modifications de l'horloge {} ?", self.typed_code())
        };
        self.dialogs.confirm(
            ConfirmRequest::destructive(
                question,
                "Les changements faits depuis le dernier enregistrement seront perdus.",
                "Abandonner les modifications",
            )
            .or_else("Continuer l'édition"),
        )
    }

    fn typed_code(&self) -> String {
        self.code.with(|code| text::upper(code.trim()))
    }

    /// « Condition » grisee face a un serveur de moins de 1.30, ou dans l'horloge d'un ecran.
    fn refresh_kinds(&self) {
        let kinds = clock_planner::kinds_for(self.store.supports_condition_slots(), self.is_main_list());
        if refill(&self.choices.kinds, kinds.into_iter().map(Rc::new).collect()) {
            for slot in self.slots.to_vec() {
                slot.refresh_kind_choice();
            }
        }
    }

    // ------------------------------------------------------------------ textes

    pub fn sequences(&self) -> Vec<Rc<SequenceChoice>> {
        self.choices.sequences.to_vec()
    }

    /// Listes separees (ecrans PUB15, PUB45…) proposees par un creneau Ecran.
    pub fn screen_lists(&self) -> Vec<Rc<LogListItem>> {
        self.choices.screen_lists.to_vec()
    }

    pub fn palette(&self) -> Vec<&'static str> {
        PALETTE.to_vec()
    }

    pub fn title(&self) -> String {
        if self.is_new.get() {
            return "Nouvelle horloge".to_owned();
        }
        let code = self.code.get();
        if code.trim().is_empty() {
            return "Horloge".to_owned();
        }
        let name = self
            .name
            .with(|name| if name.is_empty() { String::new() } else { format!(" · {name}") });
        format!("Horloge {}{name}", text::upper(&code))
    }

    /// « Liste principale · 6 créneaux dont 2 repères · 1:00:00 planifié (écart +0:00) · cible 1:00:00 ».
    pub fn subtitle(&self) -> String {
        let list = self.selected_list.with(|list| list.as_ref().map(|list| list.0.name.clone()));
        let list = list.unwrap_or_else(|| "Liste principale".to_owned());
        let gap = if self.has_target() {
            format!(" (écart {})", self.gap_text())
        } else {
            String::new()
        };
        format!(
            "{list} · {} · {} planifié{gap} · {}",
            self.slot_count_text.get(),
            self.planned_text(),
            self.target_text()
        )
    }

    fn gap_text(&self) -> String {
        time_text::signed_ms(i64::from(self.planned_ms()) - i64::from(self.target_ms()))
    }

    /// Ce que veut dire l'etat, et la tolerance.
    pub fn balance_tooltip(&self) -> String {
        if !self.has_target() {
            return "Écran sans durée cible : seul le total planifié compte.".to_owned();
        }
        format!(
            "Total planifié {} pour une cible de {} (écart {}) ; à l'heure à 30 s près, comme le générateur.",
            self.planned_text(),
            time(self.target_ms()),
            self.gap_text()
        )
    }

    pub fn dirty_text(&self) -> &'static str {
        if self.is_dirty.get() { "non enregistrée" } else { "" }
    }

    pub fn target_ms(&self) -> i32 {
        self.selected_list
            .with(|list| clock_planner::target_for(list.as_ref().map(|list| &list.0)))
    }

    pub fn target_text(&self) -> String {
        match self.target_ms() {
            0 => "écran sans durée cible".to_owned(),
            target => format!("cible {}", time(target)),
        }
    }

    fn of_plan<T: Default>(&self, read: impl FnOnce(&Plan) -> T) -> T {
        self.plan.with(|plan| plan.as_deref().map(read)).unwrap_or_default()
    }

    pub fn planned_ms(&self) -> i32 {
        self.of_plan(|plan| plan.planned_ms)
    }

    pub fn planned_text(&self) -> String {
        time(self.planned_ms())
    }

    pub fn balance_text(&self) -> String {
        self.of_plan(Plan::balance_text)
    }

    /// Etat seul : À L'HEURE, MANQUE, DÉBORDE, SANS CIBLE.
    pub fn balance_state(&self) -> &'static str {
        self.of_plan(Plan::state_label)
    }

    /// L'etat et, en cas de probleme, la valeur (« MANQUE 1:30 »).
    pub fn balance_badge(&self) -> String {
        self.of_plan(Plan::state_text)
    }

    pub fn is_over(&self) -> bool {
        self.of_plan(Plan::is_over)
    }

    pub fn is_under(&self) -> bool {
        self.of_plan(Plan::is_under)
    }

    pub fn is_on_time(&self) -> bool {
        self.of_plan(Plan::is_on_time)
    }

    pub fn has_target(&self) -> bool {
        self.of_plan(Plan::has_target)
    }

    pub fn segments(&self) -> Vec<Rc<Segment>> {
        self.segments.get()
    }

    pub fn list_id(&self) -> i32 {
        self.selected_list
            .with(|list| list.as_ref().map_or(LogListDto::MAIN_ID, |list| list.0.id))
    }

    fn is_main_list(&self) -> bool {
        self.list_id() == LogListDto::MAIN_ID
    }

    pub fn has_clocks(&self) -> bool {
        !self.clocks.is_empty()
    }

    pub fn has_slots(&self) -> bool {
        !self.slots.is_empty()
    }

    // ------------------------------------------------------------------ creneau choisi

    pub fn selected_slot(&self) -> Option<Rc<ClockSlotViewModel>> {
        self.slot.get()
    }

    /// Une saisie en cours s'applique au creneau qu'elle visait, avant que le volet change ; le message d'une saisie refusee ne reste pas sur un creneau quitte.
    pub fn set_selected_slot(&self, value: Option<Rc<ClockSlotViewModel>>) {
        let left = self.slot.get();
        if left == value {
            return;
        }
        self.apply_pending_input();
        self.slot.set(value);
        if let Some(left) = left {
            left.clear_input_problems();
        }
    }

    pub fn has_selected_slot(&self) -> bool {
        self.slot.with(Option::is_some)
    }

    fn selected_position(&self) -> Option<usize> {
        self.slots.index_of(&self.slot.get()?)
    }

    pub fn selected_slot_index(&self) -> i32 {
        self.selected_position().map_or(-1, |index| index as i32)
    }

    /// « Créneau 3 sur 10 ».
    pub fn selected_slot_header(&self) -> String {
        if self.has_selected_slot() {
            format!("Créneau {} sur {}", self.selected_slot_index() + 1, self.slots.len())
        } else {
            String::new()
        }
    }

    // ------------------------------------------------------------------ apercu des conditions

    /// Lundi d'abord.
    pub fn preview_days() -> Vec<Rc<PreviewDayChoice>> {
        ClockBranchViewModel::WEEK_ORDER.map(Self::day_choice).to_vec()
    }

    pub fn preview_hours() -> Vec<Rc<PreviewHourChoice>> {
        (0..24).map(Self::hour_choice).collect()
    }

    fn day_choice(day: i32) -> Rc<PreviewDayChoice> {
        Rc::new(PreviewDayChoice {
            day,
            label: DAY_NAMES[day as usize],
        })
    }

    fn hour_choice(hour: i32) -> Rc<PreviewHourChoice> {
        Rc::new(PreviewHourChoice {
            hour,
            label: format!("{hour:02}:00"),
        })
    }

    pub fn preview_day(&self) -> Rc<PreviewDayChoice> {
        self.preview_day.get()
    }

    /// Un null venu de la liste est ignore.
    pub fn set_preview_day(&self, value: Option<Rc<PreviewDayChoice>>) {
        if let Some(value) = value {
            self.preview_day.set(value);
        }
    }

    pub fn preview_hour(&self) -> Rc<PreviewHourChoice> {
        self.preview_hour.get()
    }

    /// Un null venu de la liste est ignore.
    pub fn set_preview_hour(&self, value: Option<Rc<PreviewHourChoice>>) {
        if let Some(value) = value {
            self.preview_hour.set(value);
        }
    }

    /// Choisit l'heure de l'apercu : jour de la semaine (0 : dimanche) et heure pleine.
    pub fn preview(&self, day: i32, hour: i32) {
        self.preview_day.set(Self::day_choice(day.clamp(0, 6)));
        self.preview_hour.set(Self::hour_choice(hour.clamp(0, 23)));
    }

    /// Debut local de l'heure d'apercu, dans une semaine de reference sans changement d'heure.
    pub fn preview_hour_start(&self) -> DateTime {
        let hours = self.preview_day.with(|day| day.day) * 24 + self.preview_hour.with(|hour| hour.hour);
        DateTime::local(2024, 1, 7, 0, 0, 0).add_ms(i64::from(hours) * i64::from(clock_planner::HOUR_MS))
    }

    /// Les resumes de la liste des horloges sont comptes a l'heure de l'apercu : refaits si l'une a une condition.
    fn preview_changed(&self) {
        self.recalculate();
        let has_condition = self
            .clocks
            .with(|clocks| clocks.iter().any(|row| clock_conditions::has_condition(&row.dto.slots)));
        if has_condition {
            self.refresh_row_summaries();
        }
    }

    // ------------------------------------------------------------------ chargement

    pub async fn load(&self) {
        self.is_busy.set(true);
        if let Err(error) = self.read_all().await {
            self.set_status(format!("Horloges indisponibles : {error}"), true);
        }
        self.is_busy.set(false);
    }

    async fn read_all(&self) -> Result<()> {
        // Tout est lu avant de toucher aux listes de choix : une lecture qui echoue en route laisse l'horloge affichee avec les siennes.
        let (store, station) = (self.store.clone(), self.station_id);
        let mut categories = background(async move { store.get_categories(station).await }).await?;
        categories.sort_by_cached_key(|c| (c.kind != ItemKind::Music, TextKey::new(&c.code)));
        let templates = self.read_templates().await?;
        let store = self.store.clone();
        let mut lists = background(async move { store.get_lists(station).await }).await?;
        lists.sort_by_key(|list| if list.is_main() { -1 } else { list.sort_order });
        if lists.is_empty() {
            lists.push(LogListDto::main(station));
        }
        let keep = self.selected_id();
        let store = self.store.clone();
        let clocks = background(async move { store.get_clocks(station).await }).await?;
        self.quietly(|| {
            self.take_templates(templates);
            self.choices.categories.set(categories);
            let lists: Vec<_> = lists.into_iter().map(|list| Rc::new(LogListItem(list))).collect();
            let screens = lists.iter().filter(|list| !list.0.is_main()).cloned().collect();
            refill(&self.lists, lists);
            refill(&self.choices.screen_lists, screens);
            self.refresh_kinds();
        });
        self.rebuild_rows(clocks);
        let kept = self.row(|row| Some(row.id()) == keep);
        match kept.or_else(|| self.clocks.get(0)) {
            Some(row) => self.edit(&row.dto, false),
            None => self.start_new(),
        }
        self.loaded.set(true);
        if self.has_clocks() {
            self.set_status("", false);
        }
        Ok(())
    }

    async fn read_templates(&self) -> Result<Vec<MusicTemplateDto>> {
        let (store, station) = (self.store.clone(), self.station_id);
        let mut templates = background(async move { store.get_templates(station).await }).await?;
        templates.sort_by_cached_key(|template| TextKey::new(&template.code));
        Ok(templates)
    }

    fn take_templates(&self, templates: Vec<MusicTemplateDto>) {
        let choices = std::iter::once(SequenceChoice::none()).chain(templates.iter().map(SequenceChoice::new));
        refill(&self.choices.sequences, choices.collect());
        self.templates.replace(templates);
    }

    /// Un creneau de l'horloge affichee (modifiee ou non) cite cette sequence.
    pub fn cites_sequence(&self, sequence_id: i32) -> bool {
        self.slots.with(|slots| {
            slots
                .iter()
                .any(|slot| slot.shows_template() && slot.template.with(|t| t.id == Some(sequence_id)))
        })
    }

    /// Relit les sequences proposees aux creneaux (l'une vient d'etre supprimee) sans toucher a l'horloge en cours d'edition. Un creneau qui cite une sequence
    /// disparue le dit. Sans reponse, la liste reste telle quelle.
    pub async fn refresh_sequences(&self) {
        let Ok(templates) = self.read_templates().await else {
            return;
        };
        self.quietly(|| {
            let known: HashSet<i32> = templates.iter().map(|template| template.id).collect();
            self.take_templates(templates);
            for slot in self.slots.to_vec() {
                let template = slot.template.get();
                if let Some(id) = template.id.filter(|id| !template.is_deleted && !known.contains(id)) {
                    slot.template.set(SequenceChoice::deleted(id));
                }
            }
        });
        self.recalculate();
        self.refresh_row_summaries();
    }

    /// Change ailleurs, rien en attente ici : tout est relu, l'horloge et le creneau choisis sont gardes.
    pub async fn reload_from_server(&self) {
        let slot = self.selected_position();
        let (status, is_error) = (self.status.get(), self.has_error.get());
        self.load().await;
        if let Some(slot) = slot.and_then(|index| self.slots.get(index)) {
            self.set_selected_slot(Some(slot));
        }
        // Un refus de saisie dit juste avant reste lisible, sauf si la relecture echoue.
        if !self.has_error.get() && self.status.with(String::is_empty) && !status.is_empty() {
            self.set_status(status, is_error);
        }
    }

    /// Ouvre l'onglet sur une horloge precise (depuis la grille) ; charge d'abord si necessaire.
    pub async fn open(&self, clock_id: i32) {
        if !self.loaded.get() {
            self.load().await;
        }
        self.select_clock(clock_id);
    }

    pub fn select_clock(&self, clock_id: i32) {
        let row = self.row(|row| row.id() == clock_id);
        if row.is_some() {
            self.selected.set(row);
        }
    }

    fn row(&self, wanted: impl Fn(&ClockRowViewModel) -> bool) -> Option<Rc<ClockRowViewModel>> {
        self.clocks.with(|clocks| clocks.iter().find(|row| wanted(row)).cloned())
    }

    fn selected_id(&self) -> Option<i32> {
        self.selected.with(|row| row.as_ref().map(|row| row.id()))
    }

    fn rebuild_rows(&self, mut clocks: Vec<ClockDto>) {
        clocks.sort_by(|a, b| {
            let rank = |clock: &ClockDto| {
                if clock.log_list_id == LogListDto::MAIN_ID {
                    -1
                } else {
                    clock.log_list_id
                }
            };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| text::cmp_ordinal(&text::upper(&a.code), &text::upper(&b.code)))
        });
        let rows = clocks.into_iter().map(|clock| {
            let list = self
                .lists
                .with(|lists| lists.iter().find(|list| list.0.id == clock.log_list_id).cloned());
            let list_dto = list.as_ref().map(|list| &list.0);
            Rc::new(ClockRowViewModel {
                list_code: match list_dto {
                    _ if clock.log_list_id == LogListDto::MAIN_ID => String::new(),
                    Some(list) => list.code.clone(),
                    None => format!("liste #{}", clock.log_list_id),
                },
                summary: clock_planner::summary(&clock, list_dto, self),
                detail: clock_planner::detail(&clock, list_dto, self),
                dto: clock,
            })
        });
        let rows: Vec<_> = rows.collect();
        self.quietly(|| {
            let keep = self.selected_id();
            self.clocks.replace_all(rows);
            self.selected.set(self.row(|row| Some(row.id()) == keep));
        });
    }

    fn refresh_row_summaries(&self) {
        let clocks = self.clocks.with(|clocks| clocks.iter().map(|row| row.dto.clone()).collect());
        self.rebuild_rows(clocks);
    }

    fn edit(&self, dto: &ClockDto, as_new: bool) {
        self.quietly(|| {
            self.selected.set(self.row(|row| row.id() == dto.id).filter(|_| !as_new));
            self.is_new.set(as_new);
            self.code.set(if as_new { "" } else { &dto.code });
            self.name.set(if as_new && dto.id != 0 {
                format!("{} (copie)", dto.name)
            } else {
                dto.name.clone()
            });
            let color = dto.color.clone().filter(|color| !color.trim().is_empty());
            self.color
                .set(color.unwrap_or_else(|| PALETTE[self.clocks.len() % PALETTE.len()].to_owned()));
            self.notes.set(dto.notes.clone().unwrap_or_default());
            let own = self
                .lists
                .with(|lists| lists.iter().find(|list| list.0.id == dto.log_list_id).or(lists.first()).cloned());
            self.selected_list.set(own);
            for slot in self.slots.to_vec() {
                slot.edited.clear();
            }
            let mut slots = dto.slots.clone();
            slots.sort_by_key(|slot| slot.position);
            let slots = slots.into_iter().map(|slot| {
                let id = if as_new { 0 } else { slot.id };
                self.wrap(&ClockSlotDto { id, ..slot })
            });
            self.slots.replace_all(slots.collect::<Vec<_>>());
            self.set_selected_slot(self.slots.get(0));
            self.is_dirty.set(false);
        });
        self.recalculate();
        self.look_up();
    }

    fn wrap(&self, dto: &ClockSlotDto) -> Rc<ClockSlotViewModel> {
        let category = dto.source.category_id.and_then(|id| self.category(id));
        let template = self
            .choices
            .sequences
            .with(|all| all.iter().find(|choice| choice.id == dto.music_template_id).cloned());
        let screen = dto.log_list_id.and_then(|id| {
            self.choices
                .screen_lists
                .with(|lists| lists.iter().find(|list| list.0.id == id).cloned())
        });
        let tools = SlotTools {
            searcher: self.media.clone().map(lookups::searcher),
            search_delay: self.search_delay,
            choices: self.choices.clone(),
        };
        let slot = ClockSlotViewModel::new(dto, category, template.unwrap_or_else(SequenceChoice::none), screen, tools);
        self.tell_items(&slot);
        self.listen_to(&slot);
        slot
    }

    fn listen_to(&self, slot: &Rc<ClockSlotViewModel>) {
        let source = Rc::downgrade(slot);
        slot.edited.on(&self.this, move |editor, edit| {
            if let Some(slot) = source.upgrade() {
                editor.slot_edited(&slot, *edit);
            }
        });
    }

    fn slot_edited(&self, slot: &ClockSlotViewModel, edit: SlotEdit) {
        if self.is_setting.get() {
            return;
        }
        self.is_dirty.set(true);
        self.learn_items(slot);
        self.recalculate();
        if edit == SlotEdit::Content {
            self.look_up();
        }
    }

    // ------------------------------------------------------------------ compteur de temps

    /// Recompte l'heure : debut et fin de chaque creneau, segments de la vue, total et ecart a la cible.
    pub fn recalculate(&self) {
        let slots = self.slots.to_vec();
        let dtos: Vec<_> = slots.iter().enumerate().map(|(index, slot)| slot.to_dto(index)).collect();
        let target_ms = self.target_ms();
        let plan = clock_planner::compute(&dtos, target_ms, self);
        for (index, (slot, own)) in slots.iter().zip(&plan.slots).enumerate() {
            slot.set_target_ms(target_ms);
            slot.apply_plan(own, index);
        }
        self.segments.set(plan.segments.iter().cloned().map(Rc::new).collect::<Vec<_>>());
        // Un seul vocabulaire : un repere est aussi un creneau, avec son numero.
        let markers = slots.iter().filter(|slot| slot.is_marker()).count();
        let plural = |count: usize| if count > 1 { "s" } else { "" };
        self.slot_count_text.set(match (slots.len(), markers) {
            (0, _) => "aucun créneau".to_owned(),
            (count, 0) => format!("{count} créneau{}", if count > 1 { "x" } else { "" }),
            (count, _) => format!(
                "{count} créneau{} dont {markers} repère{}",
                if count > 1 { "x" } else { "" },
                plural(markers)
            ),
        });
        self.apply_conditions(&slots, &dtos, &plan);
        self.plan.set(Some(Rc::new(plan)));
    }

    /// Creneaux Condition : position jugee, heures de la semaine atteintes par chaque cas, cas de l'apercu, et l'ecart qui compte entre le depart estime
    /// d'un creneau enchaine et sa position jugee.
    fn apply_conditions(&self, slots: &[Rc<ClockSlotViewModel>], dtos: &[ClockSlotDto], plan: &Plan) {
        let verdicts = clock_planner::judge(dtos, plan.target_ms, Some(self.preview_hour_start()));
        let mut lines = Vec::new();
        for (index, slot) in slots.iter().enumerate() {
            let Some(verdict) = verdicts[index] else { continue };
            let hits = clock_conditions::hits(dtos, index, clock_planner::judging_target(plan.target_ms));
            let start_ms = plan.slots[index].start_ms;
            let drift = slot.timing.get() == 0 && clock_planner::case_shifts(dtos[index].branches.as_deref(), verdict.offset_ms, start_ms);
            slot.apply_condition(verdict.offset_ms, &hits, verdict.branch, drift);
            let chosen = usize::try_from(verdict.branch).ok().and_then(|branch| slot.branches.get(branch));
            let chosen = match chosen {
                Some(case) if case.is_otherwise() => format!("sinon : {}", case.content_text()),
                Some(case) => format!("cas {} ({})", verdict.branch + 1, case.description()),
                None => "aucun cas ne correspond".to_owned(),
            };
            lines.push(format!("Créneau {} · {chosen} · {}", index + 1, slot.judged_text()));
        }
        self.has_condition.set(!lines.is_empty());
        self.preview_text.set(lines.join("\n"));
    }

    // ------------------------------------------------------------------ horloges

    fn start_new(&self) {
        let blank = ClockDto {
            station_id: self.station_id,
            ..ClockDto::default()
        };
        self.edit(&blank, true);
        self.set_status("Nouvelle horloge : code et nom, puis Inser ou « Ajouter un créneau »", false);
    }

    fn can_duplicate(&self) -> bool {
        !self.is_busy.get() && !self.is_new.get() && self.selected.with(Option::is_some)
    }

    /// Copie de l'horloge affichee et de ses creneaux, nouveau code a saisir.
    async fn duplicate(&self) {
        let Some(row) = self.selected.get() else { return };
        if self.confirm_discard().await {
            self.edit(&row.dto, true);
            self.set_status(format!("Copie de {} : choisir un nouveau code", row.code()), false);
        }
    }

    async fn delete(&self) {
        let Some(row) = self.selected.get() else { return };
        let question = ConfirmRequest::destructive(
            format!("Supprimer l'horloge {} ?", row.code()),
            format!(
                "« {} » disparaît de la station ; les cases de la grille qui l'utilisent devront être réaffectées.",
                row.name()
            ),
            "Supprimer l'horloge",
        );
        if !self.dialogs.confirm(question).await {
            return;
        }
        self.is_busy.set(true);
        let (store, station, id) = (self.store.clone(), self.station_id, row.id());
        match background(async move { store.delete_clock(station, id).await }).await {
            Ok(_) => self.forget(&row),
            Err(error) => self.set_status(format!("Suppression refusée : {error}"), true),
        }
        self.is_busy.set(false);
    }

    /// L'horloge n'existe plus : la suivante prend sa place.
    fn forget(&self, row: &Rc<ClockRowViewModel>) {
        let index = self.clocks.index_of(row).unwrap_or(0);
        let others = self.dtos_without(|other| other.id() == row.id());
        self.quietly(|| {
            self.selected.set(None);
        });
        self.rebuild_rows(others);
        match self.clocks.get(index.min(self.clocks.len().saturating_sub(1))) {
            Some(next) => self.edit(&next.dto, false),
            None => {
                self.is_dirty.set(false);
                self.start_new();
            }
        }
        self.set_status(format!("Horloge {} supprimée", row.code()), false);
        self.deleted.raise(&row.id());
    }

    fn dtos_without(&self, removed: impl Fn(&ClockRowViewModel) -> bool) -> Vec<ClockDto> {
        self.clocks
            .with(|clocks| clocks.iter().filter(|row| !removed(row)).map(|row| row.dto.clone()).collect())
    }

    // ------------------------------------------------------------------ creneaux

    /// Un creneau de la nature choisie (un titre tire sans choix) apres la selection, ou en fin, pre-rempli avec ce qui a du sens.
    fn add_slot(&self, info: Option<&ClockKindInfo>) {
        let kind = info.map_or(ClockSlotKind::Pick, |info| info.kind);
        let is_main = self.is_main_list();
        let refusal = match kind {
            ClockSlotKind::Condition if !self.store.supports_condition_slots() => Some(clock_conditions::TOO_OLD_SERVER),
            ClockSlotKind::Condition if !is_main => Some(clock_conditions::MAIN_LIST_ONLY),
            _ => info.and_then(|info| info.unavailable),
        };
        if let Some(refusal) = refusal {
            self.set_status(refusal, true);
            return;
        }
        let previous = self.slot.get();
        let is_marker = kind == ClockSlotKind::Marker;
        let category_id = previous
            .as_ref()
            .filter(|_| matches!(kind, ClockSlotKind::Pick | ClockSlotKind::Fill))
            .and_then(|slot| slot.category.with(|category| category.as_ref().map(|c| c.id)));
        let end_ms = previous.as_ref().map_or(0, |slot| slot.end_ms.get());
        // La premiere liste d'ecran pas encore placee dans l'horloge (PUB15, puis PUB45…).
        let screen = self
            .choices
            .screen_lists
            .to_vec()
            .into_iter()
            .find(|list| !self.places_screen(list.0.id));
        let screen = screen.filter(|_| kind == ClockSlotKind::ListInsert).map(|list| list.0.id);
        let slot = self.wrap(&ClockSlotDto {
            kind,
            offset_ms: if is_marker { end_ms.max(0).min(self.target_ms()) } else { 0 },
            timing: i32::from(is_marker),
            source: PickSourceDto {
                category_id,
                ..PickSourceDto::default()
            },
            max_items: (kind == ClockSlotKind::AutoHook).then_some(clock_planner::DEFAULT_HOOKS),
            block: previous.map_or(1, |slot| slot.block.get()),
            log_list_id: screen,
            branches: (kind == ClockSlotKind::Condition).then(ClockSlotViewModel::default_branches),
            ..ClockSlotDto::default()
        });
        let index = self.selected_position().map_or(self.slots.len(), |index| index + 1);
        self.place(slot.clone(), index);
        let number = slot.number();
        let (text, is_error) = match kind {
            ClockSlotKind::VoiceTrack if !is_main => (
                "Un créneau Voice track ne se place que dans une horloge de la liste principale : choisissez la liste principale ou retirez-le".to_owned(),
                true,
            ),
            ClockSlotKind::ListInsert if !is_main => (
                "Un créneau Écran ne se place que dans une horloge de la liste principale : choisissez la liste principale ou retirez-le".to_owned(),
                true,
            ),
            ClockSlotKind::ListInsert if screen.is_none() => (
                "Écran ajouté : aucune liste d'écran disponible (créez PUB15, PUB45… dans les listes)".to_owned(),
                true,
            ),
            ClockSlotKind::Condition => (
                format!("Créneau « Condition » ajouté en position {number} : pour chaque cas, les jours, la plage horaire et le contenu"),
                false,
            ),
            _ => (format!("{} ajouté en position {number}", clock_planner::info(kind).label), false),
        };
        self.set_status(text, is_error);
    }

    fn places_screen(&self, list_id: i32) -> bool {
        self.slots
            .with(|slots| slots.iter().any(|slot| slot.shows_list() && slot.screen_list_id() == Some(list_id)))
    }

    fn place(&self, slot: Rc<ClockSlotViewModel>, index: usize) {
        self.slots.insert(index, slot.clone());
        self.set_selected_slot(Some(slot));
        self.is_dirty.set(true);
        self.recalculate();
    }

    /// Copie du creneau choisi, juste apres lui.
    fn duplicate_slot(&self) {
        if let (Some(slot), Some(index)) = (self.slot.get(), self.selected_position()) {
            let copy = slot.copy();
            self.listen_to(&copy);
            self.place(copy, index + 1);
            self.set_status(format!("Créneau {} dupliqué", slot.number()), false);
        }
    }

    /// Retire le creneau choisi, sans confirmation : Annuler le rend.
    fn remove_slot(&self) {
        if let (Some(slot), Some(index)) = (self.slot.get(), self.selected_position()) {
            slot.edited.clear();
            self.slots.remove(index);
            let next = index.min(self.slots.len().saturating_sub(1));
            self.set_selected_slot(self.slots.get(next));
            self.is_dirty.set(true);
            self.recalculate();
            self.set_status(format!("Créneau retiré ({})", slot.kind_label()), false);
        }
    }

    fn shift_slot(&self, delta: isize) {
        if let Some(from) = self.selected_position()
            && let Some(to) = from.checked_add_signed(delta)
        {
            self.move_slot(from, to);
        }
    }

    /// Glisser-deposer : rang final d'un creneau lache avant (ou `after` : apres) le creneau vise ; `None` si rien ne bougerait. Le creneau quitte sa place avant
    /// d'etre insere : lache plus bas, son arrivee recule d'un rang.
    pub fn drop_index_for(&self, slot: &Rc<ClockSlotViewModel>, target: &Rc<ClockSlotViewModel>, after: bool) -> Option<usize> {
        let (from, at) = (self.slots.index_of(slot)?, self.slots.index_of(target)?);
        let insert_at = at + usize::from(after);
        let to = if insert_at > from { insert_at - 1 } else { insert_at };
        (at != from && to != from).then_some(to)
    }

    /// Depot d'un glisser ; la selection suit le creneau.
    pub fn move_slot_beside(&self, slot: &Rc<ClockSlotViewModel>, target: &Rc<ClockSlotViewModel>, after: bool) {
        if let (Some(from), Some(to)) = (self.slots.index_of(slot), self.drop_index_for(slot, target, after)) {
            self.move_slot(from, to);
        }
    }

    /// Deplace un creneau au rang final `to` ; la selection le suit.
    pub fn move_slot(&self, from: usize, to: usize) {
        let Some(slot) = self.slots.get(from).filter(|_| to < self.slots.len() && from != to) else {
            return;
        };
        self.slots.move_item(from, to);
        self.set_selected_slot(Some(slot));
        self.is_dirty.set(true);
        self.recalculate();
        self.set_status(format!("Créneau déplacé en position {}", to + 1), false);
    }

    // ------------------------------------------------------------------ saisie en cours

    /// Fourni par la vue : applique les saisies en cours des champs du volet et rend la raison d'un refus. Appele avant d'enregistrer, de changer de creneau ou
    /// d'horloge, de creer ou de dupliquer : une heure tapee n'est jamais perdue sans rien dire.
    pub fn set_pending_input_committer(&self, committer: Option<InputCommitter>) {
        let old = self.pending_input_committer.replace(committer);
        drop(old);
    }

    /// Une saisie vient d'etre refusee : la raison va aussi dans la ligne d'etat, qui la garde quand une relecture refait le volet juste apres.
    pub fn report_input_refusal(&self, refusal: &str) {
        self.set_status(refusal, true);
    }

    /// Applique la saisie en cours, s'il y en a une ; rend la raison d'un refus.
    pub fn apply_pending_input(&self) -> Option<String> {
        if !self.has_pending_input.get() {
            return None;
        }
        let committer = self.pending_input_committer.borrow().clone()?;
        let refusal = committer();
        self.has_pending_input.set(false);
        refusal
    }
}

/// Remplace le contenu d'une liste de choix, sauf s'il n'a pas change : ses listes deroulantes gardent leur choix. Vrai si elle a change.
pub(super) fn refill<T: PartialEq + Clone + 'static>(target: &ObservableList<T>, items: Vec<T>) -> bool {
    let differs = target.with(|own| own != items);
    if differs {
        target.replace_all(items);
    }
    differs
}
