use std::{
    cell::{OnceCell, RefCell},
    collections::{HashMap, HashSet},
    fmt,
    rc::{Rc, Weak},
};

use radio_contracts::{MediaTreeNodeDto, text};
use radio_ui::{bindable, model::Observable};

use crate::{numbers::french_integer, services::category_order};

/// Largeur d'un cran d'indentation : celle du chevron, pour que les enfants s'alignent sous le libelle du parent.
const INDENT_STEP: f64 = 16.0;

/// Noeud de l'arbre de navigation, aplati avec son niveau pour une liste. Le compteur se met a jour sur place. Une categorie qui a des sous-categories
/// affichees porte un chevron et se deplie ou se replie.
pub struct MediaNodeViewModel {
    dto: MediaTreeNodeDto,
    level: usize,
    parent: Weak<MediaNodeViewModel>,
    /// Enfants affiches, dans l'ordre de l'arbre.
    children: RefCell<Vec<Rc<MediaNodeViewModel>>>,
    path_label: OnceCell<String>,
    search_key: OnceCell<String>,
    /// Deplie : ses enfants se voient. Par defaut tout est replie.
    pub is_expanded: Observable<bool>,
    /// Categorie dont au moins un enfant est affiche : elle porte un chevron.
    pub is_expandable: Observable<bool>,
    pub count: Observable<i32>,
    /// Titres d'autres categories qui y sont aussi.
    pub secondary_count: Observable<i32>,
    /// Attenue a l'ecran : rien de diffusable dedans, ou simple parent d'un dossier trouve par le filtre. Il garde sa place.
    pub is_dimmed: Observable<bool>,
}

bindable!(MediaNodeViewModel {
    fn key,
    fn label,
    fn display_label,
    fn hint,
    fn expand_label,
    fn indent,
    fn is_folder,
    fn is_category,
    fn is_move_target,
    fn is_group,
    fn is_empty_subtree,
    fn path_label,
    fn count_text,
    fn secondary_count_hint,
    fn color,
    is_expanded,
    is_expandable,
    count,
    secondary_count,
    is_dimmed
});

impl fmt::Debug for MediaNodeViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MediaNodeViewModel({} {})", self.dto.key, self.dto.label)
    }
}

impl MediaNodeViewModel {
    pub fn new(dto: MediaTreeNodeDto, level: usize, parent: Option<&Rc<Self>>) -> Rc<Self> {
        let node = Rc::new(Self {
            level,
            parent: parent.map(Rc::downgrade).unwrap_or_default(),
            children: RefCell::default(),
            path_label: OnceCell::new(),
            search_key: OnceCell::new(),
            is_expanded: Observable::default(),
            is_expandable: Observable::default(),
            count: Observable::new(dto.count),
            secondary_count: Observable::new(dto.secondary_count),
            is_dimmed: Observable::default(),
            dto,
        });
        if let Some(parent) = parent {
            parent.children.borrow_mut().push(node.clone());
        }
        node
    }

    pub fn dto(&self) -> &MediaTreeNodeDto {
        &self.dto
    }

    /// Parent affiche ; aucun pour une categorie de premier niveau : l'enveloppe « Catégories » n'est pas affichee.
    pub fn parent(&self) -> Option<Rc<Self>> {
        self.parent.upgrade()
    }

    /// Ses parents, du plus proche a la racine.
    pub fn ancestors(&self) -> impl Iterator<Item = Rc<Self>> + use<> {
        std::iter::successors(self.parent(), |node| node.parent())
    }

    pub fn children(&self) -> Vec<Rc<Self>> {
        self.children.borrow().clone()
    }

    pub fn has_child(&self, matches: impl Fn(&Rc<Self>) -> bool) -> bool {
        self.children.borrow().iter().any(matches)
    }

    pub fn has_children(&self) -> bool {
        !self.children.borrow().is_empty()
    }

    pub fn is_descendant_of(&self, ancestor: &Rc<Self>) -> bool {
        self.ancestors().any(|node| Rc::ptr_eq(&node, ancestor))
    }

