//! Travail partagé par plusieurs demandeurs. Pas d'équivalent dans `src/` : en C#, une copie commune s'arrêtait avec le `CancellationToken` du premier demandeur, et les autres échouaient avec lui.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::hash::Hash;
use std::sync::Mutex;

use futures_util::future::{BoxFuture, FutureExt, Shared, WeakShared};

use crate::error::Result;
use crate::files::lock;

/// Une seule exécution à la fois par clé : les demandes suivantes attendent la même. Elle continue tant qu'un demandeur l'attend, et s'arrête quand tous ont lâché leur futur.
pub(crate) struct SharedWork<K, T: Clone>(Mutex<HashMap<K, WeakShared<BoxFuture<'static, Result<T>>>>>);

impl<K, T: Clone> Default for SharedWork<K, T> {
    fn default() -> Self {
        SharedWork(Mutex::default())
    }
}

impl<K, T: Clone> fmt::Debug for SharedWork<K, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SharedWork")
    }
}

impl<K: Eq + Hash, T: Clone> SharedWork<K, T> {
    pub(crate) fn run<F>(&self, key: K, start: impl FnOnce() -> F) -> Shared<BoxFuture<'static, Result<T>>>
    where
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let mut running = lock(&self.0);
        running.retain(|_, work| work.upgrade().is_some_and(|w| w.peek().is_none()));
        if let Some(work) = running.get(&key).and_then(WeakShared::upgrade) {
            return work;
        }
        let work = start().boxed().shared();
        if let Some(weak) = work.downgrade() {
            running.insert(key, weak);
        }
        work
    }
}
