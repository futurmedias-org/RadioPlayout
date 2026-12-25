//! Fiche d'un element. Une ligne de lecture en tete (nature, categorie, duree, passages, etat), puis cinq sections dans l'ordre du metier : Identité, Antenne
//! (marqueurs en lecture, sonie), Diffusion (periode, gain force, masque 168 h), Fichier, Historique. L'edition demande le droit de modifier ; le serveur
//! reverifie. Fermer avec des modifications non enregistrees se confirme.

mod checks;
mod saving;
mod secondary;
mod texts;
mod week;

use std::{
    cell::{Cell, RefCell},
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
};

use chrono::NaiveDate;
use radio_client_core::{Result, media_store::MediaStore};
use radio_contracts::{
    ItemKind, MediaDeleteRequest, MediaDeleteResultDto, MediaDetailDto,
    media::{media_delete_rules, week_masks},
};
use radio_ui::{
    bindable, bindable_enum,
    model::{Command, Observable, ObservableList},
};

pub use checks::{CHECKS_KIND_PENDING, CHECKS_PRIMARY_PENDING, SecondaryCategoryCheck};
pub use secondary::{SECONDARY_DISABLED, SECONDARY_NO_PRIMARY, SECONDARY_NO_RIGHT, SecondaryCategorySuggestion, SecondaryCategoryTag};
pub use texts::{HistoryRowViewModel, MediaMarkerLine};
pub use week::{DISPLAY_DAYS, WeekCellViewModel, WeekDayHeaderViewModel, WeekRowViewModel, day_name};

use super::{CategoryItem, DayValue, KindValue, time_text};
use crate::{
    abstractions::{LocalEvent, background},
    local_time::to_local,
    services::{ConfirmRequest, DialogService, category_order, station_sync::sync_text, wording},
};

bindable_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum MediaDetailSection {
        #[default]
        General,
        File,
        Playback,
        Scheduling,
        History,
    }
}

/// Une section de la fiche et son nom a l'ecran.
#[derive(Debug)]
pub struct MediaDetailSectionItem {
    pub section: MediaDetailSection,
    pub label: &'static str,
}

bindable!(MediaDetailSectionItem { section, label });

/// Une nature et son nom en francais : jamais « Music » a l'ecran.
#[derive(Debug)]
pub struct MediaKindOption {
    pub kind: KindValue,
    pub name: &'static str,
}

bindable!(MediaKindOption { kind, name });

const DAY_FORMAT: &str = "%Y-%m-%d";

/// « AAAA-MM-JJ » exactement.
fn parse_day(text: &str) -> Option<NaiveDate> {
    let day = NaiveDate::parse_from_str(text, DAY_FORMAT).ok()?;
    (day.format(DAY_FORMAT).to_string() == text).then_some(day)
}

pub struct MediaDetailViewModel {
    this: Weak<Self>,
    store: Arc<dyn MediaStore>,
    /// `None` : sans confirmation.
    dialogs: Option<Rc<dyn DialogService>>,
    pub media_item_id: i64,
    can_edit: bool,
    dto: Observable<Option<Rc<MediaDetailDto>>>,
    /// Les champs tels que le serveur les connait.
    saved_signature: Observable<String>,
    /// Change a chaque geste secondaire ecrit dans la fiche : une relecture commencee avant lui garde ses categories secondaires au lieu de remettre celles, plus
    /// anciennes, qu'elle a lues.
    secondary_version: Cell<u64>,
    highlighted: RefCell<Option<Rc<SecondaryCategorySuggestion>>>,
    /// Lignes, principale et cases de l'arbre a cocher : tant qu'elles ne changent pas, les cases se mettent a jour sur place et gardent le focus.
    checks_shape: RefCell<Vec<checks::Shape>>,
    /// Cases cochees ou decochees pendant que la fiche etait occupee : l'etat voulu, par categorie, dans l'ordre des clics.
    pending_checks: RefCell<Vec<(i32, bool)>>,
    draining: Cell<bool>,
    sending_check: RefCell<Option<String>>,

