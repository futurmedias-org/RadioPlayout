//! L'arbre des elements : arene, liens logiques et visuels, classes, noms. Les valeurs des proprietes sont dans `values`.
//!
//! Tout ce qui se deduit de l'arbre (valeur d'une propriete, style actif, pseudo-classe) est calcule a la demande et garde tant que rien ne
//! change : `version` augmente a chaque modification d'un element deja en place, et perime ce qui avait ete garde.

mod pseudo_classes;
mod values;

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

pub use values::{Binding, BindingSource, Converter, Source};

use crate::{
    controls::Presented,
    layout::LayoutState,
    registry::{PropertyId, Registry, TypeId},
    style::{ResourceDictionary, StyleSheet, Template},
    ui::Ui,
    value::{Size, Value},
    views::View,
};
use values::{Frames, ValueCache};

/// Numero d'un element. Celui d'un element retire n'est jamais reattribue : `generation` le distingue de son successeur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementId {
    index: u32,
    generation: u32,
}

#[derive(Debug)]
pub struct Element {
    pub type_id: TypeId,
    pub name: Option<Rc<str>>,
    /// Classes du fichier ou du code.
    pub classes: Vec<Rc<str>>,
    /// Pseudo-classes posees par la souris, le clavier et le focus. Les autres se deduisent de l'etat du controle.
    pub pseudo_classes: Vec<Rc<str>>,
    pub logical_parent: Option<ElementId>,
    pub visual_parent: Option<ElementId>,
    /// Element dont les valeurs heritees viennent, s'il differe du parent logique.
    pub inheritance_parent: Option<ElementId>,
    /// Controle dont le gabarit a cree cet element.
    pub templated_parent: Option<ElementId>,
    pub logical_children: Vec<ElementId>,
    pub visual_children: Vec<ElementId>,
    pub resources: Option<Rc<ResourceDictionary>>,
    pub styles: Option<Rc<StyleSheet>>,
    /// Element qui porte les noms du fichier ou du gabarit de celui-ci.
    pub name_scope: Option<ElementId>,
    names: HashMap<Rc<str>, ElementId>,
    /// `Classes.selected="{Binding ...}"` : classes posees par une liaison.
    pub class_bindings: Vec<(Rc<str>, Rc<Binding>)>,
    /// Evenements du fichier et nom de leur methode, pour l'etage `input`.
    pub events: Vec<(Rc<str>, Rc<str>)>,
    local: Vec<(PropertyId, Source)>,
    template_values: Vec<(PropertyId, Source)>,
    /// Gabarit deja construit.
    pub(crate) applied_template: Option<Rc<Template>>,
    /// Contenu deja presente par un `ContentPresenter`, ou elements deja presentes par un `ItemsPresenter`.
    pub(crate) presented: Option<Presented>,
    /// Rang dans la liste dont cet element est un conteneur.
    pub item_index: Option<usize>,
    pub(crate) layout: LayoutState,
    frames: RefCell<Option<Rc<Frames>>>,
    cache: RefCell<ValueCache>,
}

struct Slot {
    generation: u32,
    element: Option<Box<Element>>,
}

pub struct Tree {
    ui: Rc<Ui>,
    slots: Vec<Slot>,
    free: Vec<u32>,
    root: Option<ElementId>,
    version: u64,
    virtual_stacks: Vec<ElementId>,
    /// Vues de l'application, dont le code reagit a leur taille.
    views: Vec<View>,
    /// Passe de mise en page en cours.
    pass: u64,
    /// Pixels de l'ecran pour un pixel de la mise en page.
    scale: f64,
    /// Proprietes en cours de calcul, pour couper une dependance circulaire.
    evaluating: RefCell<Vec<(ElementId, PropertyId)>>,
    /// Vrai si un cycle a ete coupe pendant le calcul en cours.
    cycle: Cell<bool>,
}

