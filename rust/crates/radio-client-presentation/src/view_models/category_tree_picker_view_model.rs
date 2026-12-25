use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    fmt,
    rc::{Rc, Weak},
};

use radio_contracts::{CategoryDto, ItemKind};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, Trigger},
};

use super::{ItemType, item_type, labels, list_sync::sync_ordered};
use crate::{
    abstractions::LocalEvent,
    services::{category_order, wording},
};

/// Largeur d'un cran d'indentation : celle du chevron, pour que les enfants s'alignent sous le libelle du parent.
pub const INDENT_STEP: f64 = 16.0;

/// Une categorie dans l'arbre du selecteur : rangee sous sa categorie parente, avec sa nature, sa couleur et son chemin (« Genres › Électro › Club »).
pub struct CategoryTreeRow {
    category: CategoryDto,
    level: usize,
    parent: Weak<CategoryTreeRow>,
    children: RefCell<Vec<Rc<CategoryTreeRow>>>,
    path: String,
    /// Chemin et code sans casse ni accents, pour la recherche.
    search_key: String,
    /// Deplie : ses sous-categories se voient.
    pub is_expanded: Observable<bool>,
    /// Au moins une sous-categorie a montrer : la ligne porte un chevron.
    pub is_expandable: Observable<bool>,
    /// Ligne de contexte (parent d'un resultat, ou d'une categorie de musique) : attenuee.
    pub is_dimmed: Observable<bool>,
    /// Se prend : elle est dans ce que le filtre montre (musique, ou toutes).
    pub is_pickable: Observable<bool>,
    /// La categorie deja choisie : marquee « ACTUELLE ».
    pub is_current: Observable<bool>,
    /// La pastille de nature se montre : avec « Toutes », ou sur une categorie qui n'est pas de la musique.
    pub shows_type: Observable<bool>,
}

bindable!(CategoryTreeRow {
    fn id,
    fn code,
    fn name,
    fn color,
    fn is_music,
    fn type_,
    fn type_label,
    fn kind_name,
    fn indent,
    path,
    fn hint,
    is_expanded,
    is_expandable,
    is_dimmed,
    is_pickable,
    is_current,
    shows_type,
    fn expand_label
});

impl fmt::Debug for CategoryTreeRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CategoryTreeRow({} {})", self.category.id, self.path)
    }
}

impl CategoryTreeRow {
    fn new(category: CategoryDto, parent: Option<&Rc<Self>>, is_expanded: bool) -> Rc<Self> {
        let path = match parent {
            Some(parent) => format!("{}{}{}", parent.path, category_order::SEPARATOR, category.name),
            None => category.name.clone(),
        };
        let row = Rc::new(Self {
            level: parent.map_or(0, |parent| parent.level + 1),
            parent: parent.map(Rc::downgrade).unwrap_or_default(),
            children: RefCell::default(),
            search_key: category_order::fold(&format!("{path} {}", category.code)),
            path,
            category,
            is_expanded: Observable::new(is_expanded),
            is_expandable: Observable::default(),
            is_dimmed: Observable::default(),
            is_pickable: Observable::new(true),
            is_current: Observable::default(),
            shows_type: Observable::default(),
        });
        if let Some(parent) = parent {
            parent.children.borrow_mut().push(row.clone());
        }
        row
    }

    pub fn category(&self) -> &CategoryDto {
        &self.category
    }

    pub fn id(&self) -> i32 {
        self.category.id
    }

    pub fn code(&self) -> String {
        self.category.code.clone()
    }

    pub fn name(&self) -> String {
        self.category.name.clone()
    }

    pub fn color(&self) -> Option<String> {
        self.category.color.clone()
    }

    pub fn kind(&self) -> ItemKind {
        self.category.kind
    }

    pub fn is_music(&self) -> bool {
        self.kind() == ItemKind::Music
    }

    pub fn type_(&self) -> ItemType {
        item_type(self.kind())
    }