    /// Sections dans l'ordre du metier : Identité, Antenne, Diffusion, Fichier, Historique.
    pub section_items: Vec<Rc<MediaDetailSectionItem>>,
    pub kinds: Vec<KindValue>,
    pub kind_options: Vec<Rc<MediaKindOption>>,
    /// Ordre de l'arbre (parents d'abord) : la liste ecrit le chemin « Bruitages › Foule » de chaque categorie.
    pub categories: ObservableList<Rc<CategoryItem>>,
    /// Masque de diffusion 168 h : 24 lignes d'heures × 7 jours (lundi en premier).
    pub week_rows: Vec<Rc<WeekRowViewModel>>,
    /// Un clic ouvre ou ferme tout le jour.
    pub week_days: Vec<Rc<WeekDayHeaderViewModel>>,
    pub history: ObservableList<Rc<HistoryRowViewModel>>,
    pub history_summary: Observable<String>,

    pub selected_section: Observable<MediaDetailSection>,
    pub window_title: Observable<String>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    pub is_busy: Observable<bool>,
    pub is_loaded: Observable<bool>,
    /// La fiche n'existe plus sur le serveur : plus rien ne s'enregistre.
    pub is_deleted: Observable<bool>,
    /// La mediatheque a change ailleurs alors que des champs attendent d'etre enregistres : bandeau « Modifié ailleurs · Recharger ».
    pub has_external_change: Observable<bool>,

    pub title: Observable<String>,
    pub artist: Observable<String>,
    pub album: Observable<String>,
    pub album_artist: Observable<String>,
    pub year: Observable<String>,
    pub genre: Observable<String>,
    pub label: Observable<String>,
    pub publisher: Observable<String>,
    pub author: Observable<String>,
    pub composer: Observable<String>,
    pub isrc: Observable<String>,
    pub language: Observable<String>,
    pub bpm: Observable<String>,
    pub mood: Observable<String>,
    pub energy: Observable<String>,
    pub comment: Observable<String>,

    pub kind: Observable<KindValue>,
    pub category: Observable<Option<Rc<CategoryItem>>>,
    pub is_enabled: Observable<bool>,
    /// « AAAA-MM-JJ », ou vide.
    pub start_date: Observable<String>,
    pub end_date: Observable<String>,
    pub gain_override_db: Observable<String>,

    /// Les categories secondaires du titre, dans l'ordre de leur ajout.
    pub secondary_tags: ObservableList<Rc<SecondaryCategoryTag>>,
    /// Les categories proposees par le champ d'ajout (filtrees par la frappe, sans la principale ni celles deja en etiquette).
    pub category_suggestions: ObservableList<Rc<SecondaryCategorySuggestion>>,
    pub new_secondary_text: Observable<String>,
    /// La proposition qu'Entrée ajoute (la premiere des qu'on tape).
    pub selected_suggestion: Observable<Option<Rc<SecondaryCategorySuggestion>>>,
    /// Le champ d'ajout a le focus (pose par la vue) : la liste des propositions s'ouvre meme sans frappe.
    pub is_secondary_field_focused: Observable<bool>,
    /// Un ajout ou un retrait est parti au serveur.
    pub is_secondary_busy: Observable<bool>,
    /// Lignes de l'arbre a cocher, parents d'abord.
    pub category_checks: ObservableList<Rc<SecondaryCategoryCheck>>,

    pub cue_editor_requested: LocalEvent<i64>,
    /// Fiche enregistree : le navigateur relit la ligne.
    pub saved: LocalEvent<i64>,
    /// Supprimee pour de bon : le navigateur retire la ligne, l'ecran ferme la fiche.
    pub deleted: LocalEvent<i64>,
    /// Remise en diffusion (vrai), ou mise hors diffusion face a un serveur ancien (faux).
    pub enabled_changed: LocalEvent<(i64, bool)>,
    /// Une etiquette s'est ajoutee ou retiree (ou peut-etre, sans reponse) : l'ecran relit la liste et l'arbre.
    pub secondary_categories_changed: LocalEvent<i64>,

    pub save_command: Command,
    pub reload_command: Command,
    pub reload_external_command: Command,
    pub delete_item_command: Command,
    pub restore_item_command: Command,
    pub open_cue_editor_command: Command,
    pub toggle_week_cell_command: Command,
    pub toggle_week_day_command: Command,
    pub toggle_week_hour_command: Command,
    pub all_week_command: Command,
    pub invert_week_command: Command,
    pub add_secondary_command: Command,
    pub remove_secondary_command: Command,
    pub toggle_category_check_command: Command,
}