impl Tree {
    pub fn new(ui: Rc<Ui>) -> Self {
        Self {
            ui,
            slots: Vec::new(),
            free: Vec::new(),
            root: None,
            version: 1,
            virtual_stacks: Vec::new(),
            views: Vec::new(),
            pass: 0,
            scale: 1.0,
            evaluating: RefCell::default(),
            cycle: Cell::new(false),
        }
    }

    pub fn ui(&self) -> &Rc<Ui> {
        &self.ui
    }

    pub fn registry(&self) -> &Registry {
        self.ui.registry()
    }

    pub fn root(&self) -> Option<ElementId> {
        self.root
    }

    pub fn set_root(&mut self, root: ElementId) {
        self.root = Some(root);
        self.changed();
    }

    pub(crate) fn version(&self) -> u64 {
        self.version
    }

    pub(crate) fn pass(&self) -> u64 {
        self.pass
    }

    pub(crate) fn next_pass(&mut self) {
        self.pass += 1;
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// Change l'echelle de l'ecran, sur laquelle la mise en page s'arrondit.
    pub fn set_scale(&mut self, scale: f64) {
        self.scale = scale;
        self.changed();
    }

    /// Perime tout ce qui avait ete calcule.
    pub(crate) fn changed(&mut self) {
        self.version += 1;
    }

    /// Perime ce qui avait ete calcule, si quelque chose l'avait ete depuis cet element. Un element neuf ne perime rien.
    fn touch(&mut self, id: ElementId) {
        let element = self.element(id);
        if element.frames.borrow().is_some() || element.cache.borrow().is_used() {
            self.changed();
        }
    }

    pub fn create(&mut self, type_id: TypeId) -> ElementId {
        let element = Box::new(Element {
            type_id,
            name: None,
            classes: Vec::new(),
            pseudo_classes: Vec::new(),
            logical_parent: None,
            visual_parent: None,
            inheritance_parent: None,
            templated_parent: None,
            logical_children: Vec::new(),
            visual_children: Vec::new(),
            resources: None,
            styles: None,
            name_scope: None,
            names: HashMap::new(),
            class_bindings: Vec::new(),
            events: Vec::new(),
            local: Vec::new(),
            template_values: Vec::new(),
            applied_template: None,
            presented: None,
            item_index: None,
            layout: LayoutState::default(),
            frames: RefCell::default(),
            cache: RefCell::default(),
        });
        match self.free.pop() {
            Some(index) => {
                let slot = &mut self.slots[index as usize];
                slot.element = Some(element);
                ElementId {
                    index,
                    generation: slot.generation,
                }
            }
            None => {
                self.slots.push(Slot {
                    generation: 0,
                    element: Some(element),
                });
                ElementId {
                    index: (self.slots.len() - 1) as u32,
                    generation: 0,
                }
            }
        }
    }

    /// Un element, s'il existe encore.
    pub fn get(&self, id: ElementId) -> Option<&Element> {
        let slot = self.slots.get(id.index as usize)?;
        (slot.generation == id.generation).then_some(slot.element.as_deref()).flatten()
    }

    /// Un element de l'arbre. Un numero vient toujours de l'arbre lui-meme ; en garder un apres `remove` est une faute du programme.
    pub fn element(&self, id: ElementId) -> &Element {
        self.get(id).expect("element retire de l'arbre")
    }

    pub(crate) fn element_mut(&mut self, id: ElementId) -> &mut Element {
        let slot = &mut self.slots[id.index as usize];
        assert_eq!(slot.generation, id.generation, "element retire de l'arbre");
        slot.element.as_deref_mut().expect("element retire de l'arbre")
    }

    pub fn is_a(&self, id: ElementId, base: TypeId) -> bool {
        self.registry().is_a(self.element(id).type_id, base)
    }

    /// Ajoute un enfant logique.
    pub fn add_logical(&mut self, parent: ElementId, child: ElementId) {
        if self.element(child).logical_parent == Some(parent) {
            return;
        }
        if let Some(old) = self.element(child).logical_parent {
            self.element_mut(old).logical_children.retain(|c| *c != child);
        }
        self.element_mut(child).logical_parent = Some(parent);
        self.element_mut(parent).logical_children.push(child);
        self.touch(parent);
        self.touch(child);
        self.forget(child);
    }

    /// Donne a un element son parent logique sans en faire un de ses enfants : la racine d'un gabarit.
    pub(crate) fn set_logical_parent(&mut self, child: ElementId, parent: ElementId) {
        self.element_mut(child).logical_parent = Some(parent);
        self.touch(child);
        self.forget(child);
    }

    /// Un contenu prend les valeurs heritees du presentateur qui le montre, et non de son parent logique.
    pub(crate) fn set_inheritance_parent(&mut self, child: ElementId, parent: ElementId) {
        self.element_mut(child).inheritance_parent = Some(parent);
        self.touch(child);
        self.forget(child);
    }

    pub(crate) fn set_item_index(&mut self, container: ElementId, index: usize) {
        if self.element(container).item_index != Some(index) {
            self.element_mut(container).item_index = Some(index);
            self.touch(container);
        }
    }

    /// Declare une pile virtualisee, dont la partie visible est suivie apres chaque mise en page.
    pub(crate) fn add_virtual_stack(&mut self, id: ElementId) {
        self.virtual_stacks.push(id);
    }

    /// Piles virtualisees encore dans l'arbre.
    pub(crate) fn virtual_stacks(&mut self) -> Vec<ElementId> {
        let mut stacks = std::mem::take(&mut self.virtual_stacks);
        stacks.retain(|id| self.get(*id).is_some());
        self.virtual_stacks.clone_from(&stacks);
        stacks
    }

    pub(crate) fn add_view(&mut self, element: ElementId) {
        self.views.push(View {
            element,
            size: Size::default(),
        });
    }

    /// Prend les vues encore dans l'arbre, le temps de prevenir leur code ; `restore_views` les rend.
    pub(crate) fn take_views(&mut self) -> Vec<View> {
        let mut views = std::mem::take(&mut self.views);
        views.retain(|view| self.get(view.element).is_some());
        views
    }

    pub(crate) fn restore_views(&mut self, views: Vec<View>) {
        self.views.splice(0..0, views);
    }

    /// Remplace les ressources propres d'un element.
    pub fn set_resources(&mut self, id: ElementId, resources: Rc<ResourceDictionary>) {
        self.element_mut(id).resources = Some(resources);
        self.changed();
    }

    /// Ajoute un enfant visuel, en dernier.
    pub fn add_visual(&mut self, parent: ElementId, child: ElementId) {
        if let Some(old) = self.element(child).visual_parent {
            self.element_mut(old).visual_children.retain(|c| *c != child);
        }
        self.element_mut(child).visual_parent = Some(parent);
        self.element_mut(parent).visual_children.push(child);
    }

    /// Enfant a la fois logique et visuel : celui d'un panneau ou d'un decorateur.
    pub fn add_child(&mut self, parent: ElementId, child: ElementId) {
        self.add_logical(parent, child);
        self.add_visual(parent, child);
    }

    /// Detache un element de son parent visuel, sans le retirer de l'arbre logique.
    pub fn detach_visual(&mut self, child: ElementId) {
        if let Some(parent) = self.element_mut(child).visual_parent.take() {
            self.element_mut(parent).visual_children.retain(|c| *c != child);
        }
    }

    /// Retire un element et tout ce qui en depend.
    pub fn remove(&mut self, id: ElementId) {
        let Some(element) = self.get(id) else { return };
        let (logical, visual) = (element.logical_parent, element.visual_parent);
        // Un element de l'application place ici par un presentateur survit au gabarit qui le montrait.
        let generated = element.presented.as_ref().is_none_or(|p| p.generated);
        let (children, placed): (Vec<_>, Vec<_>) =
            (element.visual_children.iter().copied()).partition(|child| generated || self.element(*child).logical_parent == Some(id));
        let children: Vec<ElementId> = element.logical_children.iter().copied().chain(children).collect();
        if let Some(parent) = logical.filter(|p| self.get(*p).is_some()) {
            self.element_mut(parent).logical_children.retain(|c| *c != id);
        }
        if let Some(parent) = visual.filter(|p| self.get(*p).is_some()) {
            self.element_mut(parent).visual_children.retain(|c| *c != id);
        }
        for child in placed {
            self.detach_visual(child);
        }
        for child in children {
            self.remove(child);
        }
        let slot = &mut self.slots[id.index as usize];
        if slot.generation == id.generation {
            slot.element = None;
            slot.generation += 1;
            self.free.push(id.index);
        }
        if self.root == Some(id) {
            self.root = None;
        }
        self.changed();
    }

    /// Oublie les styles d'un element deplace et de sa descendance.
    fn forget(&mut self, id: ElementId) {
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            let element = self.element_mut(id);
            element.frames.take();
            element.cache.take();
            pending.extend(&element.logical_children);
            pending.extend(element.visual_children.iter().filter(|c| !element.logical_children.contains(c)));
        }
    }

