use std::{
    cell::RefCell,
    fmt,
    rc::{Rc, Weak},
};

use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList},
};

use crate::{
    numbers::french_integer,
    services::category_order,
    view_models::{
        MediaBrowserViewModel, MediaMoveTarget, MediaNodeViewModel, MediaRowViewModel,
        media_browser_view_model::{folder_destination, is_in, parent_folder_id, target_of},
    },
};

pub const FILE_SENTENCE: &str = "Classement seulement : les fichiers restent à leur place sur le disque.";

/// Une destination : une categorie ou un dossier, dans l'ordre de l'arbre.
#[derive(Debug)]
pub struct MoveTargetRow {
    node: Rc<MediaNodeViewModel>,
    pub target: MediaMoveTarget,
    /// Le nom sous son parent ; le chemin complet quand un filtre aplatit la liste.
    pub label: String,
    pub indent: f64,
    /// La selection y est deja : on la montre, on ne peut pas y deposer.
    pub is_current: bool,
}

bindable!(MoveTargetRow {
    label,
    indent,
    is_current,
    fn is_folder,
    fn is_category,
    fn color,
    fn count_text,
    fn is_empty,
    fn hint
});

impl MoveTargetRow {
    pub fn is_folder(&self) -> bool {
        self.target.is_folder
    }

    pub fn is_category(&self) -> bool {
        !self.target.is_folder
    }

    pub fn color(&self) -> Option<String> {
        self.node.color()
    }

    pub fn count_text(&self) -> String {
        self.node.count_text()
    }

    pub fn is_empty(&self) -> bool {
        self.node.is_empty_subtree()
    }

    pub fn hint(&self) -> String {
        self.node.path_label().to_owned()
    }
}

/// Ce que le choix d'une destination fera.
#[derive(Debug, Clone)]
pub enum MoveGesture {
    /// « Déplacer vers… » : ranger ces lignes.
    Move(Vec<Rc<MediaRowViewModel>>),
    /// « Ajouter aussi à… » : des categories seulement, chaque titre garde la sienne.
    AlsoAdd(Vec<Rc<MediaRowViewModel>>),
    /// « Déplacer le dossier vers… » : ce dossier, avec ses sous-dossiers et ses elements ; les destinations sont la racine et les autres dossiers.
    Folder(Rc<MediaNodeViewModel>),
}

/// « Déplacer vers… » (F6, clic droit) : toutes les categories et tous les dossiers, vides compris, dans l'ordre de l'arbre, avec un filtre et la phrase de ce
/// que le geste fera. Tout se fait au clavier : Entrée, ↑ ↓, Échap.
pub struct MoveTargetPickerViewModel {
    browser: Rc<MediaBrowserViewModel>,
    pub gesture: MoveGesture,
    close: Box<dyn Fn()>,
    all: RefCell<Vec<Rc<MoveTargetRow>>>,
    pub targets: ObservableList<Rc<MoveTargetRow>>,
    pub filter: Observable<String>,
    pub selected: Observable<Option<Rc<MoveTargetRow>>>,
    pub is_busy: Observable<bool>,
    pub confirm_command: Command,
    pub cancel_command: Command,
}

bindable!(MoveTargetPickerViewModel {
    fn is_folder_move,
    fn is_also,
    fn shows_new_folder,
    fn title,
    targets,
    filter,
    selected,
    is_busy,
    fn has_no_match,
    fn no_match_text,
    fn preview,
    fn file_note,
    fn can_confirm,
    fn confirm_label,
    confirm_command,
    cancel_command
});

impl fmt::Debug for MoveTargetPickerViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MoveTargetPickerViewModel({})", self.title())
    }
}

fn what(rows: &[Rc<MediaRowViewModel>]) -> String {
    match rows {
        [row] => format!("« {} »", row.headline()),
        _ => format!("{} éléments", french_integer(rows.len() as i64)),
    }
}

impl MoveTargetPickerViewModel {
    pub fn new(browser: Rc<MediaBrowserViewModel>, gesture: MoveGesture, close: impl Fn() + 'static) -> Rc<Self> {
        let picker = Rc::new_cyclic(|this: &Weak<Self>| Self {
            browser,
            gesture,
            close: Box::new(close),
            all: RefCell::default(),
            targets: ObservableList::new(),
            filter: Observable::default(),
            selected: Observable::default(),
            is_busy: Observable::default(),
            confirm_command: Command::future(this, |picker: Rc<Self>| async move { picker.confirm().await }).when(this, Self::can_confirm),
            cancel_command: Command::new(this, |picker: &Self| (picker.close)()),
        });
        picker.filter.changed(&Rc::downgrade(&picker), |picker, _| picker.apply_filter());
        picker.reload(None);
        picker
    }

