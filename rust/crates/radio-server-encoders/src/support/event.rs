use std::sync::{Arc, Mutex};

use super::threads::lock;

type Handler<A> = Arc<dyn Fn(&A) + Send + Sync>;

/// Un `event Action<A>` de la version C# : les abonnes sont appeles dans l'ordre, sur le thread qui leve l'evenement, sans verrou tenu.
pub(crate) struct Event<A: ?Sized>(Mutex<Vec<Handler<A>>>);

impl<A: ?Sized> Event<A> {
    pub fn new() -> Self {
        Event(Mutex::new(Vec::new()))
    }

    pub fn subscribe(&self, handler: impl Fn(&A) + Send + Sync + 'static) {
        lock(&self.0).push(Arc::new(handler));
    }

    pub fn raise(&self, value: &A) {
        let handlers = lock(&self.0).clone();
        for handler in handlers {
            handler(value);
        }
    }
}
