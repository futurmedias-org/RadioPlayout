use std::ptr;
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::lock;

/// Objet immuable publie par le controle et lu par le thread audio : remplace le « champ reference lu en volatile » de la version C#.
///
/// - Cote RT, [`read`](Self::read) coute deux operations atomiques : ni attente, ni comptage de reference, ni liberation.
/// - Cote controle, [`store`](Self::store) remplace l'objet et met l'ancien de cote ; il n'est libere (toujours par un thread de controle) que
///   lorsqu'aucune lecture n'est en cours. Un lecteur arrive ensuite ne peut voir que le nouveau.
pub(crate) struct RtCell<T> {
    current: AtomicPtr<T>,
    readers: AtomicUsize,
    owned: Mutex<Owned<T>>,
}

struct Owned<T> {
    current: Option<Arc<T>>,
    retired: Vec<Arc<T>>,
}

impl<T> RtCell<T> {
    pub fn new(value: Option<Arc<T>>) -> Self {
        let cell = RtCell {
            current: AtomicPtr::new(ptr::null_mut()),
            readers: AtomicUsize::new(0),
            owned: Mutex::new(Owned {
                current: None,
                retired: Vec::new(),
            }),
        };
        cell.store(value);
        cell
    }

    /// Publie `value`. Jamais sur le thread audio.
    pub fn store(&self, value: Option<Arc<T>>) {
        let mut owned = lock(&self.owned);
        let raw = value.as_ref().map_or(ptr::null_mut(), |v| Arc::as_ptr(v).cast_mut());
        self.current.store(raw, Ordering::SeqCst);
        if let Some(old) = std::mem::replace(&mut owned.current, value) {
            owned.retired.push(old);
        }
        let free = if self.readers.load(Ordering::SeqCst) == 0 {
            std::mem::take(&mut owned.retired)
        } else {
            Vec::new()
        };
        drop(owned);
        drop(free); // hors du verrou : liberer un objet peut en liberer d'autres
    }

    /// L'objet publie, pour le controle.
    pub fn get(&self) -> Option<Arc<T>> {
        lock(&self.owned).current.clone()
    }

    /// Lecture temps reel : l'objet reste valide tant que la garde vit.
    pub fn read(&self) -> RtRef<'_, T> {
        self.readers.fetch_add(1, Ordering::SeqCst);
        RtRef {
            cell: self,
            value: self.current.load(Ordering::SeqCst),
        }
    }
}

pub(crate) struct RtRef<'a, T> {
    cell: &'a RtCell<T>,
    value: *const T,
}

impl<T> RtRef<'_, T> {
    pub fn get(&self) -> Option<&T> {
        // SAFETY: `value` est nul ou vient d'un `Arc` garde par la cellule (courant ou mis de cote). `store` ne lache un objet qu'apres avoir
        // publie le suivant puis vu `readers` a zero, le tout en `SeqCst` : comme cette garde s'est comptee avant de lire le pointeur, soit
        // elle a lu le nouveau, soit `store` l'a vue et garde l'ancien. L'objet n'est jamais modifie (acces partage seulement).
        unsafe { self.value.as_ref() }
    }
}

impl<T> Drop for RtRef<'_, T> {
    fn drop(&mut self) {
        self.cell.readers.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// Valeur dont la liberation se voit : une lecture apres liberation donnerait autre chose que deux moities egales.
    struct Pair(u64, u64);

    impl Drop for Pair {
        fn drop(&mut self) {
            self.0 = u64::MAX;
            self.1 = 0;
        }
    }

    #[test]
    fn a_reader_never_sees_a_freed_value_and_nothing_leaks() {
        let cell = Arc::new(RtCell::new(Some(Arc::new(Pair(0, 0)))));
        let stop = Arc::new(AtomicBool::new(false));
        let reader = {
            let (cell, stop) = (cell.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut last = 0;
                while !stop.load(Ordering::Relaxed) {
                    let guard = cell.read();
                    let pair = guard.get().expect("toujours une valeur");
                    assert_eq!(pair.0, pair.1);
                    assert!(pair.0 >= last, "les publications se voient dans l'ordre");
                    last = pair.0;
                }
            })
        };
        let mut published = Vec::new();
        for i in 1..=20_000 {
            let value = Arc::new(Pair(i, i));
            published.push(Arc::downgrade(&value));
            cell.store(Some(value));
        }
        stop.store(true, Ordering::Relaxed);
        reader.join().unwrap();
        cell.store(None);
        assert!(
            published.iter().all(|w| w.strong_count() == 0),
            "tout ce qui a ete retire est libere"
        );
    }
}
