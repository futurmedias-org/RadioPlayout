//! Evenements entre objets : l'equivalent des `event` du C#. Pas d'equivalent dans `src/Shared/Radio.Automation`.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::sync::lock;

type Handler<T> = Arc<dyn Fn(&T) + Send + Sync>;
type Handlers<T> = Arc<Vec<(Subscription, Handler<T>)>>;

/// Un evenement et ses abonnes. Les abonnes sont appeles dans l'ordre d'abonnement, sur le thread qui leve l'evenement et hors de tout verrou de
/// l'automation : ils peuvent rappeler l'objet qui les previent.
pub struct Event<T: ?Sized> {
    handlers: Mutex<Handlers<T>>,
    next: AtomicU64,
}

/// Abonnement a un [`Event`] : a rendre a [`Event::unsubscribe`] pour ne plus etre appele. L'ignorer laisse l'abonne en place aussi longtemps que l'evenement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Subscription(u64);

impl<T: ?Sized> Event<T> {
    pub fn new() -> Self {
        Event {
            handlers: Mutex::new(Arc::default()),
            next: AtomicU64::new(1),
        }
    }

    pub fn subscribe(&self, handler: impl Fn(&T) + Send + Sync + 'static) -> Subscription {
        let id = Subscription(self.next.fetch_add(1, Ordering::Relaxed));
        let mut handlers = lock(&self.handlers);
        let mut list = handlers.as_ref().clone();
        list.push((id, Arc::new(handler)));
        *handlers = Arc::new(list);
        id
    }

    /// Sans effet si l'abonnement a deja ete rendu. Un appel en cours sur un autre thread peut encore finir apres le retour, comme en C#.
    pub fn unsubscribe(&self, id: Subscription) {
        let mut handlers = lock(&self.handlers);
        let list = handlers.iter().filter(|(x, _)| *x != id).cloned().collect();
        *handlers = Arc::new(list);
    }

    pub fn raise(&self, value: &T) {
        let handlers = lock(&self.handlers).clone();
        for (_, handler) in handlers.iter() {
            handler(value);
        }
    }

    /// Comme [`raise`](Self::raise), mais un abonne qui panique n'arrete pas l'appelant : la panne va au journal.
    pub(crate) fn raise_guarded(&self, value: &T, source: &str) {
        if catch_unwind(AssertUnwindSafe(|| self.raise(value))).is_err() {
            tracing::warn!("{source} : abonne en erreur");
        }
    }

    pub fn has_subscribers(&self) -> bool {
        !lock(&self.handlers).is_empty()
    }
}

impl<T: ?Sized> Default for Event<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: ?Sized> fmt::Debug for Event<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Event({} abonnes)", lock(&self.handlers).len())
    }
}