    /// Rien de diffusable dans ce noeud ni dans ses descendants.
    pub fn is_empty_subtree(&self) -> bool {
        let is_empty = |node: &Self| node.count.get() == 0 && node.secondary_count.get() == 0;
        let mut pending = self.children();
        while let Some(node) = pending.pop() {
            if !is_empty(&node) {
                return false;
            }
            pending.extend(node.children.borrow().iter().cloned());
        }
        is_empty(self)
    }

    pub fn key(&self) -> &str {
        &self.dto.key
    }

    pub fn label(&self) -> &str {
        &self.dto.label
    }

    /// Libelle ecrit dans l'arbre : pour une categorie, son nom seul ; le code reste en infobulle.
    pub fn display_label(&self) -> &str {
        name_of(&self.dto)
    }

    /// Infobulle : le libelle complet, code de categorie compris.
    pub fn hint(&self) -> String {
        match code_and_name(&self.dto) {
            Some((code, name)) => format!("{name} (code {code})"),
            None => self.dto.label.clone(),
        }
    }

    /// Libelle du chevron : « Déplier Bruitages » ou « Replier Bruitages ».
    pub fn expand_label(&self) -> String {
        let verb = if self.is_expanded.get() { "Replier" } else { "Déplier" };
        format!("{verb} {}", self.display_label())
    }

    pub fn level(&self) -> usize {
        self.level
    }

    pub fn indent(&self) -> f64 {
        self.level as f64 * INDENT_STEP
    }

    /// Un dossier virtuel (une appartenance), a distinguer d'une categorie (unique par element).
    pub fn is_folder(&self) -> bool {
        self.dto.folder_id.is_some()
    }

    /// Un depot de fichiers sur ce noeud a une cible. Sur un type ou un filtre, la categorie se choisit dans la bande IMPORTS.
    pub fn is_category(&self) -> bool {
        self.dto.category_id.is_some()
    }

    /// Peut recevoir des lignes : une categorie ou un dossier virtuel.
    pub fn is_move_target(&self) -> bool {
        self.is_category() || self.is_folder()
    }

    /// Titre de groupe (Tout, Dossiers, États…), en gras ; les categories de premier niveau sont des dossiers, pas des titres.
    pub fn is_group(&self) -> bool {
        self.level == 0 && !self.is_category()
    }

    /// Chemin ecrit depuis la racine (« Bruitages › Foule ») ; les groupes (« Dossiers ») n'en font pas partie.
    pub fn path_label(&self) -> &str {
        self.path_label.get_or_init(|| {
            let mut names: Vec<String> = self
                .ancestors()
                .take_while(|node| node.is_move_target())
                .map(|node| node.display_label().to_owned())
                .collect();
            names.reverse();
            names.push(self.display_label().to_owned());
            names.join(category_order::SEPARATOR)
        })
    }

    /// Le chemin sans casse ni accents, pour le filtre de l'arbre.
    pub fn search_key(&self) -> &str {
        self.search_key.get_or_init(|| category_order::fold(self.path_label()))
    }

    /// « 120 », ou « 120 + 4 » quand des titres d'autres categories y sont aussi.
    pub fn count_text(&self) -> String {
        let count = french_integer(self.count.get().into());
        match self.secondary_count.get() {
            secondary @ 1.. => format!("{count} + {}", french_integer(secondary.into())),
            _ => count,
        }
    }

    /// Infobulle du compteur : ce que veut dire le second nombre ; aucune sans titre secondaire.
    pub fn secondary_count_hint(&self) -> Option<String> {
        match self.secondary_count.get() {
            0 => None,
            1 => Some("1 titre rangé ailleurs est aussi dans cette catégorie".to_owned()),
            n => Some(format!(
                "{} titres rangés ailleurs sont aussi dans cette catégorie",
                french_integer(n.into())
            )),
        }
    }

    pub fn color(&self) -> Option<String> {
        self.dto.color.clone()
    }

    /// Le noeud fait-il doublon avec les pastilles de type ou les filtres rapides ?
    pub fn is_duplicate(&self) -> bool {
        self.dto.key == "kinds"
            || self.dto.parent_key.as_deref() == Some("kinds")
            || self.dto.key.starts_with("kind:")
            || matches!(self.dto.filter.as_deref(), Some("recent" | "missing" | "trash" | "disabled"))
    }

