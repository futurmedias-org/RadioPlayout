//! Porte de `SchedulingService.cs` : programmation musicale cote serveur.

mod bulk_removal;
mod campaigns;
mod clocks;
mod deleted_items;
mod generation;
mod grid;
mod log_editing;
mod screen_editing;
mod screens;
mod stored_hour;
mod tail_plan;

use std::fmt;
use std::sync::Arc;

use radio_contracts::DateTime;
use radio_server_data::{DbError, RadioDb};
use radio_server_encoders::{BoxFuture, UtcNow};

pub use clocks::{save_clock, unknown_sequence_in_slot};
pub(crate) use deleted_items::empty_voice_slot;
pub use generation::{GenerationOptions, GenerationProgress, GenerationStepReport, HourSources, SimulatedHour, holder, simulate};
pub use grid::{add_exception, set_grid};
pub use log_editing::{Author, LoadedHourEdit};
#[doc(hidden)]
pub use log_editing::{HourClaim, claim_hour};
pub(crate) use log_editing::{claim_or_refuse, free_hour_duration, manual_note, tolerance};
pub use screen_editing::{ScreenLineRemoval, ScreenRemoval};
pub(crate) use screens::retime_main_hours;
pub(crate) use stored_hour::StoredHour;
pub use tail_plan::{TailPlan, TailRequest};

/// Travail glisse par un test au milieu d'une operation (course entre deux postes).
pub type TestHook = Arc<dyn Fn() -> BoxFuture<'static, ()> + Send + Sync>;

/// Travail glisse par un test dans le retrait groupe de chaque heure : heure, essai, puis faux avant le tri des lignes, vrai juste avant l'ecriture. Une erreur
/// simule une panne.
pub type BulkHook = Arc<dyn Fn(DateTime, i32, bool) -> BoxFuture<'static, Result<(), DbError>> + Send + Sync>;

/// Programmation musicale cote serveur : referentiel (horloges, modeles, grille, exceptions, regles), generation des logs par heure avec rapport de conflits,
/// editeur de log (remplacer, retirer, inserer, deplacer, regenerer). Les heures deja chargees dans la playlist sont verrouillees : elles se modifient dans la
/// playlist.
#[derive(Clone)]
pub struct SchedulingService {
    db: RadioDb,
    now: UtcNow,
    before_write: Option<TestHook>,
    before_bulk_hour: Option<BulkHook>,
}

impl fmt::Debug for SchedulingService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SchedulingService").finish_non_exhaustive()
    }
}

impl SchedulingService {
    pub fn new(db: RadioDb) -> Self {
        SchedulingService {
            db,
            now: Arc::new(DateTime::utc_now),
            before_write: None,
            before_bulk_hour: None,
        }
    }

    /// Horloge des dates ecrites (generation, edition).
    pub fn with_clock(self, now: UtcNow) -> Self {
        SchedulingService { now, ..self }
    }

    /// Tests de concurrence : appele dans une edition, entre la lecture de l'heure et son ecriture.
    #[doc(hidden)]
    pub fn with_before_write(self, hook: TestHook) -> Self {
        SchedulingService {
            before_write: Some(hook),
            ..self
        }
    }

    /// Tests de concurrence : appele par le retrait groupe.
    #[doc(hidden)]
    pub fn with_before_bulk_hour(self, hook: BulkHook) -> Self {
        SchedulingService {
            before_bulk_hour: Some(hook),
            ..self
        }
    }

    pub fn db(&self) -> &RadioDb {
        &self.db
    }
}
