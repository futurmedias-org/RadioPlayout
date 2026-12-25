//! Les blocs d'une sequence musicale et leurs categories.

use std::rc::{Rc, Weak};

use radio_contracts::{CategoryDto, MusicTemplateSlotDto, PickSourceDto};
use radio_ui::{
    bindable,
    model::{Observable, ObservableList},
};

use super::count;

/// Un creneau : une categorie ou, pour les sequences importees, une source decrite par son libelle.
#[derive(Debug)]
pub struct SequenceSlotViewModel {
    block: Weak<SequenceBlockViewModel>,
    pub block_number: i32,
    pub id: i32,
    pub category: Option<CategoryDto>,
    pub source: PickSourceDto,
    /// Code de la categorie : ce qui s'ecrit dans la case et dans le resume du bloc.
    pub label: String,
    pub name: String,
}

bindable!(SequenceSlotViewModel { id, label, name, fn color });

impl SequenceSlotViewModel {
    /// Une categorie posee par l'operateur.
    pub fn new(block: &Rc<SequenceBlockViewModel>, category: CategoryDto) -> Rc<Self> {
        Rc::new(Self {
            block: Rc::downgrade(block),
            block_number: block.number,
            id: 0,
            source: PickSourceDto {
                category_id: Some(category.id),
                ..PickSourceDto::default()
            },
            label: category.code.clone(),
            name: category.name.clone(),
            category: Some(category),
        })
    }

    /// Un creneau enregistre ; sans `category`, son libelle le decrit.
    pub fn stored(block: &Rc<SequenceBlockViewModel>, category: Option<CategoryDto>, dto: &MusicTemplateSlotDto) -> Rc<Self> {
        let or_label = |own: Option<&String>, unknown: &str| own.or(dto.label.as_ref()).map_or_else(|| unknown.to_owned(), Clone::clone);
        Rc::new(Self {
            block: Rc::downgrade(block),
            block_number: block.number,
            id: dto.id,
            source: dto.source.clone(),
            label: or_label(category.as_ref().map(|c| &c.code), "?"),
            name: or_label(category.as_ref().map(|c| &c.name), "source inconnue"),
            category,
        })
    }

    /// Le meme creneau dans un autre bloc.
    pub fn moved_to(&self, block: &Rc<SequenceBlockViewModel>) -> Rc<Self> {
        Rc::new(Self {
            block: Rc::downgrade(block),
            block_number: block.number,
            id: self.id,
            category: self.category.clone(),
            source: self.source.clone(),
            label: self.label.clone(),
            name: self.name.clone(),
        })
    }

    /// Aucun : la sequence affichee a change.
    pub fn block(&self) -> Option<Rc<SequenceBlockViewModel>> {
        self.block.upgrade()
    }

    pub fn color(&self) -> Option<&str> {
        self.category.as_ref()?.color.as_deref()
    }

    pub fn to_dto(&self, position: i32) -> MusicTemplateSlotDto {
        MusicTemplateSlotDto {
            id: self.id,
            position,
            label: Some(self.label.clone()),
            source: self.source.clone(),
            block: self.block_number,
        }
    }
}

/// Un bloc : la suite des categories que la generation boucle dans les creneaux de l'horloge portant ce numero.
#[derive(Debug)]
pub struct SequenceBlockViewModel {
    pub number: i32,
    pub slots: ObservableList<Rc<SequenceSlotViewModel>>,
    /// « joué par STD, MATIN », « aucune horloge ne joue ce bloc » ; vide quand la sequence n'est pas dans la grille.
    pub usage_text: Observable<String>,
    /// Aucune horloge de la grille ne joue ce bloc.
    pub is_unused: Observable<bool>,
}

bindable!(SequenceBlockViewModel { number, fn title, slots, usage_text, is_unused, fn summary, fn count_text, fn is_empty });

impl SequenceBlockViewModel {
    pub fn new(number: i32) -> Rc<Self> {
        Rc::new(Self {
            number,
            slots: ObservableList::new(),
            usage_text: Observable::default(),
            is_unused: Observable::default(),
        })
    }

    pub fn title(&self) -> String {
        format!("Bloc {}", self.number)
    }

    /// « SUPERHIT › HIT › NEW ».
    pub fn summary(&self) -> String {
        self.slots.with(|slots| {
            if slots.is_empty() {
                return "bloc vide : ajouter une catégorie".to_owned();
            }
            slots.iter().map(|slot| slot.label.as_str()).collect::<Vec<_>>().join(" › ")
        })
    }

    pub fn count_text(&self) -> String {
        match self.slots.len() {
            0 => "aucune catégorie".to_owned(),
            n => count(n, "catégorie"),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }
}