    pub fn is_folder_move(&self) -> bool {
        matches!(self.gesture, MoveGesture::Folder(_))
    }

    pub fn is_also(&self) -> bool {
        matches!(self.gesture, MoveGesture::AlsoAdd(_))
    }

    /// « Nouveau dossier… » se propose pour ranger des lignes, pas pour ajouter aussi ni pour deplacer un dossier.
    pub fn shows_new_folder(&self) -> bool {
        matches!(self.gesture, MoveGesture::Move(_))
    }

    pub fn title(&self) -> String {
        match &self.gesture {
            MoveGesture::Folder(folder) => format!("Déplacer le dossier « {} » vers…", folder.display_label()),
            MoveGesture::AlsoAdd(rows) => format!("Ajouter {} aussi à…", what(rows)),
            MoveGesture::Move(rows) => format!("Déplacer {} vers…", what(rows)),
        }
    }

    pub fn has_no_match(&self) -> bool {
        self.targets.is_empty()
    }

    pub fn no_match_text(&self) -> String {
        self.filter
            .with(|filter| format!("Rien pour « {} ». Effacez un mot, ou créez un dossier.", filter.trim()))
    }

    /// Ce que le geste fera ; avant tout choix, ce que veut dire ranger.
    pub fn preview(&self) -> String {
        let selected = self.selected.get();
        match (&self.gesture, selected) {
            (MoveGesture::Folder(folder), Some(row)) => self
                .browser
                .folder_move_refusal(folder, Some(&row.node))
                .unwrap_or_else(|| self.browser.folder_move_preview(folder, &row.node)),
            (_, Some(row)) if row.is_current => format!("Déjà dans « {} ».", row.target.name),
            (MoveGesture::AlsoAdd(rows), Some(row)) => self.browser.also_add_preview(rows, &row.target),
            (MoveGesture::Move(rows), Some(row)) => self.browser.move_preview(rows, &row.target),
            (MoveGesture::Folder(_), None) => "Le dossier part avec ses sous-dossiers et ses éléments ; choisissez où il va.".to_owned(),
            (MoveGesture::AlsoAdd(_), None) => "La catégorie choisie s'ajoute à celles du titre : il reste rangé où il est.".to_owned(),
            (MoveGesture::Move(_), None) => {
                "Une catégorie remplace la précédente ; un dossier s'ajoute à ce que l'élément a déjà.".to_owned()
            }
        }
    }

