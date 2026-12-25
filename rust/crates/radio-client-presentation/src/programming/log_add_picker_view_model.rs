use std::{
    cell::Cell,
    collections::HashSet,
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};

use futures_util::future::{AbortHandle, abortable};
use radio_client_core::media_store::MediaStore;
use radio_contracts::{CategoryDto, ItemKind, MediaQueryDto};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, delay},
};

use crate::{
    abstractions::{LocalEvent, background, start},
    antenne::CartPickRow,
    numbers,
    services::wording,
    view_models::{CategoryItem, CategoryTreePickerViewModel, Hour, KindChip, LogEditorViewModel},
};

type Row = Rc<CartPickRow>;

/// « Ajouter des éléments » du LOG : recherche dans la mediatheque, par nature et par categorie. La frappe reste au champ, ↑ ↓ choisissent, Entrée insere apres la
/// ligne choisie du LOG, Maj+Entrée en fin d'heure, Échap ferme.
///
/// La fenetre reste ouverte pour composer une heure : la ligne inseree devient la ligne choisie, la suivante se pose apres elle. Une recherche tapee pas encore
/// revenue n'insere rien ; un refus reste ecrit ici.
pub struct LogAddPickerViewModel {
    this: Weak<Self>,
    log: Rc<LogEditorViewModel>,
    store: Arc<dyn MediaStore>,
    close: Box<dyn Fn()>,
    running: Cell<Option<AbortHandle>>,
    /// Delai avant de chercher apres une frappe.
    pub search_delay: Cell<Duration>,
    categories: Observable<Rc<Vec<CategoryDto>>>,
    pub category_picker: Rc<CategoryTreePickerViewModel>,
    /// Categorie qui limite la recherche ; `None` : toute la mediatheque.
    pub category: Observable<Option<Rc<CategoryItem>>>,
    pub kind_chips: Vec<Rc<KindChip>>,
    pub query: Observable<String>,
    pub results: ObservableList<Row>,
    /// Resultat actif : celui qu'Entrée insere.
    pub selected: Observable<Option<Row>>,
    /// Selection multiple, dans l'ordre de la liste ; vide pour une seule ligne.
    selected_rows: Observable<Vec<Row>>,
    pub is_placing: Observable<bool>,
    /// Une recherche est partie et n'est pas revenue.
    pub is_searching: Observable<bool>,
    pub status: Observable<String>,
    /// Le statut est un refus : ecrit en ambre.
    pub is_refused: Observable<bool>,
    /// La vue rend le clavier a la recherche.
    pub focus_search_requested: LocalEvent<()>,
    pub clear_category_command: Command,
    pub set_kind_command: Command,
    pub confirm_command: Command,
    pub confirm_end_command: Command,
    pub pick_command: Command,
    pub cancel_command: Command,
}

bindable!(LogAddPickerViewModel {
    category_picker,
    category,
    fn has_category,
    fn category_text,
    fn has_categories,
    fn title,
    fn confirm_label,
    fn where_text,
    fn is_where_refused,
    results,
    kind_chips,
    query,
    selected,
    is_placing,
    is_searching,
    status,
    is_refused,
    fn selection_text,
    clear_category_command,
    set_kind_command,
    confirm_command,
    confirm_end_command,
    pick_command,
    cancel_command
});

impl fmt::Debug for LogAddPickerViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LogAddPickerViewModel({})", self.where_text())
    }
}

impl LogAddPickerViewModel {
    pub const PAGE_SIZE: i32 = 60;
    pub const ALL_MEDIA: &str = "Toute la médiathèque";
    /// La musique, puis l'habillage.
    const KINDS: [ItemKind; 5] = [ItemKind::Music, ItemKind::Jingle, ItemKind::Ad, ItemKind::News, ItemKind::Bed];