    pub(super) fn set_counts(&self, dto: &MediaTreeNodeDto) {
        self.count.set(dto.count);
        self.secondary_count.set(dto.secondary_count);
    }
}

fn code_and_name(dto: &MediaTreeNodeDto) -> Option<(&str, &str)> {
    dto.category_id?;
    dto.label.split_once(" · ").filter(|(code, _)| !code.is_empty())
}

/// Nom affiche d'un noeud : le nom seul pour une categorie (« CODE · Nom » → « Nom »), le libelle sinon.
fn name_of(dto: &MediaTreeNodeDto) -> &str {
    code_and_name(dto).map_or(&dto.label, |(_, name)| name)
}

fn same_place(a: &MediaTreeNodeDto, b: &MediaTreeNodeDto) -> bool {
    let without_counts = |dto: &MediaTreeNodeDto| MediaTreeNodeDto {
        count: 0,
        secondary_count: 0,
        ..dto.clone()
    };
    without_counts(a) == without_counts(b)
}

/// Aplatit l'arbre, parents avant enfants. Les categories de l'enveloppe « Catégories » passent au premier niveau ; les categories soeurs et les dossiers freres
/// sont tries, les autres noeuds gardent l'ordre du serveur.
///
/// `reuse` : noeuds deja affiches, par cle. Un noeud identique (libelle, couleur, filtre, meme parent garde, meme niveau) est repris tel quel avec son nouveau
/// compteur, pour que l'arbre affiche ne bouge pas.
pub fn flatten(nodes: &[MediaTreeNodeDto], reuse: &HashMap<String, Rc<MediaNodeViewModel>>) -> Vec<Rc<MediaNodeViewModel>> {
    let mut by_parent: HashMap<&str, Vec<&MediaTreeNodeDto>> = HashMap::new();
    for node in nodes {
        by_parent
            .entry(node.parent_key.as_deref().unwrap_or_default())
            .or_default()
            .push(node);
    }
    for children in by_parent.values_mut() {
        if children
            .iter()
            .all(|child| child.category_id.is_some() || child.folder_id.is_some())
        {
            children.sort_by(|a, b| category_order::compare(name_of(a), name_of(b)).then_with(|| text::cmp_ordinal(&a.key, &b.key)));
        }
    }
    let mut result = Vec::with_capacity(nodes.len());
    // Une boucle de parents : un noeud ne s'ajoute qu'une fois.
    let mut seen = HashSet::new();
    // Une pile : la profondeur de l'arbre vient du serveur.
    let mut pending: Vec<(&MediaTreeNodeDto, usize, Option<Rc<MediaNodeViewModel>>)> = Vec::new();
    let open = |pending: &mut Vec<_>, key: &str, level: usize, parent: Option<&Rc<MediaNodeViewModel>>| {
        let children = by_parent.get(key).into_iter().flatten().rev();
        pending.extend(children.map(|child| (*child, level, parent.cloned())));
    };
    open(&mut pending, "", 0, None);
    while let Some((dto, level, parent)) = pending.pop() {
        if !seen.insert(dto.key.as_str()) {
            continue;
        }
        let kept = reuse
            .get(&dto.key)
            .filter(|was| was.level == level && was.parent() == parent && same_place(&was.dto, dto));
        let node = match kept {
            Some(node) => {
                // Parents avant enfants : ses enfants y seront rattaches a nouveau, dans le nouvel ordre.
                let old = node.children.take();
                drop(old);
                if let Some(parent) = &parent {
                    parent.children.borrow_mut().push(node.clone());
                }
                node.set_counts(dto);
                node.clone()
            }
            None => MediaNodeViewModel::new(dto.clone(), level, parent.as_ref()),
        };
        result.push(node.clone());
        if level == 0 && dto.key == super::CATEGORIES_ROOT_KEY {
            open(&mut pending, &dto.key, 0, None);
        } else {
            open(&mut pending, &dto.key, level + 1, Some(&node));
        }
    }
    result
}
