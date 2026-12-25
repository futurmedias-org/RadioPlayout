//! Editeur des campagnes : la fiche (annonceur, spot, periode, priorite), les passages reserves jour × heure avec une colonne par ecran, le remplissage de
//! chaque ecran par les autres campagnes de la periode, et le rapport de diffusion.

mod cells;

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    rc::{Rc, Weak},
    sync::Arc,
};

pub use cells::{CampaignCellViewModel, CampaignColumnViewModel, CampaignRowViewModel, SpotChoice};
use chrono::{Datelike, Days, NaiveDate, NaiveTime};
use radio_client_core::{Error, Result, log_store::LogStore, media_store::MediaStore};
use radio_contracts::{AdCampaignDto, AdCampaignReportDto, AdCampaignSlotDto, DateTime, ItemKind, LogListDto, MediaQueryDto, TimeZone};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList},
};

use super::{DISPLAY_DAYS, DayValue, LogListItem, day_short, time_text};
use crate::{
    abstractions::{Answer, LocalEvent, background, start},
    local_time::{in_zone, zone_to_utc},
    services::{ConfirmRequest, DialogService, answered, dialog_service::selection_guard, local_now},
    shortcuts::shortcut_catalog,
    text_order::TextKey,
};

/// Liste, jour (0 : dimanche), heure.
type SlotKey = (i32, i32, i32);
type Campaign = Rc<AdCampaignDto>;

const MAX_PASSES: i32 = 10;
/// Une campagne neuve dure quatre semaines.
const NEW_CAMPAIGN_DAYS: Days = Days::new(27);
const REPORT_LINES: usize = 200;

/// Ce que le serveur a rendu ; une partie absente n'a pas ete relue.
struct Fresh {
    lists: Option<Vec<LogListDto>>,
    spots: Option<Vec<SpotChoice>>,
    campaigns: Vec<AdCampaignDto>,
}

pub struct CampaignEditorViewModel {
    this: Weak<Self>,
    store: Arc<dyn LogStore>,
    media: Option<Arc<dyn MediaStore>>,
    dialogs: Rc<dyn DialogService>,
    station_id: i32,
    zone: TimeZone,

    slots: RefCell<BTreeMap<SlotKey, i32>>,
    /// Ecrans en colonnes.
    screens: RefCell<Vec<Rc<LogListItem>>>,
    /// Les champs changent parce que le programme les pose.
    is_setting: Cell<bool>,
    /// Change a chaque campagne affichee : une reponse lente n'est pas pour la suivante.
    edition: Cell<u64>,
    /// Derniere lecture demandee : les precedentes ne s'affichent pas.
    reading: Cell<u64>,
    /// Ecritures finies : une liste lue pendant l'une d'elles est deja vieille.
    writes: Cell<u64>,

    /// La liste des campagnes vient de changer.
    pub listed: LocalEvent<()>,
    /// Une autre campagne est affichee, ou une neuve.
    pub edited: LocalEvent<()>,
    /// Un rapport vient d'etre calcule.
    pub reported: LocalEvent<()>,

    pub campaigns: ObservableList<Campaign>,
    pub lists: ObservableList<Rc<LogListItem>>,
    pub spots: ObservableList<Rc<SpotChoice>>,
    pub rows: ObservableList<Rc<CampaignRowViewModel>>,
    /// En-tetes des colonnes jour × ecran, dans l'ordre des cases.
    pub columns: ObservableList<Rc<CampaignColumnViewModel>>,
    pub report_lines: ObservableList<String>,

    selected: Observable<Option<Campaign>>,
    /// Ecran courant, toujours en colonne : « Effacer ses passages » et les en-tetes d'heure agissent sur lui.
    pub selected_list: Observable<Option<Rc<LogListItem>>>,
    pub show_ended: Observable<bool>,
    pub name: Observable<String>,
    pub advertiser: Observable<String>,
    pub selected_spot: Observable<Option<Rc<SpotChoice>>>,
    pub start_date: Observable<DayValue>,
    pub end_date: Observable<DayValue>,
    pub priority: Observable<i32>,
    pub is_active: Observable<bool>,
    pub notes: Observable<String>,
    pub is_new: Observable<bool>,
    pub is_dirty: Observable<bool>,
    pub is_busy: Observable<bool>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    pub loaded: Observable<bool>,
    pub report_text: Observable<String>,
    /// « 25 cases sur PUB15 ».
    pub list_coverage_text: Observable<String>,
    pub bookings_text: Observable<String>,

    pub toggle_cell_command: Command,
    pub add_pass_command: Command,
    pub toggle_column_command: Command,
    pub select_day_command: Command,
    pub select_hour_command: Command,
    pub clear_list_command: Command,
    pub new_command: Command,
    pub duplicate_command: Command,
    pub delete_command: Command,
    pub save_command: Command,
    pub revert_command: Command,
    pub report_command: Command,
}

