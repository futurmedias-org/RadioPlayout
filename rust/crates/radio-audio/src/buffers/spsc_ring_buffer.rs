use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::AudioError;

/// Index isole sur sa propre ligne de cache (128 octets : deux lignes, le prechargement d'Intel les prend par paires, et la ligne d'Apple).
#[repr(align(128))]
struct PaddedIndex(AtomicU64);

struct Ring<T> {
    buffer: Box<[UnsafeCell<T>]>,
    mask: u64,
    // Faux partage evite : chaque index sur sa propre ligne de cache.
    head: PaddedIndex, // prochain index de lecture (consommateur)
    tail: PaddedIndex, // prochain index d'ecriture (producteur)
}

// SAFETY: les cases ne sont touchees que par le producteur (celles hors de [head, tail)) et le consommateur (celles de [head, tail)), qui sont
// uniques (poignees non clonables, methodes en `&mut self`). La publication de `tail` / `head` (Release / Acquire) les fait changer de main.
unsafe impl<T: Send> Sync for Ring<T> {}

impl<T> Ring<T> {
    fn count(&self) -> usize {
        // `head` d'abord : `tail` lu ensuite ne peut pas etre en retard sur lui.
        let head = self.head.0.load(Ordering::Acquire);
        let tail = self.tail.0.load(Ordering::Acquire);
        (tail.wrapping_sub(head) as usize).min(self.buffer.len())
    }

    /// Debut des cases. `UnsafeCell<T>` a la meme representation que `T`.
    fn base(&self) -> *mut T {
        UnsafeCell::raw_get(self.buffer.as_ptr())
    }
}

/// Ring buffer mono-producteur / mono-consommateur, sans verrou, sans allocation apres construction.
/// Le producteur (thread decodeur) ecrit, le consommateur (thread audio) lit.
/// Les index sont des compteurs monotones 64 bits : pas de modulo ambigu, pas d'ABA.
///
/// La version C# partage un seul objet et compte sur les appelants pour respecter les roles ; ici [`split`](Self::split) les separe, et c'est
/// le compilateur qui garantit un seul producteur et un seul consommateur. Le `Reset()` du C# (consommateur garanti inactif) devient
/// [`RingConsumer::clear`] : il faut tenir le consommateur pour vider.
pub struct SpscRingBuffer<T: Copy + Default + Send> {
    producer: RingProducer<T>,
    consumer: RingConsumer<T>,
}

impl<T: Copy + Default + Send> SpscRingBuffer<T> {
    pub fn new(capacity_power_of_two: usize) -> Result<Self, AudioError> {
        if !capacity_power_of_two.is_power_of_two() {
            return Err(AudioError::InvalidArgument(
                "La capacite doit etre une puissance de deux.".to_owned(),
            ));
        }
        let buffer = (0..capacity_power_of_two).map(|_| UnsafeCell::new(T::default())).collect();
        let ring = Arc::new(Ring {
            buffer,
            mask: capacity_power_of_two as u64 - 1,
            head: PaddedIndex(AtomicU64::new(0)),
            tail: PaddedIndex(AtomicU64::new(0)),
        });
        Ok(SpscRingBuffer {
            producer: RingProducer { ring: ring.clone() },
            consumer: RingConsumer { ring },
        })
    }

    pub fn capacity(&self) -> usize {
        self.producer.capacity()
    }

    pub fn count(&self) -> usize {
        self.producer.count()
    }

    pub fn free_space(&self) -> usize {
        self.producer.free_space()
    }

    /// Separe les deux roles, un par thread.
    pub fn split(self) -> (RingProducer<T>, RingConsumer<T>) {
        (self.producer, self.consumer)
    }
}

/// Cote ecriture d'un [`SpscRingBuffer`].
pub struct RingProducer<T: Copy + Default + Send> {
    ring: Arc<Ring<T>>,
}

impl<T: Copy + Default + Send> RingProducer<T> {
    pub fn capacity(&self) -> usize {
        self.ring.buffer.len()
    }

    /// Nombre d'elements disponibles en lecture (vue approximative mais sure pour chaque cote).
    pub fn count(&self) -> usize {
        self.ring.count()
    }

    pub fn free_space(&self) -> usize {
        self.capacity() - self.count()
    }

