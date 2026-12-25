use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::AudioError;

/// Demande d'arret d'un travail long (analyse, rendu), partagee entre celui qui demande et celui qui travaille. Les clones sont lies.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_canceled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// Erreur [`AudioError::Canceled`] si l'arret est demande.
    pub fn check(&self) -> Result<(), AudioError> {
        if self.is_canceled() { Err(AudioError::Canceled) } else { Ok(()) }
    }
}