bindable!(CampaignEditorViewModel {
    lists,
    spots,
    rows,
    columns,
    report_lines,
    fn day_headers,
    selected_list,
    show_ended,
    name,
    advertiser,
    selected_spot,
    start_date,
    end_date,
    priority,
    is_active,
    notes,
    is_new,
    is_dirty,
    is_busy,
    status,
    has_error,
    loaded,
    report_text,
    list_coverage_text,
    bookings_text,
    fn title,
    fn dirty_text,
    fn spot_text,
    fn period_text,
    fn summary_text,
    toggle_cell_command,
    add_pass_command,
    toggle_column_command,
    select_day_command,
    select_hour_command,
    clear_list_command,
    new_command,
    duplicate_command,
    delete_command,
    save_command,
    revert_command,
    report_command
});

impl CampaignEditorViewModel {
    pub fn new(
        store: Arc<dyn LogStore>,
        dialogs: Rc<dyn DialogService>,
        station_id: i32,
        media: Option<Arc<dyn MediaStore>>,
        zone: TimeZone,
    ) -> Rc<Self> {
        let today = local_now().date();
        let can_save = |editor: &Self| editor.is_dirty.get() && !editor.is_busy.get();
        let is_saved = |editor: &Self| !editor.is_busy.get() && !editor.is_new.get() && editor.selected.with(Option::is_some);
        let on_cell = |this: &Weak<Self>, count: fn(&CampaignCellViewModel) -> i32| {
            Command::with(this, move |editor: &Self, cell: Option<Rc<CampaignCellViewModel>>| {
                if let Some(cell) = cell {
                    editor.book([(&*cell, count(&cell))]);
                }
            })
        };
        let editor = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            store,
            media,
            dialogs,
            station_id,
            zone,
            slots: RefCell::default(),
            screens: RefCell::default(),
            is_setting: Cell::default(),
            edition: Cell::default(),
            reading: Cell::default(),
            writes: Cell::default(),
            listed: LocalEvent::new(),
            edited: LocalEvent::new(),
            reported: LocalEvent::new(),
            campaigns: ObservableList::new(),
            lists: ObservableList::new(),
            spots: ObservableList::new(),
            rows: ObservableList::new(),
            columns: ObservableList::new(),
            report_lines: ObservableList::new(),
            selected: Observable::default(),
            selected_list: Observable::default(),
            show_ended: Observable::default(),
            name: Observable::default(),
            advertiser: Observable::default(),
            selected_spot: Observable::default(),
            start_date: Observable::new(DayValue(today)),
            end_date: Observable::new(DayValue(four_weeks(today))),
            priority: Observable::default(),
            is_active: Observable::new(true),
            notes: Observable::default(),
            is_new: Observable::new(true),
            is_dirty: Observable::default(),
            is_busy: Observable::default(),
            status: Observable::default(),
            has_error: Observable::default(),
            loaded: Observable::default(),
            report_text: Observable::default(),
            list_coverage_text: Observable::default(),
            bookings_text: Observable::new(bookings(0, 0)),
            toggle_cell_command: on_cell(this, |cell| i32::from(!cell.is_booked())),
            // Jusqu'a cinq passages, puis retour a un.
            add_pass_command: on_cell(this, |cell| if cell.count.get() >= 5 { 1 } else { cell.count.get() + 1 }),
            toggle_column_command: Command::with(this, |editor: &Self, column: Option<Rc<CampaignColumnViewModel>>| {
                if let Some(column) = column {
                    editor.toggle_cells(|cell| cell.day_of_week == column.day_of_week && cell.list_id == column.list_id);
                }
            }),
            select_day_command: Command::with(this, |editor: &Self, day: i32| {
                let list = editor.list_id();
                editor.toggle_cells(|cell| cell.day_of_week == day && cell.list_id == list);
            }),
            select_hour_command: Command::with(this, |editor: &Self, hour: i32| {
                let list = editor.list_id();
                editor.toggle_cells(|cell| cell.hour == hour && cell.list_id == list);
            }),
            clear_list_command: Command::new(this, Self::clear_list),
            new_command: Command::future(this, |editor: Rc<Self>| async move {
                if editor.confirm_discard().await {
                    editor.start_new();
                }
            })
            .when(this, |editor| !editor.is_busy.get()),
            duplicate_command: Command::future(this, |editor: Rc<Self>| async move {
                if editor.confirm_discard().await {
                    editor.duplicate();
                }
            })
            .when(this, is_saved),
            delete_command: Command::future(this, |editor: Rc<Self>| async move { editor.delete().await }).when(this, is_saved),
            save_command: Command::future(this, |editor: Rc<Self>| async move { editor.save().await }).when(this, can_save),
            revert_command: Command::new(this, Self::revert).when(this, can_save),
            report_command: Command::future(this, |editor: Rc<Self>| async move { editor.report().await }).when(this, is_saved),
        });
        editor.build_grid();
        editor.follow();
        editor
    }

    fn follow(&self) {
        let this = &self.this;
        self.name.changed(this, |editor, _| editor.touched());
        self.advertiser.changed(this, |editor, _| editor.touched());
        self.priority.changed(this, |editor, _| editor.touched());
        self.is_active.changed(this, |editor, _| editor.touched());
        self.notes.changed(this, |editor, _| editor.touched());
        // Le remplissage des ecrans depend du spot et de la periode.
        self.selected_spot.changed(this, |editor, _| editor.touched_and_render());
        self.start_date.changed(this, |editor, _| editor.touched_and_render());
        self.end_date.changed(this, |editor, _| editor.touched_and_render());
        self.selected_list.changed(this, |editor, _| {
            if !editor.is_setting.get() {
                editor.build_grid();
                editor.render();
            }
        });
        self.show_ended.changed(this, |editor, _| {
            if editor.loaded.get()
                && let Some(editor) = editor.this.upgrade()
            {
                start(async move { editor.read(false, false, true).await });
            }
        });
    }

    fn touched(&self) {
        if !self.is_setting.get() {
            self.is_dirty.set(true);
        }
    }

    fn touched_and_render(&self) {
        if !self.is_setting.get() {
            self.is_dirty.set(true);
            self.render();
        }
    }

    fn quietly(&self, set: impl FnOnce()) {
        self.is_setting.set(true);
        set();
        self.is_setting.set(false);
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text);
        self.has_error.set(is_error);
    }

    // ------------------------------------------------------------------ textes

    pub fn day_headers(&self) -> Vec<String> {
        DISPLAY_DAYS.map(day_short).to_vec()
    }

    pub fn title(&self) -> String {
        match self.name.get() {
            _ if self.is_new.get() => "Nouvelle campagne".to_owned(),
            name if name.trim().is_empty() => "Campagne".to_owned(),
            name => name,
        }
    }

    pub fn dirty_text(&self) -> &'static str {
        if self.is_dirty.get() { "NON ENREGISTRÉE" } else { "" }
    }

    pub fn spot_text(&self) -> String {
        self.selected_spot
            .with(|spot| spot.as_ref().map_or_else(|| "aucun spot choisi".to_owned(), |spot| spot.label()))
    }

    pub fn period_days(&self) -> i64 {
        ((self.end_date.get().0 - self.start_date.get().0).num_days() + 1).max(0)
    }

    pub fn period_text(&self) -> String {
        let days = self.period_days();
        format!("{days} jour{}", plural(days))
    }

    /// « Garage du centre · Spot Garage du centre (0:30) · du 28/09 au 25/10/2026 · 25 passages/semaine · 100 sur la période ».
    pub fn summary_text(&self) -> String {
        let period = period_text(self.start_date.get().0, self.end_date.get().0);
        let parts = [
            self.advertiser.get().trim().to_owned(),
            self.spot_text(),
            period,
            self.bookings_text.get(),
        ];
        let parts: Vec<_> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        parts.join(" · ")
    }

    pub fn weekly_bookings(&self) -> i64 {
        self.slots.borrow().values().map(|count| i64::from(*count)).sum()
    }

    /// Passages sur toute la periode : chaque jour de la campagne porte les cases de son jour de semaine.
    pub fn period_bookings(&self) -> i64 {
        let (days, first) = (self.period_days(), i64::from(day_of_week(self.start_date.get().0)));
        let slots = self.slots.borrow();
        let bookings = slots.iter().map(|(&(_, day, _), count)| {
            let offset = (i64::from(day) - first).rem_euclid(7);
            let times = if days > offset { (days - offset - 1) / 7 + 1 } else { 0 };
            times * i64::from(*count)
        });
        bookings.sum()
    }

    /// Premiere heure reservee, tous ecrans confondus.
    pub fn first_booked_hour(&self) -> Option<i32> {
        self.slots.borrow().keys().map(|key| key.2).min()
    }

    pub fn selected(&self) -> Option<Campaign> {
        self.selected.get()
    }

    /// Ecrans en colonnes, dans leur ordre.
    pub fn screens(&self) -> Vec<Rc<LogListItem>> {
        self.screens.borrow().clone()
    }

    pub fn all_cells(&self) -> Vec<Rc<CampaignCellViewModel>> {
        self.rows
            .with(|rows| rows.iter().flat_map(|row| row.cells.iter().cloned()).collect())
    }

    // ------------------------------------------------------------------ choix d'une campagne

    /// Demande avant de quitter des modifications ; vrai si rien n'est en cours.
    fn confirm_discard(&self) -> Answer<bool> {
        if !self.is_dirty.get() {
            return answered(true);
        }
        let question = if self.is_new.get() {
            "Abandonner la nouvelle campagne ?".to_owned()
        } else {
            format!("Abandonner les modifications de la campagne « {} » ?", self.name.get())
        };
        self.dialogs.confirm(
            ConfirmRequest::destructive(question, "Elles ne sont pas enregistrées.", "Abandonner les modifications")
                .or_else("Continuer l'édition"),
        )
    }

    /// Affiche une campagne de la liste, apres avoir demande d'abandonner les modifications en cours.
    pub fn select(&self, id: i32) {
        if self.selected.with(|selected| selected.as_ref().is_some_and(|c| c.id == id)) {
            return;
        }
        let this = self.this.clone();
        let show = move || {
            // La liste a pu etre relue pendant la question.
            if let Some(editor) = this.upgrade()
                && let Some(campaign) = editor.campaign(id)
            {
                editor.edit(&campaign, false);
            }
        };
        selection_guard::apply(self.confirm_discard(), show, || ());
    }

    fn campaign(&self, id: i32) -> Option<Campaign> {
        self.campaigns.with(|all| all.iter().find(|c| c.id == id).cloned())
    }

    /// Le spot d'une campagne, meme s'il n'est plus proposable. A defaut de son numero, celui du meme titre : la demonstration n'a pas de numeros partages.
    fn spot_of(&self, campaign: &AdCampaignDto) -> Option<Rc<SpotChoice>> {
        if campaign.media_item_id == 0 {
            return None;
        }
        let known = self.spots.with(|spots| {
            let by_id = spots.iter().find(|spot| spot.id == campaign.media_item_id);
            let by_title = || spots.iter().find(|spot| Some(&spot.title) == campaign.media_title.as_ref());
            by_id.or_else(by_title).cloned()
        });
        Some(known.unwrap_or_else(|| {
            let spot = Rc::new(SpotChoice {
                id: campaign.media_item_id,
                title: campaign
                    .media_title
                    .clone()
                    .unwrap_or_else(|| format!("élément #{}", campaign.media_item_id)),
                duration_ms: campaign.media_duration_ms.unwrap_or(0),
            });
            self.spots.push(spot.clone());
            spot
        }))
    }

    fn edit(&self, campaign: &Campaign, as_new: bool) {
        self.edition.set(self.edition.get() + 1);
        self.quietly(|| {
            self.selected.set((!as_new).then(|| campaign.clone()));
            self.is_new.set(as_new);
            self.name.set(if as_new && campaign.id != 0 {
                format!("{} (copie)", campaign.name)
            } else {
                campaign.name.clone()
            });
            self.advertiser.set(campaign.advertiser.clone().unwrap_or_default());
            self.selected_spot.set(self.spot_of(campaign));
            self.start_date.set(DayValue(campaign.start_date));
            self.end_date.set(DayValue(campaign.end_date));
            self.priority.set(campaign.priority);
            self.is_active.set(campaign.is_active);
            self.notes.set(campaign.notes.clone().unwrap_or_default());
            let mut slots = BTreeMap::new();
            for slot in &campaign.slots {
                *slots.entry((slot.log_list_id, slot.day_of_week, slot.hour)).or_default() += slot.count;
            }
            self.slots.replace(slots);
            self.report_text.set("");
            self.report_lines.clear();
            self.build_grid();
            self.render();
            self.is_dirty.set(false);
        });
        self.edited.raise(&());
    }

    fn start_new(&self) {
        let today = local_now().date();
        let empty = AdCampaignDto {
            station_id: self.station_id,
            start_date: today,
            end_date: four_weeks(today),
            is_active: true,
            ..AdCampaignDto::default()
        };
        self.edit(&Rc::new(empty), true);
        let click = shortcut_catalog::display("Maj+clic");
        self.set_status(
            format!("Nouvelle campagne : annonceur, nom, spot, période, puis les passages dans la grille ({click} = un passage de plus)"),
            false,
        );
    }

    fn duplicate(&self) {
        if let Some(source) = self.selected.get() {
            self.edit(&source, true);
            self.set_status(
                format!("Copie de « {} » : nouveau nom, même spot et mêmes passages", source.name),
                false,
            );
        }
    }

    fn revert(&self) {
        match self.selected.get() {
            Some(campaign) => self.edit(&campaign, false),
            None => self.start_new(),
        }
        self.set_status("Modifications abandonnées", false);
    }

    // ------------------------------------------------------------------ chargement

    pub async fn load(&self) {
        self.read(false, false, false).await;
    }

    /// Les campagnes ont change ailleurs : relues, campagne choisie gardee. `lists`, `spots` : les ecrans et les spots de la mediatheque aussi.
    pub async fn reload_from_server(&self, lists: bool, spots: bool) {
        self.read(lists, spots, false).await;
    }

    /// Tout est lu avant d'afficher. `keep_edits` : seule la liste change si une campagne est en cours de modification.
    async fn read(&self, lists: bool, spots: bool, keep_edits: bool) {
        let turn = self.reading.get() + 1;
        self.reading.set(turn);
        let was_dirty = self.is_dirty.get();
        self.is_busy.set(true);
        let fresh = loop {
            let writes = self.writes.get();
            let fresh = self.fetch(lists, spots).await;
            if self.reading.get() != turn {
                return;
            }
            if self.writes.get() == writes {
                break fresh;
            }
        };
        match fresh {
            Ok(fresh) => {
                // Des modifications commencees pendant la lecture restent aussi.
                let keeps = self.is_dirty.get() && (keep_edits || !was_dirty);
                self.show(fresh, keeps);
            }
            Err(error) => self.set_status(format!("Campagnes indisponibles : {error}"), true),
        }
        self.is_busy.set(false);
    }

    async fn fetch(&self, lists: bool, spots: bool) -> Result<Fresh> {
        let (store, station, ended) = (self.store.clone(), self.station_id, self.show_ended.get());
        let reads_lists = lists || self.lists.is_empty();
        let keeps_known_lists = !self.lists.is_empty();
        let media = self.media.clone().filter(|_| spots || self.spots.is_empty());
        background(async move {
            let lists = match reads_lists {
                true => match store.get_lists(station).await {
                    // Les ecrans deja connus suffisent.
                    Err(_) if keeps_known_lists => None,
                    lists => Some(lists?),
                },
                false => None,
            };
            let spots = match media {
                Some(media) => Some(ads(&*media).await?),
                None => None,
            };
            let campaigns = store.get_campaigns(station, ended).await?;
            Ok::<_, Error>(Fresh { lists, spots, campaigns })
        })
        .await
    }

    fn show(&self, fresh: Fresh, keeps_edits: bool) {
        self.quietly(|| {
            if let Some(lists) = fresh.lists
                && self.lists.with(|known| !known.iter().map(|list| &list.0).eq(&lists))
            {
                self.show_lists(lists);
            }
            if let Some(spots) = fresh.spots {
                self.spots.replace_all(spots.into_iter().map(Rc::new));
            }
            self.campaigns.replace_all(fresh.campaigns.into_iter().map(Rc::new));
        });
        let shown = self.selected.with(|selected| selected.as_ref().map(|c| c.id));
        let again = shown.and_then(|id| self.campaign(id));
        if keeps_edits {
            if again.is_some() {
                self.selected.set(again);
            }
            self.build_grid();
            self.render();
        } else {
            match again.or_else(|| self.campaigns.get(0)) {
                Some(campaign) => self.edit(&campaign, false),
                None => self.start_new(),
            }
        }
        self.listed.raise(&());
        self.loaded.set(true);
        let (count, spots) = (self.campaigns.len(), self.spots.len());
        let (cs, ss) = (plural(count as i64), plural(spots as i64));
        let ended = if self.show_ended.get() { " (terminées comprises)" } else { "" };
        self.set_status(format!("{count} campagne{cs}{ended} · {spots} spot{ss} disponible{ss}"), false);
    }

    /// L'ecran affiche reste choisi ; a defaut le premier ecran separe (PUB15…), sinon la liste principale.
    fn show_lists(&self, lists: Vec<LogListDto>) {
        let keep = self.selected_list.with(|list| list.as_ref().map(|list| list.0.id));
        let lists: Vec<_> = lists.into_iter().map(|list| Rc::new(LogListItem(list))).collect();
        let kept = lists.iter().find(|list| Some(list.0.id) == keep);
        let chosen = kept
            .or_else(|| lists.iter().find(|list| !list.0.is_main()))
            .or(lists.first())
            .cloned();
        self.lists.replace_all(lists);
        self.selected_list.set(chosen);
    }

    // ------------------------------------------------------------------ grille de passages

    fn list_id(&self) -> i32 {
        self.selected_list
            .with(|list| list.as_ref().map_or(LogListDto::MAIN_ID, |list| list.0.id))
    }

    /// Les ecrans separes de la station, toute liste ou la campagne reserve, et l'ecran courant.
    fn compute_screens(&self) -> Vec<Rc<LogListItem>> {
        let (slots, current) = (self.slots.borrow(), self.list_id());
        let mut screens = self.lists.to_vec();
        screens.retain(|list| !list.0.is_main() || list.0.id == current || slots.keys().any(|key| key.0 == list.0.id));
        if screens.is_empty() {
            let current = self.selected_list.get();
            screens.push(current.unwrap_or_else(|| Rc::new(LogListItem(LogListDto::main(self.station_id)))));
        }
        screens
    }

    /// Refait les cases quand les colonnes changent.
    fn build_grid(&self) {
        let screens = self.compute_screens();
        let columns: Vec<_> = DISPLAY_DAYS
            .iter()
            .flat_map(|day| {
                screens.iter().map(|screen| {
                    Rc::new(CampaignColumnViewModel {
                        day_of_week: *day,
                        list_id: screen.0.id,
                        label: screen_label(&screen.0),
                        list_name: screen.0.name.clone(),
                    })
                })
            })
            .collect();
        self.screens.replace(screens);
        if self.columns.with(|known| *known == columns) {
            return;
        }
        self.rows.replace_all((0..24).map(|hour| {
            let cells = columns
                .iter()
                .map(|column| CampaignCellViewModel::new(column.day_of_week, hour, column.list_id, &column.list_name));
            Rc::new(CampaignRowViewModel {
                hour,
                cells: cells.collect(),
            })
        }));
        self.columns.replace_all(columns);
    }

    fn render(&self) {
        let (start, end) = (self.start_date.get().0, self.end_date.get().0);
        let shown = self.selected.with(|selected| selected.as_ref().map(|c| c.id));
        // Remplissage des ecrans par les autres campagnes actives de la periode.
        let mut others: HashMap<SlotKey, (i32, i64)> = HashMap::new();
        self.campaigns.with(|campaigns| {
            let campaigns = campaigns.iter().filter(|c| c.is_active && Some(c.id) != shown);
            for campaign in campaigns.filter(|c| c.start_date <= end && c.end_date >= start) {
                let duration = i64::from(campaign.media_duration_ms.unwrap_or(0));
                for slot in &campaign.slots {
                    let other = others.entry((slot.log_list_id, slot.day_of_week, slot.hour)).or_default();
                    other.0 += slot.count;
                    other.1 += i64::from(slot.count) * duration;
                }
            }
        });
        let own = self
            .selected_spot
            .with(|spot| spot.as_ref().map_or(0, |spot| i64::from(spot.duration_ms)));
        let targets: HashMap<i32, Option<i32>> = self
            .lists
            .with(|lists| lists.iter().map(|list| (list.0.id, list.0.target_ms)).collect());
        let (current, mut booked) = (self.list_id(), 0);
        for cell in self.all_cells() {
            let key = (cell.list_id, cell.day_of_week, cell.hour);
            let count = self.slots.borrow().get(&key).copied().unwrap_or(0);
            let (other_count, other_ms) = others.get(&key).copied().unwrap_or_default();
            cell.count.set(count);
            cell.others.set(other_count);
            cell.fill_ms.set(other_ms + i64::from(count) * own);
            cell.target_ms.set(targets.get(&cell.list_id).copied().flatten());
            if cell.is_booked() && cell.list_id == current {
                booked += 1;
            }
        }
        let code = self
            .selected_list
            .with(|list| list.as_ref().map_or_else(|| "MAIN".to_owned(), |list| list.0.code.clone()));
        self.list_coverage_text.set(format!("{booked} case{} sur {code}", plural(booked)));
        self.bookings_text.set(bookings(self.weekly_bookings(), self.period_bookings()));
    }

    /// Pose des passages ; zero libere la case.
    fn book<'a>(&self, cells: impl IntoIterator<Item = (&'a CampaignCellViewModel, i32)>) {
        for (cell, count) in cells {
            let key = (cell.list_id, cell.day_of_week, cell.hour);
            if count <= 0 {
                self.slots.borrow_mut().remove(&key);
            } else {
                self.slots.borrow_mut().insert(key, count.min(MAX_PASSES));
            }
        }
        self.render();
        self.touched();
    }

    /// Reserve toutes ces cases, ou les libere si elles le sont deja toutes.
    fn toggle_cells(&self, wanted: impl Fn(&CampaignCellViewModel) -> bool) {
        let mut cells = self.all_cells();
        cells.retain(|cell| wanted(cell));
        let all = cells.iter().all(|cell| cell.is_booked());
        self.book(cells.iter().map(|cell| (&**cell, if all { 0 } else { cell.count.get().max(1) })));
    }

    /// Efface les passages de l'ecran courant ; « Annuler » les rend tant que rien n'est enregistre.
    fn clear_list(&self) {
        let list = self.list_id();
        let mut removed = 0;
        self.slots.borrow_mut().retain(|key, count| {
            let stays = key.0 != list;
            if !stays {
                removed += i64::from(*count);
            }
            stays
        });
        self.render();
        self.touched();
        if removed > 0 {
            let s = plural(removed);
            let name = self
                .selected_list
                .with(|list| list.as_ref().map_or_else(|| "la liste".to_owned(), |list| list.0.name.clone()));
            self.set_status(
                format!("{removed} passage{s} effacé{s} de {name} : « Annuler » les rend tant que rien n'est enregistré"),
                false,
            );
        }
    }

    // ------------------------------------------------------------------ enregistrement

    async fn save(&self) {
        let name = self.name.get().trim().to_owned();
        if name.is_empty() {
            self.set_status("Le nom de la campagne est obligatoire", true);
            return;
        }
        let Some(spot) = self.selected_spot.get() else {
            self.set_status("Choisissez le spot (élément de type Pub de la médiathèque)", true);
            return;
        };
        if self.end_date.get() < self.start_date.get() {
            self.set_status("La fin de campagne précède son début", true);
            return;
        }
        if self.slots.borrow().is_empty() {
            let request = ConfirmRequest::normal(
                "Enregistrer une campagne sans passage ?",
                "Aucun passage n'est réservé : elle ne sera jamais diffusée.",
                "Enregistrer quand même",
            )
            .or_else("Continuer l'édition");
            if !self.dialogs.confirm(request).await {
                return;
            }
        }
        let written = |text: String| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        let slots = self
            .slots
            .borrow()
            .iter()
            .map(|(&(log_list_id, day_of_week, hour), count)| AdCampaignSlotDto {
                day_of_week,
                hour,
                log_list_id,
                count: *count,
            })
            .collect();
        let shown = self.selected.with(|selected| selected.as_ref().map(|c| c.id));
        let campaign = AdCampaignDto {
            id: shown.unwrap_or(0),
            station_id: self.station_id,
            name,
            advertiser: written(self.advertiser.get()),
            media_item_id: spot.id,
            start_date: self.start_date.get().0,
            end_date: self.end_date.get().0,
            priority: self.priority.get(),
            is_active: self.is_active.get(),
            notes: written(self.notes.get()),
            slots,
            ..AdCampaignDto::default()
        };
        let (store, edition) = (self.store.clone(), self.edition.get());
        self.is_busy.set(true);
        let answer = background(async move { store.save_campaign(&campaign).await }).await;
        self.writes.set(self.writes.get() + 1);
        match answer {
            Ok(saved) => {
                let saved = Rc::new(saved);
                self.insert(&saved);
                // Une autre campagne a pu etre ouverte entre-temps : elle le reste.
                let is_shown = self.selected.with(|selected| selected.as_ref().is_some_and(|c| c.id == saved.id));
                if is_shown || self.edition.get() == edition {
                    self.edit(&saved, false);
                } else {
                    self.render();
                }
                self.listed.raise(&());
                let weekly = i64::from(saved.weekly_bookings());
                self.set_status(
                    format!(
                        "Campagne « {} » enregistrée : {weekly} passage{}/semaine, {} sur la période",
                        saved.name,
                        plural(weekly),
                        self.period_bookings()
                    ),
                    false,
                );
            }
            Err(error) => self.set_status(format!("Enregistrement refusé : {error}"), true),
        }
        self.is_busy.set(false);
    }

    /// A sa place : actives d'abord, par date de fin puis par nom.
    fn insert(&self, saved: &Campaign) {
        let rank = |c: &AdCampaignDto| (!c.is_active, c.end_date, TextKey::new(&c.name));
        let place = rank(saved);
        self.campaigns.retain(|c| c.id != saved.id);
        let index = self.campaigns.with(|all| all.iter().take_while(|c| rank(c) < place).count());
        self.campaigns.insert(index, saved.clone());
    }

    async fn delete(&self) {
        let Some(campaign) = self.selected.get() else { return };
        let request = ConfirmRequest::destructive(
            format!("Supprimer la campagne « {} » ?", campaign.name),
            format!(
                "Ses passages réservés ({} par semaine) sont supprimés ; les heures déjà générées gardent leurs spots.",
                campaign.weekly_bookings()
            ),
            "Supprimer la campagne",
        );
        if !self.dialogs.confirm(request).await {
            return;
        }
        let (store, station, id) = (self.store.clone(), self.station_id, campaign.id);
        self.is_busy.set(true);
        let answer = background(async move { store.delete_campaign(station, id).await }).await;
        self.writes.set(self.writes.get() + 1);
        match answer {
            Ok(_) => {
                self.campaigns.retain(|c| c.id != id);
                if self.selected.with(|selected| selected.as_ref().is_some_and(|c| c.id == id)) {
                    match self.campaigns.get(0) {
                        Some(next) => self.edit(&next, false),
                        None => self.start_new(),
                    }
                } else {
                    self.render();
                }
                self.listed.raise(&());
                self.set_status(format!("Campagne « {} » supprimée", campaign.name), false);
            }
            Err(error) => self.set_status(format!("Suppression refusée : {error}"), true),
        }
        self.is_busy.set(false);
    }

    // ------------------------------------------------------------------ rapport

    /// Preuve de passage sur la periode de la campagne : reservations et passages reels.
    async fn report(&self) {
        let Some(campaign) = self.selected.get() else { return };
        let midnight = |day: NaiveDate| zone_to_utc(day.and_time(NaiveTime::MIN), self.zone);
        let from = midnight(campaign.start_date);
        let to = midnight(campaign.end_date.succ_opt().unwrap_or(campaign.end_date));
        let (store, station, id) = (self.store.clone(), self.station_id, campaign.id);
        self.is_busy.set(true);
        let answer = background(async move { store.campaign_report(station, id, from, to).await }).await;
        self.is_busy.set(false);
        // Une autre campagne est affichee : ce rapport n'est pas le sien.
        if self.selected.with(|selected| selected.as_ref().is_none_or(|c| c.id != id)) {
            return;
        }
        match answer {
            Ok(report) => {
                self.show_report(&campaign, report);
                self.set_status("Rapport de diffusion calculé depuis l'historique de diffusion", false);
                self.reported.raise(&());
            }
            Err(error) => self.set_status(format!("Rapport indisponible : {error}"), true),
        }
    }

    fn show_report(&self, campaign: &AdCampaignDto, report: AdCampaignReportDto) {
        let (booked, played) = (i64::from(report.booked), i64::from(report.played));
        let (bs, ps) = (plural(booked), plural(played));
        let (start, end) = (campaign.start_date.format("%d/%m/%Y"), campaign.end_date.format("%d/%m/%Y"));
        let share = if booked > 0 {
            format!(" ({} %)", 100 * played / booked)
        } else {
            String::new()
        };
        self.report_text.set(format!(
            "{booked} passage{bs} réservé{bs} · {played} diffusé{ps} du {start} au {end}{share}"
        ));
        let mut plays = report.plays;
        plays.sort_by_key(|play| std::cmp::Reverse(play.started_at_utc));
        self.report_lines.replace_all(plays.into_iter().take(REPORT_LINES).map(|play| {
            let time = time_text::day_and_time(in_zone(play.started_at_utc, self.zone));
            let note = play.note.map_or_else(String::new, |note| format!("  {note}"));
            format!("{time}  {}  {}{note}", time_text::duration_ms(play.played_ms.into()), play.source)
        }));
    }
}

