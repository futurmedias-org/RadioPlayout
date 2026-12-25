//! Proprietes observables.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fmt,
    rc::{Rc, Weak},
};

use crate::{
    reactive::{self, Computation, Owner, Role, Signal},
    tree::ElementId,
};

type Handler<T> = Rc<dyn Fn(&T)>;
type Numbered<T> = Vec<(u64, Handler<T>)>;

/// Ceux qu'un changement previent, dans l'ordre de leur inscription.
pub(super) struct Handlers<T> {
    handlers: Rc<RefCell<Numbered<T>>>,
    next: Cell<u64>,
}

impl<T> Default for Handlers<T> {
    fn default() -> Self {
        Self {
            handlers: Rc::default(),
            next: Cell::new(0),
        }
    }
}

impl<T: 'static> Handlers<T> {
    pub fn add(&self, handler: impl Fn(&T) + 'static) -> u64 {
        let id = self.next.replace(self.next.get() + 1);
        self.handlers.borrow_mut().push((id, Rc::new(handler)));
        id
    }

    pub fn subscribe(&self, handler: impl Fn(&T) + 'static) -> Subscription {
        let id = self.add(handler);
        let handlers = Rc::downgrade(&self.handlers);
        Subscription(Some(Box::new(move || {
            if let Some(handlers) = Weak::upgrade(&handlers) {
                // L'ancien est libere une fois la liste rendue : le detruire peut desabonner autre chose.
                let removed: Vec<_> = handlers.borrow_mut().extract_if(.., |(other, _)| *other == id).collect();
                drop(removed);
            }
        })))
    }

    /// Previent chacun, hors de tout suivi : ce qu'un gestionnaire lit ne concerne pas le calcul en cours.
    pub fn call(&self, value: &T) {
        let handlers: Vec<Handler<T>> = self.handlers.borrow().iter().map(|(_, handler)| handler.clone()).collect();
        if !handlers.is_empty() {
            reactive::untracked(|| handlers.iter().for_each(|handler| handler(value)));
        }
    }
}

/// Abonnement a un changement. Le lacher l'annule, comme `-=` sur un evenement.
#[must_use = "lacher l'abonnement l'annule"]
pub struct Subscription(Option<Box<dyn FnOnce()>>);

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(cancel) = self.0.take() {
            cancel();
        }
    }
}

impl fmt::Debug for Subscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Subscription")
    }
}

/// Une propriete observable (`[ObservableProperty]`). Une liaison ou une propriete calculee qui la lit suit ses changements d'elle-meme.
pub struct Observable<T> {
    value: RefCell<T>,
    signal: Signal,
    handlers: Handlers<T>,
}

impl<T: Clone + PartialEq + 'static> Observable<T> {
    pub fn new(value: T) -> Self {
        Self {
            value: RefCell::new(value),
            signal: Signal::default(),
            handlers: Handlers::default(),
        }
    }

    pub fn get(&self) -> T {
        self.signal.track();
        self.value.borrow().clone()
    }

    /// Lit la valeur sans la copier. `read` ne doit pas changer cette propriete.
    pub fn with<R>(&self, read: impl FnOnce(&T) -> R) -> R {
        self.signal.track();
        read(&self.value.borrow())
    }

    /// Change la valeur et previent. Rend faux, sans prevenir personne, si elle est deja la.
    pub fn set(&self, value: impl Into<T>) -> bool {
        let value = value.into();
        if *self.value.borrow() == value {
            return false;
        }
        let old = self.value.replace(value.clone());
        drop(old);
        self.signal.notify();
        self.handlers.call(&value);
        true
    }

    /// Change une partie de la valeur.
    pub fn update(&self, change: impl FnOnce(&mut T)) -> bool {
        let mut value = self.value.borrow().clone();
        change(&mut value);
        self.set(value)
    }

    /// Previent `target` de chaque changement tant qu'il existe : `partial void OnTitleChanged(string value)`.
    pub fn changed<V: 'static>(&self, target: &Weak<V>, handler: impl Fn(&V, &T) + 'static) {
        let target = target.clone();
        self.handlers.add(move |value| {
            if let Some(target) = target.upgrade() {
                handler(&target, value);
            }
        });
    }

    /// `vm.PropertyChanged += ...` pour cette propriete.
    pub fn subscribe(&self, handler: impl Fn(&T) + 'static) -> Subscription {
        self.handlers.subscribe(handler)
    }
}

impl<T: Clone + PartialEq + Default + 'static> Default for Observable<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: Clone + PartialEq + 'static> From<T> for Observable<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T: fmt::Debug> fmt::Debug for Observable<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.value.borrow().fmt(f)
    }
}

/// Changement d'un etat qui n'est pas observable (`OnPropertyChanged(nameof(Total))`) : la propriete calculee l'appelle par `track`, ce qui change
/// l'etat par `raise`.
#[derive(Debug, Default)]
pub struct Trigger(Signal);

impl Trigger {
    pub fn track(&self) {
        self.0.track();
    }

    pub fn raise(&self) {
        self.0.notify();
    }
}

struct Watched {
    node: Computation,
    run: Rc<dyn Fn()>,
}

thread_local! {
    static WATCHES: RefCell<(Option<u32>, u32, HashMap<u32, Watched>)> = RefCell::default();
}

/// Surveillance d'une valeur calculee. La lacher l'arrete.
#[must_use = "lacher la surveillance l'arrete"]
#[derive(Debug)]
pub struct Watch(u32);

impl Drop for Watch {
    fn drop(&mut self) {
        let removed = WATCHES.try_with(|watches| watches.borrow_mut().2.remove(&self.0));
        drop(removed);
    }
}

/// Previent `changed` quand ce que `read` calcule change. L'appel est fait au tour suivant du [`Dispatcher`](super::Dispatcher), et une seule fois
/// pour plusieurs changements.
pub fn watch<T: PartialEq + 'static>(read: impl Fn() -> T + 'static, changed: impl Fn(&T) + 'static) -> Watch {
    let (id, owner) = WATCHES.with_borrow_mut(|(tree, next, _)| {
        let tree = *tree.get_or_insert_with(reactive::add_tree);
        *next += 1;
        let owner = Owner {
            tree,
            element: ElementId::numbered(*next),
            role: Role::Watch,
        };
        (*next, owner)
    });
    let node = Computation::new(owner);
    let source = node.id();
    let evaluate = move || {
        reactive::begin(source);
        let value = read();
        reactive::end();
        value
    };
    let last = RefCell::new(evaluate());
    let run = Rc::new(move || {
        let value = evaluate();
        let differs = *last.borrow() != value;
        if differs {
            reactive::untracked(|| changed(&value));
            last.replace(value);
        }
    });
    WATCHES.with_borrow_mut(|(_, _, watches)| watches.insert(id, Watched { node, run }));
    Watch(id)
}

/// Refait les surveillances dont une lecture a change. Rend vrai s'il y en avait.
pub(crate) fn run_watches() -> bool {
    let pending = WATCHES.with_borrow(|(tree, ..)| tree.map(reactive::take_pending).unwrap_or_default());
    for owner in &pending {
        let run = WATCHES.with_borrow(|(.., watches)| {
            let watched = watches.get(&owner.element.number())?;
            debug_assert_eq!(reactive::owner(watched.node.id()), Some(*owner));
            Some(watched.run.clone())
        });
        if let Some(run) = run {
            run();
        }
    }
    !pending.is_empty()
}
