//! Suivi des dependances : ce qui est calcule se souvient de ce qu'il a lu, et n'est refait que si une de ces lectures change.
//!
//! Un noeud est soit une donnee (`Signal` : une propriete d'un ViewModel, les classes d'un element, sa place), soit un calcul (la valeur d'une
//! propriete, la mesure d'un element, son dessin). Lire un noeud pendant un calcul relie les deux ; personne ne declare rien.
//!
//! Un changement se propage en deux temps. Tout de suite, les calculs atteints sont marques : `Stale` si une de leurs lectures a change, `Check` si
//! elle a seulement pu changer. Plus tard, quand on redemande un calcul `Check`, ses lectures sont rafraichies dans l'ordre : s'il se revele que rien
//! n'a change, il garde son resultat. C'est ce qui arrete un changement la ou il n'a plus d'effet, comme le fait `PropertyChanged` dans Avalonia.
//!
//! Le graphe appartient au fil de l'interface : ViewModels et arbres d'un meme fil se le partagent.

use std::cell::{Cell, RefCell};

use crate::{registry::PropertyId, tree::ElementId};

/// Numero d'un noeud. `generation` distingue un noeud libere de son successeur.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NodeId {
    index: u32,
    generation: u32,
}

/// Ce qu'un noeud calcule pour un element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Value(PropertyId),
    /// Regles de style candidates.
    Frames,
    /// Une de ces regles est-elle active ?
    Rule(u16),
    Measure,
    Arrange,
    /// Place, decoupe, opacite et ordre des enfants a l'ecran.
    Compose,
    /// Ce que l'element dessine lui-meme.
    Paint,
    /// Une valeur que le programme surveille.
    Watch,
}

impl Role {
    /// Vrai pour un calcul que l'arbre doit refaire de lui-meme, sans qu'on le lui demande.
    fn is_effect(self) -> bool {
        matches!(self, Self::Measure | Self::Arrange | Self::Compose | Self::Paint | Self::Watch)
    }
}

/// Proprietaire d'un calcul.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Owner {
    pub tree: u32,
    pub element: ElementId,
    pub role: Role,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum State {
    Fresh,
    Check,
    Stale,
}

#[derive(Debug)]
struct Node {
    generation: u32,
    is_alive: bool,
    /// Vrai pendant le calcul, et pendant la verification de ses lectures.
    is_running: bool,
    is_checking: bool,
    /// Vrai pour une valeur que l'arbre refait de lui-meme : elle a une transition.
    is_followed: bool,
    state: State,
    /// `None` pour une donnee.
    owner: Option<Owner>,
    sources: Vec<NodeId>,
    observers: Vec<NodeId>,
}

/// Un calcul en cours : ses lectures sont comparees a celles de la fois d'avant, qui changent rarement.
#[derive(Debug, Clone, Copy)]
struct Observer {
    node: NodeId,
    /// Nombre de lectures deja retrouvees dans l'ancienne liste.
    known: usize,
}

#[derive(Debug, Default)]
struct Graph {
    nodes: Vec<Node>,
    free: Vec<u32>,
    /// Calculs en cours, du plus exterieur au plus interieur ; `None` suspend le suivi.
    observers: Vec<Option<Observer>>,
    /// Calculs a refaire, par arbre.
    pending: Vec<Vec<Owner>>,
    /// Marques en cours de propagation, gardees pour ne pas allouer a chaque fois.
    marking: Vec<(NodeId, State)>,
}

thread_local! {
    static GRAPH: RefCell<Graph> = RefCell::default();
}