/// Les spots proposables. La mediatheque liste aussi les elements perimes : un spot dont la date de fin est passee ne se reserve plus.
async fn ads(media: &dyn MediaStore) -> Result<Vec<SpotChoice>> {
    let query = MediaQueryDto {
        kind: Some(ItemKind::Ad),
        take: 500,
        ..MediaQueryDto::default()
    };
    let now = DateTime::utc_now();
    let mut items = media.page(&query).await?.items;
    items.retain(|item| item.end_date.is_none_or(|end| end >= now));
    items.sort_by_cached_key(|item| TextKey::new(&item.title.to_lowercase()));
    let spots = items.into_iter().map(|item| SpotChoice {
        id: item.id,
        title: item.title,
        duration_ms: item.duration_ms,
    });
    Ok(spots.collect())
}

fn plural(count: i64) -> &'static str {
    if count > 1 { "s" } else { "" }
}

fn four_weeks(from: NaiveDate) -> NaiveDate {
    from.checked_add_days(NEW_CAMPAIGN_DAYS).unwrap_or(from)
}

fn day_of_week(day: NaiveDate) -> u32 {
    day.weekday().num_days_from_sunday()
}

fn bookings(weekly: i64, period: i64) -> String {
    match weekly {
        0 => "aucun passage réservé".to_owned(),
        weekly => format!("{weekly} passage{}/semaine · {period} sur la période", plural(weekly)),
    }
}

/// « du 28/09 au 25/10/2026 ».
pub fn period_text(start: NaiveDate, end: NaiveDate) -> String {
    format!("du {} au {}", start.format("%d/%m"), end.format("%d/%m/%Y"))
}

/// Libelle court d'une colonne : le code de l'ecran.
fn screen_label(list: &LogListDto) -> String {
    if list.is_main() {
        "Principale".to_owned()
    } else {
        list.code.clone()
    }
}