    pub fn type_label(&self) -> &'static str {
        type_label(self.kind())
    }

    pub fn kind_name(&self) -> &'static str {
        if self.kind() == ItemKind::Other {
            "Autre"
        } else {
            wording::kind_name(self.kind())
        }
    }

    pub fn level(&self) -> usize {
        self.level
    }

    pub fn indent(&self) -> f64 {
        self.level as f64 * INDENT_STEP
    }

    pub fn parent(&self) -> Option<Rc<Self>> {
        self.parent.upgrade()
    }

    pub fn children(&self) -> Vec<Rc<Self>> {
        self.children.borrow().clone()
    }

    /// Chemin depuis la racine : « Genres › Électro › Club ».
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Infobulle : le chemin, le code et la nature.
    pub fn hint(&self) -> String {
        format!("{} · code {} · {}", self.path, self.category.code, self.kind_name())
    }

    /// Libelle du chevron : « Déplier Genres » ou « Replier Genres ».
    pub fn expand_label(&self) -> String {
        let verb = if self.is_expanded.get() { "Replier" } else { "Déplier" };
        format!("{verb} {}", self.category.name)
    }

    pub fn is_descendant_of(&self, ancestor: &Rc<Self>) -> bool {
        std::iter::successors(self.parent(), |row| row.parent()).any(|row| Rc::ptr_eq(&row, ancestor))
    }

    fn has_music_descendant(&self) -> bool {
        let mut pending = self.children();
        while let Some(row) = pending.pop() {
            if row.is_music() {
                return true;
            }
            pending.extend(row.children.borrow().iter().cloned());
        }
        false
    }
}

/// Pastille de type : la nature « Autre » (bruitage, chronique…) se joue comme de la musique, mais n'en affiche pas le code.
pub fn type_label(kind: ItemKind) -> &'static str {
    if kind == ItemKind::Other {
        "AUT"
    } else {
        labels::item_type(item_type(kind))
    }
}

type Source = Box<dyn Fn() -> Vec<CategoryDto>>;
type Current = Box<dyn Fn() -> Option<CategoryDto>>;

/// Selecteur de categorie en arbre : les categories rangees comme dans la mediatheque, repliables, avec une recherche qui deplie les dossiers ou elle trouve
/// quelque chose. Par defaut seules les categories de musique se montrent (« Musique ») ; « Toutes » ajoute le reste. Clavier : ↑ ↓ deplacent la ligne active,
/// → deplie, ← replie ou remonte au parent, Entrée la prend (a defaut la premiere trouvee), Échap ferme. Un choix est toujours une categorie de la liste.
pub struct CategoryTreePickerViewModel {
    this: Weak<Self>,
    source: Option<Source>,
    current_choice: Option<Current>,
    all: RefCell<Vec<Rc<CategoryTreeRow>>>,
    expanded: RefCell<HashSet<i32>>,
    refreshing: Cell<bool>,
    current: RefCell<Option<CategoryDto>>,
    /// Une bascule de groupe a refuse le faux que la vue lui ecrivait : elle relit sa valeur.
    scope_kept: Trigger,

    /// Une categorie vient d'etre prise (clic, double-clic, Entrée).
    pub picked: LocalEvent<CategoryDto>,
    /// Le selecteur se ferme sans rien prendre.
    pub cancelled: LocalEvent<()>,
    /// Lignes affichees, dans l'ordre de l'arbre (parents d'abord).
    pub rows: ObservableList<Rc<CategoryTreeRow>>,
    pub search: Observable<String>,
    /// Faux : seules les categories de musique ; vrai : toutes les natures.
    pub show_all: Observable<bool>,
    /// Ligne active : celle qu'Entrée prend.
    pub selected: Observable<Option<Rc<CategoryTreeRow>>>,
    pub is_open: Observable<bool>,
    pub summary: Observable<String>,
    pub has_no_match: Observable<bool>,
    pub no_match_text: Observable<String>,
    /// La recherche ne trouve rien en musique, mais dans les autres natures : un clic sur « Toutes » les montre.
    pub others_have_matches: Observable<bool>,

    pub open_command: Command,
    pub close_command: Command,
    pub clear_search_command: Command,
    pub toggle_command: Command,
    pub toggle_expand_command: Command,
    pub accept_active_command: Command,
    pub pick_command: Command,
}

bindable!(CategoryTreePickerViewModel {
    rows,
    search,
    show_all,
    fn is_music_only = set_is_music_only,
    fn is_all = set_is_all,
    selected,
    fn active_row,
    is_open,
    summary,
    has_no_match,
    no_match_text,
    others_have_matches,
    open_command,
    close_command,
    clear_search_command,
    toggle_command,
    toggle_expand_command,
    accept_active_command,
    pick_command
});

impl fmt::Debug for CategoryTreePickerViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CategoryTreePickerViewModel({} lignes)", self.rows.len())
    }
}

impl CategoryTreePickerViewModel {
    pub const CHOOSE_TEXT: &str = "Choisir une catégorie…";

    /// Sans source : les categories viennent de [`set_categories`](Self::set_categories).
    pub fn new() -> Rc<Self> {
        Self::with_source(None, None)
    }