    pub(crate) fn monitor(&self) -> RingMonitor<T> {
        RingMonitor { ring: self.ring.clone() }
    }

    /// Ecrit tout ou rien.
    pub fn try_write(&mut self, source: &[T]) -> bool {
        let ring = &*self.ring;
        let tail = ring.tail.0.load(Ordering::Relaxed); // seul le producteur ecrit tail
        let head = ring.head.0.load(Ordering::Acquire);
        let capacity = ring.buffer.len();
        if capacity - (tail.wrapping_sub(head) as usize) < source.len() {
            return false;
        }

        let start = (tail & ring.mask) as usize;
        let first_part = source.len().min(capacity - start);
        // SAFETY: les `source.len()` cases a partir de `tail` sont libres (verifie ci-dessus) : le consommateur ne les lira qu'une fois `tail`
        // publie. `start + first_part <= capacity`, et le reste, plus court que la capacite, repart du debut. `source` ne peut pas
        // recouvrir le tampon, prive a ce module.
        unsafe {
            let base = ring.base();
            std::ptr::copy_nonoverlapping(source.as_ptr(), base.add(start), first_part);
            std::ptr::copy_nonoverlapping(source.as_ptr().add(first_part), base, source.len() - first_part);
        }

        ring.tail.0.store(tail.wrapping_add(source.len() as u64), Ordering::Release);
        true
    }

    /// Ecrit un element.
    pub fn try_push(&mut self, item: T) -> bool {
        self.try_write(std::slice::from_ref(&item))
    }
}

/// Cote lecture d'un [`SpscRingBuffer`].
pub struct RingConsumer<T: Copy + Default + Send> {
    ring: Arc<Ring<T>>,
}

impl<T: Copy + Default + Send> RingConsumer<T> {
    pub fn capacity(&self) -> usize {
        self.ring.buffer.len()
    }

    /// Nombre d'elements disponibles en lecture (vue approximative mais sure pour chaque cote).
    pub fn count(&self) -> usize {
        self.ring.count()
    }

    /// Lit jusqu'a `destination.len()` elements. Retourne le nombre lu.
    pub fn read(&mut self, destination: &mut [T]) -> usize {
        let ring = &*self.ring;
        let head = ring.head.0.load(Ordering::Relaxed); // seul le consommateur ecrit head
        let tail = ring.tail.0.load(Ordering::Acquire);
        let available = tail.wrapping_sub(head) as usize;
        let to_read = available.min(destination.len());
        if to_read == 0 {
            return 0;
        }

        let start = (head & ring.mask) as usize;
        let first_part = to_read.min(ring.buffer.len() - start);
        // SAFETY: les `to_read` cases a partir de `head` sont publiees (`tail` lu en Acquire) : le producteur n'y touchera pas tant que `head`
        // n'a pas avance. `start + first_part <= capacity`, `to_read <= destination.len()`, et `destination` (exclusive) ne peut pas
        // recouvrir le tampon, prive a ce module.
        unsafe {
            let base = ring.base();
            std::ptr::copy_nonoverlapping(base.add(start), destination.as_mut_ptr(), first_part);
            std::ptr::copy_nonoverlapping(base, destination.as_mut_ptr().add(first_part), to_read - first_part);
        }

        ring.head.0.store(head.wrapping_add(to_read as u64), Ordering::Release);
        to_read
    }

    /// Lit un element.
    pub fn try_pop(&mut self) -> Option<T> {
        let mut item = [T::default()];
        (self.read(&mut item) == 1).then_some(item[0])
    }

    /// Vide le buffer : tout ce qui etait publie est abandonne.
    pub fn clear(&mut self) {
        let tail = self.ring.tail.0.load(Ordering::Acquire);
        self.ring.head.0.store(tail, Ordering::Release);
    }
}

/// Observateur du remplissage, pour les autres threads (interface, statistiques).
pub(crate) struct RingMonitor<T> {
    ring: Arc<Ring<T>>,
}

impl<T> RingMonitor<T> {
    pub fn capacity(&self) -> usize {
        self.ring.buffer.len()
    }

    pub fn count(&self) -> usize {
        self.ring.count()
    }
}

/// Plus petite puissance de deux qui contient `samples` echantillons.
pub(crate) fn next_power_of_two(samples: usize) -> usize {
    samples.max(1).next_power_of_two()
}