impl Graph {
    fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes
            .get(id.index as usize)
            .filter(|node| node.is_alive && node.generation == id.generation)
    }

    fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        let node = self.nodes.get_mut(id.index as usize)?;
        (node.is_alive && node.generation == id.generation).then_some(node)
    }

    fn create(&mut self, owner: Option<Owner>, state: State) -> NodeId {
        let index = self.free.pop().unwrap_or_else(|| {
            self.nodes.push(Node {
                generation: 0,
                is_alive: false,
                is_running: false,
                is_checking: false,
                is_followed: false,
                state,
                owner,
                sources: Vec::new(),
                observers: Vec::new(),
            });
            (self.nodes.len() - 1) as u32
        });
        let node = &mut self.nodes[index as usize];
        (node.is_alive, node.state, node.owner) = (true, state, owner);
        (node.is_running, node.is_checking, node.is_followed) = (false, false, false);
        NodeId {
            index,
            generation: node.generation,
        }
    }

    /// Libere un noeud. Les listes d'observateurs qui le citent encore se nettoient en grandissant.
    fn release(&mut self, id: NodeId) {
        self.mark_observers(id, State::Stale);
        if let Some(node) = self.node_mut(id) {
            node.is_alive = false;
            node.generation = node.generation.wrapping_add(1);
            node.sources.clear();
            node.observers.clear();
            self.free.push(id.index);
        }
    }

    fn mark_observers(&mut self, id: NodeId, state: State) {
        let mut marking = std::mem::take(&mut self.marking);
        let observers = self.node(id).map_or(&[][..], |node| &node.observers);
        marking.extend(observers.iter().map(|observer| (*observer, state)));
        self.propagate(marking);
    }

    fn propagate(&mut self, mut marking: Vec<(NodeId, State)>) {
        while let Some((id, state)) = marking.pop() {
            let Some(node) = self.node_mut(id) else { continue };
            if node.state >= state {
                continue;
            }
            // Un noeud deja marque a deja prevenu les siens.
            let first = node.state == State::Fresh;
            node.state = state;
            if !first {
                continue;
            }
            marking.extend(node.observers.iter().map(|observer| (*observer, State::Check)));
            let is_effect = node.is_followed;
            if let Some(owner) = node.owner.filter(|owner| is_effect || owner.role.is_effect())
                && let Some(queue) = self.pending.get_mut(owner.tree as usize)
            {
                queue.push(owner);
            }
        }
        self.marking = marking;
    }

    /// Relie une lecture au calcul en cours.
    fn track(&mut self, source: NodeId) {
        let Some(Some(observer)) = self.observers.last().copied() else {
            return;
        };
        if observer.node == source || self.node(source).is_none() {
            return;
        }
        let Some(node) = self.node(observer.node) else { return };
        if node.sources.get(observer.known) == Some(&source) {
            if let Some(Some(observer)) = self.observers.last_mut() {
                observer.known += 1;
            }
            return;
        }
        if node.sources[..observer.known.min(node.sources.len())].contains(&source) {
            return;
        }
        // Une lecture nouvelle ici : tout ce qui suivait dans l'ancienne liste est a revoir.
        self.forget_sources(observer.node, observer.known);
        if let Some(node) = self.node_mut(observer.node) {
            node.sources.push(source);
        }
        self.add_observer(source, observer.node);
        if let Some(Some(observer)) = self.observers.last_mut() {
            observer.known += 1;
        }
    }

    fn add_observer(&mut self, source: NodeId, observer: NodeId) {
        let Some(node) = self.nodes.get(source.index as usize) else {
            return;
        };
        if node.observers.len() == node.observers.capacity() && node.observers.len() >= 16 {
            let mut observers = std::mem::take(&mut self.nodes[source.index as usize].observers);
            observers.retain(|id| self.node(*id).is_some());
            self.nodes[source.index as usize].observers = observers;
        }
        self.nodes[source.index as usize].observers.push(observer);
    }

    /// Oublie les lectures d'un calcul a partir d'un rang.
    fn forget_sources(&mut self, id: NodeId, from: usize) {
        let Some(node) = self.node_mut(id) else { return };
        if from >= node.sources.len() {
            return;
        }
        for source in node.sources.split_off(from) {
            if let Some(source) = self.node_mut(source)
                && let Some(position) = source.observers.iter().position(|observer| *observer == id)
            {
                source.observers.swap_remove(position);
            }
        }
    }
}

/// Un calcul de l'arbre, libere avec son proprietaire.
#[derive(Debug)]
pub(crate) struct Computation(NodeId);

impl Computation {
    /// Un calcul encore a faire.
    pub fn new(owner: Owner) -> Self {
        Self(GRAPH.with_borrow_mut(|graph| graph.create(Some(owner), State::Stale)))
    }

    pub fn id(&self) -> NodeId {
        self.0
    }
}

