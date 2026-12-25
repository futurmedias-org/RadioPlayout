//! Fonctions que le pilote appelle. ASIO ne leur passe aucun contexte : chaque sortie ouverte prend une place dans une table fixe, et chaque
//! place a ses propres fonctions. (NAudio fabrique une fonction par objet a l'execution, ce que Rust ne fait pas.)

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};

use super::asio_driver::Callbacks;
use super::asio_out::Playback;
use crate::lock;

/// Sorties ASIO ouvertes en meme temps, tous pilotes confondus. Le poste en ouvre deux (PFL et cartwall).
pub(crate) const MAX_OUTPUTS: usize = 16;

struct Slot {
    playback: AtomicPtr<Playback>,
    /// Callbacks en cours sur cette place.
    running: AtomicUsize,
    /// Le pilote demande a etre rouvert.
    reset: AtomicBool,
}

static SLOTS: [Slot; MAX_OUTPUTS] = [const {
    Slot {
        playback: AtomicPtr::new(null_mut()),
        running: AtomicUsize::new(0),
        reset: AtomicBool::new(false),
    }
}; MAX_OUTPUTS];

static RESERVED: Mutex<[bool; MAX_OUTPUTS]> = Mutex::new([false; MAX_OUTPUTS]);

/// Une place de la table, rendue au `drop`.
pub(super) struct SlotGuard(usize);

impl SlotGuard {
    /// `None` : toutes les places sont prises.
    pub fn reserve() -> Option<SlotGuard> {
        let mut reserved = lock(&RESERVED);
        let index = reserved.iter().position(|taken| !taken)?;
        reserved[index] = true;
        Some(SlotGuard(index))
    }

    pub fn callbacks(&self) -> &'static Callbacks {
        &TABLE[self.0]
    }

    /// Ouvre la place : les callbacks du pilote atteignent `playback`.
    ///
    /// # Safety
    /// `playback` reste valable jusqu'au retour de [`close`](Self::close) ou au `drop` de la place.
    pub unsafe fn open(&self, playback: *const Playback) {
        // Ce que le pilote a demande pendant son reglage est deja fait.
        SLOTS[self.0].reset.store(false, Ordering::SeqCst);
        SLOTS[self.0].playback.store(playback.cast_mut(), Ordering::SeqCst);
    }

    pub fn take_reset(&self) -> bool {
        SLOTS[self.0].reset.swap(false, Ordering::SeqCst)
    }

    /// Ferme la place et attend la fin d'un callback en cours : au retour, `playback` n'est plus utilise. Jamais depuis le callback.
    pub fn close(&self) {
        let slot = &SLOTS[self.0];
        slot.playback.store(null_mut(), Ordering::SeqCst);
        while slot.running.load(Ordering::SeqCst) != 0 {
            std::thread::yield_now();
        }
    }
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        self.close();
        lock(&RESERVED)[self.0] = false;
    }
}

// ------------------------------------------------------ thread du pilote : zero allocation, aucun verrou, aucune panique sortante

unsafe extern "C" fn buffer_switch<const N: usize>(index: i32, _direct: i32) {
    let slot = &SLOTS[N];
    // Compte avant de lire l'adresse : `close` l'efface, puis attend que le compte retombe a zero.
    slot.running.fetch_add(1, Ordering::SeqCst);
    let playback = slot.playback.load(Ordering::SeqCst);
    if !playback.is_null() {
        // SAFETY: adresse non nulle lue apres le compte : `close` n'est pas revenu, donc l'objet est vivant (contrat de `open`).
        let playback = unsafe { &*playback };
        // Le rendu isole deja ses pannes ; rien ne doit remonter vers le pilote.
        let _ = catch_unwind(AssertUnwindSafe(|| playback.buffer_switch(index)));
    }
    slot.running.fetch_sub(1, Ordering::SeqCst);
}

unsafe extern "C" fn sample_rate_did_change(_rate: f64) {}

const SELECTOR_SUPPORTED: i32 = 1;
const ENGINE_VERSION: i32 = 2;
const RESET_REQUEST: i32 = 3;

/// Reponses de NAudio, plus une : la demande de reinitialisation (taille de tampon changee dans le panneau du pilote) est annoncee comme comprise,
/// et retenue. Elle ne se traite jamais ici : le pilote attend la reponse.
unsafe extern "C" fn message<const N: usize>(selector: i32, value: i32, _message: *mut c_void, _opt: *mut f64) -> i32 {
    match (selector, value) {
        (SELECTOR_SUPPORTED, ENGINE_VERSION | RESET_REQUEST) => 1,
        (ENGINE_VERSION, _) => 2,
        (RESET_REQUEST, _) => {
            SLOTS[N].reset.store(true, Ordering::SeqCst);
            1
        }
        _ => 0,
    }
}

unsafe extern "C" fn buffer_switch_time_info(_time: *mut c_void, _index: i32, _direct: i32) -> *mut c_void {
    null_mut()
}

const fn callbacks<const N: usize>() -> Callbacks {
    Callbacks {
        buffer_switch: buffer_switch::<N>,
        sample_rate_did_change,
        message: message::<N>,
        buffer_switch_time_info,
    }
}

static TABLE: [Callbacks; MAX_OUTPUTS] = [
    callbacks::<0>(),
    callbacks::<1>(),
    callbacks::<2>(),
    callbacks::<3>(),
    callbacks::<4>(),
    callbacks::<5>(),
    callbacks::<6>(),
    callbacks::<7>(),
    callbacks::<8>(),
    callbacks::<9>(),
    callbacks::<10>(),
    callbacks::<11>(),
    callbacks::<12>(),
    callbacks::<13>(),
    callbacks::<14>(),
    callbacks::<15>(),
];
