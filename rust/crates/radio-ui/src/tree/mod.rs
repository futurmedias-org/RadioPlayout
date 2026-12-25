//! L'arbre des elements : arene, liens logiques et visuels, classes, noms. Les valeurs des proprietes sont dans `values`.
//!
//! Tout ce qui se deduit de l'arbre (valeur d'une propriete, style actif, mesure, dessin) est calcule a la demande et garde jusqu'a ce qu'une de ses
//! lectures change : voir `reactive`.

mod bindings;
mod pseudo_classes;
mod transitions;
mod values;

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    rc::Rc,
};

pub use bindings::{Binding, BindingFailure, BindingMode, BindingSource, Converter};
pub use values::Source;

use crate::{
    behaviour::Behaviours,
    controls::Presented,
    input::{Input, KeyBinding},
    layout::LayoutState,
    reactive::{self, Computation, NodeId, Owner, Role, Signal, State},
    registry::{PropertyId, Registry, TypeId, properties as p},
    render::{Damage, Painted},
    style::{ResourceDictionary, StyleSheet, Template},
    ui::Ui,
    value::{Size, Value},
    views::View,
};
use bindings::Current;
use transitions::Animated;
use values::{Frames, ValueCache};

/// Numero d'un element. Celui d'un element retire n'est jamais reattribue : `generation` le distingue de son successeur.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementId {
    index: u32,
    generation: u32,
}

impl ElementId {
    /// Numero qui n'est celui d'aucun element.
    #[cfg(test)]
    pub(crate) const NONE: Self = Self {
        index: u32::MAX,
        generation: 0,
    };

    /// Numero d'autre chose qu'un element, dans le suivi des dependances.
    pub(crate) const fn numbered(index: u32) -> Self {
        Self { index, generation: 0 }
    }

    pub(crate) const fn number(self) -> u32 {
        self.index
    }
}

/// Ce que les calculs lisent d'un element en dehors de ses proprietes.
#[derive(Debug, Default)]
pub(crate) struct Signals {
    /// Classes et pseudo-classes posees.
    classes: Signal,
    /// Rang parmi ses freres, et enfants logiques.
    structure: Signal,
    /// Noms de sa portee.
    names: Signal,
    /// Ses propres ressources.
    resources: Signal,
    pub bounds: Signal,
    /// Contenu et fenetre d'un `ScrollContentPresenter`.
    pub scroll: Signal,
}

/// Calculs que l'arbre refait pour un element quand leurs lectures changent.
#[derive(Debug, Default)]
struct Effects {
    measure: OnceCell<Computation>,
    arrange: OnceCell<Computation>,
    compose: OnceCell<Computation>,
    paint: OnceCell<Computation>,
    /// Ce que suit le code d'un controle.
    watch: OnceCell<Computation>,
}