bindable!(MediaDetailViewModel {
    media_item_id,
    fn can_edit,
    fn is_read_only,
    section_items,
    kinds,
    kind_options,
    categories,
    week_rows,
    week_days,
    fn week_summary,
    history,
    history_summary,
    selected_section,
    window_title,
    status,
    has_error,
    is_busy,
    is_loaded,
    is_deleted,
    has_external_change,
    fn external_change_text,
    title,
    artist,
    album,
    album_artist,
    year,
    genre,
    label,
    publisher,
    author,
    composer,
    isrc,
    language,
    bpm,
    mood,
    energy,
    comment,
    kind,
    category,
    is_enabled,
    fn is_disabled,
    start_date,
    end_date,
    fn start_day = set_start_day,
    fn end_day = set_end_day,
    gain_override_db,
    fn summary_text,
    fn is_dirty,
    fn secondary_category_names,
    fn has_secondary_categories,
    fn secondary_categories_text,
    fn categories_text,
    fn file_path,
    fn file_info_text,
    fn duration_text,
    fn loudness_text,
    fn analyzed_text,
    fn missing_text,
    fn is_missing,
    fn folders_text,
    fn cues_text,
    fn marker_lines,
    fn added_text,
    fn play_stats_text,
    fn can_delete,
    fn delete_label,
    fn delete_tooltip,
    fn show_delete,
    fn show_restore,
    secondary_tags,
    category_suggestions,
    new_secondary_text,
    selected_suggestion,
    is_secondary_field_focused,
    is_secondary_busy,
    fn can_edit_secondary,
    fn show_secondary_add,
    fn secondary_read_only_reason,
    fn has_secondary_read_only_reason,
    fn show_no_secondary,
    fn is_suggesting,
    fn has_no_suggestion,
    fn no_suggestion_text,
    category_checks,
    fn show_category_checks,
    fn category_checks_reason,
    fn has_category_checks_reason,
    save_command,
    reload_command,
    reload_external_command,
    delete_item_command,
    restore_item_command,
    open_cue_editor_command,
    toggle_week_cell_command,
    toggle_week_day_command,
    toggle_week_hour_command,
    all_week_command,
    invert_week_command,
    add_secondary_command,
    remove_secondary_command,
    toggle_category_check_command
});

impl fmt::Debug for MediaDetailViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MediaDetailViewModel({} {})", self.media_item_id, self.window_title.get())
    }
}

fn section_items() -> Vec<Rc<MediaDetailSectionItem>> {
    let item = |section, label| Rc::new(MediaDetailSectionItem { section, label });
    vec![
        item(MediaDetailSection::General, "Identité"),
        item(MediaDetailSection::Playback, "Antenne"),
        item(MediaDetailSection::Scheduling, "Diffusion"),
        item(MediaDetailSection::File, "Fichier"),
        item(MediaDetailSection::History, "Historique"),
    ]
}

