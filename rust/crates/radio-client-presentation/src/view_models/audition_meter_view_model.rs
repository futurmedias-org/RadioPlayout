use radio_audio::{TimeSpan, mixing::LevelMeter};
use radio_ui::{bindable, model::Observable};

use crate::view_models::DeckViewModel;

/// Vumetre de pre-ecoute des editeurs de cue et de mix, alimente a chaque tic par la crete du dernier bloc joue. Les barres montent aussitot et retombent de
/// 24 dB/s, comme le trait des decks : la crete d'un seul bloc sautillerait.
#[derive(Debug)]
pub struct AuditionMeterViewModel {
    /// Crete du dernier tic (dBFS) : trait de crete et point de saturation.
    pub peak_left_db: Observable<f64>,
    pub peak_right_db: Observable<f64>,
    /// Hauteur des barres (dBFS).
    pub bar_left_db: Observable<f64>,
    pub bar_right_db: Observable<f64>,
}

bindable!(AuditionMeterViewModel { peak_left_db, peak_right_db, bar_left_db, bar_right_db, fn is_silent });

impl Default for AuditionMeterViewModel {
    fn default() -> Self {
        let floor = || Observable::new(Self::FLOOR_DB);
        Self {
            peak_left_db: floor(),
            peak_right_db: floor(),
            bar_left_db: floor(),
            bar_right_db: floor(),
        }
    }
}

impl AuditionMeterViewModel {
    pub const FLOOR_DB: f64 = DeckViewModel::LEVEL_FLOOR_DB;
    pub const CEILING_DB: f64 = 6.0;
    /// Retombee des barres.
    pub const FALL_DB_PER_SECOND: f64 = 24.0;

    /// Plus rien a dessiner.
    pub fn is_silent(&self) -> bool {
        [&self.peak_left_db, &self.peak_right_db, &self.bar_left_db, &self.bar_right_db]
            .into_iter()
            .all(|level| level.get() <= Self::FLOOR_DB)
    }

    /// Un tic : crete lineaire (1 = 0 dBFS), nulle hors lecture.
    pub fn update(&self, (left, right): (f32, f32), delta: TimeSpan) {
        let fall = Self::FALL_DB_PER_SECOND * delta.total_seconds().max(0.0);
        for (peak, bar, linear) in [
            (&self.peak_left_db, &self.bar_left_db, left),
            (&self.peak_right_db, &self.bar_right_db, right),
        ] {
            let db = Self::to_db(linear);
            peak.set(db);
            bar.set(db.max(Self::FLOOR_DB.max(bar.get() - fall)));
        }
    }

    /// Crete lineaire en dBFS, bornee comme sur les decks ; le silence donne le plancher.
    pub fn to_db(linear: f32) -> f64 {
        let db = LevelMeter::db(f64::from(linear));
        if db.is_finite() {
            db.clamp(Self::FLOOR_DB, Self::CEILING_DB)
        } else {
            Self::FLOOR_DB
        }
    }
}