impl Drop for Computation {
    fn drop(&mut self) {
        // Le fil se termine peut-etre, et son graphe avec lui.
        let _ = GRAPH.try_with(|graph| graph.borrow_mut().release(self.0));
    }
}

/// Une donnee suivie. Elle n'a de noeud qu'une fois lue par un calcul.
#[derive(Debug, Default)]
pub(crate) struct Signal(Cell<Option<NodeId>>);

impl Signal {
    /// Note que le calcul en cours lit cette donnee.
    pub fn track(&self) {
        GRAPH.with_borrow_mut(|graph| {
            if matches!(graph.observers.last(), Some(Some(_))) {
                let node = self.0.get().unwrap_or_else(|| graph.create(None, State::Fresh));
                self.0.set(Some(node));
                graph.track(node);
            }
        });
    }

    /// La donnee a change : ce qui l'a lue est a refaire.
    pub fn notify(&self) {
        if let Some(node) = self.0.get() {
            changed(node);
        }
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        if let Some(node) = self.0.get() {
            let _ = GRAPH.try_with(|graph| graph.borrow_mut().release(node));
        }
    }
}

/// Reserve un numero d'arbre.
pub(crate) fn add_tree() -> u32 {
    GRAPH.with_borrow_mut(|graph| {
        graph.pending.push(Vec::new());
        (graph.pending.len() - 1) as u32
    })
}

pub(crate) fn remove_tree(tree: u32) {
    let _ = GRAPH.try_with(|graph| {
        if let Some(queue) = graph.borrow_mut().pending.get_mut(tree as usize) {
            *queue = Vec::new();
        }
    });
}

/// Mesures, placements et dessins marques depuis le dernier appel.
pub(crate) fn take_pending(tree: u32) -> Vec<Owner> {
    GRAPH.with_borrow_mut(|graph| graph.pending.get_mut(tree as usize).map(std::mem::take).unwrap_or_default())
}

/// Demande qu'un calcul soit range avec ceux a refaire des qu'il est marque.
pub(crate) fn follow(node: NodeId) {
    GRAPH.with_borrow_mut(|graph| {
        if let Some(node) = graph.node_mut(node) {
            node.is_followed = true;
        }
    });
}

pub(crate) fn state(node: NodeId) -> State {
    GRAPH.with_borrow(|graph| graph.node(node).map_or(State::Fresh, |node| node.state))
}

/// Relie la lecture d'un calcul a celui en cours, et rend l'etat du premier.
pub(crate) fn track(node: NodeId) {
    GRAPH.with_borrow_mut(|graph| graph.track(node));
}

pub(crate) fn sources(node: NodeId) -> Vec<NodeId> {
    GRAPH.with_borrow(|graph| graph.node(node).map(|node| node.sources.clone()).unwrap_or_default())
}

pub(crate) fn owner(node: NodeId) -> Option<Owner> {
    GRAPH.with_borrow(|graph| graph.node(node).and_then(|node| node.owner))
}

/// Commence un calcul : il est a jour des maintenant, un changement pendant le calcul le marquera a nouveau.
pub(crate) fn begin(node: NodeId) {
    GRAPH.with_borrow_mut(|graph| {
        if let Some(node) = graph.node_mut(node) {
            node.state = State::Fresh;
            node.is_running = true;
        }
        graph.observers.push(Some(Observer { node, known: 0 }));
    });
}

/// Termine le calcul commence en dernier.
pub(crate) fn end() {
    GRAPH.with_borrow_mut(|graph| {
        if let Some(Some(observer)) = graph.observers.pop() {
            graph.forget_sources(observer.node, observer.known);
            if let Some(node) = graph.node_mut(observer.node) {
                node.is_running = false;
            }
        }
    });
}

/// Lit sans rien relier au calcul en cours.
pub(crate) fn untracked<T>(read: impl FnOnce() -> T) -> T {
    GRAPH.with_borrow_mut(|graph| graph.observers.push(None));
    let value = read();
    GRAPH.with_borrow_mut(|graph| graph.observers.pop());
    value
}

