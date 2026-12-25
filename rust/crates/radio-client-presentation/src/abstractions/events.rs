use std::{
    any::Any,
    cell::{Cell, RefCell},
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
};

use radio_automation::Event;

type Handler<T> = Rc<dyn Fn(&T)>;

struct Handlers<T> {
    list: RefCell<Vec<(u64, Handler<T>)>>,
    next: Cell<u64>,
}

/// `event Action<T>` du fil de l'interface. Les abonnes sont appeles sur place, dans l'ordre de leur abonnement.
pub struct LocalEvent<T: 'static>(Rc<Handlers<T>>);

impl<T: 'static> Default for LocalEvent<T> {
    fn default() -> Self {
        Self(Rc::new(Handlers {
            list: RefCell::default(),
            next: Cell::new(0),
        }))
    }
}

impl<T: 'static> LocalEvent<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// `+=`, jusqu'a ce que l'abonnement soit lache.
    pub fn subscribe(&self, handler: impl Fn(&T) + 'static) -> Subscription {
        let id = self.0.next.replace(self.0.next.get() + 1);
        self.0.list.borrow_mut().push((id, Rc::new(handler)));
        let handlers = Rc::downgrade(&self.0);
        Subscription(Some(Box::new(move || {
            if let Some(handlers) = handlers.upgrade() {
                // Libere une fois la liste rendue : l'abonne peut lui-meme se desabonner d'autre chose.
                let removed = {
                    let mut list = handlers.list.borrow_mut();
                    list.iter().position(|(other, _)| *other == id).map(|at| list.remove(at))
                };
                drop(removed);
            }
        })))
    }

    /// `+=` d'un ViewModel, tant qu'il existe et sans le retenir.
    pub fn on<V: 'static>(&self, target: &Weak<V>, handler: impl Fn(&V, &T) + 'static) {
        let target = target.clone();
        let id = self.0.next.get();
        let handlers = Rc::downgrade(&self.0);
        let subscription = self.subscribe(move |value| {
            if let Some(target) = target.upgrade() {
                handler(&target, value);
            } else if let Some(handlers) = handlers.upgrade() {
                handlers.list.borrow_mut().retain(|(other, _)| *other != id);
            }
        });
        subscription.forever();
    }

    pub fn raise(&self, value: &T) {
        let list: Vec<_> = self.0.list.borrow().clone();
        for (_, handler) in list {
            handler(value);
        }
    }

    /// Lache tous les abonnes.
    pub fn clear(&self) {
        drop(self.0.list.take());
    }

    pub fn has_subscribers(&self) -> bool {
        !self.0.list.borrow().is_empty()
    }
}

impl<T: 'static> fmt::Debug for LocalEvent<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LocalEvent({})", self.0.list.borrow().len())
    }
}

/// Abonnement : le lacher desabonne.
#[must_use = "lacher l'abonnement desabonne"]
pub struct Subscription(Option<Box<dyn FnOnce()>>);

impl Subscription {
    pub fn new(unsubscribe: impl FnOnce() + 'static) -> Self {
        Self(Some(Box::new(unsubscribe)))
    }

    /// Garde l'abonnement aussi longtemps que l'evenement.
    pub fn forever(mut self) {
        self.0 = None;
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(unsubscribe) = self.0.take() {
            unsubscribe();
        }
    }
}

impl fmt::Debug for Subscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Subscription")
    }
}

/// S'abonne a un evenement leve par un fil du moteur ou du reseau, tant que l'abonnement est tenu. `handler` est appele sur ce fil : il ne fait que deposer
/// dans une [`Inbox`](super::Inbox).
pub fn listen<S, T>(source: &Arc<S>, event: fn(&S) -> &Event<T>, handler: impl Fn(&T) + Send + Sync + 'static) -> Subscription
where
    S: Send + Sync + 'static,
    T: ?Sized + 'static,
{
    let id = event(source).subscribe(handler);
    let source = Arc::downgrade(source);
    Subscription::new(move || {
        if let Some(source) = source.upgrade() {
            event(&source).unsubscribe(id);
        }
    })
}

/// Abonnements, minuteries et surveillances d'un objet : laches avec lui, ou plus tot par `clear`.
#[derive(Default)]
pub struct Keep(RefCell<Vec<Box<dyn Any>>>);

impl Keep {
    pub fn add(&self, kept: impl Any) {
        self.0.borrow_mut().push(Box::new(kept));
    }

    pub fn clear(&self) {
        drop(self.0.take());
    }
}

impl fmt::Debug for Keep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Keep({})", self.0.borrow().len())
    }
}
