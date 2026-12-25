use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, Ordering};

/// Etat du seul thread du pilote. L'entree est exclusive et ne s'attend pas : un second thread est refuse.
pub(crate) struct RtCell<T> {
    busy: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: `value` n'est accessible que dans `with`, par celui qui a fait passer `busy` de faux a vrai : un thread a la fois.
unsafe impl<T: Send> Sync for RtCell<T> {}

impl<T> RtCell<T> {
    pub fn new(value: T) -> Self {
        RtCell {
            busy: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    /// Prete la valeur ; `None` si elle est deja prise.
    pub fn with<R>(&self, body: impl FnOnce(&mut T) -> R) -> Option<R> {
        if self.busy.swap(true, Ordering::Acquire) {
            return None;
        }
        let _release = Release(&self.busy);
        // SAFETY: `busy` vient d'etre pris et n'est rendu qu'a la sortie, meme sur panique : l'acces est exclusif.
        Some(body(unsafe { &mut *self.value.get() }))
    }
}

struct Release<'a>(&'a AtomicBool);

impl Drop for Release<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