    /// Donne un nom a un element, dans la portee du fichier ou du gabarit dont `scope` est la racine.
    pub fn set_name(&mut self, id: ElementId, name: &str, scope: ElementId) {
        let name: Rc<str> = name.into();
        self.element_mut(id).name = Some(name.clone());
        self.element_mut(scope).names.insert(name, id);
        self.touch(id);
        self.forget(id);
    }

    /// Element nomme, dans la portee d'un autre.
    pub fn find_name(&self, from: ElementId, name: &str) -> Option<ElementId> {
        // La racine d'une vue est nommee dans le fichier qui l'emploie, mais porte les noms du sien.
        let scope = self.element(from).name_scope.unwrap_or(from);
        [scope, from]
            .into_iter()
            .find_map(|scope| self.get(scope)?.names.get(name).copied())
            .filter(|id| self.get(*id).is_some())
    }

    /// Partie nommee du gabarit d'un controle.
    pub fn template_part(&self, control: ElementId, name: &str) -> Option<ElementId> {
        let root = self
            .element(control)
            .visual_children
            .iter()
            .find(|c| self.element(**c).templated_parent == Some(control))?;
        self.find_name(*root, name)
    }

    pub fn set_class(&mut self, id: ElementId, class: &str, present: bool) {
        let element = self.element_mut(id);
        let classes = if class.starts_with(':') {
            &mut element.pseudo_classes
        } else {
            &mut element.classes
        };
        let found = classes.iter().position(|c| &**c == class);
        match (found, present) {
            (None, true) => classes.push(class.into()),
            (Some(index), false) => {
                classes.remove(index);
            }
            _ => return,
        }
        self.touch(id);
    }