    /// La premiere recherche et la lecture des categories partent tout de suite.
    pub fn new(log: Rc<LogEditorViewModel>, store: Arc<dyn MediaStore>, close: impl Fn() + 'static) -> Rc<Self> {
        let all = KindChip::new("Tout", None);
        all.is_selected.set(true);
        let chips = Self::KINDS.map(|kind| KindChip::new(wording::kind_plural(kind), Some(kind)));
        let picker = Rc::new_cyclic(|this: &Weak<Self>| {
            let (source, current, chosen) = (this.clone(), this.clone(), this.clone());
            Self {
                this: this.clone(),
                log,
                store,
                close: Box::new(close),
                running: Cell::default(),
                search_delay: Cell::new(Duration::from_millis(200)),
                categories: Observable::default(),
                category_picker: CategoryTreePickerViewModel::for_choice(
                    move || source.upgrade().map(|p| p.categories.get().to_vec()).unwrap_or_default(),
                    move || Some(current.upgrade()?.category.get()?.dto().clone()),
                    move |category| {
                        if let Some(picker) = chosen.upgrade() {
                            picker
                                .category
                                .set(Some(CategoryItem::new(category.clone(), &picker.categories.get())));
                        }
                    },
                ),
                category: Observable::default(),
                kind_chips: std::iter::once(all).chain(chips).collect(),
                query: Observable::default(),
                results: ObservableList::new(),
                selected: Observable::default(),
                selected_rows: Observable::default(),
                is_placing: Observable::default(),
                is_searching: Observable::new(true),
                status: Observable::new("recherche…".to_owned()),
                is_refused: Observable::default(),
                focus_search_requested: LocalEvent::new(),
                clear_category_command: Command::new(this, |picker: &Self| {
                    picker.category.set(None);
                }),
                set_kind_command: Command::with(this, |picker: &Self, chip: Rc<KindChip>| {
                    for other in &picker.kind_chips {
                        other.is_selected.set(*other == chip);
                    }
                    picker.search(false);
                }),
                confirm_command: Command::future(this, |picker: Rc<Self>| async move { picker.insert(false).await })
                    .when(this, Self::can_confirm),
                confirm_end_command: Command::future(this, |picker: Rc<Self>| async move { picker.insert(true).await })
                    .when(this, Self::can_confirm),
                pick_command: Command::future_with(this, |picker: Rc<Self>, row: Option<Row>| async move { picker.pick(row).await }),
                cancel_command: Command::new(this, Self::cancel),
            }
        });
        let this = &picker.this;
        picker.query.changed(this, |picker, _| picker.search(true));
        picker.category.changed(this, |picker, _| picker.search(false));
        picker
            .category_picker
            .picked
            .on(this, |picker, _| picker.focus_search_requested.raise(&()));
        picker
            .category_picker
            .cancelled
            .on(this, |picker, ()| picker.focus_search_requested.raise(&()));
        let reading = this.clone();
        let store = picker.store.clone();
        start(async move {
            let read = background(async move { store.categories().await }).await;
            // Sans categories, la recherche et les natures restent.
            if let Some((categories, picker)) = read.ok().zip(reading.upgrade()) {
                picker.category_picker.set_categories(&categories);
                picker.categories.set(Rc::new(categories));
            }
        });
        picker.search(false);
        picker
    }