    pub fn file_note(&self) -> &'static str {
        FILE_SENTENCE
    }

    pub fn can_confirm(&self) -> bool {
        let Some(row) = self.selected.get().filter(|row| !row.is_current && !self.is_busy.get()) else {
            return false;
        };
        match &self.gesture {
            MoveGesture::Folder(folder) => self.browser.folder_move_refusal(folder, Some(&row.node)).is_none(),
            _ => true,
        }
    }

    pub fn confirm_label(&self) -> &'static str {
        let into_folder = || self.selected.get().is_some_and(|row| row.is_folder()) && self.browser.current_folder().is_none();
        match &self.gesture {
            MoveGesture::Folder(_) => "Déplacer le dossier",
            MoveGesture::AlsoAdd(_) => "Ajouter aussi",
            MoveGesture::Move(_) if into_folder() => "Ajouter au dossier",
            MoveGesture::Move(_) => "Déplacer",
        }
    }

    /// Relit les destinations de l'arbre courant (un dossier vient d'etre cree) ; `select` devient la ligne choisie.
    pub fn reload(&self, select: Option<&MediaMoveTarget>) {
        let nodes = self.browser.nodes.to_vec();
        let rows = match &self.gesture {
            MoveGesture::Folder(folder) => folder_targets(&nodes, folder),
            MoveGesture::Move(rows) => {
                let folder = self.browser.current_folder().map(|folder| folder.id);
                targets(&nodes, |target| {
                    if target.is_folder {
                        folder == Some(target.id)
                    } else {
                        rows.iter().all(|row| row.dto().category_id == Some(target.id))
                    }
                })
            }
            MoveGesture::AlsoAdd(rows) => {
                let mut all = targets(&nodes, |target| rows.iter().all(|row| is_in(row, target.id)));
                all.retain(|row| row.is_category());
                all
            }
        };
        self.all.replace(rows);
        self.apply_filter();
        if let Some(select) = select.filter(|_| !self.is_folder_move()) {
            let is_wanted = |row: &&Rc<MoveTargetRow>| (row.target.is_folder, row.target.id) == (select.is_folder, select.id);
            let row = self.targets.with(|targets| targets.iter().find(is_wanted).cloned());
            self.selected.set(row);
        }
    }

    fn apply_filter(&self) {
        let filter = self.filter.with(|filter| filter.trim().to_owned());
        let mut shown = self.all.borrow().clone();
        if !filter.is_empty() {
            shown.retain(|row| category_order::matches_filter(row.node.search_key(), &filter));
            for row in &mut shown {
                *row = Rc::new(MoveTargetRow {
                    node: row.node.clone(),
                    target: row.target.clone(),
                    label: row.node.path_label().to_owned(),
                    indent: 0.0,
                    is_current: row.is_current,
                });
            }
        }
        // Avec un filtre, la premiere destination possible est prete pour Entrée ; sans filtre, rien n'est choisi d'avance.
        let first = shown.iter().find(|row| !row.is_current).or_else(|| shown.first());
        let first = first.filter(|_| !filter.is_empty()).cloned();
        self.targets.replace_all(shown);
        self.selected.set(first);
    }

    /// ↑ ↓ depuis le champ de filtre : la frappe reste au champ, la destination change.
    pub fn move_selection(&self, delta: i32) {
        let count = self.targets.len() as i32;
        if count == 0 {
            return;
        }
        let index = match self.selected.get().and_then(|row| self.targets.index_of(&row)) {
            Some(index) => index as i32,
            None if delta > 0 => -1,
            None => count,
        };
        let next = (index + delta).clamp(0, count - 1);
        self.selected.set(self.targets.get(next as usize));
    }

    async fn confirm(&self) {
        let Some(row) = self.selected.get().filter(|row| !row.is_current) else {
            return;
        };
        self.is_busy.set(true);
        let is_done = match &self.gesture {
            MoveGesture::Folder(folder) => self.browser.move_folder(folder, &row.node).await,
            MoveGesture::AlsoAdd(rows) => self.browser.also_add_rows(rows, &row.target).await,
            MoveGesture::Move(rows) => self.browser.move_rows(rows, &row.target).await,
        };
        if is_done {
            (self.close)();
        }
        self.is_busy.set(false);
    }
}

fn targets(nodes: &[Rc<MediaNodeViewModel>], is_current: impl Fn(&MediaMoveTarget) -> bool) -> Vec<Rc<MoveTargetRow>> {
    let row = |node: &Rc<MediaNodeViewModel>| {
        let target = target_of(node)?;
        Some(Rc::new(MoveTargetRow {
            node: node.clone(),
            label: node.display_label().to_owned(),
            indent: node.indent(),
            is_current: is_current(&target),
            target,
        }))
    };
    nodes.iter().filter(|node| node.is_move_target()).filter_map(row).collect()
}

/// La racine (« Dossiers »), puis les dossiers, sauf celui qui part et ses sous-dossiers.
fn folder_targets(nodes: &[Rc<MediaNodeViewModel>], moving: &Rc<MediaNodeViewModel>) -> Vec<Rc<MoveTargetRow>> {
    let from = parent_folder_id(moving);
    let row = |node: &Rc<MediaNodeViewModel>| {
        let parent = folder_destination(node)?;
        if Rc::ptr_eq(node, moving) || node.is_descendant_of(moving) {
            return None;
        }
        let (name, label) = if node.is_folder() {
            (node.display_label(), node.display_label())
        } else {
            ("Dossiers", "Dossiers (racine)")
        };
        Some(Rc::new(MoveTargetRow {
            node: node.clone(),
            target: MediaMoveTarget {
                is_folder: true,
                id: parent.unwrap_or_default(),
                name: name.to_owned(),
            },
            label: label.to_owned(),
            indent: node.indent(),
            is_current: parent == from,
        }))
    };
    nodes.iter().filter_map(row).collect()
}
