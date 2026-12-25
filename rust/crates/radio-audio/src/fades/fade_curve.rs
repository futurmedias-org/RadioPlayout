#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum FadeCurve {
    Linear = 0,
    #[default]
    Logarithmic = 1,
    SCurve = 2,
}

impl FadeCurve {
    pub(crate) fn from_i32(value: i32) -> FadeCurve {
        match value {
            1 => FadeCurve::Logarithmic,
            2 => FadeCurve::SCurve,
            _ => FadeCurve::Linear,
        }
    }
}

const LOG_RANGE_DB: f32 = 60.0;

/// Forme des fondus. Toutes les fonctions sont pures, sans allocation, monotones,
/// et verifient shape(0) = 1 et shape(1) = 0 pour un fade-out.
pub struct FadeShapes;

impl FadeShapes {
    /// Gain lineaire d'un fade-out a la progression t dans `[0,1]`.
    pub fn fade_out(curve: FadeCurve, t: f32) -> f32 {
        if t <= 0.0 {
            return 1.0;
        }
        if t >= 1.0 {
            return 0.0;
        }
        match curve {
            FadeCurve::Linear => 1.0 - t,
            // Descente reguliere en dB (perception constante), coupee a -60 dB puis ramenee a 0 en fin.
            FadeCurve::Logarithmic => Self::db_to_linear(-LOG_RANGE_DB * t) * (1.0 - t * t * t),
            FadeCurve::SCurve => 0.5 * (1.0 + (std::f32::consts::PI * t).cos()),
        }
    }

    /// Gain lineaire d'un fade-in a la progression t dans `[0,1]`.
    pub fn fade_in(curve: FadeCurve, t: f32) -> f32 {
        Self::fade_out(curve, 1.0 - t)
    }

    pub fn db_to_linear(db: f32) -> f32 {
        10f32.powf(db / 20.0)
    }

    pub fn linear_to_db(linear: f32) -> f32 {
        if linear <= 1e-9 { -180.0 } else { 20.0 * linear.log10() }
    }
}