    /// Selecteur d'une categorie choisie dans un editeur : relit les categories dans `source` a chaque ouverture, montre la categorie deja choisie, et donne
    /// a `set` celle qui est prise. Ces fonctions ne tiennent l'editeur que par `Weak`.
    pub fn for_choice(
        source: impl Fn() -> Vec<CategoryDto> + 'static,
        current: impl Fn() -> Option<CategoryDto> + 'static,
        set: impl Fn(&CategoryDto) + 'static,
    ) -> Rc<Self> {
        let picker = Self::with_source(Some(Box::new(source)), Some(Box::new(current)));
        picker.picked.subscribe(set).forever();
        picker
    }

    fn with_source(source: Option<Source>, current_choice: Option<Current>) -> Rc<Self> {
        let picker = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            source,
            current_choice,
            all: RefCell::default(),
            expanded: RefCell::default(),
            refreshing: Cell::default(),
            current: RefCell::default(),
            scope_kept: Trigger::default(),
            picked: LocalEvent::new(),
            cancelled: LocalEvent::new(),
            rows: ObservableList::new(),
            search: Observable::default(),
            show_all: Observable::default(),
            selected: Observable::default(),
            is_open: Observable::default(),
            summary: Observable::default(),
            has_no_match: Observable::default(),
            no_match_text: Observable::default(),
            others_have_matches: Observable::default(),
            open_command: Command::new(this, Self::open),
            close_command: Command::new(this, Self::close),
            clear_search_command: Command::new(this, |picker: &Self| {
                picker.search.set("");
            }),
            toggle_command: Command::new(
                this,
                |picker: &Self| if picker.is_open.get() { picker.close() } else { picker.open() },
            ),
            toggle_expand_command: Command::with(this, |picker: &Self, row: Option<Rc<CategoryTreeRow>>| {
                if let Some(row) = row {
                    picker.set_expanded(&row, !row.is_expanded.get());
                }
            }),
            accept_active_command: Command::new(this, |picker: &Self| {
                picker.accept();
            })
            .when(this, |picker| picker.active_row().is_some()),
            pick_command: Command::with(this, |picker: &Self, row: Option<Rc<CategoryTreeRow>>| {
                if let Some(row) = row {
                    picker.pick(&row);
                }
            }),
        });
        picker.search.changed(&picker.this, |picker, _| picker.refresh(true));
        picker.show_all.changed(&picker.this, |picker, _| {
            let searching = picker.search.with(|search| !search.trim().is_empty());
            picker.refresh(searching);
        });
        picker
    }

    /// Texte du bouton d'un choix : « HIT · Genres › Hits » (code et chemin), ou « Choisir une catégorie… ».
    pub fn choice_text(category: Option<&CategoryDto>, all: &[CategoryDto]) -> String {
        category.map_or_else(
            || Self::CHOOSE_TEXT.to_owned(),
            |category| format!("{} · {}", category.code, category_order::path(category, all)),
        )
    }

    /// Toutes les categories, dans l'ordre de l'arbre.
    pub fn all_rows(&self) -> Vec<Rc<CategoryTreeRow>> {
        self.all.borrow().clone()
    }

    /// Bascule « Musique » ; un faux venu de la vue ne change rien (bouton a bascule de groupe).
    pub fn is_music_only(&self) -> bool {
        self.scope_kept.track();
        !self.show_all.get()
    }

    pub fn set_is_music_only(&self, value: bool) {
        self.choose_scope(value, false);
    }

    /// Bascule « Toutes » ; un faux venu de la vue ne change rien.
    pub fn is_all(&self) -> bool {
        self.scope_kept.track();
        self.show_all.get()
    }

    pub fn set_is_all(&self, value: bool) {
        self.choose_scope(value, true);
    }

    fn choose_scope(&self, chosen: bool, show_all: bool) {
        if chosen {
            self.show_all.set(show_all);
        } else {
            self.scope_kept.raise();
        }
    }

    /// La categorie deja choisie, marquee dans l'arbre.
    pub fn current(&self) -> Option<CategoryDto> {
        self.current.borrow().clone()
    }

    /// Remplace les categories. Les dossiers deplies, la recherche, le filtre et la ligne active restent (retrouves par numero).
    pub fn set_categories(&self, categories: &[CategoryDto]) {
        let keep = self.selected.get().map(|row| row.id());
        let mut by_id: HashMap<i32, Rc<CategoryTreeRow>> = HashMap::new();
        let mut rows = Vec::with_capacity(categories.len());
        for category in category_order::pre_order(categories) {
            let id = category.id;
            if by_id.contains_key(&id) {
                continue;
            }
            let parent = category
                .parent_id
                .filter(|parent| *parent != id)
                .and_then(|parent| by_id.get(&parent));
            let is_expanded = self.expanded.borrow().contains(&id);
            let row = CategoryTreeRow::new(category, parent, is_expanded);
            by_id.insert(id, row.clone());
            rows.push(row);
        }
        let old = self.all.replace(rows);
        self.refreshing.set(true);
        self.rows.clear();
        self.refreshing.set(false);
        drop(old);
        self.mark_current();
        self.refresh(false);
        let again = keep.and_then(|id| self.rows.with(|rows| rows.iter().find(|row| row.id() == id).cloned()));
        if again.is_some() {
            self.selected.set(again);
        }
    }

    /// Marque la categorie deja choisie.
    pub fn set_current(&self, current: Option<CategoryDto>) {
        self.current.replace(current);
        self.mark_current();
    }

    fn mark_current(&self) {
        let current = self.current.borrow().as_ref().map(|category| category.id);
        for row in self.all_rows() {
            row.is_current.set(current == Some(row.id()));
        }
    }

    /// Ouvre : categories relues, recherche videe, la categorie deja choisie montree et active. Chaque ouverture repart sur la musique.
    pub fn open(&self) {
        if let Some(source) = &self.source {
            self.set_categories(&source());
        }
        self.set_current(self.current_choice.as_ref().and_then(|current| current()));
        self.search.set("");
        self.show_all.set(false);
        self.selected.set(None);
        let current = self.current.borrow().as_ref().map(|category| category.id);
        let row = current.and_then(|id| self.all.borrow().iter().find(|row| row.id() == id).cloned());
        if let Some(row) = row {
            self.reveal(&row);
        }
        self.is_open.set(true);
    }

    /// Referme sans rien prendre.
    pub fn close(&self) {
        if self.is_open.set(false) {
            self.cancelled.raise(&());
        }
    }

    /// Montre une categorie : ses dossiers se deplient, le filtre passe a « Toutes » si elle n'est pas de la musique ; elle devient active.
    pub fn reveal(&self, row: &Rc<CategoryTreeRow>) {
        if !row.is_music() && !self.show_all.get() && !row.has_music_descendant() {
            self.show_all.set(true);
        }
        for parent in std::iter::successors(row.parent(), |row| row.parent()) {
            parent.is_expanded.set(true);
            self.expanded.borrow_mut().insert(parent.id());
        }
        self.refresh(false);
        if self.rows.index_of(row).is_some() {
            self.selected.set(Some(row.clone()));
        }
    }

    pub fn set_expanded(&self, row: &Rc<CategoryTreeRow>, expanded: bool) {
        if !row.is_expandable.get() || !row.is_expanded.set(expanded) {
            return;
        }
        if expanded {
            self.expanded.borrow_mut().insert(row.id());
        } else {
            self.expanded.borrow_mut().remove(&row.id());
            // Replier le dossier de la ligne active la ramene sur le dossier.
            if self.selected.get().is_some_and(|selected| selected.is_descendant_of(row)) {
                self.selected.set(Some(row.clone()));
            }
        }
        self.refresh(false);
    }

    /// → : deplie la ligne active, ou passe a son premier enfant si elle l'est deja. Faux : rien a faire.
    pub fn right(&self) -> bool {
        let Some(row) = self.selected.get().filter(|row| row.is_expandable.get()) else {
            return false;
        };
        if !row.is_expanded.get() {
            self.set_expanded(&row, true);
            return true;
        }
        let first = row.children().into_iter().find(|child| self.rows.index_of(child).is_some());
        first.is_some_and(|first| {
            self.selected.set(Some(first));
            true
        })
    }

    /// ← : replie la ligne active, sinon remonte a sa categorie parente. Faux : rien a faire.
    pub fn left(&self) -> bool {
        let Some(row) = self.selected.get() else { return false };
        if row.is_expandable.get() && row.is_expanded.get() {
            self.set_expanded(&row, false);
            return true;
        }
        let parent = row.parent().filter(|parent| self.rows.index_of(parent).is_some());
        parent.is_some_and(|parent| {
            self.selected.set(Some(parent));
            true
        })
    }

    /// ↑ ↓ depuis la recherche : la frappe reste au champ, la ligne active change.
    pub fn move_selection(&self, delta: i32) {
        let count = self.rows.len() as i32;
        if count == 0 {
            return;
        }
        let index = match self.selected.get().and_then(|selected| self.rows.index_of(&selected)) {
            Some(index) => index as i32,
            None if delta > 0 => -1,
            None => count,
        };
        self.selected.set(self.rows.get((index + delta).clamp(0, count - 1) as usize));
    }

    /// Ligne active, a defaut la premiere qui se prend : ce qu'Entrée prendrait.
    pub fn active_row(&self) -> Option<Rc<CategoryTreeRow>> {
        self.selected.get().or_else(|| {
            let rows = self.rows.to_vec();
            rows.into_iter().find(|row| row.is_pickable.get() && !row.is_dimmed.get())
        })
    }

    /// Entrée : prend la ligne active. Un dossier de contexte (attenue) se deplie ou se replie. Vrai si quelque chose s'est passe.
    pub fn accept(&self) -> bool {
        let Some(row) = self.active_row() else { return false };
        if row.is_pickable.get() {
            self.pick(&row);
            return true;
        }
        if !row.is_expandable.get() {
            return false;
        }
        self.set_expanded(&row, !row.is_expanded.get());
        true
    }

    /// La categorie est prise ; le selecteur se referme.
    pub fn pick(&self, row: &Rc<CategoryTreeRow>) {
        if !row.is_pickable.get() {
            return;
        }
        self.selected.set(Some(row.clone()));
        self.is_open.set(false);
        self.picked.raise(&row.category);
    }

    /// Recalcule les lignes affichees : le filtre, la recherche (ce qui correspond, ses parents pour le situer), les dossiers deplies.
    fn refresh(&self, select_first_match: bool) {
        if self.refreshing.get() {
            return;
        }
        let search = self.search.with(|search| search.trim().to_owned());
        let filtering = !search.is_empty();
        let show_all = self.show_all.get();
        let in_scope = |row: &CategoryTreeRow| show_all || row.is_music();
        let all = self.all_rows();
        let (mut matched, mut shown) = (HashSet::new(), HashSet::new());
        let mut others_matching = 0;
        for row in &all {
            if filtering && !category_order::matches_filter(&row.search_key, &search) {
                continue;
            }
            if !in_scope(row) {
                others_matching += 1;
                continue;
            }
            matched.insert(row.id());
            let mut up = Some(row.clone());
            while let Some(row) = up.filter(|row| shown.insert(row.id())) {
                up = row.parent();
            }
        }
        let mut target = Vec::with_capacity(shown.len());
        let mut hidden = HashSet::new();
        for row in &all {
            let has_shown_child = row.children.borrow().iter().any(|child| shown.contains(&child.id()));
            row.is_expandable.set(!filtering && has_shown_child);
            row.is_dimmed.set(!matched.contains(&row.id()));
            row.is_pickable.set(in_scope(row));
            row.shows_type.set(show_all || !row.is_music());
            let parent_open = row
                .parent()
                .is_none_or(|parent| !hidden.contains(&parent.id()) && (filtering || parent.is_expanded.get()));
            if parent_open && shown.contains(&row.id()) {
                target.push(row.clone());
            } else {
                hidden.insert(row.id());
            }
        }

        self.refreshing.set(true);
        sync_ordered(&self.rows, &target);
        self.refreshing.set(false);

        let count = matched.len();
        let others_have_matches = !show_all && count == 0 && others_matching > 0;
        self.has_no_match.set(target.is_empty());
        self.others_have_matches.set(others_have_matches);
        self.no_match_text.set(if !filtering && show_all {
            "Aucune catégorie sur cette station.".to_owned()
        } else if !filtering {
            "Aucune catégorie de musique : choisissez « Toutes ».".to_owned()
        } else if others_have_matches {
            format!(
                "Rien en musique pour « {search} » : {} dans les autres natures (« Toutes »).",
                categories(others_matching)
            )
        } else {
            let scope = if show_all { "" } else { " de musique" };
            format!("Aucune catégorie{scope} pour « {search} ». Effacez un mot.")
        });
        let others = all.iter().filter(|row| !in_scope(row)).count();
        self.summary.set(if filtering && count == 0 {
            String::new()
        } else if filtering {
            let outside = if others_matching > 0 && !show_all {
                format!(" · {others_matching} hors musique")
            } else {
                String::new()
            };
            format!("{} trouvée{}{outside}", categories(count), if count > 1 { "s" } else { "" })
        } else if show_all {
            categories(all.len())
        } else {
            let more = if others > 0 {
                format!(" · {others} autres avec « Toutes »")
            } else {
                String::new()
            };
            format!("{} de musique{more}", categories(all.len() - others))
        });

        if self.selected.get().is_some_and(|selected| self.rows.index_of(&selected).is_none()) {
            self.selected.set(None);
        }
        if select_first_match {
            let first = target.into_iter().find(|row| filtering && matched.contains(&row.id()));
            self.selected.set(first);
        }
    }
}

fn categories(count: usize) -> String {
    format!("{count} catégorie{}", if count == 1 { "" } else { "s" })
}
