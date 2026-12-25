use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// f32 partage entre threads (`Volatile.Read` / `Volatile.Write` d'un `float`).
#[derive(Debug, Default)]
pub(crate) struct AtomicF32(AtomicU32);

impl AtomicF32 {
    pub const fn new(value: f32) -> Self {
        AtomicF32(AtomicU32::new(value.to_bits()))
    }

    pub fn load(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Acquire))
    }

    pub fn store(&self, value: f32) {
        self.0.store(value.to_bits(), Ordering::Release);
    }

    pub fn swap(&self, value: f32) -> f32 {
        f32::from_bits(self.0.swap(value.to_bits(), Ordering::AcqRel))
    }

    /// Garde le maximum : crete accumulee par un thread temps reel, remise a zero par le lecteur. Sans effet si `value` n'est pas positif.
    pub fn accumulate_max(&self, value: f32) {
        if value.is_nan() || value <= 0.0 {
            return;
        }
        let mut current = self.0.load(Ordering::Acquire);
        while f32::from_bits(current) < value {
            match self
                .0
                .compare_exchange(current, value.to_bits(), Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => break,
                Err(seen) => current = seen,
            }
        }
    }
}

/// f64 partage entre threads.
#[derive(Debug, Default)]
pub(crate) struct AtomicF64(AtomicU64);

impl AtomicF64 {
    pub const fn new(value: f64) -> Self {
        AtomicF64(AtomicU64::new(value.to_bits()))
    }

    pub fn load(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::Acquire))
    }

    pub fn store(&self, value: f64) {
        self.0.store(value.to_bits(), Ordering::Release);
    }
}