    /// Classe ou pseudo-classe, posee ou deduite de l'etat du controle.
    pub fn has_class(&self, id: ElementId, class: &str) -> bool {
        let element = self.element(id);
        if class.starts_with(':') {
            return element.pseudo_classes.iter().any(|c| &**c == class) || pseudo_classes::is_active(self, id, class);
        }
        element.classes.iter().any(|c| &**c == class)
            || element
                .class_bindings
                .iter()
                .any(|(name, binding)| &**name == class && self.evaluate_binding(id, binding) == Some(Value::Bool(true)))
    }

    /// Rang d'un element parmi ses freres et leur nombre, comme `:nth-child` les compte. Une liste compte aussi ses elements non construits.
    pub fn child_position(&self, id: ElementId) -> Option<(usize, usize)> {
        let parent = self.element(id).logical_parent?;
        if let Some(index) = self.element(id).item_index {
            return Some((index, crate::controls::items(self, parent).len()));
        }
        let siblings = &self.element(parent).logical_children;
        Some((siblings.iter().position(|child| *child == id)?, siblings.len()))
    }

    /// Parents visuels, du plus proche au plus lointain.
    pub fn visual_ancestors(&self, id: ElementId) -> impl Iterator<Item = ElementId> + '_ {
        std::iter::successors(self.element(id).visual_parent, |id| self.element(*id).visual_parent)
    }
}