    pub fn title(&self) -> &'static str {
        "Ajouter des éléments"
    }

    pub fn confirm_label(&self) -> &'static str {
        "Insérer"
    }

    pub fn has_category(&self) -> bool {
        self.category.with(Option::is_some)
    }

    pub fn has_categories(&self) -> bool {
        self.categories.with(|categories| !categories.is_empty())
    }

    /// « Toute la médiathèque », ou « HIT · Genres › Hits ».
    pub fn category_text(&self) -> String {
        match self.category.get() {
            None => Self::ALL_MEDIA.to_owned(),
            Some(category) => CategoryTreePickerViewModel::choice_text(Some(category.dto()), &self.categories.get()),
        }
    }

    // ---- ou va l'element

    /// Une modification en cours est passagere : elle ne s'ecrit pas sous le titre.
    fn refusal_now(&self, hour: &Hour) -> Option<String> {
        if self.log.is_busy.get() {
            None
        } else {
            self.log.media_insert_refusal(Some(hour))
        }
    }

    /// « Heure 14:00 · après « Titre » », ou pourquoi l'heure choisie n'accepte rien.
    pub fn where_text(&self) -> String {
        let Some(hour) = self.log.selected_hour.get() else {
            return "Choisissez une heure dans la colonne des heures.".to_owned();
        };
        if let Some(why) = self.refusal_now(&hour) {
            return format!("Rien ne peut entrer : {why}");
        }
        let place = LogEditorViewModel::place_after(&hour, self.log.selected_entry.get().as_deref());
        format!("Heure {} · {}", hour.label, LogEditorViewModel::where_text(&place))
    }

    pub fn is_where_refused(&self) -> bool {
        self.log.selected_hour.get().is_none_or(|hour| self.refusal_now(&hour).is_some())
    }

    // ---- recherche

    /// Lance une recherche ; la precedente est abandonnee.
    fn search(&self, wait: bool) {
        self.abandon();
        let Some(this) = self.this.upgrade() else { return };
        let (search, handle) = abortable(async move { this.search_now(wait).await });
        self.running.set(Some(handle));
        self.is_searching.set(true);
        start(async move {
            // Abandonnee : la suivante ecrira le resultat.
            let _ = search.await;
        });
    }

    fn abandon(&self) {
        if let Some(running) = self.running.take() {
            running.abort();
        }
    }

    async fn search_now(&self, wait: bool) {
        let pause = self.search_delay.get();
        if wait && !pause.is_zero() {
            delay(pause).await;
        }
        let text = self.query.with(|query| query.trim().to_owned());
        let query = MediaQueryDto {
            text: Some(text.clone()).filter(|text| !text.is_empty()),
            kind: self
                .kind_chips
                .iter()
                .find(|chip| chip.is_selected.get())
                .and_then(|chip| chip.kind),
            category_id: self.category.get().map(|category| category.id),
            take: Self::PAGE_SIZE,
            ..MediaQueryDto::default()
        };
        let store = self.store.clone();
        let page = match background(async move { store.page(&query).await }).await {
            Ok(page) => page,
            Err(error) => {
                self.is_searching.set(false);
                self.is_refused.set(true);
                self.status.set(format!("Recherche impossible : {error}"));
                return;
            }
        };
        let rows: Vec<_> = page.items.iter().filter(|item| !item.is_missing).map(CartPickRow::new).collect();
        let (count, first) = (rows.len(), rows.first().cloned());
        self.results.replace_all(rows);
        self.selected_rows.set(Vec::new());
        self.selected.set(first);
        self.is_refused.set(false);
        self.status.set(if count == 0 && !text.is_empty() {
            format!("Rien pour « {text} ». Effacez un mot, ou changez de nature ou de catégorie.")
        } else if count == 0 {
            "Aucun élément de cette nature ici.".to_owned()
        } else if i64::from(page.total) > count as i64 {
            let total = numbers::french_integer(page.total.into());
            format!("{count} premiers sur {total} : précisez la recherche")
        } else {
            format!("{count} élément{}", if count > 1 { "s" } else { "" })
        });
        self.is_searching.set(false);
    }

    // ---- selection

    /// ↑ ↓ depuis le champ de recherche : la frappe reste au champ, un seul resultat est choisi.
    pub fn move_selection(&self, delta: i32) {
        let count = self.results.len() as i32;
        if count == 0 {
            return;
        }
        let index = match self.selected.get() {
            Some(selected) => self.results.index_of(&selected).map_or(-1, |index| index as i32),
            None if delta > 0 => -1,
            None => count,
        };
        self.selected_rows.set(Vec::new());
        self.selected.set(self.results.get((index + delta).clamp(0, count - 1) as usize));
    }

    /// Selection multiple de la vue, remise dans l'ordre de la liste.
    pub fn set_selected_rows(&self, rows: &[Row]) {
        let chosen: HashSet<_> = rows.iter().map(Rc::as_ptr).collect();
        let mut ordered = self.results.to_vec();
        ordered.retain(|row| chosen.contains(&Rc::as_ptr(row)));
        self.selected_rows.set(ordered);
    }

    /// Ce qu'Insérer emporte : la selection multiple, sinon le resultat actif.
    pub fn rows_to_insert(&self) -> Vec<Row> {
        let several = self.selected_rows.get();
        if several.len() > 1 {
            several
        } else {
            self.selected.get().into_iter().collect()
        }
    }

    /// Ce qu'emporte un glisser parti de `pressed` : la selection si elle la contient, sinon cette seule ligne.
    pub fn rows_to_drag(&self, pressed: &Row) -> Vec<Row> {
        let several = self.selected_rows.get();
        if several.len() > 1 && several.contains(pressed) {
            several
        } else {
            vec![pressed.clone()]
        }
    }

    /// « 3 choisis : … » ; vide pour une seule ligne.
    pub fn selection_text(&self) -> String {
        match self.selected_rows.with(Vec::len) {
            0 | 1 => String::new(),
            count => format!("{count} choisis : Insérer ou un glisser les emporte dans cet ordre"),
        }
    }

    // ---- insertion

    fn can_confirm(&self) -> bool {
        !self.rows_to_insert().is_empty() && !self.is_placing.get() && !self.is_searching.get()
    }

    async fn insert(&self, at_end: bool) {
        let rows = self.rows_to_insert();
        if rows.is_empty() {
            return;
        }
        let hour = self.log.selected_hour.get();
        let refusal = self.log.media_insert_refusal(hour.as_ref());
        let Some(hour) = hour.filter(|_| refusal.is_none()) else {
            self.status.set(format!("Insertion refusée : {}", refusal.unwrap_or_default()));
            self.is_refused.set(true);
            return;
        };
        self.is_refused.set(false);
        let anchor = self.log.selected_entry.get().filter(|_| !at_end);
        let place = LogEditorViewModel::place_after(&hour, anchor.as_deref());
        self.is_placing.set(true);
        self.status.set("Insertion…");
        let ids: Vec<_> = rows.iter().map(|row| row.id).collect();
        let labels: Vec<_> = rows.iter().map(|row| row.headline.clone()).collect();
        let outcome = self.log.insert_media_range(&place, &ids, &labels).await;
        self.is_placing.set(false);
        self.is_refused.set(outcome.refusal.is_some());
        self.status.set(self.log.status.get());
    }

    /// Double-clic : la ligne devient le resultat actif, puis s'insere.
    async fn pick(&self, row: Option<Row>) {
        if row.is_none() || self.is_searching.get() || self.is_placing.get() {
            return;
        }
        self.selected_rows.set(Vec::new());
        self.selected.set(row);
        self.insert(false).await;
    }

    pub fn cancel(&self) {
        self.abandon();
        (self.close)();
    }
}
