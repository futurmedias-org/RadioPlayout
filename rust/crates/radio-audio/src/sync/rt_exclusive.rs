use std::cell::UnsafeCell;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Etat reserve a un seul thread a la fois, le thread audio en regime normal.
///
/// Ce n'est pas un verrou : [`try_enter`](Self::try_enter) n'attend jamais (une seule operation atomique), un second entrant est refuse. Le
/// controle, lui, peut attendre la sortie du thread audio ([`enter`](Self::enter), [`wait_idle`](Self::wait_idle)), au plus la duree d'un bloc.
pub(crate) struct RtExclusive<T> {
    busy: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: la valeur n'est accessible que par un `RtExclusiveGuard`, et `busy` n'en laisse exister qu'un seul a la fois : deux threads n'ont
// jamais de reference simultanee, il suffit donc que `T` puisse changer de thread.
unsafe impl<T: Send> Sync for RtExclusive<T> {}

impl<T> RtExclusive<T> {
    pub const fn new(value: T) -> Self {
        RtExclusive {
            busy: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    /// Prend l'etat s'il est libre. N'attend jamais : utilisable sur le thread audio.
    ///
    /// `SeqCst` : le thread audio se declare occupe puis lit l'etat partage, le controle ecrit l'etat partage puis lit `busy` (barriere
    /// complete store-load des `Interlocked` de la version C#).
    pub fn try_enter(&self) -> Option<RtExclusiveGuard<'_, T>> {
        self.busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| RtExclusiveGuard { owner: self })
    }

    /// Attend l'etat. Jamais sur le thread audio.
    pub fn enter(&self) -> RtExclusiveGuard<'_, T> {
        let mut spins = 0;
        loop {
            if let Some(guard) = self.try_enter() {
                return guard;
            }
            backoff(&mut spins);
        }
    }

    /// Attend que l'etat ait ete vu libre une fois : ce qui etait en cours est fini. Jamais sur le thread audio.
    pub fn wait_idle(&self) {
        let mut spins = 0;
        while self.busy.load(Ordering::SeqCst) {
            backoff(&mut spins);
        }
    }
}

fn backoff(spins: &mut u32) {
    *spins += 1;
    match *spins {
        0..=20 => std::hint::spin_loop(),
        21..=100 => std::thread::yield_now(),
        _ => std::thread::sleep(Duration::from_millis(1)),
    }
}

/// Acces exclusif ; rend l'etat en sortant, y compris quand une panique traverse le rendu.
pub(crate) struct RtExclusiveGuard<'a, T> {
    owner: &'a RtExclusive<T>,
}

impl<T> Deref for RtExclusiveGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: cette garde est la seule en vie (`busy` pose par `try_enter`, rendu dans `drop`).
        unsafe { &*self.owner.value.get() }
    }
}

impl<T> DerefMut for RtExclusiveGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: cette garde est la seule en vie, et on la tient en exclusivite (`&mut self`).
        unsafe { &mut *self.owner.value.get() }
    }
}

impl<T> Drop for RtExclusiveGuard<'_, T> {
    fn drop(&mut self) {
        self.owner.busy.store(false, Ordering::SeqCst);
    }
}