/// Un calcul refait a donne un autre resultat. Un calcul en cours qui le lit en ce moment voit deja le nouveau : il n'est pas a refaire, sauf s'il
/// avait lu l'ancien, ce que sa marque dit.
pub(crate) fn recomputed(node: NodeId) {
    GRAPH.with_borrow_mut(|graph| {
        let mut marking = std::mem::take(&mut graph.marking);
        for observer in graph.node(node).map_or(&[][..], |node| &node.observers) {
            let is_reading = graph
                .node(*observer)
                .is_some_and(|node| node.is_running && node.state == State::Fresh);
            if !is_reading {
                marking.push((*observer, State::Stale));
            }
        }
        graph.propagate(marking);
    });
}

/// Commence a verifier les lectures d'un calcul. Rend faux si c'est deja en cours : la dependance est circulaire.
pub(crate) fn start_check(node: NodeId) -> bool {
    GRAPH.with_borrow_mut(|graph| {
        graph
            .node_mut(node)
            .is_some_and(|node| !std::mem::replace(&mut node.is_checking, true))
    })
}

pub(crate) fn end_check(node: NodeId) {
    GRAPH.with_borrow_mut(|graph| {
        if let Some(node) = graph.node_mut(node) {
            node.is_checking = false;
        }
    });
}

/// Une donnee a change : ceux qui l'ont lue sont a refaire.
pub(crate) fn changed(node: NodeId) {
    GRAPH.with_borrow_mut(|graph| graph.mark_observers(node, State::Stale));
}

/// Un calcul est a refaire ; ceux qui l'ont lu sont a verifier.
pub(crate) fn invalidate(node: NodeId) {
    GRAPH.with_borrow_mut(|graph| {
        let mut marking = std::mem::take(&mut graph.marking);
        marking.push((node, State::Stale));
        graph.propagate(marking);
    });
}

/// Un calcul verifie n'avait pas change.
pub(crate) fn confirm(node: NodeId) {
    GRAPH.with_borrow_mut(|graph| {
        if let Some(node) = graph.node_mut(node)
            && node.state == State::Check
        {
            node.state = State::Fresh;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::ElementId;

    fn effect(tree: u32) -> Computation {
        Computation::new(Owner {
            tree,
            element: ElementId::NONE,
            role: Role::Paint,
        })
    }

    fn run(node: &Computation, read: impl FnOnce()) {
        begin(node.id());
        read();
        end();
    }

    #[test]
    fn a_change_reaches_only_what_read_it() {
        let tree = add_tree();
        let (first, second) = (Signal::default(), Signal::default());
        let (a, b) = (effect(tree), effect(tree));
        run(&a, || first.track());
        run(&b, || second.track());
        first.notify();
        assert_eq!((state(a.id()), state(b.id())), (State::Stale, State::Fresh));
        assert_eq!(take_pending(tree).len(), 1);
    }

    #[test]
    fn dependencies_follow_the_last_run() {
        let tree = add_tree();
        let (first, second, third) = (Signal::default(), Signal::default(), Signal::default());
        let node = effect(tree);
        run(&node, || [&first, &second, &third].map(Signal::track).into_iter().collect());
        run(&node, || [&first, &third, &first].map(Signal::track).into_iter().collect());
        second.notify();
        assert_eq!(state(node.id()), State::Fresh);
        third.notify();
        assert_eq!(state(node.id()), State::Stale);
    }

    #[test]
    fn a_change_during_a_run_is_kept() {
        let tree = add_tree();
        let signal = Signal::default();
        let node = effect(tree);
        run(&node, || {
            signal.track();
            signal.notify();
        });
        assert_eq!(state(node.id()), State::Stale);
    }

    #[test]
    fn untracked_reads_are_not_dependencies() {
        let tree = add_tree();
        let signal = Signal::default();
        let node = effect(tree);
        run(&node, || untracked(|| signal.track()));
        signal.notify();
        assert_eq!(state(node.id()), State::Fresh);
    }

    #[test]
    fn a_released_node_is_forgotten() {
        let tree = add_tree();
        let signal = Signal::default();
        for _ in 0..1000 {
            let node = effect(tree);
            run(&node, || signal.track());
        }
        let observers = GRAPH.with_borrow(|graph| graph.node(signal.0.get().unwrap()).unwrap().observers.len());
        assert!(observers <= 32, "{observers}");
    }
}