impl MediaDetailViewModel {
    pub fn new(store: Arc<dyn MediaStore>, media_item_id: i64, can_edit: bool, dialogs: Option<Rc<dyn DialogService>>) -> Rc<Self> {
        let week_rows = week::rows();
        let kinds: Vec<KindValue> = ItemKind::ALL.iter().copied().map(KindValue).collect();
        let sheet = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            store,
            dialogs,
            media_item_id,
            can_edit,
            dto: Observable::default(),
            saved_signature: Observable::default(),
            secondary_version: Cell::default(),
            highlighted: RefCell::default(),
            checks_shape: RefCell::default(),
            pending_checks: RefCell::default(),
            draining: Cell::default(),
            sending_check: RefCell::default(),
            section_items: section_items(),
            kind_options: kinds
                .iter()
                .map(|kind| {
                    Rc::new(MediaKindOption {
                        kind: *kind,
                        name: wording::kind_name(kind.0),
                    })
                })
                .collect(),
            kinds,
            categories: ObservableList::new(),
            week_days: week::day_headers(&week_rows, can_edit),
            week_rows,
            history: ObservableList::new(),
            history_summary: Observable::default(),
            selected_section: Observable::default(),
            window_title: Observable::new("Fiche".to_owned()),
            status: Observable::default(),
            has_error: Observable::default(),
            is_busy: Observable::default(),
            is_loaded: Observable::default(),
            is_deleted: Observable::default(),
            has_external_change: Observable::default(),
            title: Observable::default(),
            artist: Observable::default(),
            album: Observable::default(),
            album_artist: Observable::default(),
            year: Observable::default(),
            genre: Observable::default(),
            label: Observable::default(),
            publisher: Observable::default(),
            author: Observable::default(),
            composer: Observable::default(),
            isrc: Observable::default(),
            language: Observable::default(),
            bpm: Observable::default(),
            mood: Observable::default(),
            energy: Observable::default(),
            comment: Observable::default(),
            kind: Observable::new(KindValue(ItemKind::Music)),
            category: Observable::default(),
            is_enabled: Observable::new(true),
            start_date: Observable::default(),
            end_date: Observable::default(),
            gain_override_db: Observable::default(),
            secondary_tags: ObservableList::new(),
            category_suggestions: ObservableList::new(),
            new_secondary_text: Observable::default(),
            selected_suggestion: Observable::default(),
            is_secondary_field_focused: Observable::default(),
            is_secondary_busy: Observable::default(),
            category_checks: ObservableList::new(),
            cue_editor_requested: LocalEvent::new(),
            saved: LocalEvent::new(),
            deleted: LocalEvent::new(),
            enabled_changed: LocalEvent::new(),
            secondary_categories_changed: LocalEvent::new(),
            save_command: Command::future(this, |sheet: Rc<Self>| async move { sheet.save().await }).when(this, |sheet| {
                sheet.can_edit && sheet.is_loaded.get() && !sheet.is_busy.get() && !sheet.is_deleted.get()
            }),
            reload_command: Command::future(this, |sheet: Rc<Self>| async move { sheet.reload_dropping_checks().await }),
            reload_external_command: Command::future(this, |sheet: Rc<Self>| async move { sheet.reload_external().await }),
            delete_item_command: Command::future(this, |sheet: Rc<Self>| async move { sheet.delete().await })
                .when(this, |sheet| sheet.show_delete() && sheet.is_loaded.get() && !sheet.is_busy.get()),
            restore_item_command: Command::future(this, |sheet: Rc<Self>| async move { sheet.restore().await })
                .when(this, |sheet| sheet.show_restore() && sheet.is_loaded.get() && !sheet.is_busy.get()),
            open_cue_editor_command: Command::new(this, |sheet: &Self| sheet.cue_editor_requested.raise(&sheet.media_item_id)),
            toggle_week_cell_command: Command::with(this, |sheet: &Self, cell: Rc<WeekCellViewModel>| {
                if sheet.can_edit {
                    cell.is_on.set(!cell.is_on.get());
                }
            }),
            toggle_week_day_command: Command::with(this, |sheet: &Self, day: i32| {
                sheet.toggle_week_cells(|cell| cell.day_of_week == day)
            }),
            toggle_week_hour_command: Command::with(this, |sheet: &Self, hour: i32| sheet.toggle_week_cells(|cell| cell.hour == hour)),
            all_week_command: Command::new(this, |sheet: &Self| {
                for cell in sheet.all_week_cells() {
                    cell.is_on.set(true);
                }
            }),
            invert_week_command: Command::new(this, |sheet: &Self| {
                for cell in sheet.all_week_cells() {
                    cell.is_on.set(!cell.is_on.get());
                }
            }),
            add_secondary_command: Command::future_with(
                this,
                |sheet: Rc<Self>, suggestion: Option<Rc<SecondaryCategorySuggestion>>| async move { sheet.add_secondary(suggestion).await },
            )
            .when(this, Self::can_change_secondary),
            remove_secondary_command: Command::future_with(this, |sheet: Rc<Self>, tag: Option<Rc<SecondaryCategoryTag>>| async move {
                if let Some(tag) = tag {
                    sheet.change_secondary(tag.id, &tag.name, true).await;
                }
            })
            .when(this, Self::can_change_secondary),
            // Jamais grisee : une case grisee perdrait le focus du clavier.
            toggle_category_check_command: Command::with(this, |sheet: &Self, row: Option<Rc<SecondaryCategoryCheck>>| {
                if let Some(row) = row {
                    sheet.toggle_category_check(&row);
                }
            }),
        });
        sheet.listen();
        sheet
    }

    fn listen(&self) {
        let this = &self.this;
        self.is_enabled.changed(this, |sheet, _| sheet.refresh_secondary_tags());
        self.is_deleted.changed(this, |sheet, _| sheet.refresh_secondary_tags());
        self.is_loaded.changed(this, |sheet, _| sheet.refresh_secondary_tags());
        self.new_secondary_text.changed(this, |sheet, _| sheet.refresh_suggestions());
        self.selected_suggestion
            .changed(this, |sheet, suggestion| sheet.highlight(suggestion.clone()));
        for busy in [&self.is_busy, &self.is_secondary_busy] {
            busy.changed(this, |sheet, is_busy| {
                if !is_busy {
                    sheet.resume_pending_checks();
                }
            });
        }
    }

    pub fn can_edit(&self) -> bool {
        self.can_edit
    }

    pub fn is_read_only(&self) -> bool {
        !self.can_edit
    }

    /// Hors diffusion (ancienne corbeille, migration) : ecrit dans l'en-tete.
    pub fn is_disabled(&self) -> bool {
        !self.is_enabled.get()
    }

    pub fn external_change_text(&self) -> &'static str {
        sync_text::MODIFIED_ELSEWHERE
    }

    /// Debut de validite au calendrier ; il ecrit le champ texte que lit l'enregistrement.
    pub fn start_day(&self) -> Option<DayValue> {
        self.start_date.with(|text| parse_day(text)).map(DayValue)
    }

    pub fn set_start_day(&self, day: Option<DayValue>) {
        self.start_date.set(day_text(day));
    }

    pub fn end_day(&self) -> Option<DayValue> {
        self.end_date.with(|text| parse_day(text)).map(DayValue)
    }

    pub fn set_end_day(&self, day: Option<DayValue>) {
        self.end_date.set(day_text(day));
    }

    // ------------------------------------------------------------------ masque de diffusion

    pub fn all_week_cells(&self) -> impl Iterator<Item = &Rc<WeekCellViewModel>> {
        self.week_rows.iter().flat_map(|row| &row.cells)
    }

    pub fn week_summary(&self) -> String {
        let on = self.all_week_cells().filter(|cell| cell.is_on.get()).count();
        if on == week_masks::LENGTH as usize {
            "168/168 : aucune restriction de diffusion".to_owned()
        } else {
            format!("{on}/168 heures diffusables")
        }
    }

    /// Ouvre toutes ces cases, ou les ferme si elles sont deja toutes ouvertes.
    fn toggle_week_cells(&self, is_wanted: impl Fn(&WeekCellViewModel) -> bool) {
        if !self.can_edit {
            return;
        }
        let cells: Vec<_> = self.all_week_cells().filter(|cell| is_wanted(cell)).collect();
        let are_on = cells.iter().all(|cell| cell.is_on.get());
        for cell in cells {
            cell.is_on.set(!are_on);
        }
    }

    // ------------------------------------------------------------------ champs modifies

    /// Des champs ont change depuis le chargement ou le dernier enregistrement : fermer demande confirmation.
    pub fn is_dirty(&self) -> bool {
        self.is_loaded.get() && self.can_edit && self.saved_signature.with(|saved| *saved != self.signature())
    }

    fn signature(&self) -> String {
        let mut parts = Vec::with_capacity(22);
        for field in [
            &self.title,
            &self.artist,
            &self.album,
            &self.album_artist,
            &self.year,
            &self.genre,
            &self.label,
            &self.publisher,
            &self.author,
            &self.composer,
            &self.isrc,
            &self.language,
            &self.bpm,
            &self.mood,
            &self.energy,
            &self.comment,
        ] {
            parts.push(field.get());
        }
        parts.push(self.kind.get().0.to_string());
        parts.push(self.category_id().map(|id| id.to_string()).unwrap_or_default());
        for field in [&self.start_date, &self.end_date, &self.gain_override_db] {
            parts.push(field.get());
        }
        parts.push(self.all_week_cells().map(|cell| if cell.is_on.get() { '1' } else { '0' }).collect());
        parts.join("\u{1f}")
    }

    /// La categorie choisie, peut-etre pas encore enregistree.
    fn category_id(&self) -> Option<i32> {
        self.category.with(|category| category.as_ref().map(|category| category.id))
    }

    fn category_name(&self, id: i32) -> String {
        self.categories
            .with(|all| all.iter().find(|category| category.id == id).map(|category| category.name.clone()))
            .unwrap_or_else(|| format!("catégorie n° {id}"))
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text);
        self.has_error.set(is_error);
    }

    // ------------------------------------------------------------------ lecture

    /// Appel au magasin, hors du fil de l'interface.
    async fn ask<T, F>(&self, call: impl FnOnce(Arc<dyn MediaStore>) -> F) -> Result<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        background(call(self.store.clone())).await
    }

    /// Un geste : la fiche est occupee, une erreur s'ecrit dans son etat.
    async fn run(&self, action: impl Future<Output = Result<(), String>>) {
        self.is_busy.set(true);
        if let Err(error) = action.await {
            self.set_status(error, true);
        }
        self.is_busy.set(false);
    }

    async fn confirm(&self, request: ConfirmRequest) -> bool {
        match &self.dialogs {
            Some(dialogs) => dialogs.confirm(request).await,
            None => true,
        }
    }

    pub async fn load(&self) {
        self.run(self.read(false)).await;
    }

    /// Tout est lu d'abord (fiche, categories, historique), puis les champs et la signature sont ecrits d'un seul tenant : un choix fait pendant la lecture n'est
    /// jamais tenu pour enregistre. `keep_edits` : relecture silencieuse ; si l'operateur a modifie la fiche entre-temps, ses champs restent et le bandeau
    /// « Modifié ailleurs » le dit.
    async fn read(&self, keep_edits: bool) -> Result<(), String> {
        let version = self.secondary_version.get();
        let id = self.media_item_id;
        let dto = self
            .ask(move |store| async move { store.detail(id).await })
            .await
            .map_err(|error| error.to_string())?;
        let mut dto = dto.ok_or_else(|| format!("élément #{id} introuvable"))?;
        let categories = self.ask(|store| async move { store.categories().await }).await.unwrap_or_default();
        let categories = category_order::pre_order(&categories);
        let history = self
            .ask(move |store| async move { store.history(id, 100).await })
            .await
            .map_err(|error| error.to_string())?;
        if keep_edits && self.is_dirty() {
            self.has_external_change.set(true);
            return Ok(());
        }
        // Un ajout ou un retrait d'etiquette a abouti pendant la lecture : son resultat est plus recent que la fiche lue.
        if self.secondary_version.get() != version
            && let Some(known) = self.dto.get()
        {
            dto.secondary_category_ids = known.secondary_category_ids.clone();
        }
        self.categories.replace_all(CategoryItem::list(&categories));
        self.write_fields(&dto);
        self.window_title.set(time_text::item_label(&dto.artist, &dto.title));
        self.dto.set(Some(Rc::new(dto)));
        self.refresh_secondary_tags();
        match history {
            None => self.history.clear(),
            Some(history) => {
                self.history.replace_all(history.entries.iter().map(HistoryRowViewModel::new));
                self.history_summary.set(format!(
                    "{} passage{} au total · {} sur 7 jours · {} sur 30 jours",
                    history.play_count,
                    if history.play_count > 1 { "s" } else { "" },
                    history.last7_days,
                    history.last30_days
                ));
            }
        }
        self.saved_signature.set(self.signature());
        self.is_loaded.set(true);
        self.has_external_change.set(false);
        Ok(())
    }

    fn write_fields(&self, dto: &MediaDetailDto) {
        let text = |value: &Option<String>| value.clone().unwrap_or_default();
        let number = |value: Option<i32>| value.map(|value| value.to_string()).unwrap_or_default();
        self.title.set(dto.title.as_str());
        self.artist.set(dto.artist.as_str());
        self.album.set(text(&dto.album));
        self.album_artist.set(text(&dto.album_artist));
        self.year.set(number(dto.year));
        self.genre.set(text(&dto.genre));
        self.label.set(text(&dto.label));
        self.publisher.set(text(&dto.publisher));
        self.author.set(text(&dto.author));
        self.composer.set(text(&dto.composer));
        self.isrc.set(text(&dto.isrc));
        self.language.set(text(&dto.language));
        self.bpm.set(number(dto.bpm));
        self.mood.set(text(&dto.mood));
        self.energy.set(number(dto.energy));
        self.comment.set(text(&dto.comment));
        self.kind.set(KindValue(dto.kind));
        let category = self
            .categories
            .with(|all| all.iter().find(|category| Some(category.id) == dto.category_id).cloned());
        self.category.set(category);
        self.is_enabled.set(dto.is_enabled);
        let day = |at: Option<radio_contracts::DateTime>| at.map(|at| to_local(at).format(DAY_FORMAT).to_string()).unwrap_or_default();
        self.start_date.set(day(dto.start_date));
        self.end_date.set(day(dto.end_date));
        let gain = dto.gain_override_db.map(|gain| radio_contracts::text::fixed(gain, 1));
        self.gain_override_db.set(gain.unwrap_or_default());
        let legacy;
        let mask = match dto.week_mask.as_deref() {
            Some(mask) => mask,
            None => {
                legacy = week_masks::from_legacy(dto.daypart_hours_mask, dto.daypart_days_mask);
                &legacy
            }
        };
        for cell in self.all_week_cells() {
            cell.is_on.set(week_masks::is_allowed(Some(mask), cell.day_of_week, cell.hour));
        }
    }

    // ------------------------------------------------------------------ change ailleurs

    /// La mediatheque a change ailleurs : fiche intacte, relue en silence (section courante gardee) ; champs modifies, rien n'est ecrase et le bandeau le dit.
    pub async fn on_external_change(&self) {
        if !self.is_loaded.get() || self.is_busy.get() {
            return;
        }
        if self.is_dirty() {
            self.has_external_change.set(true);
            return;
        }
        self.run(self.read(true)).await;
    }

    /// « Recharger » du bandeau : la version du serveur remplace les champs modifies.
    async fn reload_external(&self) {
        let question = || {
            ConfirmRequest::destructive(
                format!("Recharger la fiche de {} ?", self.quoted()),
                "Elle a été modifiée ailleurs ; vos champs non enregistrés seront remplacés par la version du serveur.",
                "Recharger",
            )
            .or_else("Continuer l'édition")
        };
        if !self.is_dirty() || self.confirm(question()).await {
            self.reload_dropping_checks().await;
        }
    }

    /// Demande par l'operateur : la version du serveur remplace la fiche, cases en attente comprises, et la fiche dit lesquelles ont ete abandonnees. Les
    /// relectures silencieuses, elles, les gardent.
    async fn reload_dropping_checks(&self) {
        let dropped = self.drop_pending_checks();
        self.load().await;
        if !dropped.is_empty() {
            self.set_status(format!("Fiche rechargée. Cases non envoyées : {dropped}."), false);
        }
    }

    // ------------------------------------------------------------------ suppression, remise en diffusion

    fn quoted(&self) -> String {
        time_text::item_quoted(&self.artist.get(), &self.title.get())
    }

    pub fn can_delete(&self) -> bool {
        self.can_edit && self.store.can_delete_media()
    }

    /// « Supprimer… » (definitif) ; « Mettre hors diffusion… » face a un serveur plus ancien, qui n'a que l'ancienne corbeille.
    pub fn delete_label(&self) -> &'static str {
        if self.store.deletes_for_good() {
            "Supprimer…"
        } else {
            "Mettre hors diffusion…"
        }
    }

    pub fn delete_tooltip(&self) -> &'static str {
        if self.store.deletes_for_good() {
            "Supprimer la fiche et son fichier du serveur, définitivement (confirmation, irréversible) ; l'historique de diffusion reste"
        } else {
            "Ce serveur ne supprime pas encore : la fiche passe hors diffusion, son fichier est gardé (confirmation)"
        }
    }

    /// « Mettre hors diffusion… » n'a de sens que sur une fiche diffusable ; « Supprimer… », toujours.
    pub fn show_delete(&self) -> bool {
        self.can_delete() && (self.store.deletes_for_good() || self.is_enabled.get())
    }

    pub fn show_restore(&self) -> bool {
        self.can_delete() && !self.is_enabled.get()
    }

    fn update_dto(&self, change: impl FnOnce(&mut MediaDetailDto)) {
        if let Some(dto) = self.dto.get() {
            let mut dto = (*dto).clone();
            change(&mut dto);
            self.dto.set(Some(Rc::new(dto)));
        }
    }

    /// Le serveur dit d'abord ce qui se passera (refus nommes, heures a venir), puis la question en rouge, puis la suppression confirmee.
    async fn delete(&self) {
        if !self.store.deletes_for_good() {
            self.disable_on_older_server().await;
            return;
        }
        let id = self.media_item_id;
        let send = |confirmed| self.ask(move |store| async move { store.delete(&MediaDeleteRequest { ids: vec![id], confirmed }).await });
        let refusal = |result: &MediaDeleteResultDto| match result.refused.first() {
            Some(refusal) => format!("Suppression impossible : {} {}.", self.quoted(), refusal.reason),
            None => "Fiche introuvable : elle a déjà été supprimée.".to_owned(),
        };
        let preview = RefCell::new(None);
        self.run(async {
            preview.replace(Some(send(false).await.map_err(|error| error.to_string())?));
            Ok(())
        })
        .await;
        let Some(preview) = preview.into_inner() else { return };
        if preview.deletable == 0 {
            self.set_status(refusal(&preview), true);
            return;
        }
        let question = preview.confirm_question.clone().unwrap_or_else(|| {
            let label = media_delete_rules::label(Some(&self.artist.get()), Some(&self.title.get()));
            media_delete_rules::question(1, Some(&label))
        });
        let detail = preview
            .confirm_detail
            .clone()
            .unwrap_or_else(|| media_delete_rules::detail(1, preview.future_lines, &preview.refused, 0));
        if !self
            .confirm(ConfirmRequest::destructive(question, detail, "Supprimer définitivement"))
            .await
        {
            return;
        }
        self.run(async {
            let done = send(true).await.map_err(|error| error.to_string())?;
            if done.deleted.is_empty() {
                self.set_status(refusal(&done), true);
                return Ok(());
            }
            self.is_deleted.set(true);
            self.set_status(media_delete_rules::summary(&done), false);
            self.deleted.raise(&id);
            Ok(())
        })
        .await;
    }

    async fn disable_on_older_server(&self) {
        let question = ConfirmRequest::normal(
            format!("Mettre {} hors diffusion ?", self.quoted()),
            "Ce serveur ne supprime pas encore (contrat 1.24 requis) : la fiche sort des tirages et de l'antenne, son fichier est gardé. « Remettre en diffusion » la remet.",
            "Mettre hors diffusion",
        );
        if !self.confirm(question).await {
            return;
        }
        let id = self.media_item_id;
        self.run(async {
            let is_done = self.ask(move |store| async move { store.disable(id).await }).await;
            if is_done.map_err(|error| error.to_string())? {
                self.is_enabled.set(false);
                self.update_dto(|dto| dto.is_enabled = false);
                self.set_status("Fiche mise hors diffusion : fichier gardé, exclue des tirages.", false);
                self.enabled_changed.raise(&(id, false));
            } else {
                self.set_status("Déjà hors diffusion (ou fiche introuvable).", true);
            }
            Ok(())
        })
        .await;
    }

    /// Sans passer par ENREGISTRER : les autres champs modifies restent a enregistrer.
    async fn restore(&self) {
        let id = self.media_item_id;
        self.run(async {
            let is_done = self.ask(move |store| async move { store.restore(id).await }).await;
            if is_done.map_err(|error| error.to_string())? {
                self.is_enabled.set(true);
                self.update_dto(|dto| dto.is_enabled = true);
                self.set_status("Fiche remise en diffusion : de nouveau tirée et diffusable.", false);
                self.enabled_changed.raise(&(id, true));
            } else {
                self.set_status("Déjà diffusable (ou fiche introuvable).", true);
            }
            Ok(())
        })
        .await;
    }
}

fn day_text(day: Option<DayValue>) -> String {
    day.map(|day| day.0.format(DAY_FORMAT).to_string()).unwrap_or_default()
}
