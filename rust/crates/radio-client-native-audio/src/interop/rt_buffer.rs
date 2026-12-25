use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicBool, Ordering};

/// Tampon de travail du seul thread du pilote, alloue a l'ouverture. L'entree est exclusive et ne s'attend pas : un second thread est refuse
/// au lieu d'ecrire en meme temps.
pub(crate) struct RtBuffer {
    busy: AtomicBool,
    samples: UnsafeCell<Box<[f32]>>,
}

// SAFETY: `samples` n'est lu et ecrit que dans `with`, par celui qui a fait passer `busy` de faux a vrai.
unsafe impl Sync for RtBuffer {}

impl RtBuffer {
    pub fn new(samples: usize) -> Self {
        RtBuffer {
            busy: AtomicBool::new(false),
            samples: UnsafeCell::new(vec![0f32; samples].into_boxed_slice()),
        }
    }

    /// Prete le tampon ; `None` s'il est deja pris.
    pub fn with<R>(&self, body: impl FnOnce(&mut [f32]) -> R) -> Option<R> {
        if self.busy.swap(true, Ordering::Acquire) {
            return None;
        }
        let _release = Release(&self.busy);
        // SAFETY: `busy` vient d'etre pris et n'est rendu qu'a la sortie, meme sur panique : l'acces est exclusif.
        Some(body(unsafe { &mut *self.samples.get() }))
    }
}

struct Release<'a>(&'a AtomicBool);

impl Drop for Release<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