impl Effects {
    fn cell(&self, role: Role) -> &OnceCell<Computation> {
        match role {
            Role::Measure => &self.measure,
            Role::Arrange => &self.arrange,
            Role::Compose => &self.compose,
            Role::Watch => &self.watch,
            _ => &self.paint,
        }
    }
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
    /// Gabarits que ses descendants prennent pour leurs donnees (`DataTemplates`).
    pub data_templates: Vec<Rc<Template>>,
    /// Element qui porte les noms du fichier ou du gabarit de celui-ci.
    pub name_scope: Option<ElementId>,
    names: HashMap<Rc<str>, ElementId>,
    /// `Classes.selected="{Binding ...}"` : classes posees par une liaison.
    pub class_bindings: Vec<(Rc<str>, Rc<Binding>)>,
    /// Evenements du fichier et leur methode, `Vue.Methode`.
    pub events: Vec<(Rc<str>, Rc<str>)>,
    /// Raccourcis du fichier.
    pub key_bindings: Vec<KeyBinding>,
    local: Vec<(PropertyId, Source)>,
    template_values: Vec<(PropertyId, Source)>,
    current: RefCell<Vec<Current>>,
    /// Valeurs qui glissent quand elles changent.
    animated: RefCell<Vec<Animated>>,
    /// Gabarit deja construit.
    pub(crate) applied_template: Option<Rc<Template>>,
    /// Contenu deja presente par un `ContentPresenter`, ou elements deja presentes par un `ItemsPresenter`.
    pub(crate) presented: Option<Presented>,
    /// Rang dans la liste dont cet element est un conteneur.
    pub item_index: Option<usize>,
    pub(crate) layout: LayoutState,
    /// Ce qui a ete dessine de l'element la derniere fois.
    pub(crate) painted: RefCell<Painted>,
    pub(crate) signals: Signals,
    effects: Effects,
    frames: RefCell<Option<Rc<Frames>>>,
    frames_node: OnceCell<Computation>,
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
    /// Taille de la fenetre a la derniere mise en page.
    pub(crate) size: Option<Size>,
    pub(crate) input: Input,
    pub(crate) behaviours: Behaviours,
    /// Numero de l'arbre dans le suivi des dependances.
    number: u32,
    virtual_stacks: Vec<ElementId>,
    /// Vues de l'application, dont le code reagit a leur taille.
    views: Vec<View>,
    /// Calculs a refaire : la mise en page, puis le dessin.
    to_lay_out: Vec<(ElementId, Role)>,
    to_draw: Vec<(ElementId, Role)>,
    /// Valeurs a transition perimees, et transitions en cours.
    to_slide: Vec<(ElementId, PropertyId)>,
    sliding: RefCell<Vec<(ElementId, PropertyId)>>,
    /// Controles dont une propriete que leur code suit a change.
    to_follow: Vec<ElementId>,
    /// Mises en page qui attendent qu'un parent cache soit montre.
    pub(crate) hidden_layout: Vec<(ElementId, Role)>,
    /// Partie de l'ecran a redessiner.
    pub(crate) damage: Damage,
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
            size: None,
            input: Input::default(),
            behaviours: Behaviours::default(),
            number: reactive::add_tree(),
            virtual_stacks: Vec::new(),
            views: Vec::new(),
            to_lay_out: Vec::new(),
            to_draw: Vec::new(),
            to_slide: Vec::new(),
            sliding: RefCell::default(),
            to_follow: Vec::new(),
            hidden_layout: Vec::new(),
            damage: Damage::default(),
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
        self.forget(root);
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }

    /// Change l'echelle de l'ecran, sur laquelle la mise en page s'arrondit.
    pub fn set_scale(&mut self, scale: f64) {
        self.scale = scale;
        self.invalidate_all();
    }

    /// Refait tout : l'echelle ou les ressources de l'application ont change.
    pub fn invalidate_all(&mut self) {
        let ids: Vec<ElementId> = (0u32..)
            .zip(&self.slots)
            .filter(|(_, slot)| slot.element.is_some())
            .map(|(index, slot)| ElementId {
                index,
                generation: slot.generation,
            })
            .collect();
        for id in ids {
            self.reset(id);
        }
    }

    /// Calcul d'un element, cree a la premiere demande.
    pub(crate) fn effect(&self, id: ElementId, role: Role) -> NodeId {
        let owner = Owner {
            tree: self.number,
            element: id,
            role,
        };
        self.element(id).effects.cell(role).get_or_init(|| Computation::new(owner)).id()
    }

    /// Marque un calcul a refaire, s'il a deja ete fait.
    pub(crate) fn invalidate(&self, id: ElementId, role: Role) {
        if let Some(effect) = self.element(id).effects.cell(role).get() {
            reactive::invalidate(effect.id());
        }
    }

    /// Vrai si un calcul est a jour, apres verification de ce qu'il a lu.
    pub(crate) fn is_fresh(&self, id: ElementId, role: Role) -> bool {
        let Some(effect) = self.element(id).effects.cell(role).get() else {
            return false;
        };
        let node = effect.id();
        self.refresh(node);
        reactive::state(node) == State::Fresh
    }

    /// Fait un calcul en suivant ce qu'il lit.
    pub(crate) fn run<T>(&mut self, id: ElementId, role: Role, compute: impl FnOnce(&mut Self) -> T) -> T {
        let node = self.effect(id, role);
        reactive::begin(node);
        let result = compute(self);
        reactive::end();
        result
    }

    /// Range les calculs marques depuis la derniere fois : la mise en page d'un cote, le dessin de l'autre.
    fn sort_pending(&mut self) {
        for owner in reactive::take_pending(self.number) {
            let queue = match owner.role {
                Role::Value(property) => {
                    self.to_slide.push((owner.element, property));
                    continue;
                }
                Role::Watch => {
                    self.to_follow.push(owner.element);
                    continue;
                }
                Role::Compose | Role::Paint => &mut self.to_draw,
                _ => &mut self.to_lay_out,
            };
            queue.push((owner.element, owner.role));
        }
    }

    fn take_slide_queue(&mut self) -> Vec<(ElementId, PropertyId)> {
        self.sort_pending();
        std::mem::take(&mut self.to_slide)
    }

    /// Demande qu'un controle soit relu au prochain tour.
    pub(crate) fn follow_later(&mut self, id: ElementId) {
        self.to_follow.push(id);
    }

    pub(crate) fn take_follow_queue(&mut self) -> Vec<ElementId> {
        self.sort_pending();
        std::mem::take(&mut self.to_follow)
    }

    pub(crate) fn take_layout_queue(&mut self) -> Vec<(ElementId, Role)> {
        self.sort_pending();
        std::mem::take(&mut self.to_lay_out)
    }

    pub(crate) fn take_draw_queue(&mut self) -> Vec<(ElementId, Role)> {
        self.sort_pending();
        std::mem::take(&mut self.to_draw)
    }

    pub(crate) fn needs_layout(&mut self) -> bool {
        self.sort_pending();
        !self.to_lay_out.is_empty()
    }

    /// Taille de la fenetre, une fois mise en page.
    pub fn window_size(&self) -> Option<Size> {
        self.size.filter(|_| self.root.is_some())
    }

    /// Vrai si la mise en page ou l'image n'est plus a jour.
    pub fn needs_update(&mut self) -> bool {
        self.sort_pending();
        !self.to_lay_out.is_empty() || !self.to_draw.is_empty() || !self.to_slide.is_empty() || !self.to_follow.is_empty()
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
            data_templates: Vec::new(),
            name_scope: None,
            names: HashMap::new(),
            class_bindings: Vec::new(),
            events: Vec::new(),
            key_bindings: Vec::new(),
            local: Vec::new(),
            template_values: Vec::new(),
            current: RefCell::default(),
            animated: RefCell::default(),
            applied_template: None,
            presented: None,
            item_index: None,
            layout: LayoutState::default(),
            painted: RefCell::default(),
            signals: Signals::default(),
            effects: Effects::default(),
            frames: RefCell::default(),
            frames_node: OnceCell::new(),
            cache: RefCell::default(),
        });
        let id = match self.free.pop() {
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
        };
        self.created(id);
        id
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
        self.element(parent).signals.structure.notify();
        self.forget(child);
    }

    /// Donne a un element son parent logique sans en faire un de ses enfants : la racine d'un gabarit.
    pub(crate) fn set_logical_parent(&mut self, child: ElementId, parent: ElementId) {
        self.element_mut(child).logical_parent = Some(parent);
        self.forget(child);
    }

    /// Un contenu prend les valeurs heritees du presentateur qui le montre, et non de son parent logique.
    pub(crate) fn set_inheritance_parent(&mut self, child: ElementId, parent: ElementId) {
        self.element_mut(child).inheritance_parent = Some(parent);
        self.forget(child);
    }

    pub(crate) fn set_item_index(&mut self, container: ElementId, index: usize) {
        if self.element(container).item_index != Some(index) {
            self.element_mut(container).item_index = Some(index);
            self.element(container).signals.structure.notify();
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
        let is_new = self.element_mut(id).resources.replace(resources).is_none();
        if is_new {
            // Personne n'a pu suivre un dictionnaire qui n'existait pas.
            self.forget(id);
        } else {
            self.element(id).signals.resources.notify();
        }
    }

    /// Ajoute un enfant visuel, en dernier.
    pub fn add_visual(&mut self, parent: ElementId, child: ElementId) {
        self.insert_visual(parent, usize::MAX, child);
    }

    /// Ajoute un enfant visuel a un rang donne.
    pub(crate) fn insert_visual(&mut self, parent: ElementId, index: usize, child: ElementId) {
        self.detach_visual(child);
        self.element_mut(child).visual_parent = Some(parent);
        let siblings = &mut self.element_mut(parent).visual_children;
        siblings.insert(index.min(siblings.len()), child);
        // L'element change de parents : ce qu'il en avait lu ne vaut plus.
        self.forget(child);
        self.children_changed(parent);
    }

    /// Range les enfants visuels d'un panneau dans l'ordre d'une liste ; les autres restent devant.
    pub(crate) fn sort_visual(&mut self, parent: ElementId, order: &[ElementId]) {
        let rank = |child: &ElementId| order.iter().position(|other| other == child).map_or(0, |rank| rank + 1);
        let children = &mut self.element_mut(parent).visual_children;
        if !children.is_sorted_by_key(rank) {
            children.sort_by_key(rank);
            self.children_changed(parent);
        }
    }

    fn children_changed(&mut self, parent: ElementId) {
        // Un element qui construit ses enfants pendant sa mesure les compte deja.
        if !self.element(parent).layout.is_measuring {
            self.invalidate(parent, Role::Measure);
        }
        self.invalidate(parent, Role::Arrange);
        self.invalidate(parent, Role::Compose);
    }

    /// Enfant a la fois logique et visuel : celui d'un panneau ou d'un decorateur.
    pub fn add_child(&mut self, parent: ElementId, child: ElementId) {
        self.add_logical(parent, child);
        self.add_visual(parent, child);
    }

    /// Detache un element de son parent visuel, sans le retirer de l'arbre logique.
    pub fn detach_visual(&mut self, child: ElementId) {
        if let Some(parent) = self.element_mut(child).visual_parent.take() {
            self.erase(child);
            self.element_mut(parent).visual_children.retain(|c| *c != child);
            self.children_changed(parent);
        }
    }

    /// Retire un element et tout ce qui en depend.
    pub fn remove(&mut self, id: ElementId) {
        let Some(element) = self.get(id) else { return };
        let (logical, visual) = (element.logical_parent, element.visual_parent);
        let element_scope = element
            .name
            .as_ref()
            .and(element.name_scope)
            .filter(|scope| *scope != id && self.get(*scope).is_some());
        // Un element de l'application place ici par un presentateur survit au gabarit qui le montrait.
        let generated = element.presented.as_ref().is_none_or(|p| p.generated);
        let (children, placed): (Vec<_>, Vec<_>) =
            (element.visual_children.iter().copied()).partition(|child| generated || self.element(*child).logical_parent == Some(id));
        let children: Vec<ElementId> = element.logical_children.iter().copied().chain(children).collect();
        self.erase(id);
        self.forget_input(id, visual);
        self.forget_behaviour(id);
        if self.get(id).is_none() {
            return;
        }
        if let Some(scope) = element_scope {
            self.element(scope).signals.names.notify();
        }
        if let Some(parent) = logical.filter(|p| self.get(*p).is_some()) {
            self.element_mut(parent).logical_children.retain(|c| *c != id);
            self.element(parent).signals.structure.notify();
        }
        if let Some(parent) = visual.filter(|p| self.get(*p).is_some()) {
            self.element_mut(parent).visual_children.retain(|c| *c != id);
            self.children_changed(parent);
        }
        for child in placed {
            self.detach_visual(child);
            if self.element(child).inheritance_parent == Some(id) {
                self.element_mut(child).inheritance_parent = None;
                self.forget(child);
            }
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
    }

    /// Oublie les styles d'un element deplace et de sa descendance.
    fn forget(&mut self, id: ElementId) {
        let mut pending = vec![id];
        while let Some(id) = pending.pop() {
            self.reset(id);
            let element = self.element(id);
            pending.extend(&element.logical_children);
            pending.extend(element.visual_children.iter().filter(|c| !element.logical_children.contains(c)));
        }
    }

    /// Oublie ce qui a ete calcule pour un seul element.
    fn reset(&mut self, id: ElementId) {
        let element = self.element_mut(id);
        if element.frames.get_mut().take().is_none() && !element.cache.get_mut().is_used() {
            return;
        }
        element.cache.take();
        for role in [Role::Measure, Role::Arrange, Role::Compose, Role::Paint] {
            self.invalidate(id, role);
        }
    }

    /// Donne un nom a un element, dans la portee du fichier ou du gabarit dont `scope` est la racine.
    pub fn set_name(&mut self, id: ElementId, name: &str, scope: ElementId) {
        let name: Rc<str> = name.into();
        self.element_mut(id).name = Some(name.clone());
        self.element_mut(scope).names.insert(name, id);
        self.element(scope).signals.names.notify();
        self.forget(id);
    }

    /// Element nomme, dans la portee d'un autre.
    pub fn find_name(&self, from: ElementId, name: &str) -> Option<ElementId> {
        // La racine d'une vue est nommee dans le fichier qui l'emploie, mais porte les noms du sien.
        let scope = self.element(from).name_scope.unwrap_or(from);
        [scope, from]
            .into_iter()
            .find_map(|scope| {
                let scope = self.get(scope)?;
                scope.signals.names.track();
                scope.names.get(name).copied()
            })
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
        self.element(id).signals.classes.notify();
    }

    /// Classe ou pseudo-classe, posee ou deduite de l'etat du controle.
    pub fn has_class(&self, id: ElementId, class: &str) -> bool {
        let element = self.element(id);
        element.signals.classes.track();
        if class.starts_with(':') {
            return element.pseudo_classes.iter().any(|c| &**c == class) || pseudo_classes::is_active(self, id, class);
        }
        element.classes.iter().any(|c| &**c == class)
            || element
                .class_bindings
                .iter()
                .any(|(name, binding)| &**name == class && self.evaluate_binding(id, p::CLASSES, binding) == Some(Value::Bool(true)))
    }

    /// Rang d'un element parmi ses freres et leur nombre, comme `:nth-child` les compte. Une liste compte aussi ses elements non construits.
    pub fn child_position(&self, id: ElementId) -> Option<(usize, usize)> {
        let parent = self.element(id).logical_parent?;
        self.element(id).signals.structure.track();
        self.element(parent).signals.structure.track();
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

impl Drop for Tree {
    fn drop(&mut self) {
        reactive::remove_tree(self.number);
    }
}
