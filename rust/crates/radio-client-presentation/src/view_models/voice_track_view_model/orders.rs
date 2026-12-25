use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    fmt,
    pin::Pin,
    rc::Rc,
};

use crate::abstractions::start;

type Order = Pin<Box<dyn Future<Output = ()>>>;

/// Gestes faits sur une prise, un a la fois et dans l'ordre. Ouvrir le micro ou arreter la prise peut attendre : un geste fait pendant ce temps attend son tour, et
/// se decide sur l'etat qu'il trouve alors.
#[derive(Default)]
pub struct TakeOrders {
    waiting: RefCell<VecDeque<Order>>,
    is_working: Cell<bool>,
}

impl fmt::Debug for TakeOrders {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TakeOrders({} en attente)", self.waiting.borrow().len())
    }
}

impl TakeOrders {
    pub fn is_working(&self) -> bool {
        self.is_working.get()
    }

    /// Fait l'ordre sur place si rien n'est en cours, sinon a son tour.
    pub fn push(self: &Rc<Self>, order: impl Future<Output = ()> + 'static) {
        self.waiting.borrow_mut().push_back(Box::pin(order));
        if self.is_working.replace(true) {
            return;
        }
        let orders = self.clone();
        start(async move {
            while let Some(order) = orders.next() {
                order.await;
            }
            orders.is_working.set(false);
        });
    }

    fn next(&self) -> Option<Order> {
        self.waiting.borrow_mut().pop_front()
    }

    /// Attend que les ordres deja donnes soient faits.
    pub async fn settled(self: &Rc<Self>) {
        if self.is_working() {
            let (done, wait) = tokio::sync::oneshot::channel();
            self.push(async move {
                let _ = done.send(());
            });
            let _ = wait.await;
        }
    }
}
